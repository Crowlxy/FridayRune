//! Real Windows native backend for Friday (`RealBackend`), implementing
//! `friday_core::services::{SearchService, PreviewService, ActionService, WorkspaceService, FridayBackend}`.
//!
//! Zero mocks, zero FFI/JSON bridge: calls `friday-search` directly in-process as a Rust rlib,
//! reads/writes Old Friday's data formats atomically (`settings.json`, `tiles.json`, `notes/*.md`,
//! `clipboard.db`, `snapshot.bin`, `usage.json`, `learning.json`), and invokes Win32 APIs directly.

pub mod ai;
pub mod catalog;
pub mod clipboard;
mod direct_path;
pub mod icons;
pub mod paths;
pub mod preview;
pub mod storage;
#[cfg(windows)]
pub mod watcher;
pub mod win32;

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread;

#[cfg(feature = "bench")]
use friday_core::bench::{self, Detail};
use friday_core::models::{
    ActionEntry, AiProviderSummary, AiTurn, ClipboardEntry, ClipboardTypeFilter, FileTypeFilter,
    IconBitmap, IconHint, IndexStatus, ItemId, ItemKind, MatchRange, NoteDocument, PaletteMode,
    PreviewContent, PreviewData, RegisteredFolderItem, SearchItem, SearchPage, SearchStatus,
    SnippetEntry, SwitcherWindowItem, TaskEntry, TileTab, TileTone,
};
use friday_core::services::{
    ActionResult, ActionService, FridayBackend, PreviewService, SearchService, WorkspaceService,
};
use friday_core::settings::FridaySettings;
use friday_search::content::{ContentCache, search_cached as content_search_cached};
use friday_search::crawler::{CrawlOptions, crawl as crawl_dir};
use friday_search::index::{
    Index, Item as SearchCoreItem, ItemKind as CoreItemKind, PreparedItems, SOURCE_MANUAL, Snapshot,
};
use friday_search::ranking::{RankingParams, search as core_search};

use crate::ai::AiRunner;
use crate::catalog::{
    builtin_features, discover_start_menu_apps, icon_for_app, icon_for_path, parse_placeholders,
    system_actions_catalog, window_commands_catalog, windows_settings_catalog,
};
use crate::clipboard::ClipboardStore;
use crate::direct_path::{DirectPath, Lookup};
use crate::icons::IconService;
use crate::paths::{FridayPaths, now_unix, write_atomic};
use crate::preview::{build_clipboard_preview, build_file_preview, build_snippet_preview};
use crate::storage::{
    LoadedSettings, RegisteredFolder, export_backup_bundle, extract_tasks, load_learning,
    load_notes, load_snippets, load_tiles, load_usage, notes_dir, save_learning, save_note,
    save_tiles, save_usage, toggle_task_in_notes,
};

type Wake = Arc<dyn Fn() + Send + Sync>;

// A scan must finish applying its filesystem reads before a live batch can
// update the same source. Watcher shutdown can interrupt a wait for that scan.
#[derive(Default)]
struct IndexWork {
    busy: Mutex<bool>,
    available: Condvar,
}

impl IndexWork {
    fn acquire(self: &Arc<Self>, stop: Option<&AtomicBool>) -> Option<IndexWorkGuard> {
        let mut busy = self.busy.lock().unwrap();
        while *busy && !stop.is_some_and(|s| s.load(Ordering::Acquire)) {
            busy = self.available.wait(busy).unwrap();
        }
        if stop.is_some_and(|s| s.load(Ordering::Acquire)) {
            return None;
        }
        *busy = true;
        Some(IndexWorkGuard(Arc::clone(self)))
    }

    #[cfg(windows)]
    fn cancel_waits(&self, stop: &AtomicBool) {
        let _busy = self.busy.lock().unwrap();
        stop.store(true, Ordering::Release);
        self.available.notify_all();
    }
}

struct IndexWorkGuard(Arc<IndexWork>);

impl Drop for IndexWorkGuard {
    fn drop(&mut self) {
        *self.0.busy.lock().unwrap() = false;
        self.0.available.notify_all();
    }
}

/// Production Windows native backend for Friday.
pub struct RealBackend {
    #[cfg(windows)]
    watcher: Option<watcher::DirectoryWatcher>,
    #[cfg(windows)]
    background_index: bool,
    paths: FridayPaths,
    loaded_settings: LoadedSettings,
    index: Arc<RwLock<Index>>,
    content_cache: ContentCache,
    index_ready: Arc<AtomicBool>,
    index_scanning: Arc<AtomicBool>,
    index_work: Arc<IndexWork>,
    index_epoch: Arc<AtomicUsize>,
    background_dirty: Arc<AtomicBool>,
    indexed_count: Arc<AtomicUsize>,
    manual_items: HashMap<String, SearchItem>,
    manual_order: Vec<String>,
    clipboard: ClipboardStore,
    icons: IconService,
    ai_runner: AiRunner,
    last_start_with_windows: bool,
    wake: Option<Wake>,
    wake_lookup: Option<Wake>,
    browse: Lookup<(DirectPath, FileTypeFilter), Vec<friday_search::ranking::Hit>>,
    preview: Lookup<(String, Option<String>), PreviewData>,
    snippets: Vec<SnippetEntry>,
    notes_root: PathBuf,
    notes: Vec<NoteDocument>,
    tasks: Vec<TaskEntry>,
    tile_tabs: Vec<TileTab>,
    switcher_windows: Vec<SwitcherWindowItem>,
    ai_turns: Vec<AiTurn>,
    favorites: HashMap<String, bool>,
}

impl RealBackend {
    /// Starts the real backend using the current user's Friday directories (`%APPDATA%\Friday` &
    /// `%LOCALAPPDATA%\Friday`, or `FRIDAY_DATA_DIR` when overridden).
    pub fn start() -> Self {
        Self::start_in(FridayPaths::resolve(), true)
    }

    /// Starts the native backend on the UI thread and wakes the host when background work completes.
    pub fn start_with_wake(wake: impl Fn() + Send + Sync + 'static) -> Self {
        Self::start_inner(FridayPaths::resolve(), true, Some(Arc::new(wake)))
    }

    /// Starts the backend rooted at `paths`. When `background_index` is `true`, loads
    /// `snapshot.bin` (or crawls registered folders) asynchronously on a background thread.
    pub fn start_in(paths: FridayPaths, background_index: bool) -> Self {
        Self::start_inner(paths, background_index, None)
    }

    fn start_inner(paths: FridayPaths, background_index: bool, wake: Option<Wake>) -> Self {
        let loaded_settings = LoadedSettings::load(&paths);
        let notes_root = notes_dir(&paths, loaded_settings.notes_folder.as_deref());
        let notes = load_notes(&notes_root);
        let tasks = extract_tasks(&notes);
        let tile_tabs = load_tiles(&paths);
        let snippets = load_snippets(&paths);
        let mut clipboard = ClipboardStore::open(paths.clipboard_db());
        clipboard.observe(loaded_settings.settings.clipboard_enabled, wake.as_ref());

        let ManualCatalog {
            items: manual_items,
            order: manual_order,
            core_items: core_manual,
        } = build_manual_catalog(&loaded_settings, &paths, background_index);

        let mut initial_index = Index::new();
        let usage_records = load_usage(&paths);
        let learning_records = load_learning(&paths);
        let mut favorites = HashMap::new();
        for u in &usage_records {
            if u.pinned {
                favorites.insert(u.id.clone(), true);
            }
        }
        if !usage_records.is_empty() {
            initial_index.import_usage(usage_records);
        }
        if !learning_records.is_empty() {
            initial_index.import_learning(learning_records);
        }
        initial_index
            .replace_source_prepared(SOURCE_MANUAL, PreparedItems::with_aliases(core_manual));

        let initial_len = initial_index.len();
        let index = Arc::new(RwLock::new(initial_index));
        let index_ready = Arc::new(AtomicBool::new(!background_index));
        let index_scanning = Arc::new(AtomicBool::new(false));
        let background_dirty = Arc::new(AtomicBool::new(false));
        let wake_lookup: Option<Wake> = wake.as_ref().map(|wake| {
            let wake = Arc::clone(wake);
            let dirty = Arc::clone(&background_dirty);
            Arc::new(move || {
                dirty.store(true, Ordering::Release);
                wake();
            }) as Wake
        });
        let indexed_count = Arc::new(AtomicUsize::new(initial_len));
        let index_work: Arc<IndexWork> = Arc::default();
        let index_epoch: Arc<AtomicUsize> = Arc::default();

        let switcher_windows = if background_index {
            win32::to_switcher_items(&win32::enumerate_windows())
        } else {
            Vec::new()
        };
        let preview_paths = paths.clone();
        let last_start_with_windows = loaded_settings.settings.start_with_windows;

        let mut backend = Self {
            #[cfg(windows)]
            watcher: None,
            #[cfg(windows)]
            background_index,
            paths,
            loaded_settings,
            index,
            content_cache: ContentCache::default(),
            index_ready,
            index_scanning,
            index_work,
            index_epoch,
            background_dirty,
            indexed_count,
            manual_items,
            manual_order,
            clipboard,
            icons: IconService::new(wake.clone()),
            ai_runner: AiRunner::new(wake.clone()),
            last_start_with_windows,
            wake,
            wake_lookup,
            browse: Lookup::new(|(path, filter): &(DirectPath, FileTypeFilter)| {
                path.browse(*filter)
            }),
            preview: Lookup::new(move |(path, query): &(String, Option<String>)| {
                build_file_preview(&preview_paths, path, query.as_deref())
            }),
            snippets,
            notes_root,
            notes,
            tasks,
            tile_tabs,
            switcher_windows,
            ai_turns: Vec::new(),
            favorites,
        };
        if background_index {
            let guard = backend.index_work.acquire(None).unwrap();
            backend.restart_watcher();
            let idx_bg = Arc::clone(&backend.index);
            let ready_bg = Arc::clone(&backend.index_ready);
            let count_bg = Arc::clone(&backend.indexed_count);
            let epoch = Arc::clone(&backend.index_epoch);
            let paths_bg = backend.paths.clone();
            let folders = backend.loaded_settings.registered_folders.clone();
            let wake_bg = backend.index_wake();
            if thread::Builder::new()
                .name("friday-index-loader".to_owned())
                .spawn(move || {
                    let targets = index_targets(&paths_bg, &folders);
                    load_or_crawl_index(&idx_bg, &paths_bg, &targets, &count_bg, (&epoch, 0));
                    ready_bg.store(true, Ordering::Release);
                    drop(guard);
                    wake_bg();
                })
                .is_err()
            {
                backend.index_ready.store(true, Ordering::Release);
                backend.index_wake()();
            }
        }
        backend
    }

    fn index_wake(&self) -> Wake {
        self.wake_lookup.clone().unwrap_or_else(|| {
            let dirty = Arc::clone(&self.background_dirty);
            Arc::new(move || dirty.store(true, Ordering::Release))
        })
    }

    fn restart_watcher(&mut self) {
        #[cfg(windows)]
        if self.background_index {
            drop(self.watcher.take());
            self.watcher = watcher::DirectoryWatcher::start_with_work(
                &self.loaded_settings.registered_folders,
                Arc::clone(&self.index),
                Arc::clone(&self.indexed_count),
                self.index_wake(),
                Arc::clone(&self.index_work),
            )
            .ok();
        }
    }

    fn request_rescan(&mut self, reconfigured: bool) -> Result<String, String> {
        if self.index_scanning.swap(true, Ordering::AcqRel) && !reconfigured {
            return Ok("すでに再走査を実行中です".to_owned());
        }
        let index = Arc::clone(&self.index);
        let scanning = Arc::clone(&self.index_scanning);
        let count = Arc::clone(&self.indexed_count);
        let work = Arc::clone(&self.index_work);
        let epoch = Arc::clone(&self.index_epoch);
        let expected = epoch.load(Ordering::Acquire);
        let wake = self.index_wake();
        let paths = self.paths.clone();
        let folders = self.loaded_settings.registered_folders.clone();
        if thread::Builder::new()
            .name("friday-index-rescan".to_owned())
            .spawn(move || {
                let guard = work.acquire(None).unwrap();
                if epoch.load(Ordering::Acquire) != expected {
                    return;
                }
                let targets = if reconfigured {
                    folders
                } else {
                    index_targets(&paths, &folders)
                };
                let keep = targets
                    .iter()
                    .map(|folder| folder.path.clone())
                    .collect::<Vec<_>>();
                if let Ok(mut idx) = index.write()
                    && epoch.load(Ordering::Relaxed) == expected
                {
                    idx.retain_folders(&keep);
                    count.store(idx.len(), Ordering::Relaxed);
                }
                crawl_index_targets(&index, &targets, &count, (&epoch, expected));
                let bytes = index.read().ok().and_then(|idx| {
                    (epoch.load(Ordering::Relaxed) == expected)
                        .then(|| idx.to_snapshot().encode().ok())
                        .flatten()
                });
                if let Some(bytes) = bytes {
                    let _ = write_atomic(&paths.snapshot_bin(), &bytes);
                }
                // Reconfiguration advances the epoch under the same index lock.
                let finished = if let Ok(_index) = index.read()
                    && epoch.load(Ordering::Relaxed) == expected
                {
                    scanning.store(false, Ordering::Release);
                    true
                } else {
                    false
                };
                drop(guard);
                if finished {
                    wake();
                }
            })
            .is_err()
        {
            self.index_scanning.store(false, Ordering::Release);
            return Err("再走査スレッドを起動できませんでした".to_owned());
        }
        Ok("インデックスの再走査を開始しました".to_owned())
    }

    fn registered_folders_changed(&mut self, removed: Option<&str>) -> Result<(), String> {
        #[cfg(windows)]
        drop(self.watcher.take());
        if let Ok(mut idx) = self.index.write() {
            self.index_epoch.fetch_add(1, Ordering::Release);
            if let Some(path) = removed {
                idx.replace_source(path, Vec::new());
                self.indexed_count.store(idx.len(), Ordering::Relaxed);
            }
        }
        self.restart_watcher();
        self.request_rescan(true).map(|_| ())
    }

    /// Direct access to the underlying `friday-search` index (useful for tests & benchmarks).
    pub fn index(&self) -> &Arc<RwLock<Index>> {
        &self.index
    }

    /// Returns total indexed item count (manual + file index).
    pub fn indexed_item_count(&self) -> usize {
        self.indexed_count.load(Ordering::Relaxed)
    }

    fn resolve_target_path(&self, id: &ItemId) -> Option<String> {
        if let Some(item) = self.manual_items.get(&id.0) {
            return Some(item.target_path.clone());
        }
        if let Some(clip) = self.clipboard.entries().iter().find(|c| &c.id == id) {
            return Some(clip.full_text.clone());
        }
        if let Some(snip) = self.snippets.iter().find(|s| &s.id == id) {
            return Some(snip.template.clone());
        }
        if let Some(rest) = id.0.strip_prefix("app:") {
            return Some(rest.to_owned());
        }
        if let Some(rest) = id.0.strip_prefix("file:") {
            return Some(rest.to_owned());
        }
        // In `friday-search`, file/folder item IDs ARE their full filesystem paths.
        if Path::new(&id.0).is_absolute() || id.0.contains('\\') || id.0.contains('/') {
            return Some(id.0.clone());
        }
        None
    }

    fn hit_to_search_item(
        &self,
        hit: &friday_search::ranking::Hit,
        query: &str,
        section: &str,
    ) -> SearchItem {
        if let Some(existing) = self.manual_items.get(&hit.id) {
            let mut item = existing.clone();
            item.pinned = hit.pinned || *self.favorites.get(&hit.id).unwrap_or(&false);
            item.section = section.to_owned();
            item.match_ranges = compute_match_ranges(&item.title, query);
            return item;
        }
        let is_dir = hit.kind == CoreItemKind::Folder;
        let kind = match hit.kind {
            CoreItemKind::Application => ItemKind::Application,
            CoreItemKind::Folder => ItemKind::Folder,
            CoreItemKind::Quicklink => ItemKind::Quicklink,
            CoreItemKind::Command => ItemKind::Command,
            CoreItemKind::File | CoreItemKind::Snippet => ItemKind::File,
        };
        let parent_loc = Path::new(&hit.path)
            .parent()
            .map(|p| self.paths.shorten_display(&p.to_string_lossy()))
            .filter(|s| !s.is_empty());
        let icon = match kind {
            ItemKind::Application => icon_for_app(&hit.name),
            _ => icon_for_path(&hit.path, is_dir),
        };
        let primary_action_label = if is_dir {
            "フォルダを開く".to_owned()
        } else {
            "開く".to_owned()
        };
        SearchItem {
            id: ItemId(hit.id.clone()),
            kind,
            title: hit.name.clone(),
            location: parent_loc,
            target_path: hit.path.clone(),
            section: section.to_owned(),
            icon,
            pinned: hit.pinned || *self.favorites.get(&hit.id).unwrap_or(&false),
            primary_action_label,
            match_ranges: compute_match_ranges(&hit.name, query),
            arguments: Vec::new(),
            opens_mode: None,
            opens_window: None,
        }
    }

    fn search_direct_path(
        &self,
        generation: u64,
        query: &str,
        filter: FileTypeFilter,
    ) -> Option<SearchPage> {
        let Some(path) = DirectPath::parse(query, self.paths.home.as_deref()) else {
            self.browse.clear();
            return None;
        };
        let hits = if let Some(wake) = &self.wake_lookup {
            self.browse.get((path, filter), wake)
        } else {
            Ok(Some(Arc::new(path.browse(filter))))
        };
        let items: Vec<_> = hits
            .iter()
            .filter_map(|hits| hits.as_ref())
            .flat_map(|hits| hits.iter())
            .map(|hit| {
                let section = if hit.kind == CoreItemKind::Folder {
                    "フォルダ"
                } else {
                    "ファイル"
                };
                self.hit_to_search_item(hit, "", section)
            })
            .collect();
        Some(SearchPage {
            generation,
            status: if !matches!(hits, Ok(None)) && items.is_empty() {
                SearchStatus::EmptyNoResults
            } else {
                SearchStatus::Ready
            },
            total_count: items.len(),
            items,
            fallbacks: Vec::new(),
            status_notice: match hits {
                Ok(None) => Some("パスを確認しています…".to_owned()),
                Err(_) => Some("パスを確認できませんでした".to_owned()),
                Ok(Some(_)) => None,
            },
        })
    }

    fn build_fallbacks(&self, query: &str) -> Vec<SearchItem> {
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let engine = &self.loaded_settings.web_search_engine;
        let web_url = format_web_search_url(engine, q);
        let mut out = vec![
            SearchItem {
                id: ItemId(format!("fallback:web:{q}")),
                kind: ItemKind::WebFallback,
                title: format!("{engine} で「{q}」を検索"),
                location: Some("ブラウザで開く".to_owned()),
                target_path: web_url,
                section: "フォールバック".to_owned(),
                icon: IconHint::Browser,
                pinned: false,
                primary_action_label: "Web 検索".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            SearchItem {
                id: ItemId(format!("fallback:files:{q}")),
                kind: ItemKind::FileSearchFallback,
                title: format!("ファイル検索で「{q}」を探す"),
                location: Some("ファイル検索".to_owned()),
                target_path: q.to_owned(),
                section: "フォールバック".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F3AF}',
                    tone: Some(TileTone::Teal),
                },
                pinned: false,
                primary_action_label: "ファイル検索".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::FileSearch),
                opens_window: None,
            },
        ];
        if self.loaded_settings.settings.ai_enabled {
            out.push(SearchItem {
                id: ItemId(format!("fallback:ai:{q}")),
                kind: ItemKind::AiFallback,
                title: format!("AI に「{q}」を聞く"),
                location: Some("AI".to_owned()),
                target_path: q.to_owned(),
                section: "フォールバック".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F708}',
                    tone: Some(TileTone::Purple),
                },
                pinned: false,
                primary_action_label: "AI に聞く".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: Some(PaletteMode::Ai),
                opens_window: None,
            });
        }
        out
    }

    fn persist_usage_and_learning(&self) {
        if let Ok(idx) = self.index.read() {
            let _ = save_usage(&self.paths, &idx.export_usage());
            let _ = save_learning(&self.paths, idx.export_learning());
        }
    }
}

fn index_targets(paths: &FridayPaths, folders: &[RegisteredFolder]) -> Vec<RegisteredFolder> {
    if !folders.is_empty() {
        return folders.to_vec();
    }
    paths
        .home
        .iter()
        .flat_map(|home| ["Desktop", "Documents", "Downloads"].map(|sub| home.join(sub)))
        .filter(|path| path.is_dir())
        .map(|path| RegisteredFolder {
            path: path.to_string_lossy().into_owned(),
            max_depth: 4,
        })
        .collect()
}

fn load_or_crawl_index(
    index_lock: &RwLock<Index>,
    paths: &FridayPaths,
    targets: &[RegisteredFolder],
    count: &AtomicUsize,
    (epoch, expected): (&AtomicUsize, usize),
) {
    let snap_path = paths.snapshot_bin();
    let mut loaded_from_snapshot = false;
    #[cfg(feature = "bench")]
    let mut snapshot_items = 0;

    let bytes = fs::read(&snap_path);
    #[cfg(feature = "bench")]
    bench::record("snapshot_read_end", Detail::Success { ok: bytes.is_ok() });

    let decoded = bytes.ok().and_then(|bytes| {
        let decoded = Snapshot::decode(&bytes);
        #[cfg(feature = "bench")]
        bench::record(
            "snapshot_decode_end",
            Detail::Success {
                ok: decoded.is_ok(),
            },
        );
        decoded.ok()
    });
    if let Some(snapshot) = decoded
        && let Ok(mut idx) = index_lock.write()
        && epoch.load(Ordering::Relaxed) == expected
    {
        let keep = targets.iter().map(|f| f.path.clone()).collect::<Vec<_>>();
        let loaded = idx.load_snapshot(snapshot);
        let n = loaded.saturating_sub(idx.retain_folders(&keep));
        count.store(idx.len(), Ordering::Relaxed);
        #[cfg(feature = "bench")]
        {
            snapshot_items = n;
            bench::record("snapshot_build_end", Detail::Count { items: n });
        }
        if n > 0 {
            loaded_from_snapshot = true;
        }
    }

    if !loaded_from_snapshot {
        crawl_index_targets(index_lock, targets, count, (epoch, expected));
    }

    #[cfg(feature = "bench")]
    bench::record(
        "index_ready",
        Detail::Index {
            items: count.load(Ordering::Relaxed),
            snapshot_items,
        },
    );
}

fn crawl_index_targets(
    index_lock: &RwLock<Index>,
    targets: &[RegisteredFolder],
    count: &AtomicUsize,
    (epoch, expected): (&AtomicUsize, usize),
) {
    for folder in targets {
        if epoch.load(Ordering::Acquire) != expected {
            break;
        }
        let opts = CrawlOptions {
            max_depth: folder.max_depth,
            ..Default::default()
        };
        let crawled = crawl_dir(Path::new(&folder.path), &opts);
        if !crawled.root_unreadable {
            let prepared = PreparedItems::new(crawled.items);
            if let Ok(mut idx) = index_lock.write()
                && epoch.load(Ordering::Relaxed) == expected
            {
                idx.replace_source_prepared(&folder.path, prepared);
                count.store(idx.len(), Ordering::Relaxed);
            }
        }
    }
}

struct ManualCatalog {
    items: HashMap<String, SearchItem>,
    order: Vec<String>,
    core_items: Vec<(SearchCoreItem, Vec<String>)>,
}

fn build_manual_catalog(
    loaded: &LoadedSettings,
    paths: &FridayPaths,
    discover_apps: bool,
) -> ManualCatalog {
    let mut map = HashMap::new();
    let mut order = Vec::new();
    let mut core_items: Vec<(SearchCoreItem, Vec<String>)> = Vec::new();

    let mut insert = |item: SearchItem, core_kind: CoreItemKind, aliases: Vec<String>| {
        let id = item.id.0.clone();
        if map.contains_key(&id) {
            return;
        }
        core_items.push((
            SearchCoreItem::new(
                id.clone(),
                core_kind,
                item.title.clone(),
                item.target_path.clone(),
            ),
            aliases,
        ));
        order.push(id.clone());
        map.insert(id, item);
    };

    for (item, aliases) in builtin_features() {
        insert(item, CoreItemKind::Command, aliases);
    }

    for (i, ql) in loaded.quicklinks.iter().enumerate() {
        let args = parse_placeholders(&ql.path);
        let mut aliases = Vec::new();
        if !ql.alias.is_empty() {
            aliases.push(ql.alias.clone());
        }
        let is_web = ql.path.starts_with("http://") || ql.path.starts_with("https://");
        let item = SearchItem {
            id: ItemId(format!("quicklink:{i}:{}", ql.name)),
            kind: ItemKind::Quicklink,
            title: ql.name.clone(),
            location: Some(if is_web {
                "Quicklink (Web)".to_owned()
            } else {
                paths.shorten_display(&ql.path)
            }),
            target_path: ql.path.clone(),
            section: "Quicklinks".to_owned(),
            icon: if is_web {
                IconHint::Browser
            } else {
                IconHint::Glyph {
                    codepoint: '\u{F4FB}',
                    tone: Some(TileTone::Teal),
                }
            },
            pinned: false,
            primary_action_label: "開く".to_owned(),
            match_ranges: Vec::new(),
            arguments: args,
            opens_mode: None,
            opens_window: None,
        };
        insert(item, CoreItemKind::Quicklink, aliases);
    }

    for (i, cmd) in loaded.commands.iter().enumerate() {
        let mut aliases = Vec::new();
        if !cmd.alias.is_empty() {
            aliases.push(cmd.alias.clone());
        }
        let item = SearchItem {
            id: ItemId(format!("cmd:{i}:{}", cmd.name)),
            kind: ItemKind::Command,
            title: cmd.name.clone(),
            location: Some(cmd.command.clone()),
            target_path: cmd.command.clone(),
            section: "コマンド".to_owned(),
            icon: IconHint::Glyph {
                codepoint: '\u{F74E}',
                tone: Some(TileTone::Ink),
            },
            pinned: false,
            primary_action_label: "実行".to_owned(),
            match_ranges: Vec::new(),
            arguments: Vec::new(),
            opens_mode: None,
            opens_window: None,
        };
        insert(item, CoreItemKind::Command, aliases);
    }

    if discover_apps {
        for app in discover_start_menu_apps() {
            let item = SearchItem {
                id: ItemId(app.id),
                kind: ItemKind::Application,
                title: app.name.clone(),
                location: Some("アプリ".to_owned()),
                target_path: app.path,
                section: "アプリケーション".to_owned(),
                icon: icon_for_app(&app.name),
                pinned: false,
                primary_action_label: "起動".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            };
            insert(item, CoreItemKind::Application, app.aliases);
        }
    }

    if loaded.settings.windows_settings_enabled {
        for (item, aliases) in windows_settings_catalog() {
            insert(item, CoreItemKind::Command, aliases);
        }
    }
    if loaded.settings.system_actions_enabled {
        for (item, aliases) in system_actions_catalog() {
            insert(item, CoreItemKind::Command, aliases);
        }
    }
    if loaded.settings.window_management_enabled {
        for (item, aliases) in window_commands_catalog() {
            insert(item, CoreItemKind::Command, aliases);
        }
    }

    ManualCatalog {
        items: map,
        order,
        core_items,
    }
}

impl SearchService for RealBackend {
    fn search_launcher(&self, generation: u64, query: &str, simulate_empty: bool) -> SearchPage {
        if simulate_empty {
            return SearchPage {
                generation,
                status: SearchStatus::EmptyGettingStarted,
                items: Vec::new(),
                fallbacks: Vec::new(),
                total_count: 0,
                status_notice: None,
            };
        }
        let q = query.trim();
        if let Some(page) = self.search_direct_path(generation, q, FileTypeFilter::All) {
            return page;
        }
        let now = now_unix();
        let params = RankingParams::default();

        let hits = self
            .index
            .read()
            .map(|idx| core_search(&idx, q, now, 80, &params))
            .unwrap_or_default();

        let mut items: Vec<SearchItem> = Vec::new();
        if q.is_empty() {
            // Show pinned / frequently used items from real usage first, then top built-in features.
            let mut seen = std::collections::HashSet::new();
            for h in hits.iter().take(12) {
                if seen.insert(h.id.clone()) {
                    let sec = if h.pinned {
                        "お気に入り"
                    } else {
                        "最近使った項目"
                    };
                    items.push(self.hit_to_search_item(h, "", sec));
                }
            }
            for id in &self.manual_order {
                if items.len() >= 18 {
                    break;
                }
                if let Some(it) = self.manual_items.get(id)
                    && matches!(it.kind, ItemKind::BuiltinFeature | ItemKind::Quicklink)
                    && seen.insert(id.clone())
                {
                    let mut cloned = it.clone();
                    cloned.section = "よく使う項目".to_owned();
                    items.push(cloned);
                }
            }
        } else {
            for h in &hits {
                let sec = if h.pinned {
                    "お気に入り"
                } else {
                    match h.kind {
                        CoreItemKind::Application => "アプリケーション",
                        CoreItemKind::Quicklink => "Quicklinks",
                        CoreItemKind::Command => self
                            .manual_items
                            .get(&h.id)
                            .map(|m| m.section.as_str())
                            .unwrap_or("コマンド"),
                        CoreItemKind::File | CoreItemKind::Folder | CoreItemKind::Snippet => {
                            "ファイルとフォルダ"
                        }
                    }
                };
                items.push(self.hit_to_search_item(h, q, sec));
            }
        }

        let fallbacks = self.build_fallbacks(q);
        let status = if items.is_empty() && !q.is_empty() {
            SearchStatus::EmptyNoResults
        } else {
            SearchStatus::Ready
        };
        let total_count = items.len();
        SearchPage {
            generation,
            status,
            items,
            fallbacks,
            total_count,
            status_notice: self.index_status_hint(),
        }
    }

    fn search_files(
        &self,
        generation: u64,
        query: &str,
        filter: FileTypeFilter,
        folder_scope: Option<&str>,
    ) -> SearchPage {
        let q = query.trim();
        let now = now_unix();
        let params = RankingParams::default();

        // Support `content:<text>` real full-text file search via `friday_search::content`.
        if let Some((prefix_q, content_needle)) = split_content_query(q)
            && !content_needle.is_empty()
        {
            self.browse.clear();
            let Ok(idx) = self.index.read() else {
                return SearchPage {
                    generation,
                    status: SearchStatus::EmptyNoResults,
                    items: Vec::new(),
                    fallbacks: Vec::new(),
                    total_count: 0,
                    status_notice: None,
                };
            };
            let scope_query = build_file_search_query(prefix_q, filter, folder_scope);
            let candidates = if scope_query.is_empty() {
                core_search(&idx, "file:", now, 500, &params)
            } else {
                core_search(&idx, &scope_query, now, 500, &params)
            };
            let candidate_items: Vec<(SearchCoreItem, bool)> = candidates
                .iter()
                .filter(|h| h.kind == CoreItemKind::File)
                .map(|h| {
                    (
                        SearchCoreItem::new(h.id.clone(), h.kind, h.name.clone(), h.path.clone()),
                        h.pinned,
                    )
                })
                .collect();
            drop(idx);
            let matched = content_search_cached(
                candidate_items.into_iter(),
                content_needle,
                120,
                || false,
                &self.content_cache,
            );
            let items: Vec<SearchItem> = matched
                .iter()
                .map(|h| self.hit_to_search_item(h, content_needle, "本文一致"))
                .collect();
            let total_count = items.len();
            return SearchPage {
                generation,
                status: if items.is_empty() {
                    SearchStatus::EmptyNoResults
                } else {
                    SearchStatus::Ready
                },
                items,
                fallbacks: Vec::new(),
                total_count,
                status_notice: Some(format!("本文検索: \"{content_needle}\" ({total_count} 件)")),
            };
        }

        if let Some(page) = self.search_direct_path(generation, q, filter) {
            return page;
        }
        let effective = build_file_search_query(q, filter, folder_scope);
        let hits = self
            .index
            .read()
            .map(|idx| core_search(&idx, &effective, now, 200, &params))
            .unwrap_or_default();

        let items: Vec<SearchItem> = hits
            .iter()
            .filter(|h| matches!(h.kind, CoreItemKind::File | CoreItemKind::Folder))
            .filter(|h| matches_file_type_filter(h, filter))
            .filter(|h| match folder_scope {
                Some(scope) if !scope.is_empty() => starts_with_folder(&h.path, scope),
                _ => true,
            })
            .map(|h| {
                let sec = if h.kind == CoreItemKind::Folder {
                    "フォルダ"
                } else {
                    "ファイル"
                };
                self.hit_to_search_item(h, q, sec)
            })
            .collect();

        let total_count = items.len();
        SearchPage {
            generation,
            status: if items.is_empty() && !q.is_empty() {
                SearchStatus::EmptyNoResults
            } else {
                SearchStatus::Ready
            },
            items,
            fallbacks: Vec::new(),
            total_count,
            status_notice: self.index_status_hint(),
        }
    }

    fn search_clipboard(&self, query: &str, filter: ClipboardTypeFilter) -> Vec<ClipboardEntry> {
        self.clipboard.search(query, filter)
    }

    fn search_snippets(&self, query: &str) -> Vec<SnippetEntry> {
        let q = query.trim().to_lowercase();
        self.snippets
            .iter()
            .filter(|s| s.enabled)
            .filter(|s| {
                q.is_empty()
                    || s.name.to_lowercase().contains(&q)
                    || s.template.to_lowercase().contains(&q)
                    || s.keyword
                        .as_deref()
                        .is_some_and(|k| k.to_lowercase().contains(&q))
            })
            .cloned()
            .collect()
    }

    fn search_tasks(&self, query: &str, show_completed: bool) -> Vec<TaskEntry> {
        let q = query.trim().to_lowercase();
        self.tasks
            .iter()
            .filter(|t| show_completed || !t.completed)
            .filter(|t| {
                q.is_empty()
                    || t.text.to_lowercase().contains(&q)
                    || t.note_title.to_lowercase().contains(&q)
            })
            .cloned()
            .collect()
    }
}

impl PreviewService for RealBackend {
    fn preview_file(&self, id: &ItemId, content_query: Option<&str>) -> PreviewData {
        let Some(path) = self.resolve_target_path(id) else {
            return PreviewData {
                title: id.0.clone(),
                content: PreviewContent::None,
                info: Vec::new(),
            };
        };
        // A preview for a direct path or a network share can also require filesystem I/O.
        if let Some(wake) = &self.wake_lookup
            && (path.starts_with("\\\\") || self.browse.is_requested())
        {
            let key = (path, content_query.map(str::to_owned));
            let pending_title = Path::new(&key.0)
                .file_name()
                .map_or_else(|| key.0.clone(), |name| name.to_string_lossy().into_owned());
            return self.preview.get(key, wake).ok().flatten().map_or_else(
                || PreviewData {
                    title: pending_title,
                    content: PreviewContent::None,
                    info: Vec::new(),
                },
                |preview| (*preview).clone(),
            );
        }
        self.preview.clear();
        build_file_preview(&self.paths, &path, content_query)
    }

    fn preview_clipboard(&self, id: &ItemId) -> PreviewData {
        if let Some(entry) = self.clipboard.entries().iter().find(|e| &e.id == id) {
            return build_clipboard_preview(entry);
        }
        PreviewData {
            title: String::new(),
            content: PreviewContent::None,
            info: Vec::new(),
        }
    }

    fn preview_snippet(&self, id: &ItemId) -> PreviewData {
        if let Some(entry) = self.snippets.iter().find(|s| &s.id == id) {
            return build_snippet_preview(entry);
        }
        PreviewData {
            title: String::new(),
            content: PreviewContent::None,
            info: Vec::new(),
        }
    }
}

impl ActionService for RealBackend {
    fn actions_for(&self, mode: PaletteMode, id: &ItemId) -> Vec<ActionEntry> {
        match mode {
            PaletteMode::Clipboard => vec![
                ActionEntry {
                    id: "copy-text".to_owned(),
                    label: "クリップボードへコピー".to_owned(),
                    glyph: '\u{F2CA}',
                    shortcut: vec!["Enter".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "pin".to_owned(),
                    label: "ピン留めを切り替え".to_owned(),
                    glyph: '\u{F5EA}',
                    shortcut: vec!["Ctrl".to_owned(), "P".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "delete-clip".to_owned(),
                    label: "履歴から削除".to_owned(),
                    glyph: '\u{F34D}',
                    shortcut: vec!["Del".to_owned()],
                    destructive: true,
                    requires_confirm: false,
                    separator_before: true,
                },
            ],
            PaletteMode::Snippets => vec![ActionEntry {
                id: "copy-text".to_owned(),
                label: "スニペットをコピー".to_owned(),
                glyph: '\u{F2CA}',
                shortcut: vec!["Enter".to_owned()],
                destructive: false,
                requires_confirm: false,
                separator_before: false,
            }],
            PaletteMode::Tasks => vec![ActionEntry {
                id: "toggle-task".to_owned(),
                label: "完了状態を切り替え".to_owned(),
                glyph: '\u{EC92}',
                shortcut: vec!["Enter".to_owned()],
                destructive: false,
                requires_confirm: false,
                separator_before: false,
            }],
            _ => {
                let is_file = self
                    .resolve_target_path(id)
                    .is_some_and(|p| Path::new(&p).exists());
                let mut actions = vec![ActionEntry {
                    id: "open".to_owned(),
                    label: "開く".to_owned(),
                    glyph: '\u{F5AC}',
                    shortcut: vec!["Enter".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                }];
                if is_file {
                    actions.push(ActionEntry {
                        id: "reveal".to_owned(),
                        label: "エクスプローラーで表示".to_owned(),
                        glyph: '\u{F423}',
                        shortcut: vec!["Ctrl".to_owned(), "Enter".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                    actions.push(ActionEntry {
                        id: "open-admin".to_owned(),
                        label: "管理者として実行".to_owned(),
                        glyph: '\u{F6B6}',
                        shortcut: vec![],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                }
                actions.push(ActionEntry {
                    id: "copy-path".to_owned(),
                    label: "パスをコピー".to_owned(),
                    glyph: '\u{F2CA}',
                    shortcut: vec!["Ctrl".to_owned(), "Shift".to_owned(), "C".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: true,
                });
                actions.push(ActionEntry {
                    id: "favorite".to_owned(),
                    label: "お気に入りを切り替え".to_owned(),
                    glyph: '\u{F708}',
                    shortcut: vec!["Ctrl".to_owned(), "P".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                });
                if is_file {
                    actions.push(ActionEntry {
                        id: "trash".to_owned(),
                        label: "ゴミ箱へ移動".to_owned(),
                        glyph: '\u{F34D}',
                        shortcut: vec!["Ctrl".to_owned(), "Del".to_owned()],
                        destructive: true,
                        requires_confirm: true,
                        separator_before: true,
                    });
                }
                actions
            }
        }
    }

    fn execute(&mut self, action_id: &str, target: &ItemId, confirmed: bool) -> ActionResult {
        // Window Switcher activation (`hwnd:<num>`).
        if let Some(hwnd_str) = target.0.strip_prefix("hwnd:")
            && let Ok(hwnd) = hwnd_str.parse::<isize>()
        {
            return match win32::activate_window(hwnd) {
                Ok(()) => ActionResult::Success {
                    notice: "ウィンドウを切り替えました".to_owned(),
                },
                Err(message) => ActionResult::Error { message },
            };
        }

        // Window Management snap commands (`win:*`).
        if let Some(layout) = target.0.strip_prefix("win:") {
            return match win32::snap_window(None, layout, self.loaded_settings.window_gap) {
                Ok(()) => ActionResult::Success {
                    notice: "ウィンドウを配置しました".to_owned(),
                },
                Err(message) => ActionResult::Error { message },
            };
        }

        // System Actions (`sys:*`) with confirmation support.
        if let Some(sys_cmd) = target.0.strip_prefix("sys:") {
            let needs_confirm = self.loaded_settings.settings.system_actions_confirm
                && matches!(sys_cmd, "restart" | "shutdown" | "signout" | "empty-trash");
            if needs_confirm && !confirmed {
                let (title, msg, label) = match sys_cmd {
                    "restart" => (
                        "PC を再起動しますか？",
                        "作業中のデータは保存してください。",
                        "再起動",
                    ),
                    "shutdown" => (
                        "PC をシャットダウンしますか？",
                        "作業中のデータは保存してください。",
                        "シャットダウン",
                    ),
                    "signout" => (
                        "サインアウトしますか？",
                        "現在のセッションを終了します。",
                        "サインアウト",
                    ),
                    _ => (
                        "ゴミ箱を空にしますか？",
                        "ゴミ箱内のファイルは完全に削除されます。",
                        "空にする",
                    ),
                };
                return ActionResult::NeedsConfirmation {
                    title: title.to_owned(),
                    message: msg.to_owned(),
                    confirm_label: label.to_owned(),
                    destructive: true,
                };
            }
            let res = match sys_cmd {
                "lock" => win32::lock_workstation(),
                "sleep" => win32::sleep_system(),
                "signout" => win32::sign_out(),
                "restart" => win32::restart_system(),
                "shutdown" => win32::shutdown_system(),
                "empty-trash" => win32::empty_recycle_bin(),
                _ => Err("未対応のシステム操作です".to_owned()),
            };
            return match res {
                Ok(()) => ActionResult::Success {
                    notice: "システム操作を実行しました".to_owned(),
                },
                Err(message) => ActionResult::Error { message },
            };
        }

        // Web search fallback (`fallback:web:<query>`).
        if let Some(q) = target.0.strip_prefix("fallback:web:") {
            let url = format_web_search_url(&self.loaded_settings.web_search_engine, q);
            return match win32::shell_open(&url) {
                Ok(()) => ActionResult::Success {
                    notice: "ブラウザで検索しました".to_owned(),
                },
                Err(message) => ActionResult::Error { message },
            };
        }

        match action_id {
            "copy-text" | "paste" | "paste_snippet" => {
                if let Some(clip) = self.clipboard.entries().iter().find(|c| &c.id == target) {
                    let txt = clip.full_text.clone();
                    return match self.clipboard.write_to_system_clipboard(&txt) {
                        Ok(()) => ActionResult::Success {
                            notice: "コピーしました".to_owned(),
                        },
                        Err(message) => ActionResult::Error { message },
                    };
                }
                if let Some(snip) = self.snippets.iter().find(|s| &s.id == target) {
                    let txt = snip.template.clone();
                    return match self.clipboard.write_to_system_clipboard(&txt) {
                        Ok(()) => ActionResult::Success {
                            notice: format!("スニペット「{}」をコピーしました", snip.name),
                        },
                        Err(message) => ActionResult::Error { message },
                    };
                }
                // Also support copying raw text (e.g. calculator/color result passed via ItemId).
                match self.clipboard.write_to_system_clipboard(&target.0) {
                    Ok(()) => ActionResult::Success {
                        notice: "コピーしました".to_owned(),
                    },
                    Err(message) => ActionResult::Error { message },
                }
            }
            "copy-path" => {
                let Some(path) = self.resolve_target_path(target) else {
                    return ActionResult::Error {
                        message: "コピーするパスが見つかりません".to_owned(),
                    };
                };
                match self.clipboard.write_to_system_clipboard(&path) {
                    Ok(()) => ActionResult::Success {
                        notice: "パスをコピーしました".to_owned(),
                    },
                    Err(message) => ActionResult::Error { message },
                }
            }
            "pin" => {
                let pinned = self.toggle_pin_clipboard(target);
                ActionResult::Success {
                    notice: if pinned {
                        "ピン留めしました".to_owned()
                    } else {
                        "ピン留めを解除しました".to_owned()
                    },
                }
            }
            "delete-clip" => {
                if self.clipboard.delete_item(target) {
                    ActionResult::Success {
                        notice: "クリップボード履歴から削除しました".to_owned(),
                    }
                } else {
                    ActionResult::Error {
                        message: "削除対象が見つかりません".to_owned(),
                    }
                }
            }
            "favorite" => {
                let fav = self.toggle_favorite_item(target);
                ActionResult::Success {
                    notice: if fav {
                        "お気に入りに追加しました".to_owned()
                    } else {
                        "お気に入りを解除しました".to_owned()
                    },
                }
            }
            "toggle-task" => {
                let done = self.toggle_task_completed(target);
                ActionResult::Success {
                    notice: if done {
                        "タスクを完了にしました".to_owned()
                    } else {
                        "タスクを未完了に戻しました".to_owned()
                    },
                }
            }
            "reveal" => {
                let Some(path) = self.resolve_target_path(target) else {
                    return ActionResult::Error {
                        message: "対象パスが見つかりません".to_owned(),
                    };
                };
                match win32::reveal_in_explorer(&path) {
                    Ok(()) => ActionResult::Success {
                        notice: "エクスプローラーで表示しました".to_owned(),
                    },
                    Err(message) => ActionResult::Error { message },
                }
            }
            "open-admin" => {
                let Some(path) = self.resolve_target_path(target) else {
                    return ActionResult::Error {
                        message: "対象パスが見つかりません".to_owned(),
                    };
                };
                match win32::shell_open_as_admin(&path) {
                    Ok(()) => ActionResult::Success {
                        notice: "管理者として起動しました".to_owned(),
                    },
                    Err(message) => ActionResult::Error { message },
                }
            }
            "trash" => {
                let Some(path) = self.resolve_target_path(target) else {
                    return ActionResult::Error {
                        message: "対象パスが見つかりません".to_owned(),
                    };
                };
                if !confirmed {
                    let name = Path::new(&path)
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| path.clone());
                    return ActionResult::NeedsConfirmation {
                        title: "ゴミ箱へ移動しますか？".to_owned(),
                        message: format!("「{name}」をゴミ箱へ移動します。"),
                        confirm_label: "ゴミ箱へ移動".to_owned(),
                        destructive: true,
                    };
                }
                match win32::trash_file(&path) {
                    Ok(()) => ActionResult::Success {
                        notice: "ゴミ箱へ移動しました".to_owned(),
                    },
                    Err(message) => ActionResult::Error { message },
                }
            }
            _ => {
                // Default "open" / "launch" action.
                let Some(path) = self.resolve_target_path(target) else {
                    return ActionResult::Error {
                        message: "対象が見つかりません".to_owned(),
                    };
                };
                match win32::shell_open(&path) {
                    Ok(()) => ActionResult::Success {
                        notice: "開きました".to_owned(),
                    },
                    Err(message) => ActionResult::Error { message },
                }
            }
        }
    }
}

impl WorkspaceService for RealBackend {
    fn settings(&self) -> &FridaySettings {
        &self.loaded_settings.settings
    }

    fn settings_mut(&mut self) -> &mut FridaySettings {
        &mut self.loaded_settings.settings
    }

    fn notes(&self) -> &[NoteDocument] {
        &self.notes
    }

    fn notes_mut(&mut self) -> &mut Vec<NoteDocument> {
        &mut self.notes
    }

    fn tile_tabs(&self) -> &[TileTab] {
        &self.tile_tabs
    }

    fn tile_tabs_mut(&mut self) -> &mut Vec<TileTab> {
        &mut self.tile_tabs
    }

    fn switcher_windows(&self) -> &[SwitcherWindowItem] {
        &self.switcher_windows
    }

    fn ai_turns(&self) -> &[AiTurn] {
        &self.ai_turns
    }

    fn ask_ai(&mut self, prompt: &str) {
        self.ai_runner
            .start_turn(&self.loaded_settings.ai, prompt, &mut self.ai_turns);
    }

    fn toggle_pin_clipboard(&mut self, id: &ItemId) -> bool {
        self.clipboard.toggle_pin(id)
    }

    fn toggle_favorite_item(&mut self, id: &ItemId) -> bool {
        let next = !self.favorites.get(&id.0).copied().unwrap_or(false);
        self.favorites.insert(id.0.clone(), next);
        if let Ok(mut idx) = self.index.write() {
            idx.set_pinned(&id.0, next);
        }
        self.persist_usage_and_learning();
        next
    }

    fn toggle_task_completed(&mut self, id: &ItemId) -> bool {
        if let Some((note_idx, completed)) = toggle_task_in_notes(&mut self.notes, id) {
            let _ = save_note(&self.notes_root, &self.notes[note_idx]);
            self.tasks = extract_tasks(&self.notes);
            return completed;
        }
        false
    }
}

impl FridayBackend for RealBackend {
    fn poll_background(&mut self) -> bool {
        let mut changed = self.background_dirty.swap(false, Ordering::AcqRel);
        if self
            .clipboard
            .poll_system_clipboard(self.loaded_settings.settings.clipboard_enabled)
        {
            changed = true;
        }
        if self.ai_runner.poll_updates(&mut self.ai_turns) {
            changed = true;
        }
        changed
    }

    fn poll_icons_ready(&mut self) -> bool {
        self.icons.take_dirty()
    }

    fn resolve_icon(
        &self,
        kind: ItemKind,
        target_path: &str,
        target_px: u32,
    ) -> Option<IconBitmap> {
        self.icons.resolve(kind, target_path, target_px)
    }

    fn notify_settings_changed(&mut self) {
        let snapshot = self.loaded_settings.settings.clone();
        self.clipboard
            .observe(snapshot.clipboard_enabled, self.wake.as_ref());
        if snapshot.start_with_windows != self.last_start_with_windows {
            self.last_start_with_windows = snapshot.start_with_windows;
            let _ = win32::sync_startup_registration(snapshot.start_with_windows);
        }
        let _ = self.loaded_settings.save(&self.paths, &snapshot);
    }

    fn notify_note_saved(&mut self, index: usize) {
        if let Some(note) = self.notes.get(index) {
            let _ = save_note(&self.notes_root, note);
            self.tasks = extract_tasks(&self.notes);
        }
    }

    fn notify_tiles_changed(&mut self) {
        let _ = save_tiles(&self.paths, &self.tile_tabs);
    }

    fn refresh_switcher_windows(&mut self) {
        self.switcher_windows = win32::to_switcher_items(&win32::enumerate_windows());
    }

    fn index_status_hint(&self) -> Option<String> {
        if !self.index_ready.load(Ordering::Acquire) {
            Some("インデックスを読み込み中…".to_owned())
        } else if self.index_scanning.load(Ordering::Acquire) {
            Some("インデックスを再走査中…".to_owned())
        } else {
            None
        }
    }

    fn record_launch(&mut self, id: &ItemId, query: &str) {
        if let Ok(mut idx) = self.index.write() {
            idx.record_use(&id.0, query.trim(), now_unix());
        }
        self.persist_usage_and_learning();
    }

    fn index_status(&self) -> IndexStatus {
        IndexStatus {
            item_count: self.indexed_count.load(Ordering::Relaxed),
            scanning: !self.index_ready.load(Ordering::Acquire)
                || self.index_scanning.load(Ordering::Acquire),
            registered_folders: self
                .loaded_settings
                .registered_folders
                .iter()
                .map(|f| RegisteredFolderItem {
                    path: f.path.clone(),
                    max_depth: f.max_depth,
                })
                .collect(),
        }
    }

    fn trigger_index_rescan(&mut self) -> Result<String, String> {
        self.request_rescan(false)
    }

    fn add_registered_folder(&mut self, path: &str) -> Result<String, String> {
        let trimmed = path.trim().trim_matches('"');
        if trimmed.is_empty() {
            return Err("フォルダのパスを入力してください".to_owned());
        }
        if !Path::new(trimmed).is_dir() {
            return Err(format!("フォルダが見つかりません: {trimmed}"));
        }
        if self
            .loaded_settings
            .registered_folders
            .iter()
            .any(|f| f.path.eq_ignore_ascii_case(trimmed))
        {
            return Err("そのフォルダはすでに登録されています".to_owned());
        }
        self.loaded_settings
            .registered_folders
            .push(RegisteredFolder {
                path: trimmed.to_owned(),
                max_depth: 6,
            });
        let snapshot = self.loaded_settings.settings.clone();
        if let Err(error) = self.loaded_settings.save(&self.paths, &snapshot) {
            self.loaded_settings.registered_folders.pop();
            return Err(error.to_string());
        }
        self.registered_folders_changed(None)?;
        Ok(format!("「{trimmed}」を検索フォルダに追加しました"))
    }

    fn remove_registered_folder(&mut self, path: &str) -> Result<String, String> {
        let Some(position) = self
            .loaded_settings
            .registered_folders
            .iter()
            .position(|f| f.path.eq_ignore_ascii_case(path.trim()))
        else {
            return Err("削除対象のフォルダが見つかりません".to_owned());
        };
        let removed = self.loaded_settings.registered_folders.remove(position);
        let snapshot = self.loaded_settings.settings.clone();
        if let Err(error) = self.loaded_settings.save(&self.paths, &snapshot) {
            self.loaded_settings
                .registered_folders
                .insert(position, removed);
            return Err(error.to_string());
        }
        self.registered_folders_changed(Some(&removed.path))?;
        Ok(format!("「{}」を検索フォルダから削除しました", path.trim()))
    }

    fn ai_providers(&self) -> Vec<AiProviderSummary> {
        self.loaded_settings.ai.summaries()
    }

    fn set_ai_provider_enabled(&mut self, provider_id: &str, enabled: bool) {
        self.loaded_settings.ai.set_enabled(provider_id, enabled);
        if enabled && self.loaded_settings.settings.ai_default_provider.is_empty() {
            self.loaded_settings.settings.ai_default_provider = provider_id.to_ascii_lowercase();
            self.loaded_settings.ai.default_provider = provider_id.to_ascii_lowercase();
        }
        let snapshot = self.loaded_settings.settings.clone();
        let _ = self.loaded_settings.save(&self.paths, &snapshot);
    }

    fn set_ai_default_provider(&mut self, provider_id: &str) {
        let lower = provider_id.trim().to_ascii_lowercase();
        self.loaded_settings.settings.ai_default_provider = lower.clone();
        self.loaded_settings.ai.default_provider = lower;
        let snapshot = self.loaded_settings.settings.clone();
        let _ = self.loaded_settings.save(&self.paths, &snapshot);
    }

    fn stop_ai(&mut self) {
        self.ai_runner.stop(&mut self.ai_turns);
    }

    fn open_data_folder(&self) -> Result<String, String> {
        let _ = fs::create_dir_all(&self.paths.roaming);
        win32::shell_open(&self.paths.roaming.to_string_lossy())?;
        Ok(format!(
            "設定フォルダを開きました ({})",
            self.paths.roaming.display()
        ))
    }

    fn clear_clipboard_history(&mut self) -> Result<String, String> {
        let removed = self.clipboard.clear_unpinned();
        Ok(format!("ピン留め以外の履歴 {removed} 件を削除しました"))
    }

    fn export_backup(&self) -> Result<String, String> {
        let dest = export_backup_bundle(&self.paths)?;
        Ok(format!("バックアップを保存しました: {}", dest.display()))
    }
}

// ---------- Helpers ----------

fn split_content_query(query: &str) -> Option<(&str, &str)> {
    let lower = query.to_ascii_lowercase();
    let idx = lower.find("content:")?;
    let before = query[..idx].trim();
    let after = query[idx + "content:".len()..].trim();
    Some((before, after))
}

fn build_file_search_query(
    query: &str,
    filter: FileTypeFilter,
    folder_scope: Option<&str>,
) -> String {
    let mut parts = Vec::new();
    match filter {
        FileTypeFilter::Folder => parts.push("folder:".to_owned()),
        FileTypeFilter::Document => {
            parts.push("ext:pdf;doc;docx;xls;xlsx;ppt;pptx;txt;md;csv;rtf".to_owned());
        }
        FileTypeFilter::Image => {
            parts.push("ext:png;jpg;jpeg;gif;webp;bmp;svg;ico;psd;avif".to_owned());
        }
        FileTypeFilter::Audio => parts.push("ext:mp3;wav;flac;aac;m4a;ogg".to_owned()),
        FileTypeFilter::Video => parts.push("ext:mp4;mkv;mov;avi;webm;wmv".to_owned()),
        FileTypeFilter::All => {}
    }
    if let Some(scope) = folder_scope
        && !scope.trim().is_empty()
        && !query.contains('\\')
        && !query.contains('/')
    {
        parts.push(format!("path:\"{}\"", scope.trim()));
    }
    if !query.is_empty() {
        parts.push(query.to_owned());
    } else if parts.is_empty() {
        parts.push("file:".to_owned());
    }
    parts.join(" ")
}

fn matches_file_type_filter(hit: &friday_search::ranking::Hit, filter: FileTypeFilter) -> bool {
    if filter == FileTypeFilter::All {
        return true;
    }
    if filter == FileTypeFilter::Folder {
        return hit.kind == CoreItemKind::Folder;
    }
    if hit.kind != CoreItemKind::File {
        return false;
    }
    let ext = Path::new(&hit.path)
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match filter {
        FileTypeFilter::Document => matches!(
            ext.as_str(),
            "pdf" | "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx" | "txt" | "md" | "csv" | "rtf"
        ),
        FileTypeFilter::Image => matches!(
            ext.as_str(),
            "png" | "jpg" | "jpeg" | "gif" | "webp" | "bmp" | "svg" | "ico" | "psd" | "avif"
        ),
        FileTypeFilter::Audio => {
            matches!(ext.as_str(), "mp3" | "wav" | "flac" | "aac" | "m4a" | "ogg")
        }
        FileTypeFilter::Video => {
            matches!(ext.as_str(), "mp4" | "mkv" | "mov" | "avi" | "webm" | "wmv")
        }
        FileTypeFilter::All | FileTypeFilter::Folder => true,
    }
}

fn starts_with_folder(path: &str, scope: &str) -> bool {
    let s = scope.trim_end_matches(['\\', '/']);
    if path.len() < s.len() || !path[..s.len()].eq_ignore_ascii_case(s) {
        return false;
    }
    path.len() == s.len() || path.as_bytes()[s.len()] == b'\\' || path.as_bytes()[s.len()] == b'/'
}

fn format_web_search_url(engine: &str, query: &str) -> String {
    let encoded = url_encode(query);
    match engine.to_ascii_lowercase().as_str() {
        "bing" => format!("https://www.bing.com/search?q={encoded}"),
        "duckduckgo" | "ddg" => format!("https://duckduckgo.com/?q={encoded}"),
        "yahoo" => format!("https://search.yahoo.co.jp/search?p={encoded}"),
        _ => format!("https://www.google.com/search?q={encoded}"),
    }
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else if b == b' ' {
            out.push('+');
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn compute_match_ranges(title: &str, query: &str) -> Vec<MatchRange> {
    let q = query.trim();
    if q.is_empty() {
        return Vec::new();
    }
    // Strip operator tokens so highlight focuses on the plain search term.
    let term = q
        .split_whitespace()
        .find(|tok| !tok.contains(':') && !tok.starts_with('!'))
        .unwrap_or(q);
    if term.is_empty() {
        return Vec::new();
    }
    let lower_t = title.to_lowercase();
    let lower_q = term.to_lowercase();
    if lower_t.len() == title.len()
        && let Some(start) = lower_t.find(&lower_q)
    {
        return vec![MatchRange {
            start,
            end: start + lower_q.len(),
        }];
    }
    if let Some(start) = title.find(term) {
        return vec![MatchRange {
            start,
            end: start + term.len(),
        }];
    }
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direct_paths_browse_and_preview_without_index_entries() {
        let root = temp_root("direct-path");
        fs::create_dir_all(root.join("Desktop")).unwrap();
        fs::create_dir_all(root.join("Desktop").join("Nested")).unwrap();
        fs::write(root.join("Design.txt"), "Friday direct preview").unwrap();
        fs::write(root.join("Other.rs"), "").unwrap();
        let backend = RealBackend::start_in(FridayPaths::from_root(&root), false);
        let query = format!("{}/", root.display());
        let page = backend.search_launcher(1, &query, false);
        assert_eq!(page.generation, 1);
        assert_eq!(page.items[0].kind, ItemKind::Folder);
        assert_eq!(page.items[0].title, "Desktop");
        assert!(page.items.iter().all(|item| item.title != "Nested"));

        let page = backend.search_files(2, "~/deS", FileTypeFilter::All, None);
        let titles: Vec<_> = page.items.iter().map(|item| item.title.as_str()).collect();
        assert_eq!(titles, ["Desktop", "Design.txt"]);
        let filtered = backend.search_files(3, "~/deS", FileTypeFilter::Folder, None);
        assert_eq!(filtered.items.len(), 1);
        assert_eq!(filtered.items[0].title, "Desktop");

        let file = backend.search_files(4, "~/Design.txt", FileTypeFilter::All, None);
        assert_eq!(file.items.len(), 1);
        assert_eq!(file.items[0].kind, ItemKind::File);
        assert_eq!(
            backend.preview_file(&file.items[0].id, None).title,
            "Design.txt"
        );
        assert_eq!(
            backend.resolve_target_path(&file.items[0].id).as_deref(),
            root.join("Design.txt").to_str()
        );
        assert_eq!(
            backend.search_launcher(4, "~/Design.txt", false).items[0].id,
            file.items[0].id
        );
        assert!(matches!(
            backend.preview_file(&file.items[0].id, None).content,
            PreviewContent::Text { .. }
        ));
        assert_eq!(
            backend.search_launcher(5, "~/Missing/Child", false).status,
            SearchStatus::EmptyNoResults
        );
        assert!(
            backend
                .search_launcher(6, "~/Design.txt/", false)
                .items
                .is_empty()
        );
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn direct_path_results_are_capped_and_sorted_before_truncation() {
        let root = temp_root("direct-path-cap");
        let files = root.join("files");
        fs::create_dir(&files).unwrap();
        for number in (0..205).rev() {
            fs::write(files.join(format!("{number:03}.txt")), "").unwrap();
        }
        fs::create_dir(files.join("Zulu")).unwrap();
        let backend = RealBackend::start_in(FridayPaths::from_root(&root), false);
        let page = backend.search_files(1, "~/files/", FileTypeFilter::All, None);
        assert_eq!(page.items.len(), 200);
        assert_eq!(page.items[0].title, "Zulu");
        assert_eq!(page.items[1].title, "000.txt");
        assert_eq!(page.items[199].title, "198.txt");
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn index_completion_wakes_the_host_once() {
        use std::sync::mpsc;
        use std::time::Duration;

        let root = temp_root("index-wake");
        let (wake, events) = mpsc::channel();
        let mut backend = RealBackend::start_inner(
            FridayPaths::from_root(&root),
            true,
            Some(Arc::new(move || wake.send(()).unwrap())),
        );
        events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(backend.index_status_hint().is_none());
        assert!(backend.poll_background());
        assert!(!backend.poll_background());
        assert!(events.try_recv().is_err());
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }
    use friday_core::models::TileSize;
    use friday_core::settings::{LightPalette, ThemeMode, WindowMode};

    pub(super) fn temp_root(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "friday-backend-test-{tag}-{}-{}",
            std::process::id(),
            now_unix()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn read_json(path: impl AsRef<Path>) -> serde_json::Value {
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap()
    }

    fn wait_until(condition: impl Fn() -> bool) {
        use std::time::{Duration, Instant};

        let deadline = Instant::now() + Duration::from_secs(10);
        while !condition() {
            assert!(
                Instant::now() < deadline,
                "timed out waiting for backend update"
            );
            thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn registered_folders_persist_and_rescan_updates_index_and_snapshot() {
        let root = temp_root("registered-folders");
        let paths = FridayPaths::from_root(&root);
        let folder = root.join("Desktop");
        fs::create_dir(&folder).unwrap();
        let first = folder.join("first.txt");
        let second = folder.join("second.txt");
        fs::write(&first, "").unwrap();
        let mut backend = RealBackend::start_in(paths.clone(), false);
        let original_count = backend.index_status().item_count;
        let folder = folder.to_str().unwrap();
        backend.add_registered_folder(folder).unwrap();
        wait_until(|| !backend.index_status().scanning);
        let status = backend.index_status();
        assert_eq!(status.registered_folders.len(), 1);
        assert_eq!(status.registered_folders[0].path, folder);
        assert_eq!(status.registered_folders[0].max_depth, 6);
        assert_eq!(status.item_count, original_count + 1);
        assert_eq!(
            read_json(paths.settings_json())["registeredFolders"][0]["path"],
            folder
        );
        assert!(
            backend
                .index()
                .read()
                .unwrap()
                .position_of(first.to_str().unwrap())
                .is_some()
        );

        fs::remove_file(&first).unwrap();
        fs::write(&second, "").unwrap();
        backend.trigger_index_rescan().unwrap();
        wait_until(|| !backend.index_status().scanning);
        let snapshot = || {
            let mut index = Index::new();
            index
                .load_snapshot(Snapshot::decode(&fs::read(paths.snapshot_bin()).unwrap()).unwrap());
            index
        };
        let saved = snapshot();
        assert_eq!(saved.len(), 1);
        assert!(saved.position_of(second.to_str().unwrap()).is_some());
        assert!(
            backend
                .index()
                .read()
                .unwrap()
                .position_of(second.to_str().unwrap())
                .is_some()
        );

        // A rescan queued before removal must never restore the removed source.
        let guard = backend.index_work.acquire(None).unwrap();
        backend.trigger_index_rescan().unwrap();
        backend
            .remove_registered_folder(&folder.to_ascii_uppercase())
            .unwrap();
        drop(guard);
        wait_until(|| !backend.index_status().scanning);
        assert!(backend.index_status().registered_folders.is_empty());
        assert_eq!(backend.index_status().item_count, original_count);
        assert_eq!(
            read_json(paths.settings_json())["registeredFolders"],
            serde_json::json!([])
        );
        assert!(snapshot().is_empty());
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn changing_registered_folders_reconciles_live_watches() {
        let root = temp_root("reconcile-watcher");
        let folder = root.join("files");
        let retained = root.join("retained");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&retained).unwrap();
        let mut backend = RealBackend::start_in(FridayPaths::from_root(&root), true);
        wait_until(|| !backend.index_status().scanning);
        backend
            .add_registered_folder(folder.to_str().unwrap())
            .unwrap();
        backend
            .add_registered_folder(retained.to_str().unwrap())
            .unwrap();
        wait_until(|| !backend.index_status().scanning);
        let file = folder.join("live.txt");
        fs::write(&file, "").unwrap();
        wait_until(|| {
            backend
                .index()
                .read()
                .unwrap()
                .position_of(file.to_str().unwrap())
                .is_some()
        });
        backend
            .remove_registered_folder(folder.to_str().unwrap())
            .unwrap();
        wait_until(|| !backend.index_status().scanning);
        assert!(
            backend
                .index()
                .read()
                .unwrap()
                .position_of(file.to_str().unwrap())
                .is_none()
        );
        let renamed = folder.join("after-removal.txt");
        let sentinel = retained.join("still-watched.txt");
        fs::rename(&file, &renamed).unwrap();
        fs::write(&sentinel, "").unwrap();
        wait_until(|| {
            backend
                .index()
                .read()
                .unwrap()
                .position_of(sentinel.to_str().unwrap())
                .is_some()
        });
        assert!(
            backend
                .index()
                .read()
                .unwrap()
                .position_of(renamed.to_str().unwrap())
                .is_none()
        );
        assert_eq!(backend.index_status().registered_folders.len(), 1);
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn ai_provider_changes_preserve_unknown_settings_and_stop_active_turns() {
        use friday_core::models::AiTurnStatus;

        let root = temp_root("ai-settings");
        let paths = FridayPaths::from_root(&root);
        let original = serde_json::json!({
            "unrecognized": {"keep": 42},
            "ai": {"providers": {"ollama": {"enabled": false, "extra": "retained"}}}
        });
        write_atomic(
            &paths.settings_json(),
            &serde_json::to_vec(&original).unwrap(),
        )
        .unwrap();
        let mut backend = RealBackend::start_in(paths.clone(), false);
        assert!(
            backend
                .ai_providers()
                .iter()
                .any(|p| p.id == "ollama" && !p.enabled)
        );
        backend.set_ai_provider_enabled("OLLAMA", true);
        backend.set_ai_default_provider(" OLLAMA ");
        backend.ai_turns.push(AiTurn {
            question: "Test".to_owned(),
            answer_markdown: "Partial answer".to_owned(),
            provider: "ollama".to_owned(),
            status: AiTurnStatus::Streaming,
        });
        backend.stop_ai();
        assert_eq!(backend.ai_turns()[0].status, AiTurnStatus::Stopped);
        assert_eq!(backend.ai_turns()[0].answer_markdown, "Partial answer");
        let saved = read_json(paths.settings_json());
        assert_eq!(saved["ai"]["defaultProvider"], "ollama");
        assert_eq!(saved["ai"]["providers"]["ollama"]["enabled"], true);
        assert_eq!(saved["ai"]["providers"]["ollama"]["extra"], "retained");
        assert_eq!(saved["unrecognized"], original["unrecognized"]);
        drop(backend);
        let reloaded = RealBackend::start_in(paths, false);
        assert!(
            reloaded
                .ai_providers()
                .iter()
                .any(|p| p.id == "ollama" && p.enabled && p.is_default)
        );
        drop(reloaded);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn clear_clipboard_history_keeps_pinned_items_in_sqlite() {
        let root = temp_root("clear-clipboard");
        let paths = FridayPaths::from_root(&root);
        let mut backend = RealBackend::start_in(paths.clone(), false);
        backend
            .clipboard
            .record_text("keep".to_owned(), "test".to_owned());
        let pinned = backend.clipboard.entries()[0].id.clone();
        assert!(backend.toggle_pin_clipboard(&pinned));
        backend
            .clipboard
            .record_text("remove".to_owned(), "test".to_owned());
        assert_eq!(backend.clipboard.entries().len(), 2);
        backend.clear_clipboard_history().unwrap();
        assert_eq!(backend.clipboard.entries().len(), 1);
        assert_eq!(backend.clipboard.entries()[0].id, pinned);
        drop(backend);
        let reloaded = RealBackend::start_in(paths, false);
        let entries = reloaded.clipboard.entries();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].id, pinned);
        assert!(entries[0].pinned);
        drop(reloaded);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn export_backup_includes_settings_tiles_and_snippets() {
        let root = temp_root("export-backup");
        let paths = FridayPaths::from_root(&root);
        let settings = serde_json::json!({"customField": "preserved"});
        let tiles = serde_json::json!({"Pages": [{"Name": "Test"}]});
        let snippets = serde_json::json!([{"name": "Greeting", "content": "Hello"}]);
        for (path, value) in [
            (paths.settings_json(), &settings),
            (paths.tiles_json(), &tiles),
            (paths.snippets_json(), &snippets),
        ] {
            write_atomic(&path, &serde_json::to_vec(value).unwrap()).unwrap();
        }

        let backend = RealBackend::start_in(paths.clone(), false);
        backend.export_backup().unwrap();
        let backup = read_json(paths.roaming.join("friday-backup.json"));
        assert_eq!(backup["format"], "friday-backup-v1");
        assert!(backup["exportedAtUnix"].as_i64().unwrap() > 0);
        assert_eq!(backup["settings"], settings);
        assert_eq!(backup["tiles"], tiles);
        assert_eq!(backup["snippets"], snippets);
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn settings_roundtrip_preserves_unknown_old_friday_fields() {
        let root = temp_root("settings");
        let paths = FridayPaths::from_root(&root);
        fs::create_dir_all(&paths.roaming).unwrap();
        fs::write(
            paths.settings_json(),
            r#"{
                "theme": "Light",
                "lightPalette": "mist",
                "windowMode": "Compact",
                "acrylicEnabled": true,
                "acrylicDensity": 60,
                "customUnknownField": { "keepMe": 42 },
                "registeredFolders": [{ "path": "C:\\Work", "maxDepth": 8 }],
                "quicklinks": [{ "name": "社内", "path": "https://example.com/{q}", "alias": "ex" }]
            }"#,
        )
        .unwrap();

        let mut loaded = LoadedSettings::load(&paths);
        assert_eq!(loaded.settings.theme, ThemeMode::Light);
        assert_eq!(loaded.settings.light_palette, LightPalette::Mist);
        assert_eq!(loaded.settings.window_mode, WindowMode::Compact);
        assert_eq!(loaded.registered_folders.len(), 1);
        assert_eq!(loaded.quicklinks.len(), 1);

        let mut updated = loaded.settings.clone();
        updated.theme = ThemeMode::Dark;
        loaded.save(&paths, &updated).unwrap();

        let reread_raw: serde_json::Value =
            serde_json::from_str(&fs::read_to_string(paths.settings_json()).unwrap()).unwrap();
        assert_eq!(reread_raw["theme"], "Dark");
        assert_eq!(reread_raw["customUnknownField"]["keepMe"], 42);
        assert_eq!(reread_raw["registeredFolders"][0]["path"], "C:\\Work");
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_reads_legacy_palette_hotkey_and_prefers_canonical_key() {
        let root = temp_root("settings-hotkey");
        let paths = FridayPaths::from_root(&root);
        fs::create_dir_all(&paths.roaming).unwrap();
        for key in ["hotkey", "PaletteHotkey", "paletteHotkey", "palette_hotkey"] {
            let fixture = format!(r#"{{"{key}": " Alt + Space "}}"#);
            fs::write(paths.settings_json(), fixture).unwrap();
            assert_eq!(
                LoadedSettings::load(&paths).settings.palette_hotkey,
                "Alt + Space"
            );
        }
        fs::write(
            paths.settings_json(),
            r#"{"PaletteHotkey":"Alt + Space","hotkey":"Ctrl+Alt+F9"}"#,
        )
        .unwrap();
        assert_eq!(
            LoadedSettings::load(&paths).settings.palette_hotkey,
            "Ctrl+Alt+F9"
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn notes_and_tasks_toggle_persists_to_markdown() {
        let root = temp_root("notes");
        let paths = FridayPaths::from_root(&root);
        let ndir = paths.default_notes_dir();
        fs::create_dir_all(&ndir).unwrap();
        let note_file = ndir.join("会議メモ.md");
        fs::write(&note_file, "# 定例\n- [ ] 見積書を送る\n- [x] 議事録共有\n").unwrap();

        let mut backend = RealBackend::start_in(paths, false);
        let open_tasks = backend.search_tasks("", false);
        assert_eq!(open_tasks.len(), 1);
        assert_eq!(open_tasks[0].text, "見積書を送る");

        let task_id = open_tasks[0].id.clone();
        assert!(backend.toggle_task_completed(&task_id));
        assert!(backend.search_tasks("", false).is_empty());

        let disk = fs::read_to_string(&note_file).unwrap();
        assert!(disk.contains("- [x] 見積書を送る"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn non_ascii_path_with_different_home_prefix_is_preserved() {
        let paths = FridayPaths::from_root("C:/User");
        assert_eq!(paths.shorten_display("C:/仕事/文書"), "C:/仕事/文書");
        assert_eq!(paths.shorten_display("c:/user/文書"), "~/文書");
    }

    #[test]
    fn legacy_tiles_keep_layout_and_folder_hint_on_save() {
        let root = temp_root("legacy-tiles");
        let paths = FridayPaths::from_root(&root);
        let mut slots = vec![serde_json::Value::Null; 24];
        slots[23] = serde_json::json!({"Name": "Missing", "Path": r"C:\missing", "Folder": true});
        let legacy = serde_json::json!({"Pages": [{"Name": "Legacy", "Slots": slots}]});
        paths::write_atomic(&paths.tiles_json(), &serde_json::to_vec(&legacy).unwrap()).unwrap();

        let tabs = load_tiles(&paths);
        let tab = &tabs[0];
        assert_eq!((tab.columns, tab.rows, tab.size), (6, 4, TileSize::Small));
        assert_eq!(tab.slots[23].as_ref().unwrap().folder, Some(true));
        assert_eq!(tab.slots[23].as_ref().unwrap().icon, IconHint::Folder);
        save_tiles(&paths, &tabs).unwrap();
        assert_eq!(load_tiles(&paths), tabs);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn clipboard_sqlite_record_search_pin_and_delete() {
        let root = temp_root("clipboard");
        let paths = FridayPaths::from_root(&root);
        let mut store = ClipboardStore::open(paths.clipboard_db());
        let conn = rusqlite::Connection::open(store.db_path()).unwrap();
        conn.execute_batch(
            "CREATE VIRTUAL TABLE items_fts USING fts5(
                text, content='items', content_rowid='rowid', tokenize='trigram'
            );
            CREATE TRIGGER items_ai AFTER INSERT ON items BEGIN
                INSERT INTO items_fts(rowid, text) VALUES(new.rowid, new.text);
            END;",
        )
        .unwrap();

        store.record_text("https://rust-lang.org".to_owned(), "Edge".to_owned());
        store.record_text("#1F4E79".to_owned(), "Figma".to_owned());
        store.record_text("見積書レビュー依頼".to_owned(), "Slack".to_owned());

        assert_eq!(store.search("", ClipboardTypeFilter::All).len(), 3);
        assert_eq!(store.search("", ClipboardTypeFilter::Link).len(), 1);
        assert_eq!(store.search("", ClipboardTypeFilter::Color).len(), 1);
        let old_text_count: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM items WHERE kind = 'text'",
                [],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(old_text_count, 3);
        drop(conn);

        let hits = store.search("見積", ClipboardTypeFilter::All);
        assert_eq!(hits.len(), 1);
        let id = hits[0].id.clone();
        assert!(store.toggle_pin(&id));
        assert!(store.entries().iter().find(|e| e.id == id).unwrap().pinned);
        assert!(store.delete_item(&id));
        assert_eq!(store.search("", ClipboardTypeFilter::All).len(), 2);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn real_file_search_content_search_and_preview_work_end_to_end() {
        let root = temp_root("filesearch");
        let paths = FridayPaths::from_root(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let file_a = docs.join("mitsumori_2026.txt");
        fs::write(&file_a, "Friday 見積書\n合計金額: 198,000円\n").unwrap();

        let backend = RealBackend::start_in(paths, false);
        let crawled = crawl_dir(
            &docs,
            &CrawlOptions {
                max_depth: 4,
                skip_hidden: true,
                ..Default::default()
            },
        );
        backend
            .index()
            .write()
            .unwrap()
            .replace_source_prepared(&docs.to_string_lossy(), PreparedItems::new(crawled.items));

        let page = backend.search_files(1, "mitsumori", FileTypeFilter::All, None);
        assert_eq!(page.items.len(), 1);
        let id = page.items[0].id.clone();

        let content_page = backend.search_files(2, "content:198,000", FileTypeFilter::All, None);
        assert_eq!(content_page.items.len(), 1);

        let preview = backend.preview_file(&id, Some("198,000"));
        match preview.content {
            PreviewContent::Text {
                content, matches, ..
            } => {
                assert!(content.contains("合計金額"));
                assert_eq!(matches.len(), 1);
            }
            other => panic!("expected text preview, got {other:?}"),
        }
        let _ = fs::remove_dir_all(&root);
    }
}
