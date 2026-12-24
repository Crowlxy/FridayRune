//! Real Windows native backend for Friday (`RealBackend`), implementing
//! `friday_core::services::{SearchService, PreviewService, ActionService, WorkspaceService, FridayBackend}`.
//!
//! Zero mocks, zero FFI/JSON bridge: calls `friday-search` directly in-process as a Rust rlib,
//! reads/writes Old Friday's data formats atomically (`settings.json`, `notes/*.md`,
//! `clipboard.db`, `snapshot.bin`, `usage.json`, `learning.json`), and invokes Win32 APIs directly.

/// Writes a warning to `friday.log` (and to stderr in debug builds), like `eprintln!`.
#[macro_export]
macro_rules! log_warn {
    ($($arg:tt)*) => {{
        let message = format!($($arg)*);
        #[cfg(debug_assertions)]
        eprintln!("{message}");
        $crate::app_log::warn(&message);
    }};
}

pub mod ai;
pub mod app_log;
pub mod backup;
pub mod catalog;
pub mod clipboard;
mod clipboard_thumbs;
pub mod culture_order;
mod direct_path;
pub mod file_picker;
pub mod icons;
pub mod paste;
pub mod paths;
pub mod preview;
mod preview_text;
#[cfg(any(windows, test))]
mod raw_input;
pub mod selection;
#[cfg(windows)]
mod settings_watch;
#[cfg(windows)]
pub mod setup;
pub mod shared_defs;
pub mod storage;
pub mod store_apps;
pub mod switcher_thumbnails;
mod thumbnails;
#[cfg(windows)]
mod update;
#[cfg(windows)]
mod update_feed;
#[cfg(windows)]
mod update_http;
#[cfg(windows)]
mod update_install;
#[cfg(windows)]
mod update_manifest;
#[cfg(windows)]
pub mod watcher;
pub mod win32;

#[cfg(windows)]
pub use update_install::{
    AFTER_UPDATE_ARG, INSTALLED_ARG, make_release_manifest, needs_setup, try_handoff_to_newer,
};

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, RwLock};
use std::thread;

#[cfg(feature = "bench")]
use friday_core::bench::{self, Detail};
use friday_core::models::{
    ActionEntry, AiModelChoice, AiProviderDetail, AiProviderSummary, AiTurn, ArgumentSpec,
    BackupCategory, BackupOpened, BackupPreviewSection, BackupResultLine, ClipboardEntry,
    ClipboardTypeFilter, CustomCommandEntry, FileTypeFilter, IconBitmap, IconHint, IndexStatus,
    ItemId, ItemKind, MatchRange, NoteDocument, PaletteMode, PreviewContent, PreviewData,
    QuicklinkEntry, RegisteredFolderItem, SearchItem, SearchPage, SearchStatus, SnippetEntry,
    SwitcherWindowItem, TaskEntry, TileTone,
};
use friday_core::placement::PalettePosition;
use friday_core::services::{
    ActionResult, ActionService, FridayBackend, PreviewService, SearchService, WorkspaceService,
};
use friday_core::settings::{ClipboardAction, ClipboardChord, FridaySettings};
use friday_search::content::{ContentCache, search_cached as content_search_cached};
use friday_search::crawler::CrawlOptions;
use friday_search::incremental::{cache_allowed, crawl_directories, fingerprint};
use friday_search::index::{
    Index, Item as SearchCoreItem, ItemKind as CoreItemKind, PreparedCrawl, PreparedItems,
    SOURCE_MANUAL, Snapshot, UsageRecord,
};
use friday_search::learning::LearningRecord;
use friday_search::ranking::{RankingParams, search as core_search};

use crate::ai::AiRunner;

/// Models each AI provider lists (Ollama `/api/tags`), read in the background.
#[derive(Default)]
struct AiModelCache {
    listed: Mutex<BTreeMap<String, Vec<String>>>,
    fetching: AtomicBool,
    revision: std::sync::atomic::AtomicU64,
}
use crate::catalog::{
    builtin_features, discover_start_menu_apps, icon_for_app, icon_for_path, parse_placeholders,
    system_actions_catalog, window_commands_catalog, windows_settings_catalog,
};
use crate::clipboard::ClipboardStore;
use crate::direct_path::{BrowseRequest, BrowseResult, CancellableLookup, DirectPath, Lookup};
use crate::icons::IconService;
use crate::paths::{FridayPaths, now_unix, write_atomic};
#[cfg(test)]
use crate::preview::build_file_preview;
use crate::preview::{
    build_clipboard_preview, build_clipboard_preview_with_image, build_file_preview_cancellable,
    build_snippet_preview,
};
use crate::storage::{
    LoadedSettings, RegisteredFolder, extract_tasks, load_learning, load_notes, load_snippets,
    load_usage, notes_dir, save_learning, save_note, save_snippets, save_usage,
    toggle_task_in_notes,
};

fn is_web_target(target: &str) -> bool {
    url::Url::parse(target.trim())
        .ok()
        .is_some_and(|u| matches!(u.scheme(), "http" | "https") && u.host_str().is_some())
}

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

#[derive(Clone, PartialEq, Eq)]
struct ContentSearchKey {
    query: String,
    filter: FileTypeFilter,
    folder_scope: String,
    index_revision: usize,
}

#[derive(Clone, PartialEq, Eq)]
struct FilePreviewKey {
    path: String,
    query: Option<String>,
    folder: bool,
}

/// Production Windows native backend for Friday.
pub struct RealBackend {
    #[cfg(windows)]
    watcher: Option<watcher::DirectoryWatcher>,
    background_index: bool,
    paths: FridayPaths,
    loaded_settings: LoadedSettings,
    settings_draft: Option<FridaySettings>,
    index: Arc<RwLock<Index>>,
    content_cache: Arc<ContentCache>,
    content_search: CancellableLookup<ContentSearchKey, Vec<friday_search::ranking::Hit>>,
    index_ready: Arc<AtomicBool>,
    index_scanning: Arc<AtomicBool>,
    index_work: Arc<IndexWork>,
    index_epoch: Arc<AtomicUsize>,
    index_revision: Arc<AtomicUsize>,
    background_dirty: Arc<AtomicBool>,
    /// Raised by `settings_watch` when `settings.json` changes on disk (S-01).
    settings_file_changed: Arc<AtomicBool>,
    /// Store apps listed by the background thread (`None` until it finishes; H7).
    store_apps: Arc<Mutex<Option<Vec<store_apps::StoreApp>>>>,
    /// Start Menu / Desktop shortcuts found at start (rebuilds do not rescan the disk).
    shortcut_apps: Vec<catalog::DiscoveredApp>,
    /// Raised when `store_apps` was filled, so the next poll adds them to the catalog.
    store_apps_ready: Arc<AtomicBool>,
    /// `applications.hidden` / `aliases` the catalog was last built with.
    built_app_prefs: AppPrefs,
    /// Whether the catalog was last built with snippets in it.
    built_snippets_in_launcher: bool,
    /// Backup file opened in Settings › バックアップ, until imported or closed.
    opened_backup: Option<(PathBuf, backup::BackupContents)>,
    preview_dirty: Arc<AtomicBool>,
    indexed_count: Arc<AtomicUsize>,
    manual_items: HashMap<String, SearchItem>,
    manual_order: Vec<String>,
    clipboard: ClipboardStore,
    icons: IconService,
    clipboard_thumbs: clipboard_thumbs::ClipboardThumbs,
    thumbnails: thumbnails::Thumbnails,
    #[cfg(windows)]
    raw_input: Option<raw_input::RawInput>,
    #[cfg(windows)]
    raw_input_warning: Option<String>,
    ai_runner: AiRunner,
    ai_models: Arc<AiModelCache>,
    #[cfg(windows)]
    updates: update::UpdateService,
    last_start_with_windows: bool,
    /// The startup settings notice (C# `loaded.Warning` / `loaded.Created`), taken once.
    settings_notice: Option<(String, bool)>,
    wake: Option<Wake>,
    wake_lookup: Option<Wake>,
    wake_preview: Option<Wake>,
    browse: CancellableLookup<BrowseRequest, BrowseResult>,
    preview: CancellableLookup<FilePreviewKey, PreviewData>,
    clipboard_preview: Lookup<(ItemId, String), Option<IconBitmap>>,
    snippets: Vec<SnippetEntry>,
    /// Personal snippets, then shared ones (C# `SnippetLibrary.Merge`): what search, preview,
    /// expansion and keyword typing use. `snippets` stays the personal list Settings edits.
    snippet_library: Vec<SnippetEntry>,
    /// Commands and snippets from `sharedDefinitionFiles` (H9).
    shared_defs: shared_defs::SharedDefinitions,
    /// `loadSharedDefinitions` and the file list `shared_defs` was (or is being) read with.
    shared_defs_key: (bool, Vec<String>),
    /// Files read by the worker thread, tagged with the `shared_generation` they were read for.
    shared_loaded: Arc<Mutex<Option<(u64, shared_defs::SharedDefinitions)>>>,
    /// Bumped on every load, so a slow read of an older file list is dropped (C# generation).
    shared_generation: u64,
    /// A worker thread is reading the shared files.
    shared_loading: bool,
    /// Settings › アプリ rows, sorted; dropped when the catalog is rebuilt.
    app_rows_cache: Mutex<Option<Vec<(String, String)>>>,
    /// Approved shared Commands (`approved-commands.json`).
    approvals: shared_defs::ApprovalStore,
    /// Some enabled snippet uses `{selection}` (C# `_hasSelectionSnippets`).
    has_selection_snippets: bool,
    /// The selection read when the palette last opened, for `{selection}`.
    selection_prefetch: Option<selection::Prefetch>,
    /// Keyword typed in `(window, characters)` whose snippet the palette is asking arguments for
    /// (C# `_pendingKeyword`). The next paste into that window deletes it first.
    pending_keyword: Option<(isize, usize)>,
    /// Paths moved to the Recycle Bin from File Search, hidden until they exist again (C#
    /// `PendingDeletions`): the index may list them until its next scan.
    trashed: Mutex<Vec<String>>,
    notes_root: PathBuf,
    notes: Vec<NoteDocument>,
    tasks: Vec<TaskEntry>,
    switcher_windows: Vec<SwitcherWindowItem>,
    ai_turns: Vec<AiTurn>,
    favorites: HashMap<String, bool>,
    last_foreground: Option<(isize, String)>,
    window_management_target: isize,
    pending_window_activation: Option<isize>,
    window_actions: win32::WindowManagement,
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
        let recovery = storage::recover_backup_import(&paths);
        let mut loaded_settings = LoadedSettings::load(&paths);
        let settings_notice = match (&loaded_settings.warning, loaded_settings.created) {
            (Some(warning), _) => Some((warning.clone(), true)),
            (None, true) => Some((
                format!(
                    "設定ファイルを作成しました: {}",
                    loaded_settings.path.display()
                ),
                false,
            )),
            (None, false) => None,
        };
        if let Err(error) = recovery {
            loaded_settings.parse_failed = true;
            crate::log_warn!("Friday backup recovery: {error}");
        }
        let notes_root = notes_dir(&paths, &loaded_settings.settings.notes_folder);
        let notes = if loaded_settings.settings.notes_enabled {
            load_notes(&notes_root)
        } else {
            Vec::new()
        };
        let tasks = extract_tasks(&notes);
        let snippets = load_snippets(&paths);
        // Shared files can sit on a slow network share: they load after start (C# `Task.Run`).
        let shared = shared_defs::SharedDefinitions::default();
        let snippet_library = snippets.clone();
        let approvals =
            shared_defs::ApprovalStore::load(paths.local.join("approved-commands.json"));
        let mut clipboard = ClipboardStore::open(paths.clipboard_db());
        let _ = clipboard.prune_expired(loaded_settings.settings.clipboard_retention_days);
        let _ = clipboard.prune_excess(loaded_settings.settings.clipboard_max_items);
        clipboard.observe(loaded_settings.settings.clipboard_enabled, wake.as_ref());

        // Start Menu and Desktop shortcuts, read once; catalog rebuilds reuse them.
        let shortcut_apps = if background_index {
            discover_start_menu_apps()
        } else {
            Vec::new()
        };
        let built_app_prefs = app_prefs(&loaded_settings);
        let built_snippets_in_launcher = snippets_in_launcher(&loaded_settings);
        let ManualCatalog {
            items: manual_items,
            order: manual_order,
            core_items: core_manual,
        } = build_manual_catalog_with(
            &loaded_settings,
            &shortcut_apps,
            &[],
            &shared.commands,
            &snippet_library,
        );

        let mut initial_index = Index::new();
        // A backup import staged usage and learning for this start (C# `BackupUsagePending`).
        backup::apply_staged_usage(&paths);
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
        let preview_dirty = Arc::new(AtomicBool::new(false));
        let wake_lookup: Option<Wake> = wake.as_ref().map(|wake| {
            let wake = Arc::clone(wake);
            let dirty = Arc::clone(&background_dirty);
            Arc::new(move || {
                dirty.store(true, Ordering::Release);
                wake();
            }) as Wake
        });
        let wake_preview: Option<Wake> = wake.as_ref().map(|wake| {
            let wake = Arc::clone(wake);
            let dirty = Arc::clone(&preview_dirty);
            Arc::new(move || {
                dirty.store(true, Ordering::Release);
                wake();
            }) as Wake
        });
        let indexed_count = Arc::new(AtomicUsize::new(initial_len));
        let index_work: Arc<IndexWork> = Arc::default();
        let index_epoch: Arc<AtomicUsize> = Arc::default();

        let preview_paths = paths.clone();
        let clipboard_db = paths.clipboard_db();
        let last_start_with_windows = loaded_settings.settings.start_with_windows;
        #[cfg(windows)]
        let updates = update::UpdateService::new(
            background_index && loaded_settings.settings.update_check_automatically,
            wake.clone(),
        );
        #[cfg(windows)]
        if background_index && !cfg!(test) {
            update_install::maintain_installation(last_start_with_windows);
        }

        let content_cache = Arc::new(ContentCache::default());
        let content_index = Arc::clone(&index);
        let content_cache_bg = Arc::clone(&content_cache);
        let content_search = CancellableLookup::new(
            move |key: &ContentSearchKey, cancelled: &(dyn Fn() -> bool + Sync)| {
                for _ in 0..8 {
                    if cancelled() {
                        return Vec::new();
                    }
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
                run_indexed_content_search(&content_index, &content_cache_bg, key, cancelled)
            },
        );
        let mut backend = Self {
            #[cfg(windows)]
            watcher: None,
            background_index,
            paths,
            loaded_settings,
            settings_draft: None,
            index,
            content_cache,
            content_search,
            index_ready,
            index_scanning,
            index_work,
            index_epoch,
            index_revision: Arc::default(),
            background_dirty,
            settings_file_changed: Arc::new(AtomicBool::new(false)),
            opened_backup: None,
            store_apps: Arc::new(Mutex::new(None)),
            shortcut_apps,
            store_apps_ready: Arc::new(AtomicBool::new(false)),
            built_app_prefs,
            built_snippets_in_launcher,
            preview_dirty,
            indexed_count,
            manual_items,
            manual_order,
            clipboard,
            icons: IconService::new(wake.clone()),
            clipboard_thumbs: clipboard_thumbs::ClipboardThumbs::new(wake.clone()),
            thumbnails: thumbnails::Thumbnails::new(wake.clone()),
            #[cfg(windows)]
            raw_input: None,
            #[cfg(windows)]
            raw_input_warning: None,
            ai_runner: AiRunner::new(wake.clone()),
            ai_models: Arc::default(),
            #[cfg(windows)]
            updates,
            last_start_with_windows,
            settings_notice,
            wake,
            wake_lookup,
            wake_preview,
            browse: CancellableLookup::new(BrowseRequest::browse),
            preview: CancellableLookup::new(move |key: &FilePreviewKey, cancelled| {
                build_file_preview_cancellable(
                    &preview_paths,
                    &key.path,
                    key.query.as_deref(),
                    key.folder,
                    cancelled,
                )
            }),
            clipboard_preview: Lookup::new(move |(id, path): &(ItemId, String)| {
                clipboard::preview_image(&clipboard_db, id, path)
            }),
            snippets,
            snippet_library,
            shared_defs: shared,
            shared_defs_key: (false, Vec::new()),
            shared_loaded: Arc::new(Mutex::new(None)),
            shared_generation: 0,
            shared_loading: false,
            app_rows_cache: Mutex::new(None),
            approvals,
            has_selection_snippets: false,
            selection_prefetch: None,
            pending_keyword: None,
            trashed: Mutex::new(Vec::new()),
            notes_root,
            notes,
            tasks,
            switcher_windows: Vec::new(),
            ai_turns: Vec::new(),
            favorites,
            last_foreground: None,
            window_management_target: 0,
            pending_window_activation: None,
            window_actions: Default::default(),
        };
        backend.sync_raw_input();
        if backend.start_shared_load(shared_key(&backend.loaded_settings)) {
            backend.rebuild_manual_catalog();
        }
        // External edits of settings.json apply live (C# `SettingsFileWatcher`): one thread
        // blocked in `ReadDirectoryChangesW`, only for the real app (it has a wake hook).
        #[cfg(windows)]
        if background_index
            && !cfg!(test)
            && let Some(wake) = backend.wake.clone()
        {
            settings_watch::start(
                &backend.paths.settings_json(),
                Arc::clone(&backend.settings_file_changed),
                Arc::clone(&wake),
            );
            backend.spawn_store_scan(wake);
        }
        if background_index {
            let guard = backend.index_work.acquire(None).unwrap();
            backend.restart_watcher();
            let idx_bg = Arc::clone(&backend.index);
            let ready_bg = Arc::clone(&backend.index_ready);
            let count_bg = Arc::clone(&backend.indexed_count);
            let epoch = Arc::clone(&backend.index_epoch);
            let revision = Arc::clone(&backend.index_revision);
            let paths_bg = backend.paths.clone();
            let folders = backend.loaded_settings.registered_folders.clone();
            let wake_bg = backend.index_wake();
            if thread::Builder::new()
                .name("friday-index-loader".to_owned())
                .spawn(move || {
                    let targets = index_targets(&paths_bg, &folders);
                    load_or_crawl_index(
                        &idx_bg,
                        &paths_bg,
                        &targets,
                        IndexUpdate {
                            count: &count_bg,
                            revision: &revision,
                            epoch: &epoch,
                            expected: 0,
                        },
                        wake_bg.as_ref(),
                    );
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

    /// Store apps take about a second to list (C# `LoadAppsAsync` adds them after the
    /// shortcuts), so a short-lived thread does it and the next poll merges them.
    fn spawn_store_scan(&self, wake: Wake) {
        let (apps, ready) = (
            Arc::clone(&self.store_apps),
            Arc::clone(&self.store_apps_ready),
        );
        let _ = std::thread::Builder::new()
            .name("friday-store-apps".into())
            .spawn(move || {
                let listed = store_apps::enumerate_isolated();
                if let Ok(mut slot) = apps.lock() {
                    *slot = Some(listed);
                }
                ready.store(true, Ordering::Release);
                wake();
            });
    }

    fn refresh_snippet_library(&mut self) {
        self.snippet_library =
            shared_defs::merge_snippets(&self.snippets, &self.shared_defs.snippets);
        let library: Vec<_> = self.snippet_library.iter().map(snippet_ref).collect();
        self.has_selection_snippets = library.iter().any(|snippet| {
            snippet.enabled && friday_core::template::snippet_uses_selection(snippet, &library)
        });
        self.sync_raw_input();
    }

    /// Reads the shared files again when `loadSharedDefinitions` or the list changed. Returns
    /// whether the catalog needs a rebuild.
    fn reload_shared_if_changed(&mut self) -> bool {
        let key = shared_key(&self.loaded_settings);
        if key == self.shared_defs_key {
            return false;
        }
        self.start_shared_load(key)
    }

    /// Loads the shared files for `key` (C# `ReloadSharedDefinitionsAsync`): the old shared
    /// items go at once and a worker thread reads the files, merged by `poll_background`.
    /// Without a wake hook (tests) the files are read here. Returns whether the shared items
    /// changed now, so the catalog needs a rebuild.
    fn start_shared_load(&mut self, key: (bool, Vec<String>)) -> bool {
        self.shared_generation += 1;
        self.shared_defs_key = key.clone();
        self.shared_loading = false;
        let had_items = !self.shared_defs.commands.is_empty()
            || !self.shared_defs.snippets.is_empty()
            || !self.shared_defs.warnings.is_empty();
        if !key.0 || key.1.is_empty() {
            self.shared_defs = shared_defs::SharedDefinitions::default();
            self.refresh_snippet_library();
            return had_items;
        }
        let Some(wake) = self.wake.clone() else {
            self.shared_defs = load_shared(&key);
            self.refresh_snippet_library();
            return true;
        };
        self.shared_defs = shared_defs::SharedDefinitions::default();
        self.refresh_snippet_library();
        self.shared_loading = true;
        let (slot, generation) = (Arc::clone(&self.shared_loaded), self.shared_generation);
        let spawned = std::thread::Builder::new()
            .name("friday-shared-defs".into())
            .spawn(move || {
                let defs = load_shared(&key);
                if let Ok(mut slot) = slot.lock() {
                    *slot = Some((generation, defs));
                }
                wake();
            });
        if spawned.is_err() {
            self.shared_loading = false;
            self.shared_defs = load_shared(&self.shared_defs_key);
            self.refresh_snippet_library();
            return true;
        }
        had_items
    }

    /// Merges shared files read by the worker thread. Returns whether they arrived.
    fn take_loaded_shared(&mut self) -> bool {
        let loaded = self
            .shared_loaded
            .lock()
            .ok()
            .and_then(|mut slot| slot.take());
        let Some((generation, defs)) = loaded else {
            return false;
        };
        if generation != self.shared_generation {
            return false;
        }
        self.shared_loading = false;
        self.shared_defs = defs;
        self.refresh_snippet_library();
        self.rebuild_manual_catalog();
        true
    }

    fn rebuild_manual_catalog(&mut self) {
        self.built_app_prefs = app_prefs(&self.loaded_settings);
        if let Ok(mut rows) = self.app_rows_cache.lock() {
            *rows = None;
        }
        let store = self.store_apps.lock().ok().and_then(|apps| apps.clone());
        let catalog = build_manual_catalog_with(
            &self.loaded_settings,
            &self.shortcut_apps,
            store.as_deref().unwrap_or_default(),
            &self.shared_defs.commands,
            &self.snippet_library,
        );
        self.built_snippets_in_launcher = snippets_in_launcher(&self.loaded_settings);
        let mut index = self.index.write().unwrap();
        index.replace_source_prepared(
            SOURCE_MANUAL,
            PreparedItems::with_aliases(catalog.core_items),
        );
        self.indexed_count.store(index.len(), Ordering::Relaxed);
        self.index_revision.fetch_add(1, Ordering::Release);
        self.manual_items = catalog.items;
        self.manual_order = catalog.order;
    }

    pub fn ensure_raw_input_registered(&mut self) {
        #[cfg(windows)]
        if let Some(service) = &mut self.raw_input {
            service.repair_registration();
            self.raw_input_warning = service.registration_error().map(raw_input_warning);
            if let Some(warning) = &self.raw_input_warning {
                crate::log_warn!("{warning}");
            }
        }
    }

    fn sync_raw_input(&mut self) {
        #[cfg(windows)]
        {
            let settings = &self.loaded_settings.settings;
            let library = if settings.snippets_enabled && settings.snippets_global_expand {
                self.snippet_library
                    .iter()
                    .filter(|snippet| snippet.enabled)
                    .map(snippet_ref)
                    .collect()
            } else {
                Vec::new()
            };
            let mut exclusions = self
                .loaded_settings
                .settings
                .clipboard_excluded_apps
                .clone();
            if let Some(apps) = self
                .loaded_settings
                .raw
                .get("snippets")
                .and_then(|value| value.get("excludedApps"))
                .and_then(serde_json::Value::as_array)
            {
                exclusions.extend(
                    apps.iter()
                        .filter_map(serde_json::Value::as_str)
                        .map(str::to_owned),
                );
            }
            self.raw_input_warning = None;
            match (
                raw_input::Binding::new(library, exclusions, settings.clipboard_enabled),
                &mut self.raw_input,
            ) {
                (Some(binding), Some(service)) => service.rebind(binding),
                (Some(binding), None) => {
                    match raw_input::RawInput::start(
                        binding,
                        self.paths.clipboard_db(),
                        self.wake.clone(),
                    ) {
                        Ok(service) => self.raw_input = Some(service),
                        Err(error) => self.raw_input_warning = Some(raw_input_warning(&error)),
                    }
                }
                (None, _) => self.raw_input = None,
            }
            if let Some(error) = self
                .raw_input
                .as_ref()
                .and_then(raw_input::RawInput::registration_error)
            {
                self.raw_input_warning = Some(raw_input_warning(error));
            }
            if let Some(warning) = &self.raw_input_warning {
                crate::log_warn!("{warning}");
            }
        }
    }

    fn persist_ai_settings(&mut self, mut settings: LoadedSettings) {
        let snapshot = settings.settings.clone();
        match settings.save(&self.paths, &snapshot) {
            Ok(()) => self.loaded_settings = settings,
            Err(error) => crate::log_warn!("Friday AI settings: {error}"),
        }
    }

    fn replace_notes_root(&mut self, root: PathBuf) {
        self.notes = if self.loaded_settings.settings.notes_enabled {
            load_notes(&root)
        } else {
            Vec::new()
        };
        self.tasks = extract_tasks(&self.notes);
        self.notes_root = root;
    }

    fn apply_settings(&mut self) -> Result<(), String> {
        self.sync_raw_input();
        let settings = &self.loaded_settings.settings;
        #[cfg(windows)]
        self.updates
            .set_automatic(self.background_index && settings.update_check_automatically);
        self.clipboard
            .prune_expired(settings.clipboard_retention_days);
        self.clipboard.prune_excess(settings.clipboard_max_items);
        self.clipboard
            .observe(settings.clipboard_enabled, self.wake.as_ref());
        if settings.start_with_windows != self.last_start_with_windows {
            win32::sync_startup_registration(settings.start_with_windows)?;
            self.last_start_with_windows = settings.start_with_windows;
        }
        #[cfg(windows)]
        if let Some(warning) = &self.raw_input_warning {
            return Err(warning.clone());
        }
        Ok(())
    }

    pub fn load_palette_positions(&self) -> BTreeMap<String, PalettePosition> {
        storage::load_palette_positions(&self.paths)
    }

    pub fn save_palette_positions(
        &self,
        positions: &BTreeMap<String, PalettePosition>,
    ) -> std::io::Result<()> {
        storage::save_palette_positions(&self.paths, positions)
    }

    pub fn clear_palette_positions(&self) -> std::io::Result<()> {
        storage::clear_palette_positions(&self.paths)
    }

    fn change_definition(
        &mut self,
        section: &str,
        id: &str,
        replacement: Option<serde_json::Value>,
    ) -> Result<(), String> {
        self.loaded_settings
            .change_definition(&self.paths, section, id, replacement)?;
        self.rebuild_manual_catalog();
        Ok(())
    }

    fn update_snippets(&mut self, entries: Vec<SnippetEntry>) -> Result<(), String> {
        save_snippets(&self.paths, &entries)?;
        self.snippets = entries;
        self.refresh_snippet_library();
        if snippets_in_launcher(&self.loaded_settings) {
            self.rebuild_manual_catalog();
        }
        Ok(())
    }

    fn toggle_task(&mut self, id: &ItemId) -> Result<bool, String> {
        let note_id =
            id.0.strip_prefix("task:")
                .and_then(|id| id.rsplit_once('#'))
                .map(|(note, _)| note);
        let index = self
            .notes
            .iter()
            .position(|note| Some(note.id.as_str()) == note_id)
            .ok_or_else(|| "タスクが見つかりません".to_owned())?;
        let mut note = self.notes[index].clone();
        let (_, completed) = toggle_task_in_notes(std::slice::from_mut(&mut note), id)
            .ok_or_else(|| "タスクが見つかりません".to_owned())?;
        save_note(&self.notes_root, &mut note)
            .map_err(|error| format!("タスクを保存できません: {error}"))?;
        self.notes[index] = note;
        self.tasks = extract_tasks(&self.notes);
        Ok(completed)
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
                &index_targets(&self.paths, &self.loaded_settings.registered_folders),
                Arc::clone(&self.index),
                Arc::clone(&self.indexed_count),
                Some(Arc::clone(&self.index_revision)),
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
        let revision = Arc::clone(&self.index_revision);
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
                let targets = index_targets(&paths, &folders);
                let keep = targets
                    .iter()
                    .map(|folder| folder.path.clone())
                    .collect::<Vec<_>>();
                if let Ok(mut idx) = index.write()
                    && epoch.load(Ordering::Relaxed) == expected
                    && idx.retain_folders(&keep) > 0
                {
                    count.store(idx.len(), Ordering::Relaxed);
                    revision.fetch_add(1, Ordering::Release);
                }
                let update = IndexUpdate {
                    count: &count,
                    revision: &revision,
                    epoch: &epoch,
                    expected,
                };
                crawl_index_targets(&index, &targets, &update, false);
                persist_index_snapshot(&index, &paths, &update);
                // Reconfiguration advances the epoch under the same index lock.
                let finished = if let Ok(_index) = index.read()
                    && epoch.load(Ordering::Relaxed) == expected
                {
                    revision.fetch_add(1, Ordering::Release);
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
                self.index_revision.fetch_add(1, Ordering::Release);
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
        if let Some(clip) = self.clipboard.entry(id) {
            return Some(clip.full_text.clone());
        }
        if let Some(snip) = self.snippet_library.iter().find(|s| &s.id == id) {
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

    /// Most paths remembered by [`Self::remember_trashed`] (C# `PendingDeletions.Capacity`).
    const TRASHED_CAPACITY: usize = 1024;

    fn remember_trashed(&self, path: &str) {
        let key = trashed_key(path);
        let mut trashed = self.trashed.lock().unwrap_or_else(|e| e.into_inner());
        trashed.retain(|p| *p != key);
        if trashed.len() >= Self::TRASHED_CAPACITY {
            trashed.remove(0);
        }
        trashed.push(key);
    }

    /// Drops hits moved to the Recycle Bin that the index still lists. Only those rows touch the
    /// disk; one that exists again (restored) is forgotten and shown (C# `PendingDeletions.Filter`).
    fn hide_trashed(&self, hits: &mut Vec<friday_search::ranking::Hit>) {
        let mut trashed = self.trashed.lock().unwrap_or_else(|e| e.into_inner());
        if trashed.is_empty() {
            return;
        }
        hits.retain(|hit| {
            let key = trashed_key(&hit.path);
            let Some(at) = trashed.iter().position(|p| *p == key) else {
                return true;
            };
            if Path::new(&hit.path).exists() {
                trashed.remove(at);
                true
            } else {
                false
            }
        });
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
        // ADR-0106: parent path is shown ONLY for File and Folder rows.
        let parent_loc = matches!(kind, ItemKind::File | ItemKind::Folder)
            .then(|| self.paths.parent_display(&hit.path))
            .flatten();
        let icon = match kind {
            ItemKind::Application => icon_for_app(&hit.name),
            _ => icon_for_path(&hit.path, is_dir),
        };
        let primary_action_label = friday_core::palette::kind_open_verb(kind).to_owned();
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
        Some(self.browse_page(generation, BrowseRequest::Path(path, filter), ""))
    }

    fn browse_page(&self, generation: u64, request: BrowseRequest, query: &str) -> SearchPage {
        let folder = match &request {
            BrowseRequest::Folder(path, _, filter) => Some((
                friday_core::file_search::folder_name(&path.to_string_lossy()).to_owned(),
                *filter,
            )),
            BrowseRequest::Path(_, _) => None,
        };
        let result = if let Some(wake) = &self.wake_lookup {
            self.browse.get(request, wake)
        } else {
            Ok(Some(Arc::new(request.browse(&|| false))))
        };
        let unreadable = result
            .as_ref()
            .ok()
            .and_then(|opt| opt.as_ref())
            .is_some_and(|r| r.unreadable);
        let items: Vec<_> = result
            .iter()
            .filter_map(|opt| opt.as_ref())
            .flat_map(|r| r.hits.iter())
            .map(|hit| {
                let section = if let Some((folder_name, _)) = &folder {
                    folder_name
                } else if hit.kind == CoreItemKind::Folder {
                    "フォルダ"
                } else {
                    "ファイル"
                };
                self.hit_to_search_item(hit, query, section)
            })
            .collect();
        let total_count = items.len();
        SearchPage {
            generation,
            status: if matches!(result, Ok(None)) {
                SearchStatus::LoadingContent
            } else if items.is_empty() {
                SearchStatus::EmptyNoResults
            } else {
                SearchStatus::Ready
            },
            total_count,
            items,
            fallbacks: Vec::new(),
            status_notice: match result {
                Ok(None) => Some("フォルダを読み込んでいます…".to_owned()),
                Err(_) => Some("パスを確認できませんでした".to_owned()),
                Ok(Some(_)) => {
                    if total_count == 0
                        && let Some((_, filter)) = folder
                    {
                        Some(friday_core::file_search::folder_empty_message(
                            query, filter, unreadable,
                        ))
                    } else {
                        None
                    }
                }
            },
        }
    }

    /// C# `Fallbacks.Available` before ordering: every destination the settings allow. The web
    /// search link is filled with `q` (`None` when a custom URL cannot take it).
    fn fallback_candidates(&self, q: &str) -> Vec<friday_core::palette::FallbackEntry> {
        use friday_core::palette::{
            FALLBACK_AI_ID, FALLBACK_FILE_SEARCH_ID, FALLBACK_WEB_SEARCH_ID, FallbackEntry,
            FallbackKind, fallback_quicklink_id, web_search_fallback_title,
        };
        let engine = &self.loaded_settings.settings.web_search_engine;
        let mut candidates = vec![FallbackEntry {
            id: FALLBACK_WEB_SEARCH_ID.to_owned(),
            kind: FallbackKind::WebSearch,
            title: web_search_fallback_title(engine),
            link: format_web_search_url(
                engine,
                Some(self.loaded_settings.settings.web_search_custom_url.as_str()),
                q,
            )
            .ok(),
        }];
        // ADR-0018 / Fallbacks.cs: only offer File Search fallback when search folders exist.
        if !self.loaded_settings.registered_folders.is_empty() {
            candidates.push(FallbackEntry {
                id: FALLBACK_FILE_SEARCH_ID.to_owned(),
                kind: FallbackKind::FileSearch,
                title: "ファイルを検索".to_owned(),
                link: None,
            });
        }
        for ql in self.loaded_settings.quicklinks.iter().filter(|ql| {
            ql.enabled && !ql.name.trim().is_empty() && !parse_placeholders(&ql.path).is_empty()
        }) {
            candidates.push(FallbackEntry {
                id: fallback_quicklink_id(&ql.path),
                kind: FallbackKind::Quicklink,
                title: ql.name.clone(),
                link: Some(ql.path.clone()),
            });
        }
        if self.loaded_settings.settings.ai_enabled {
            candidates.push(FallbackEntry {
                id: FALLBACK_AI_ID.to_owned(),
                kind: FallbackKind::Ai,
                title: "AI に聞く".to_owned(),
                link: None,
            });
        }

        candidates
    }

    fn build_fallbacks(&self, query: &str) -> Vec<SearchItem> {
        use friday_core::palette::{
            FALLBACK_TITLE_QUERY_LIMIT, FallbackKind, fallback_open_verb, fallback_section_title,
            order_and_filter_fallbacks,
        };
        let q = query.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let ordered = order_and_filter_fallbacks(
            self.fallback_candidates(q),
            &self.loaded_settings.settings.fallbacks_order,
            &self.loaded_settings.settings.fallbacks_disabled,
        );
        let section = fallback_section_title(q, FALLBACK_TITLE_QUERY_LIMIT);

        let mut out = Vec::with_capacity(ordered.len());
        for entry in ordered {
            let verb = fallback_open_verb(entry.kind).to_owned();
            match entry.kind {
                FallbackKind::WebSearch => {
                    // Execution reports an invalid custom URL after the user chooses the row.
                    out.push(SearchItem {
                        id: ItemId(format!("fallback:web:{q}")),
                        kind: ItemKind::WebFallback,
                        title: entry.title,
                        location: None,
                        target_path: entry.link.unwrap_or_default(),
                        section: section.clone(),
                        icon: IconHint::Browser,
                        pinned: false,
                        primary_action_label: verb,
                        match_ranges: Vec::new(),
                        arguments: Vec::new(),
                        opens_mode: None,
                        opens_window: None,
                    });
                }
                FallbackKind::FileSearch => {
                    out.push(SearchItem {
                        id: ItemId(format!("fallback:files:{q}")),
                        kind: ItemKind::FileSearchFallback,
                        title: entry.title,
                        location: None,
                        target_path: q.to_owned(),
                        section: section.clone(),
                        icon: IconHint::Glyph {
                            codepoint: '\u{F3AF}',
                            tone: Some(TileTone::Teal),
                        },
                        pinned: false,
                        primary_action_label: verb,
                        match_ranges: Vec::new(),
                        arguments: Vec::new(),
                        opens_mode: Some(PaletteMode::FileSearch),
                        opens_window: None,
                    });
                }
                FallbackKind::Quicklink => {
                    let Some(template) = entry.link else { continue };
                    let filled = fill_quicklink_fallback_target(&template, q);
                    let is_web = is_web_target(&filled);
                    out.push(SearchItem {
                        id: ItemId(format!("fallback:ql:{filled}")),
                        kind: ItemKind::Quicklink,
                        title: entry.title,
                        location: None,
                        target_path: filled,
                        section: section.clone(),
                        icon: if is_web {
                            IconHint::Browser
                        } else {
                            IconHint::Glyph {
                                codepoint: '\u{F4E5}',
                                tone: Some(TileTone::Teal),
                            }
                        },
                        pinned: false,
                        primary_action_label: verb,
                        match_ranges: Vec::new(),
                        arguments: Vec::new(),
                        opens_mode: None,
                        opens_window: None,
                    });
                }
                FallbackKind::Ai => {
                    out.push(SearchItem {
                        id: ItemId(format!("fallback:ai:{q}")),
                        kind: ItemKind::AiFallback,
                        title: entry.title,
                        location: None,
                        target_path: q.to_owned(),
                        section: section.clone(),
                        icon: IconHint::Glyph {
                            codepoint: '\u{EB34}',
                            tone: Some(TileTone::Purple),
                        },
                        pinned: false,
                        primary_action_label: verb,
                        match_ranges: Vec::new(),
                        arguments: Vec::new(),
                        opens_mode: Some(PaletteMode::Ai),
                        opens_window: None,
                    });
                }
            }
        }
        out
    }

    fn persist_usage_and_learning(&self) {
        if let Ok(idx) = self.index.read() {
            let _ = save_usage(&self.paths, &idx.export_usage());
            let _ = save_learning(&self.paths, idx.export_learning());
        }
    }

    fn resolve_target_name(&self, id: &ItemId) -> Option<String> {
        if let Some(item) = self.manual_items.get(&id.0) {
            return Some(item.title.clone());
        }
        if let Some(path) = self.resolve_target_path(id) {
            let trimmed = path.trim_end_matches(['\\', '/']);
            if let Some(name) = Path::new(trimmed).file_name() {
                return Some(name.to_string_lossy().into_owned());
            }
            return Some(path);
        }
        None
    }

    fn item_has_recent_use(&self, id: &ItemId) -> bool {
        let pinned = *self.favorites.get(&id.0).unwrap_or(&false);
        if pinned {
            return false;
        }
        self.index.read().ok().is_some_and(|idx| {
            idx.export_usage()
                .iter()
                .any(|u| u.id == id.0 && !u.pinned && (u.uses > 0 || u.last_used_unix.is_some()))
        })
    }
}

fn fill_quicklink_fallback_target(template: &str, query: &str) -> String {
    let args = friday_core::template::quicklink_arguments(template);
    if let Some(first) = args.first() {
        let mut values = HashMap::new();
        values.insert(first.name.clone(), query.to_owned());
        if let Ok(filled) = friday_core::template::quicklink_try_fill(template, &values) {
            return filled;
        }
    }
    let encoded = url_encode(query);
    template
        .replace("{argument}", &encoded)
        .replace("{query}", &encoded)
        .replace("{q}", &encoded)
}

fn dedup_shortcut_hits(hits: Vec<friday_search::ranking::Hit>) -> Vec<friday_search::ranking::Hit> {
    struct Wrapper(friday_search::ranking::Hit);
    impl friday_core::palette::ShortcutDedupHit for Wrapper {
        fn dedup_id(&self) -> &str {
            &self.0.id
        }
        fn dedup_name(&self) -> &str {
            &self.0.name
        }
        fn dedup_path(&self) -> &str {
            &self.0.path
        }
        fn dedup_is_app(&self) -> bool {
            self.0.kind == CoreItemKind::Application
        }
        fn dedup_is_file(&self) -> bool {
            self.0.kind == CoreItemKind::File
        }
        fn dedup_is_folder(&self) -> bool {
            self.0.kind == CoreItemKind::Folder
        }
        fn dedup_pinned(&self) -> bool {
            self.0.pinned
        }
    }
    friday_core::palette::without_shortcut_duplicates(hits.into_iter().map(Wrapper).collect())
        .into_iter()
        .map(|w| w.0)
        .collect()
}

fn index_targets(paths: &FridayPaths, folders: &[RegisteredFolder]) -> Vec<RegisteredFolder> {
    if !folders.is_empty() {
        return folders.to_vec();
    }
    paths
        .home
        .iter()
        .flat_map(|home| ["Desktop", "Documents", "Downloads"].map(|sub| home.join(sub)))
        .map(|path| RegisteredFolder {
            path: path.to_string_lossy().into_owned(),
            max_depth: 4,
        })
        .collect()
}

struct IndexUpdate<'a> {
    count: &'a AtomicUsize,
    revision: &'a AtomicUsize,
    epoch: &'a AtomicUsize,
    expected: usize,
}

impl IndexUpdate<'_> {
    fn current(&self) -> bool {
        self.epoch.load(Ordering::Acquire) == self.expected
    }

    fn publish(&self, index: &Index) {
        self.count.store(index.len(), Ordering::Relaxed);
        self.revision.fetch_add(1, Ordering::Release);
    }
}

fn load_or_crawl_index(
    index_lock: &RwLock<Index>,
    paths: &FridayPaths,
    targets: &[RegisteredFolder],
    update: IndexUpdate<'_>,
    wake: impl FnOnce(),
) {
    let bytes = fs::read(paths.snapshot_bin());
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
    #[cfg(feature = "bench")]
    let mut snapshot_items = 0;
    let mut restored = false;
    if let Some(mut snapshot) = decoded {
        let keep: HashSet<_> = targets
            .iter()
            .map(|folder| folder.path.to_lowercase())
            .collect();
        snapshot
            .sources
            .retain(|source| keep.contains(&source.name.to_lowercase()));
        if let Some(_snapshot_count) = publish_restored_index(index_lock, snapshot, &update) {
            restored = true;
            #[cfg(feature = "bench")]
            {
                snapshot_items = _snapshot_count;
                bench::record(
                    "snapshot_build_end",
                    Detail::Count {
                        items: snapshot_items,
                    },
                );
            }
        }
    }
    if restored {
        wake();
    }

    // The index keeps restore metadata only for accepted sources. crawl_plan checks
    // each source's fingerprint (including depth) and falls back to a full scan
    // for absent, discarded, legacy, or incompatible sources.
    if crawl_index_targets(index_lock, targets, &update, restored) {
        persist_index_snapshot(index_lock, paths, &update);
    }

    #[cfg(feature = "bench")]
    bench::record(
        "index_ready",
        Detail::Index {
            items: update.count.load(Ordering::Relaxed),
            snapshot_items,
        },
    );
}

fn publish_restored_index(
    index_lock: &RwLock<Index>,
    snapshot: Snapshot,
    update: &IndexUpdate<'_>,
) -> Option<usize> {
    use friday_search::relevance::Role;

    // IndexWork excludes file writers during startup, so the live index contains
    // just the manual catalog. Capture it again if it changes during preparation.
    let prepare_manual = || {
        let (manual, revision) = {
            let index = index_lock.read().ok()?;
            let manual = (0..index.len())
                .map(|position| {
                    let aliases = index
                        .aliases_of(position)
                        .iter()
                        .filter(|alias| alias.role() == Role::UserAlias)
                        .map(|alias| alias.text(index.alias_texts()).to_owned())
                        .collect();
                    (index.item_at(position), aliases)
                })
                .collect::<Vec<_>>();
            (manual, update.revision.load(Ordering::Acquire))
        };
        Some((PreparedItems::with_aliases(manual), revision))
    };

    if !update.current() {
        return None;
    }
    let (manual, mut revision) = prepare_manual()?;
    let mut restored = Index::new();
    restored.replace_source_prepared(SOURCE_MANUAL, manual);
    let loaded = restored.load_snapshot(snapshot);

    loop {
        let mut index = index_lock.write().ok()?;
        if !update.current() {
            return None;
        }
        if revision == update.revision.load(Ordering::Acquire) {
            restored.import_usage(index.export_usage());
            restored.import_learning(index.export_learning().to_vec());
            *index = restored;
            update.publish(&index);
            return Some(loaded);
        }
        drop(index);
        let manual;
        (manual, revision) = prepare_manual()?;
        restored.replace_source_prepared(SOURCE_MANUAL, manual);
    }
}

fn persist_index_snapshot(index: &RwLock<Index>, paths: &FridayPaths, update: &IndexUpdate<'_>) {
    let bytes = index.read().ok().and_then(|idx| {
        update
            .current()
            .then(|| idx.to_snapshot().encode().ok())
            .flatten()
    });
    if let Some(bytes) = bytes
        && update.current()
    {
        let _ = write_atomic(&paths.snapshot_bin(), &bytes);
    }
}

fn crawl_index_targets(
    index_lock: &RwLock<Index>,
    targets: &[RegisteredFolder],
    update: &IndexUpdate<'_>,
    reconcile_restored: bool,
) -> bool {
    // An explicit rescan reads the full directory tree, including on filesystems with stale mtimes.
    let fresh = Index::new();
    let mut applied = false;
    for folder in targets {
        if !update.current() {
            break;
        }
        let opts = CrawlOptions {
            max_depth: folder.max_depth,
            ..Default::default()
        };
        let now = now_unix();
        let fingerprint = fingerprint(&opts);
        let plan = if reconcile_restored && cache_allowed(&folder.path) {
            let Ok(index) = index_lock.read() else { break };
            index.crawl_plan(&folder.path, now, fingerprint)
        } else {
            fresh.crawl_plan(&folder.path, now, fingerprint)
        };
        let path = Path::new(&folder.path);
        let crawled = crawl_directories(path, &opts, plan.prev(), std::time::SystemTime::now());
        let missing = crawled.root_unreadable
            && fs::metadata(path).is_err_and(|error| error.kind() == std::io::ErrorKind::NotFound);
        if !crawled.root_unreadable {
            let prepared = PreparedCrawl::new(crawled.dirs, &plan, now);
            if let Ok(mut idx) = index_lock.write()
                && update.current()
                && idx.apply_crawl(&folder.path, prepared).is_ok()
            {
                update.publish(&idx);
                applied = true;
            }
        } else if missing
            && let Ok(mut idx) = index_lock.write()
            && update.current()
        {
            let before = idx.len();
            idx.replace_source(&folder.path, Vec::new());
            if idx.len() != before {
                update.publish(&idx);
                applied = true;
            }
        }
    }
    applied
}

struct ManualCatalog {
    items: HashMap<String, SearchItem>,
    order: Vec<String>,
    core_items: Vec<(SearchCoreItem, Vec<String>)>,
}

/// The launcher's own items: built-in features, Quicklinks, Commands, `shortcuts` and Store apps
/// whose name no shortcut already has (C# `LoadAppsAsync`: shortcuts win on the same name).
/// `applications.hidden` and `aliases`: catalog inputs edited in Settings › アプリ.
type AppPrefs = (Vec<String>, BTreeMap<String, Vec<String>>);

fn app_prefs(loaded: &LoadedSettings) -> AppPrefs {
    (
        loaded.settings.applications_hidden.clone(),
        loaded.settings.applications_aliases.clone(),
    )
}

/// Start Menu / Desktop shortcuts, then Store apps whose name no shortcut has (C# order).
fn listed_apps(
    shortcuts: &[catalog::DiscoveredApp],
    store: &[store_apps::StoreApp],
) -> Vec<catalog::DiscoveredApp> {
    let mut names: HashSet<String> = shortcuts.iter().map(|a| a.name.to_lowercase()).collect();
    let packaged = store
        .iter()
        .filter(|app| names.insert(app.name.to_lowercase()))
        .map(|app| catalog::DiscoveredApp {
            id: format!("store:{}", app.aumid),
            name: app.name.clone(),
            path: format!("{}{}", store_apps::APPS_FOLDER_PREFIX, app.aumid),
            aliases: catalog::app_aliases(&app.name),
        });
    shortcuts.iter().cloned().chain(packaged).collect()
}

/// Launcher item id prefix of a snippet (C# `SnippetScreen.ItemPrefix`).
pub const SNIPPET_ITEM_PREFIX: &str = "snippet:";

/// Snippets and their commands are Launcher items (C# `Snippets is { Enabled, ShowInLauncher }`).
fn snippets_in_launcher(loaded: &LoadedSettings) -> bool {
    loaded.settings.snippets_enabled && loaded.settings.snippets_show_in_launcher
}

/// `loadSharedDefinitions` and the files to read; empty when shared definitions are off.
fn shared_key(loaded: &LoadedSettings) -> (bool, Vec<String>) {
    (
        loaded.settings.shared_definitions_enabled,
        loaded.settings.shared_definition_files.clone(),
    )
}

fn load_shared(key: &(bool, Vec<String>)) -> shared_defs::SharedDefinitions {
    if !key.0 {
        return shared_defs::SharedDefinitions::default();
    }
    let defs = shared_defs::load(&key.1);
    for warning in &defs.warnings {
        crate::log_warn!("Friday: {warning}");
    }
    defs
}

fn build_manual_catalog_with(
    loaded: &LoadedSettings,
    shortcuts: &[catalog::DiscoveredApp],
    store: &[store_apps::StoreApp],
    shared_commands: &[shared_defs::SharedCommand],
    snippets: &[SnippetEntry],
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
        let enabled =
            if item.opens_window == Some(friday_core::models::FridayWindowKind::WindowSwitcher) {
                loaded.settings.navigation_enabled
            } else {
                match item.id.0.as_str() {
                    "friday:clipboard-history" => loaded.settings.clipboard_enabled,
                    "friday:snippets" => snippets_in_launcher(loaded),
                    "friday:notes" | "friday:tasks" => loaded.settings.notes_enabled,
                    "friday:ai" => loaded.settings.ai_enabled,
                    _ => true,
                }
            };
        if !enabled {
            continue;
        }
        if item.id.0 == "friday:notes" {
            for (id, title) in [
                ("friday:note-create", "新しいノート"),
                ("friday:notes-search", "ノートを検索"),
            ] {
                let mut command = item.clone();
                command.id = ItemId::from(id);
                command.title = title.to_owned();
                command.primary_action_label = title.to_owned();
                command.target_path = format!("friday://{}", &id[7..]);
                insert(command, CoreItemKind::Command, Vec::new());
            }
        }
        if item.id.0 == "friday:tasks" {
            let mut command = item.clone();
            command.id = ItemId::from("friday:note-task-add");
            command.title = "タスクを追加".into();
            command.primary_action_label.clone_from(&command.title);
            command.target_path = "friday://note-task-add".into();
            command.opens_mode = None;
            command.arguments = vec![ArgumentSpec {
                name: "内容".into(),
                placeholder: "内容".into(),
                required: true,
                choices: Vec::new(),
                initial_value: String::new(),
            }];
            insert(command, CoreItemKind::Command, Vec::new());
        }
        insert(item, CoreItemKind::Command, aliases);
    }

    for ql in loaded.quicklinks.iter().filter(|entry| entry.enabled) {
        let args = parse_placeholders(&ql.path);
        let mut aliases = Vec::new();
        if !ql.alias.is_empty() {
            aliases.push(ql.alias.clone());
        }
        let is_web = ql.path.starts_with("http://") || ql.path.starts_with("https://");
        let item = SearchItem {
            id: ItemId(friday_core::palette::definition_catalog_id(
                "quicklink",
                "quicklinks",
                &ql.id,
                &ql.name,
            )),
            kind: ItemKind::Quicklink,
            title: ql.name.clone(),
            location: None,
            target_path: ql.path.clone(),
            section: "Quicklinks".to_owned(),
            icon: if is_web {
                IconHint::Browser
            } else {
                IconHint::Glyph {
                    codepoint: '\u{F4E5}',
                    tone: Some(TileTone::Teal),
                }
            },
            pinned: false,
            primary_action_label: "Quicklink を開く".to_owned(),
            match_ranges: Vec::new(),
            arguments: args,
            opens_mode: None,
            opens_window: None,
        };
        insert(item, CoreItemKind::Quicklink, aliases);
    }

    for cmd in loaded.commands.iter().filter(|entry| entry.enabled) {
        let mut aliases = Vec::new();
        if !cmd.alias.is_empty() {
            aliases.push(cmd.alias.clone());
        }
        let item = SearchItem {
            id: ItemId(friday_core::palette::definition_catalog_id(
                "cmd", "commands", &cmd.id, &cmd.name,
            )),
            kind: ItemKind::Command,
            title: cmd.name.clone(),
            location: None,
            target_path: cmd.command.clone(),
            section: "Commands".to_owned(),
            icon: IconHint::Glyph {
                codepoint: '\u{EE6F}',
                tone: Some(TileTone::Ink),
            },
            pinned: false,
            primary_action_label: "Command を実行".to_owned(),
            match_ranges: Vec::new(),
            arguments: Vec::new(),
            opens_mode: None,
            opens_window: None,
        };
        insert(item, CoreItemKind::Command, aliases);
    }

    // Shared Commands (C# `CommandRegistry`): listed like personal ones; running asks first.
    for cmd in shared_commands {
        let item = SearchItem {
            id: ItemId(cmd.id.clone()),
            kind: ItemKind::Command,
            title: cmd.name.clone(),
            location: None,
            target_path: cmd.command_line(),
            section: "Commands".to_owned(),
            icon: IconHint::Glyph {
                codepoint: '\u{EE6F}',
                tone: Some(TileTone::Ink),
            },
            pinned: false,
            primary_action_label: "Command を実行".to_owned(),
            match_ranges: Vec::new(),
            arguments: Vec::new(),
            opens_mode: None,
            opens_window: None,
        };
        insert(
            item,
            CoreItemKind::Command,
            cmd.alias.iter().cloned().collect(),
        );
    }

    // Snippets (C# `SnippetItems`, `snippets.showInLauncher`): Enter pastes, like the Snippets
    // screen; arguments are filled inline.
    if snippets_in_launcher(loaded) {
        insert(
            SearchItem {
                id: ItemId::from("friday:snippet-create"),
                kind: ItemKind::Command,
                title: "スニペットを作成".to_owned(),
                location: None,
                target_path: String::new(),
                section: "Commands".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F2F0}',
                    tone: Some(TileTone::Green),
                },
                pinned: false,
                primary_action_label: "スニペットを作成".to_owned(),
                match_ranges: Vec::new(),
                arguments: Vec::new(),
                opens_mode: None,
                opens_window: None,
            },
            CoreItemKind::Command,
            Vec::new(),
        );
        for snippet in snippets.iter().filter(|s| s.enabled) {
            let mut title = match snippet.keyword.as_deref().map(str::trim) {
                Some(keyword) if !keyword.is_empty() => format!("{} ({keyword})", snippet.name),
                _ => snippet.name.clone(),
            };
            if snippet.shared {
                title.push_str("（共有）");
            }
            let item = SearchItem {
                id: ItemId(format!("{SNIPPET_ITEM_PREFIX}{}", snippet.id.0)),
                kind: ItemKind::Command,
                title,
                location: None,
                target_path: String::new(),
                section: "スニペット".to_owned(),
                icon: IconHint::Glyph {
                    codepoint: '\u{F2F0}',
                    tone: Some(TileTone::Green),
                },
                pinned: false,
                primary_action_label: "スニペットを貼り付け".to_owned(),
                match_ranges: Vec::new(),
                arguments: snippet.arguments.clone(),
                opens_mode: None,
                opens_window: None,
            };
            insert(item, CoreItemKind::Snippet, Vec::new());
        }
    }

    {
        // C# `ApplicationPreferences.Apply`: hidden apps leave the launcher, aliases add names.
        let hidden: HashSet<&str> = loaded
            .settings
            .applications_hidden
            .iter()
            .map(String::as_str)
            .collect();
        for mut app in listed_apps(shortcuts, store) {
            if hidden.contains(app.id.as_str()) {
                continue;
            }
            if let Some(extra) = loaded.settings.applications_aliases.get(&app.id) {
                app.aliases.extend(extra.iter().cloned());
            }
            let item = SearchItem {
                id: ItemId(app.id),
                kind: ItemKind::Application,
                title: app.name.clone(),
                location: None,
                target_path: app.path,
                section: "アプリケーション".to_owned(),
                icon: icon_for_app(&app.name),
                pinned: false,
                primary_action_label: "アプリケーションを開く".to_owned(),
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
        let (can_sleep, can_hibernate) = win32::power_capabilities();
        for (item, aliases) in system_actions_catalog(can_sleep, can_hibernate) {
            insert(item, CoreItemKind::Command, aliases);
        }
    }
    if loaded.settings.window_management_enabled
        && loaded.settings.window_management_show_in_launcher
    {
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
        if friday_core::file_search::content_query(q).is_some() {
            return self.search_files(generation, q, FileTypeFilter::All, None);
        }
        self.content_search.clear();
        if let Some(page) = self.search_direct_path(generation, q, FileTypeFilter::All) {
            return page;
        }
        let now = now_unix();
        let params = RankingParams::default();

        let hits = self
            .index
            .read()
            .map(|idx| core_search(&idx, q, now, 100, &params))
            .unwrap_or_default();
        let hits = dedup_shortcut_hits(hits);

        let mut items: Vec<SearchItem> = Vec::new();
        if q.is_empty() {
            if hits.is_empty() {
                return SearchPage {
                    generation,
                    status: SearchStatus::EmptyGettingStarted,
                    items: Vec::new(),
                    fallbacks: Vec::new(),
                    total_count: 0,
                    status_notice: self.index_status_hint(),
                };
            }
            // C# PaletteRows.Build: お気に入り → 種別順（Application, File, Folder, Quicklink, Snippet, Command）
            // → Windows 設定 → システム操作.
            for h in hits.iter().filter(|h| h.pinned) {
                items.push(self.hit_to_search_item(h, "", "お気に入り"));
            }
            let is_win_setting = |h: &friday_search::ranking::Hit| {
                self.manual_items
                    .get(&h.id)
                    .is_some_and(|m| m.kind == ItemKind::WindowsSetting)
            };
            let is_sys_action = |h: &friday_search::ranking::Hit| {
                self.manual_items
                    .get(&h.id)
                    .is_some_and(|m| m.kind == ItemKind::SystemAction)
            };
            for (kind, sec) in [
                (CoreItemKind::Application, "アプリケーション"),
                (CoreItemKind::File, "ファイル"),
                (CoreItemKind::Folder, "フォルダ"),
                (CoreItemKind::Quicklink, "Quicklinks"),
                (CoreItemKind::Snippet, "スニペット"),
                (CoreItemKind::Command, "Commands"),
            ] {
                for h in hits.iter().filter(|h| {
                    !h.pinned && h.kind == kind && !is_win_setting(h) && !is_sys_action(h)
                }) {
                    items.push(self.hit_to_search_item(h, "", sec));
                }
            }
            for h in hits.iter().filter(|h| !h.pinned && is_win_setting(h)) {
                items.push(self.hit_to_search_item(h, "", "Windows 設定"));
            }
            for h in hits.iter().filter(|h| !h.pinned && is_sys_action(h)) {
                items.push(self.hit_to_search_item(h, "", "システム操作"));
            }
        } else {
            // Non-empty query: single 「検索結果」 section preserving exact ranking score order (PaletteRows.cs).
            for h in &hits {
                items.push(self.hit_to_search_item(h, q, "検索結果"));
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
        let folder_scope = folder_scope.filter(|scope| !scope.is_empty());
        if let Some(content_query) = friday_core::file_search::content_query(q) {
            self.browse.clear();
            if content_query.is_empty() {
                self.content_search.clear();
                return SearchPage {
                    generation,
                    status: SearchStatus::EmptyNoResults,
                    items: Vec::new(),
                    fallbacks: Vec::new(),
                    total_count: 0,
                    status_notice: Some(friday_core::file_search::CONTENT_BLANK_MESSAGE.to_owned()),
                };
            }
            let key = ContentSearchKey {
                query: content_query.to_owned(),
                filter,
                folder_scope: folder_scope.unwrap_or_default().trim().to_owned(),
                index_revision: self.index_revision.load(Ordering::Acquire),
            };
            let matched = if let Some(wake) = &self.wake_lookup {
                match self.content_search.get(key, wake) {
                    Ok(Some(hits)) => (*hits).clone(),
                    Ok(None) => {
                        return SearchPage {
                            generation,
                            status: SearchStatus::LoadingContent,
                            items: Vec::new(),
                            fallbacks: Vec::new(),
                            total_count: 0,
                            status_notice: Some(format!(
                                "本文を検索しています… \"{content_query}\""
                            )),
                        };
                    }
                    Err(_) => Vec::new(),
                }
            } else {
                run_indexed_content_search(&self.index, &self.content_cache, &key, &|| false)
            };

            let items: Vec<SearchItem> = matched
                .iter()
                .map(|h| self.hit_to_search_item(h, "", friday_core::file_search::RESULTS_TITLE))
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
                status_notice: (total_count == 0)
                    .then(|| friday_core::file_search::CONTENT_EMPTY_MESSAGE.to_owned()),
            };
        }
        // Leaving `content:` search immediately cancels any in-flight background file scan.
        self.content_search.clear();

        // Inside a folder drill-in (ADR-0019 §9, `MainWindow.FileSearch.cs:385-391`),
        // always read that folder's direct children from disk (folders first, natural order,
        // hidden/system skipped, up to 1,000 entries) rather than querying the recursive index.
        if let Some(folder) = folder_scope {
            return self.browse_page(
                generation,
                BrowseRequest::Folder(PathBuf::from(folder), q.to_owned(), filter),
                q,
            );
        }

        if let Some(page) = self.search_direct_path(generation, q, filter) {
            return page;
        }
        let effective = friday_core::file_search::compose(q, filter);
        let index = self.index.read().ok();
        let mut hits = index.as_ref().map_or_else(Vec::new, |idx| {
            core_search(
                idx,
                &effective,
                now,
                friday_core::file_search::limit(q),
                &params,
            )
        });
        hits.retain(|hit| {
            matches!(hit.kind, CoreItemKind::File | CoreItemKind::Folder)
                && matches_file_type_filter(hit, filter)
                && (!q.is_empty() || hit.score > 0.0)
        });
        drop(index);
        self.hide_trashed(&mut hits);
        self.browse.clear();
        let section = if q.is_empty() {
            friday_core::file_search::RECENT_TITLE
        } else {
            friday_core::file_search::RESULTS_TITLE
        };
        let items: Vec<SearchItem> = hits
            .iter()
            .map(|h| self.hit_to_search_item(h, q, section))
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
        self.snippet_library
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
        let folder = content_query.is_none()
            && self.index.read().is_ok_and(|index| {
                index
                    .position_of(&id.0)
                    .is_some_and(|pos| index.kind_at(pos) == CoreItemKind::Folder)
            });
        if let Some(wake) = &self.wake_preview {
            let key = FilePreviewKey {
                path,
                query: content_query.map(str::to_owned),
                folder,
            };
            let pending_title = Path::new(&key.path).file_name().map_or_else(
                || key.path.clone(),
                |name| name.to_string_lossy().into_owned(),
            );
            return match self.preview.get(key, wake) {
                Ok(Some(preview)) => (*preview).clone(),
                Ok(None) => PreviewData {
                    title: pending_title,
                    content: PreviewContent::Loading,
                    info: Vec::new(),
                },
                Err(error) => PreviewData {
                    title: pending_title,
                    content: PreviewContent::MissingFile {
                        message: format!("見本を読み込めません: {error}"),
                    },
                    info: Vec::new(),
                },
            };
        }
        build_file_preview_cancellable(&self.paths, &path, content_query, folder, &|| false)
    }

    fn preview_clipboard(&self, id: &ItemId) -> PreviewData {
        if let Some(entry) = &self.clipboard.entry(id) {
            if entry.kind == ClipboardTypeFilter::Image {
                if let Some(wake) = &self.wake_preview {
                    let key = (id.clone(), entry.full_text.clone());
                    return match self.clipboard_preview.get(key, wake) {
                        Ok(Some(bitmap)) => {
                            build_clipboard_preview_with_image(entry, (*bitmap).clone())
                        }
                        Ok(None) => PreviewData {
                            title: entry.title.clone(),
                            content: PreviewContent::Loading,
                            info: Vec::new(),
                        },
                        Err(_) => build_clipboard_preview_with_image(entry, None),
                    };
                }
                let bitmap =
                    clipboard::preview_image(self.clipboard.db_path(), id, &entry.full_text);
                return build_clipboard_preview_with_image(entry, bitmap);
            }
            self.clipboard_preview.clear();
            return build_clipboard_preview(entry);
        }
        PreviewData {
            title: String::new(),
            content: PreviewContent::None,
            info: Vec::new(),
        }
    }

    fn preview_snippet(&self, id: &ItemId) -> PreviewData {
        if let Some(entry) = self.snippet_library.iter().find(|s| &s.id == id) {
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
        // Fallback rows: execute + configure fallbacks only (C# OpenActions PaletteRow.Fallback).
        if id.0.starts_with("fallback:") || id.0.starts_with("fb:") {
            let open_label = if id.0.starts_with("fallback:files:") || id.0.starts_with("fb:files")
            {
                "ファイルを検索"
            } else if id.0.starts_with("fallback:ai:") || id.0.starts_with("fb:ai") {
                "AI に聞く"
            } else if id.0.starts_with("fallback:ql:") {
                "Quicklink を開く"
            } else {
                "Web で検索"
            };
            return vec![
                ActionEntry {
                    id: "open".to_owned(),
                    label: open_label.to_owned(),
                    glyph: '\u{F583}',
                    shortcut: vec!["↵".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "open-fallback-settings".to_owned(),
                    label: "検索アクションを設定…".to_owned(),
                    glyph: '\u{F6AA}',
                    shortcut: vec![],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: true,
                },
            ];
        }

        match mode {
            PaletteMode::Clipboard => {
                let default_action = self.loaded_settings.settings.clipboard_default_action;
                let clip = self.clipboard.entry(id);
                let clip = clip.as_ref();
                let pinned = clip.is_some_and(|c| c.pinned);
                let has_plain = clip.is_none_or(|c| c.kind != ClipboardTypeFilter::Image);
                // C# `OpenClipActions`: 「AI で…」 for text clips while AI is on.
                let ai_text = self.loaded_settings.settings.ai_enabled
                    && clip.is_some_and(|c| {
                        !matches!(
                            c.kind,
                            ClipboardTypeFilter::Image | ClipboardTypeFilter::File
                        )
                    });
                let target = self.paste_target_name();
                // C# `ClipboardActions`: the default takes Enter, Paste the key it left free.
                let chords = [
                    (ClipboardChord::Enter, vec!["↵".to_owned()]),
                    (
                        ClipboardChord::CtrlEnter,
                        vec!["Ctrl".to_owned(), "↵".to_owned()],
                    ),
                    (
                        ClipboardChord::CtrlShiftEnter,
                        vec!["Ctrl".to_owned(), "Shift".to_owned(), "↵".to_owned()],
                    ),
                ];
                let mut entries: Vec<ActionEntry> = chords
                    .into_iter()
                    .filter_map(|(chord, shortcut)| {
                        let action = ClipboardAction::resolve(default_action, chord, has_plain)?;
                        let (label, glyph) = match (action, &target) {
                            (ClipboardAction::Copy, _) => {
                                ("クリップボードにコピー".to_owned(), '\u{F32C}')
                            }
                            (ClipboardAction::Paste, Some(app)) => {
                                (format!("{app} に貼り付け"), '\u{F2D6}')
                            }
                            (ClipboardAction::Paste, None) => ("貼り付け".to_owned(), '\u{F2D6}'),
                            (ClipboardAction::PastePlainText, _) => {
                                ("プレーンテキストで貼り付け".to_owned(), '\u{E36A}')
                            }
                        };
                        Some(ActionEntry {
                            id: action.action_id().to_owned(),
                            label,
                            glyph,
                            shortcut,
                            destructive: false,
                            requires_confirm: false,
                            separator_before: false,
                        })
                    })
                    .collect();
                entries.push(ActionEntry {
                    id: "paste-keep-open".to_owned(),
                    label: "開いたまま貼り付け".to_owned(),
                    glyph: '\u{EE5E}',
                    shortcut: vec!["Alt".to_owned(), "↵".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                });
                if ai_text {
                    entries.push(ActionEntry {
                        id: "ai-actions".to_owned(),
                        label: "AI で…".to_owned(),
                        glyph: '\u{EB34}',
                        shortcut: vec![],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    });
                }
                // C# `OpenClipActions`: a copied file can be shown, opened, or its path copied.
                if clip.is_some_and(|c| c.kind == ClipboardTypeFilter::File) {
                    for (i, (action, label, glyph)) in [
                        ("reveal", "エクスプローラーで表示", '\u{F419}'),
                        ("open", "開く", '\u{F583}'),
                        ("copy-path", "パスをコピー", '\u{F32C}'),
                    ]
                    .into_iter()
                    .enumerate()
                    {
                        entries.push(ActionEntry {
                            id: action.to_owned(),
                            label: label.to_owned(),
                            glyph,
                            shortcut: vec![],
                            destructive: false,
                            requires_confirm: false,
                            separator_before: i == 0,
                        });
                    }
                }
                entries.extend(vec![
                    ActionEntry {
                        id: "pin".to_owned(),
                        label: if pinned {
                            "ピン留めを外す"
                        } else {
                            "ピン留め"
                        }
                        .to_owned(),
                        glyph: '\u{F602}',
                        shortcut: vec!["Ctrl".to_owned(), ".".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    },
                    ActionEntry {
                        id: "delete-clip".to_owned(),
                        label: "項目を削除".to_owned(),
                        glyph: '\u{F34D}',
                        shortcut: vec!["Ctrl".to_owned(), "Del".to_owned()],
                        destructive: true,
                        requires_confirm: false,
                        separator_before: true,
                    },
                    ActionEntry {
                        id: "clipboard:clear-all".to_owned(),
                        label: "すべての項目を削除".to_owned(),
                        glyph: '\u{F34D}',
                        shortcut: vec!["Ctrl".to_owned(), "Shift".to_owned(), "Del".to_owned()],
                        destructive: true,
                        requires_confirm: true,
                        separator_before: false,
                    },
                ]);
                entries
            }
            PaletteMode::Snippets => vec![
                ActionEntry {
                    id: "paste_snippet".to_owned(),
                    label: match self.paste_target_name() {
                        Some(app) => format!("{app} に貼り付け"),
                        None => "スニペットを貼り付け".to_owned(),
                    },
                    glyph: '\u{F2D6}',
                    shortcut: vec!["↵".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                ActionEntry {
                    id: "copy-text".to_owned(),
                    label: "展開してコピー".to_owned(),
                    glyph: '\u{F32C}',
                    shortcut: vec!["Ctrl".to_owned(), "↵".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
                // C# `OpenSnippetActions`: edit a personal one, duplicate a shared one, create.
                if self.snippet_library.iter().any(|s| &s.id == id && s.shared) {
                    ActionEntry {
                        id: "snippet-duplicate".to_owned(),
                        label: "個人用に複製".to_owned(),
                        glyph: '\u{F32C}',
                        shortcut: vec![],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    }
                } else {
                    ActionEntry {
                        id: "snippet-edit".to_owned(),
                        label: "スニペットを編集".to_owned(),
                        glyph: '\u{F3DE}',
                        shortcut: vec![],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    }
                },
                ActionEntry {
                    id: "snippet-create".to_owned(),
                    label: "スニペットを作成".to_owned(),
                    glyph: '\u{F10A}',
                    shortcut: vec![],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                },
            ],
            PaletteMode::Tasks => {
                let done = self
                    .search_tasks("", true)
                    .into_iter()
                    .find(|t| &t.id == id)
                    .is_some_and(|t| t.completed);
                vec![
                    ActionEntry {
                        id: "toggle-task".to_owned(),
                        label: if done {
                            "未完了に戻す"
                        } else {
                            "済みにする"
                        }
                        .to_owned(),
                        glyph: if done { '\u{F291}' } else { '\u{F28D}' },
                        shortcut: vec!["↵".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "open-note".to_owned(),
                        label: "ノートを開く".to_owned(),
                        glyph: '\u{F56C}',
                        shortcut: vec!["Tab".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "toggle-completed-tasks".to_owned(),
                        label: "済みも見る / 済みを隠す".to_owned(),
                        glyph: '\u{ECDA}',
                        shortcut: vec!["Ctrl".to_owned(), "D".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    },
                ]
            }
            PaletteMode::FileSearch => {
                let target_path = self.resolve_target_path(id);
                let is_dir = target_path
                    .as_deref()
                    .is_some_and(|p| Path::new(p).is_dir());
                let open_label = if is_dir {
                    "フォルダを開く"
                } else {
                    "ファイルを開く"
                };
                let mut actions = vec![
                    ActionEntry {
                        id: "open".to_owned(),
                        label: open_label.to_owned(),
                        glyph: '\u{F583}',
                        shortcut: vec!["↵".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "reveal".to_owned(),
                        label: "エクスプローラーで表示".to_owned(),
                        glyph: '\u{F419}',
                        shortcut: vec!["Ctrl".to_owned(), "↵".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                ];
                if is_dir {
                    actions.push(ActionEntry {
                        id: "enter-folder".to_owned(),
                        label: "フォルダの中を見る".to_owned(),
                        glyph: '\u{F182}',
                        shortcut: vec!["Tab".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                }
                actions.extend([
                    ActionEntry {
                        id: "quicklook".to_owned(),
                        label: "大きく表示".to_owned(),
                        glyph: '\u{E5F3}',
                        shortcut: vec!["Ctrl".to_owned(), "Y".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "copy-file".to_owned(),
                        label: "ファイルをコピー".to_owned(),
                        glyph: '\u{F32C}',
                        shortcut: vec!["Ctrl".to_owned(), "C".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    },
                    ActionEntry {
                        id: "copy-path".to_owned(),
                        label: "パスをコピー".to_owned(),
                        glyph: '\u{F32C}',
                        shortcut: vec!["Ctrl".to_owned(), "Shift".to_owned(), "C".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                    ActionEntry {
                        id: "copy-name".to_owned(),
                        label: "名前をコピー".to_owned(),
                        glyph: '\u{F32C}',
                        shortcut: vec![],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    },
                ]);
                let can_forget = self.item_has_recent_use(id);
                if can_forget {
                    actions.push(ActionEntry {
                        id: "forget-recent".to_owned(),
                        label: "最近使った項目から削除".to_owned(),
                        glyph: '\u{F47F}',
                        shortcut: vec![],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    });
                }
                actions.push(ActionEntry {
                    id: "trash".to_owned(),
                    label: "ゴミ箱へ移動".to_owned(),
                    glyph: '\u{F34D}',
                    shortcut: vec!["Ctrl".to_owned(), "Del".to_owned()],
                    destructive: true,
                    requires_confirm: false,
                    separator_before: !can_forget,
                });
                actions
            }
            _ => {
                // Launcher item actions matching C# `MainWindow.Palette.OpenActions` (NO Trash in Launcher!).
                let manual = self.manual_items.get(&id.0);
                let target_path = self.resolve_target_path(id).unwrap_or_default();
                let is_dir = manual
                    .map(|m| m.kind == ItemKind::Folder)
                    .unwrap_or_else(|| Path::new(&target_path).is_dir());
                let window_command = id.0.starts_with("friday:window:")
                    || id.0 == friday_core::window_switch::COMMAND_ID;
                let kind = if id.0.starts_with("friday:window:") {
                    ItemKind::WindowCommand
                } else if id.0 == friday_core::window_switch::COMMAND_ID {
                    ItemKind::BuiltinFeature
                } else {
                    manual.map(|m| m.kind).unwrap_or(if is_dir {
                        ItemKind::Folder
                    } else if id.0.starts_with("app:") {
                        ItemKind::Application
                    } else {
                        ItemKind::File
                    })
                };
                let open_label = if window_command {
                    "Command を実行".to_owned()
                } else {
                    manual
                        .map(|m| m.primary_action_label.clone())
                        .unwrap_or_else(|| friday_core::palette::kind_open_verb(kind).to_owned())
                };
                let pinned = *self.favorites.get(&id.0).unwrap_or(&false);
                let mut actions = vec![ActionEntry {
                    id: "open".to_owned(),
                    label: open_label,
                    glyph: '\u{F583}',
                    shortcut: vec!["↵".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: false,
                }];
                if id.0.starts_with("quicklink:") {
                    actions.push(ActionEntry {
                        id: "edit-launcher-item".to_owned(),
                        label: "Quicklink を編集".to_owned(),
                        glyph: '\u{F3DE}',
                        shortcut: vec!["Ctrl".to_owned(), "E".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                } else if id.0.starts_with("cmd:") {
                    actions.push(ActionEntry {
                        id: "edit-launcher-item".to_owned(),
                        label: "Command を編集".to_owned(),
                        glyph: '\u{F3DE}',
                        shortcut: vec!["Ctrl".to_owned(), "E".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                }
                if friday_core::palette::can_reveal_kind(kind, &target_path)
                    && !target_path.is_empty()
                {
                    actions.push(ActionEntry {
                        id: "reveal".to_owned(),
                        label: "エクスプローラーで表示".to_owned(),
                        glyph: '\u{F419}',
                        shortcut: vec!["Ctrl".to_owned(), "↵".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                }
                if kind == ItemKind::Folder {
                    actions.push(ActionEntry {
                        id: "enter-folder".to_owned(),
                        label: "フォルダの中を見る".to_owned(),
                        glyph: '\u{F182}',
                        shortcut: vec!["Tab".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                }
                if !matches!(
                    kind,
                    ItemKind::BuiltinFeature | ItemKind::SystemAction | ItemKind::WindowCommand
                ) {
                    let is_win_setting = kind == ItemKind::WindowsSetting;
                    actions.push(ActionEntry {
                        id: "copy-path".to_owned(),
                        label: if is_win_setting {
                            "URI をコピー"
                        } else {
                            "パスをコピー"
                        }
                        .to_owned(),
                        glyph: '\u{F32C}',
                        shortcut: vec!["Ctrl".to_owned(), "Shift".to_owned(), "C".to_owned()],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: true,
                    });
                    actions.push(ActionEntry {
                        id: "copy-name".to_owned(),
                        label: "名前をコピー".to_owned(),
                        glyph: '\u{F32C}',
                        shortcut: vec![],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                }
                actions.push(ActionEntry {
                    id: "favorite".to_owned(),
                    label: if pinned {
                        "お気に入りから外す"
                    } else {
                        "お気に入りに追加"
                    }
                    .to_owned(),
                    glyph: if pinned { '\u{F71B}' } else { '\u{F710}' },
                    shortcut: vec!["Ctrl".to_owned(), "Shift".to_owned(), "F".to_owned()],
                    destructive: false,
                    requires_confirm: false,
                    separator_before: true,
                });
                if self.item_has_recent_use(id) {
                    actions.push(ActionEntry {
                        id: "forget-recent".to_owned(),
                        label: "最近使った項目から削除".to_owned(),
                        glyph: '\u{F47F}',
                        shortcut: vec![],
                        destructive: false,
                        requires_confirm: false,
                        separator_before: false,
                    });
                }
                actions
            }
        }
    }

    fn paste_expanded_snippet(&mut self, snippet: &SnippetEntry, text: &ItemId) -> ActionResult {
        let keyword_paste = snippet.show_confirmation
            && self.pending_keyword.is_some_and(|(hwnd, count)| {
                count > 0
                    && self
                        .last_foreground
                        .as_ref()
                        .is_some_and(|(target, _)| *target == hwnd)
            });
        let result = self.execute("paste_snippet", text, false);
        if keyword_paste && matches!(result, ActionResult::Success { .. }) {
            #[cfg(windows)]
            if let Some(raw) = &self.raw_input {
                raw.confirm_keyword(snippet.name.clone());
            }
        }
        result
    }

    fn execute(&mut self, action_id: &str, target: &ItemId, confirmed: bool) -> ActionResult {
        // Window Switcher activation (`hwnd:<num>`).
        if let Some(hwnd_str) = target.0.strip_prefix("hwnd:")
            && let Ok(hwnd) = hwnd_str.parse::<isize>()
        {
            let result = if action_id == "close-window" {
                win32::close_switcher_window(hwnd)
            } else {
                // C# `Commit` releases the DWM thumbnails first: a minimized window restored
                // while still registered can stay black.
                switcher_thumbnails::clear();
                win32::begin_switcher_activation(hwnd).inspect(|()| {
                    self.pending_window_activation = Some(hwnd);
                })
            };
            return match result {
                Ok(()) => ActionResult::Success {
                    notice: "ウィンドウを切り替えました".to_owned(),
                },
                Err(message) => ActionResult::Error { message },
            };
        }

        // Window Management snap commands (`win:*` or `friday:window:*` — all 33 commands).
        if matches!(action_id, "open" | "window-hotkey")
            && let Some(layout) = target
                .0
                .strip_prefix("win:")
                .or_else(|| target.0.strip_prefix("friday:window:"))
        {
            if !self.loaded_settings.settings.window_management_enabled {
                return ActionResult::Error {
                    message: "ウィンドウ管理が無効です".to_owned(),
                };
            }
            let from_palette = action_id != "window-hotkey";
            let target_hwnd = from_palette.then_some(self.window_management_target);
            if target_hwnd.is_some_and(|hwnd| !win32::can_manage_window(hwnd)) {
                return ActionResult::Error {
                    message: "配置できるウィンドウが見つかりません".into(),
                };
            }
            let result = win32::snap_window_with_memory(
                target_hwnd,
                layout,
                self.loaded_settings.settings.window_gap,
                self.loaded_settings.settings.window_cycle_mode.into(),
                &mut self.window_actions,
            );
            if let Err(message) = result {
                crate::log_warn!("ウィンドウ管理に失敗: {layout}: {message}");
                if !from_palette {
                    return ActionResult::Error { message };
                }
            }
            if let Some(hwnd) = target_hwnd.filter(|_| layout != "minimize") {
                let _ = win32::set_foreground(hwnd);
                self.pending_window_activation = Some(hwnd);
            }
            return ActionResult::Success {
                notice: "ウィンドウを配置しました".to_owned(),
            };
        }

        // System Actions (`sys:*`) with confirmation support.
        if let Some(sys_cmd) = target.0.strip_prefix("sys:") {
            // C# `SystemActions.RequiresConfirmation` + `MainWindow.ExecuteSystemActionAsync`:
            // only sign-out / restart / shutdown ask, titled 「{Title}しますか？」, Cancel default.
            let label = match sys_cmd {
                "signout" => Some("サインアウト"),
                "restart" => Some("再起動"),
                "shutdown" => Some("シャットダウン"),
                _ => None,
            };
            if let Some(label) = label
                && self.loaded_settings.settings.system_actions_confirm
                && !confirmed
            {
                return ActionResult::NeedsConfirmation {
                    title: format!("{label}しますか？"),
                    message: "開いているアプリの作業を保存してください。".to_owned(),
                    confirm_label: label.to_owned(),
                    destructive: true,
                };
            }
            let (can_sleep, can_hibernate) = win32::power_capabilities();
            let res = match sys_cmd {
                "lock" => win32::lock_workstation(),
                "sleep" if !can_sleep => Err("この PC ではスリープを使えません".to_owned()),
                "sleep" => win32::sleep_system(),
                "hibernate" if !can_hibernate => Err("この PC では休止状態を使えません".to_owned()),
                "hibernate" => win32::hibernate_system(),
                "signout" => win32::sign_out(),
                "restart" => win32::restart_system(),
                "shutdown" => win32::shutdown_system(),
                "recycle-bin" => win32::open_recycle_bin(),
                _ => Err("未対応の操作です".to_owned()),
            };
            // C# hides the palette with no success HUD; a failure shows the error in a HUD.
            return match res {
                Ok(()) => ActionResult::Success {
                    notice: String::new(),
                },
                Err(message) => ActionResult::Error { message },
            };
        }

        // Web search fallback (`fallback:web:<query>`).
        if let Some(q) = target.0.strip_prefix("fallback:web:") {
            let url = match format_web_search_url(
                &self.loaded_settings.settings.web_search_engine,
                Some(self.loaded_settings.settings.web_search_custom_url.as_str()),
                q,
            ) {
                Ok(url) => url,
                Err(message) => {
                    return ActionResult::Error {
                        message: message.to_owned(),
                    };
                }
            };
            let browser = self.loaded_settings.settings.browser.as_deref();
            return match win32::open_web_target(&url, browser) {
                Ok(()) => ActionResult::Success {
                    notice: "ブラウザで検索しました".to_owned(),
                },
                Err(message) => ActionResult::Error { message },
            };
        }

        // Quicklink fallback (`fallback:ql:<filled_target>`).
        if let Some(filled) = target.0.strip_prefix("fallback:ql:") {
            let result = if is_web_target(filled) {
                let browser = self.loaded_settings.settings.browser.as_deref();
                win32::open_web_target(filled, browser)
            } else {
                win32::shell_open(filled)
            };
            return match result {
                Ok(()) => ActionResult::Success {
                    notice: "Quicklink を開きました".to_owned(),
                },
                Err(message) => ActionResult::Error { message },
            };
        }

        match action_id {
            "copy-text" | "copy-snippet" | "paste" | "paste_plain" | "paste_snippet"
            | "paste-keep-open" => {
                let should_paste = matches!(
                    action_id,
                    "paste" | "paste_plain" | "paste_snippet" | "paste-keep-open"
                );
                let clipboard_error = |message| {
                    if should_paste {
                        ActionResult::Error { message }
                    } else {
                        copy_failed(message)
                    }
                };
                let paste_hwnd = self.last_foreground.as_ref().map(|(h, _)| *h);
                let paste_app = self.last_foreground.as_ref().map(|(_, n)| n.clone());
                // C# `TakePendingKeyword`: a snippet pasted into the window its keyword was typed
                // in replaces the keyword. Taken once, whichever way this action goes.
                let keyword_backspaces = match self.pending_keyword.take() {
                    Some((hwnd, count)) if Some(hwnd) == paste_hwnd => count,
                    _ => 0,
                };

                if let Some(clip) = self.clipboard.entry(target) {
                    let written = if clip.kind == ClipboardTypeFilter::Image {
                        if action_id == "paste_plain" {
                            // C# `ClipboardRules.Resolve`: an image has no plain-text form.
                            return ActionResult::Error {
                                message: "画像は書式なしでは貼り付けられません".to_owned(),
                            };
                        }
                        self.clipboard.write_image_to_system_clipboard(target)
                    } else if clip.kind == ClipboardTypeFilter::File && action_id != "paste_plain" {
                        // C# `WriteClipAsync`: the file itself (plain text pastes the path).
                        let path = clip.full_text.trim().to_owned();
                        if !Path::new(&path).exists() {
                            return ActionResult::Error {
                                message: "ファイルが移動または削除されています".to_owned(),
                            };
                        }
                        self.clipboard.write_file_to_system_clipboard(&path)
                    } else {
                        let txt = clip.full_text.clone();
                        self.clipboard.write_to_system_clipboard(&txt)
                    };
                    if let Err(message) = written {
                        return clipboard_error(message);
                    }
                    // C# `PerformClipAsync`: a used item moves to the top.
                    self.clipboard.promote(target);
                    if should_paste && paste_hwnd.is_some() {
                        if let Err(message) = win32::paste_into_window_checked(
                            paste_hwnd,
                            self.clipboard.last_write_sequence(),
                        ) {
                            return ActionResult::Error { message };
                        }
                        let notice = match paste_app {
                            Some(app) => format!("{app} に貼り付けました"),
                            None => "貼り付けました".to_owned(),
                        };
                        return ActionResult::Success { notice };
                    }
                    return ActionResult::Success {
                        notice: "コピーしました".to_owned(),
                    };
                }
                if let Some(snip) = self.snippet_library.iter().find(|s| &s.id == target) {
                    let name = snip.name.clone();
                    let expanded = self
                        .expand_snippet(target, &HashMap::new())
                        .map(|e| e.text)
                        .unwrap_or_else(|| snip.template.clone());
                    let write_res = if should_paste {
                        self.clipboard.write_private_to_system_clipboard(&expanded)
                    } else {
                        self.clipboard.write_to_system_clipboard(&expanded)
                    };
                    if let Err(message) = write_res {
                        return clipboard_error(message);
                    }
                    if should_paste && paste_hwnd.is_some() {
                        if let Err(message) = win32::paste_into_window_replacing(
                            paste_hwnd,
                            self.clipboard.last_write_sequence(),
                            keyword_backspaces,
                        ) {
                            return ActionResult::Error { message };
                        }
                        return ActionResult::Success {
                            notice: format!("スニペット「{name}」を貼り付けました"),
                        };
                    }
                    return ActionResult::Success {
                        notice: format!("スニペット「{name}」をコピーしました"),
                    };
                }
                // Also support copying/pasting raw text (e.g. expanded snippet with arguments,
                // calculator/color result, or AI answer passed via ItemId).
                let write_res = if matches!(action_id, "paste_snippet" | "copy-snippet") {
                    self.clipboard.write_private_to_system_clipboard(&target.0)
                } else if action_id == "copy-text" {
                    // A result or an answer copied from Friday stays in the history (C#
                    // `RecordOwnCopy`).
                    let record = self.loaded_settings.settings.clipboard_enabled;
                    self.clipboard.write_own_copy(&target.0, record)
                } else {
                    self.clipboard.write_to_system_clipboard(&target.0)
                };
                if let Err(message) = write_res {
                    return clipboard_error(message);
                }
                if should_paste && paste_hwnd.is_some() {
                    let backspaces = if action_id == "paste_snippet" {
                        keyword_backspaces
                    } else {
                        0
                    };
                    if let Err(message) = win32::paste_into_window_replacing(
                        paste_hwnd,
                        self.clipboard.last_write_sequence(),
                        backspaces,
                    ) {
                        return ActionResult::Error { message };
                    }
                    return ActionResult::Success {
                        notice: "貼り付けました".to_owned(),
                    };
                }
                ActionResult::Success {
                    notice: "コピーしました".to_owned(),
                }
            }
            "copy-path" | "copy_path" => {
                let Some(path) = self.resolve_target_path(target) else {
                    return ActionResult::Error {
                        message: "コピーするパスが見つかりません".to_owned(),
                    };
                };
                let is_uri = path.starts_with("ms-settings:");
                let record = self.loaded_settings.settings.clipboard_enabled;
                match self.clipboard.write_own_copy(&path, record) {
                    Ok(()) => ActionResult::Success {
                        notice: if is_uri {
                            "URI をコピーしました"
                        } else {
                            "パスをコピーしました"
                        }
                        .to_owned(),
                    },
                    Err(message) => copy_failed(message),
                }
            }
            "copy-name" | "copy_name" => {
                let Some(name) = self.resolve_target_name(target) else {
                    return ActionResult::Error {
                        message: "コピーする名前が見つかりません".to_owned(),
                    };
                };
                let record = self.loaded_settings.settings.clipboard_enabled;
                match self.clipboard.write_own_copy(&name, record) {
                    Ok(()) => ActionResult::Success {
                        notice: "名前をコピーしました".to_owned(),
                    },
                    Err(message) => copy_failed(message),
                }
            }
            "copy-file" => {
                let Some(path) = self.resolve_target_path(target) else {
                    return ActionResult::Error {
                        message: "対象パスが見つかりません".to_owned(),
                    };
                };
                let is_dir = Path::new(&path).is_dir();
                let record = self.loaded_settings.settings.clipboard_enabled;
                match self.clipboard.write_own_file_copy(&path, record) {
                    Ok(()) => ActionResult::Success {
                        notice: if is_dir {
                            "フォルダをコピーしました"
                        } else {
                            "ファイルをコピーしました"
                        }
                        .to_owned(),
                    },
                    Err(message) => copy_failed(message),
                }
            }
            "forget-recent" => match self.forget_recent(target) {
                Ok(()) => ActionResult::Success {
                    notice: "最近使った項目から削除しました".to_owned(),
                },
                Err(message) => ActionResult::Error { message },
            },
            "pin" => match self.clipboard.try_toggle_pin(target) {
                Ok(pinned) => ActionResult::Success {
                    notice: if pinned {
                        "ピン留めしました".to_owned()
                    } else {
                        "ピン留めを解除しました".to_owned()
                    },
                },
                Err(message) => ActionResult::Error { message },
            },
            "delete-clip" => match self.clipboard.try_delete_item(target) {
                Ok(()) => ActionResult::Success {
                    notice: "クリップボード履歴から削除しました".to_owned(),
                },
                Err(message) => ActionResult::Error { message },
            },
            "favorite" => {
                let fav = self.toggle_favorite_item(target);
                ActionResult::Success {
                    notice: if fav {
                        "お気に入りに追加しました".to_owned()
                    } else {
                        "お気に入りから外しました".to_owned()
                    },
                }
            }
            "toggle-task" => {
                let done = match self.toggle_task(target) {
                    Ok(done) => done,
                    Err(message) => return ActionResult::Error { message },
                };
                ActionResult::Success {
                    notice: if done {
                        "済みにしました".to_owned()
                    } else {
                        "未完了に戻しました".to_owned()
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
            "trash" => {
                let Some(path) = self.resolve_target_path(target) else {
                    return ActionResult::Error {
                        message: "対象パスが見つかりません".to_owned(),
                    };
                };
                // C# MainWindow.FileSearch.MoveToTrashAsync: no confirmation dialog (Recycle Bin is undoable),
                // and rejects non-fixed / UNC drives inside `win32::trash_file`.
                match win32::trash_file(&path) {
                    Ok(()) => {
                        self.remember_trashed(&path);
                        ActionResult::Success {
                            notice: "ゴミ箱へ移動しました".to_owned(),
                        }
                    }
                    Err(message) => ActionResult::Error { message },
                }
            }
            _ => {
                // A snippet listed in the Launcher pastes like the Snippets screen.
                if let Some(snippet_id) = target.0.strip_prefix(SNIPPET_ITEM_PREFIX) {
                    return self.execute(
                        "paste_snippet",
                        &ItemId(snippet_id.to_owned()),
                        confirmed,
                    );
                }
                // Default "open" / "launch" action.
                // Shared Commands (C# `LaunchAsync` + `CommandApprovalStore`): the first run and
                // any change to the command line ask before running.
                if target.0.starts_with("cmd:shared:")
                    && (!self.manual_items.contains_key(&target.0)
                        || !self.shared_defs.commands.iter().any(|c| c.id == target.0))
                {
                    // A stale id (the file changed or was removed) never falls through to
                    // `shell_open`, which would bypass the approval.
                    return ActionResult::Error {
                        message: "この共有 Command は見つかりません".to_owned(),
                    };
                }
                if target.0.starts_with("cmd:shared:")
                    && self.manual_items.contains_key(&target.0)
                    && let Some(command) = self
                        .shared_defs
                        .commands
                        .iter()
                        .find(|c| c.id == target.0)
                        .cloned()
                {
                    if !self.approvals.is_approved(&command) {
                        if !confirmed {
                            return ActionResult::NeedsConfirmation {
                                title: "このコマンドを実行しますか？".to_owned(),
                                message: format!(
                                    "共有定義の Command です。一度承認すると、内容が変わるまで再確認しません。\n{}",
                                    command.command_line()
                                ),
                                confirm_label: "実行".to_owned(),
                                destructive: false,
                            };
                        }
                        self.approvals.approve(&command);
                    }
                    return match win32::launch_custom_command(
                        &command.file,
                        command.args.as_deref(),
                        command.working_directory.as_deref(),
                    ) {
                        Ok(()) => ActionResult::Success {
                            notice: "コマンドを起動しました".to_owned(),
                        },
                        Err(message) => ActionResult::Error { message },
                    };
                }
                if target.0.starts_with("cmd:")
                    && self.manual_items.contains_key(&target.0)
                    && let Some(command) = self.loaded_settings.commands.iter().find(|cmd| {
                        cmd.enabled
                            && friday_core::palette::definition_catalog_id(
                                "cmd", "commands", &cmd.id, &cmd.name,
                            ) == target.0
                    })
                {
                    return match win32::launch_custom_command(
                        &command.command,
                        command.args.as_deref(),
                        command.working_directory.as_deref(),
                    ) {
                        Ok(()) => ActionResult::Success {
                            notice: "コマンドを起動しました".to_owned(),
                        },
                        Err(message) => ActionResult::Error { message },
                    };
                }
                let Some(path) = self.resolve_target_path(target) else {
                    return ActionResult::Error {
                        message: "対象が見つかりません".to_owned(),
                    };
                };
                let result = if is_web_target(&path) {
                    let browser = self.loaded_settings.settings.browser.as_deref();
                    win32::open_web_target(&path, browser)
                } else {
                    win32::shell_open(&path)
                };
                match result {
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
        self.settings_draft
            .as_ref()
            .unwrap_or(&self.loaded_settings.settings)
    }

    fn settings_mut(&mut self) -> &mut FridaySettings {
        self.settings_draft
            .get_or_insert_with(|| self.loaded_settings.settings.clone())
    }

    fn notes(&self) -> &[NoteDocument] {
        &self.notes
    }

    fn notes_mut(&mut self) -> &mut Vec<NoteDocument> {
        &mut self.notes
    }

    fn switcher_windows(&self) -> &[SwitcherWindowItem] {
        &self.switcher_windows
    }

    fn ai_turns(&self) -> &[AiTurn] {
        &self.ai_turns
    }

    fn ask_ai(&mut self, prompt: &str) {
        self.ai_runner.start_turn(
            self.loaded_settings.settings.ai_enabled,
            &self.loaded_settings.ai,
            prompt,
            &mut self.ai_turns,
        );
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

    fn toggle_task_completed(&mut self, id: &ItemId) -> Result<bool, String> {
        self.toggle_task(id)
    }
}

fn note_stamp(path: &Path) -> Option<friday_core::notes::NoteStamp> {
    friday_core::notes::NoteStamp::from_metadata(&fs::metadata(path).ok()?)
}

impl RealBackend {
    /// Releases lookup and image caches when a view hides.
    pub fn release_view_caches(&mut self) {
        // A later paste must not delete the keyword from a previous palette invocation.
        self.pending_keyword = None;
        self.preview.clear();
        self.clipboard_preview.clear();
        self.clipboard_thumbs.clear();
        self.browse.clear();
        self.content_search.clear();
        self.content_cache.clear();
        self.thumbnails.clear();
        self.icons.trim_idle();
    }
}

impl FridayBackend for RealBackend {
    #[cfg(windows)]
    fn update_status(&self) -> friday_core::models::UpdateStatus {
        self.updates.status()
    }

    #[cfg(windows)]
    fn check_for_updates(&mut self, user_initiated: bool) {
        self.updates.check(user_initiated);
    }

    #[cfg(windows)]
    fn restart_into_update(&mut self) -> Result<(), String> {
        self.updates.restart()
    }

    #[cfg(windows)]
    fn poll_update(&mut self) -> bool {
        self.updates.poll()
    }

    fn poll_background(&mut self) -> bool {
        let mut changed = self.background_dirty.swap(false, Ordering::AcqRel);
        if self.store_apps_ready.swap(false, Ordering::AcqRel) {
            self.rebuild_manual_catalog();
            changed = true;
        }
        if self.take_loaded_shared() {
            changed = true;
        }
        if self.clipboard.poll_system_clipboard(
            self.loaded_settings.settings.clipboard_enabled,
            self.loaded_settings.settings.clipboard_exclude_passwords,
            &self.loaded_settings.settings.clipboard_excluded_apps,
            &self.loaded_settings.settings.clipboard_excluded_titles,
        ) {
            self.clipboard
                .prune_excess(self.loaded_settings.settings.clipboard_max_items);
            changed = true;
        }
        if self.ai_runner.poll_updates(&mut self.ai_turns) {
            changed = true;
        }
        changed
    }

    fn take_settings_reloaded(&mut self) -> bool {
        self.reload_settings_if_changed()
    }

    fn poll_icons_ready(&mut self) -> bool {
        // Both flags are taken: `|` does not short-circuit.
        self.icons.take_dirty() | self.clipboard_thumbs.take_dirty()
    }

    fn resolve_clipboard_thumbnail(&self, id: &ItemId, target_px: u32) -> Option<IconBitmap> {
        self.clipboard_thumbs.resolve(id, target_px, || {
            let entry = self.clipboard.entry(id)?;
            (entry.kind == ClipboardTypeFilter::Image && !entry.file_missing)
                .then(|| (self.clipboard.db_path().to_path_buf(), entry.full_text))
        })
    }

    fn resolve_icon(
        &self,
        kind: ItemKind,
        target_path: &str,
        target_px: u32,
    ) -> Option<IconBitmap> {
        self.icons.resolve(kind, target_path, target_px)
    }

    fn notify_settings_changed(&mut self) -> Result<(), String> {
        let snapshot = self
            .settings_draft
            .take()
            .unwrap_or_else(|| self.loaded_settings.settings.clone());
        let notes_were_enabled = self.loaded_settings.settings.notes_enabled;
        self.loaded_settings
            .save(&self.paths, &snapshot)
            .map_err(|error| format!("設定を保存できません: {error}"))?;
        let root = notes_dir(&self.paths, &snapshot.notes_folder);
        if root != self.notes_root || snapshot.notes_enabled != notes_were_enabled {
            self.replace_notes_root(root);
        }
        let shared_changed = self.reload_shared_if_changed();
        if snapshot.notes_enabled != notes_were_enabled
            || shared_changed
            || app_prefs(&self.loaded_settings) != self.built_app_prefs
            || snippets_in_launcher(&self.loaded_settings) != self.built_snippets_in_launcher
        {
            self.rebuild_manual_catalog();
        }
        self.apply_settings()
    }

    fn notify_note_saved(&mut self, index: usize) -> Result<(), String> {
        if let Some(note) = self.notes.get_mut(index) {
            save_note(&self.notes_root, note)
                .map_err(|e| format!("ノートの保存に失敗しました: {e}"))?;
            self.tasks = extract_tasks(&self.notes);
        }
        Ok(())
    }

    fn refresh_notes(&mut self) -> Result<(), String> {
        fs::create_dir_all(&self.notes_root)
            .map_err(|e| format!("ノートのフォルダを作れません: {e}"))?;
        self.notes = storage::read_notes(&self.notes_root)
            .map_err(|e| format!("ノートのフォルダを読めません: {e}"))?;
        self.tasks = extract_tasks(&self.notes);
        Ok(())
    }

    fn save_note_edit(
        &mut self,
        id: &str,
        original: &str,
        stamp: Option<friday_core::notes::NoteStamp>,
        body: &str,
    ) -> Result<(String, Option<String>), String> {
        let path = storage::note_path(&self.notes_root, id)?;
        let title = path
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or("無題");
        let current_stamp = note_stamp(path);
        let disk = storage::read_note(path);
        let aside = match &disk {
            Ok(disk) => disk != original || stamp.is_some_and(|stamp| Some(stamp) != current_stamp),
            Err(error) if error.kind() == std::io::ErrorKind::InvalidData => true,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => false,
            Err(error) => return Err(format!("保存できませんでした: {error}")),
        };
        let saved = if aside {
            let aside = friday_core::notes::aside_title(title);
            storage::claim_note(&self.notes_root, &aside, None, |p| {
                storage::write_new_note(p, body)
            })
        } else {
            paths::write_atomic(path, body.as_bytes()).map(|()| path.to_owned())
        }
        .map_err(|e| format!("保存できませんでした: {e}"))?;
        let saved_title = saved
            .file_stem()
            .and_then(|stem| stem.to_str())
            .unwrap_or(title);
        let saved_id = saved.to_string_lossy().into_owned();
        self.notes.retain(|n| n.id != id && n.id != saved_id);
        if aside {
            let (body, read_error) = match disk {
                Ok(body) => (body, None),
                Err(error) => (String::new(), Some(storage::note_read_error(title, &error))),
            };
            self.notes.insert(
                0,
                NoteDocument {
                    id: id.to_owned(),
                    title: title.to_owned(),
                    body,
                    updated_label: "たった今".into(),
                    read_error,
                    stamp: current_stamp,
                },
            );
        }
        self.notes.insert(
            0,
            NoteDocument {
                id: saved_id.clone(),
                title: saved_title.to_owned(),
                body: body.to_owned(),
                updated_label: "たった今".into(),
                read_error: None,
                stamp: note_stamp(&saved),
            },
        );
        self.tasks
            .retain(|task| task.note_id != id && task.note_id != saved_id);
        self.tasks
            .splice(..0, extract_tasks(&self.notes[..if aside { 2 } else { 1 }]));
        let notice = aside.then(|| format!(
            "「{title}」はほかで書き換えられていたため、上書きせずに「{saved_title}」として保存しました。"
        ));
        Ok((saved_id, notice))
    }

    fn create_note(&mut self) -> Result<String, String> {
        self.refresh_notes()?;
        if let Some(note) = self.notes.iter().find(|n| {
            n.read_error.is_none()
                && friday_core::note_title::is_unnamed_note_title(&n.title)
                && n.body.trim().is_empty()
        }) {
            return Ok(note.id.clone());
        }
        let path = storage::claim_note(
            &self.notes_root,
            friday_core::note_title::UNTITLED,
            None,
            |p| storage::write_new_note(p, ""),
        )
        .map_err(|e| format!("ノートを作れません: {e}"))?;
        let id = path.to_string_lossy().into_owned();
        self.notes.insert(
            0,
            NoteDocument {
                id: id.clone(),
                title: path
                    .file_stem()
                    .unwrap_or_default()
                    .to_string_lossy()
                    .into_owned(),
                body: String::new(),
                updated_label: "たった今".into(),
                read_error: None,
                stamp: note_stamp(&path),
            },
        );
        Ok(id)
    }

    fn rename_note(&mut self, id: &str, title: &str) -> Result<String, String> {
        let source = storage::note_path(&self.notes_root, id)?;
        let title = friday_core::notes::validate_title(title)?;
        if source
            .file_name()
            .is_some_and(|name| name == format!("{title}.md").as_str())
        {
            return Ok(id.to_owned());
        }
        let path = storage::claim_note(&self.notes_root, title, Some(source), |p| {
            win32::rename_note_file(source, p)
        })
        .map_err(|e| format!("名前を変えられません: {e}"))?;
        let renamed = path.to_string_lossy().into_owned();
        if let Some(note) = self.notes.iter_mut().find(|note| note.id == id) {
            note.id.clone_from(&renamed);
            note.title = path
                .file_stem()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
        }
        self.tasks = extract_tasks(&self.notes);
        Ok(renamed)
    }

    fn add_note_task(&mut self, content: &str) -> Result<String, String> {
        if !self.loaded_settings.settings.notes_enabled {
            return Err("ノートが無効です。".into());
        }
        if content.trim().is_empty() {
            return Err("足すタスクの内容がありません。".into());
        }
        let title =
            friday_core::notes::validate_title(&self.loaded_settings.settings.notes_task_inbox)?;
        fs::create_dir_all(&self.notes_root)
            .map_err(|e| format!("ノートのフォルダを作れません: {e}"))?;
        let path = self.notes_root.join(format!("{title}.md"));
        let stamp = note_stamp(&path);
        let (path, body) = match storage::read_note(&path) {
            Ok(body) => (path, body),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => (
                storage::claim_note(&self.notes_root, title, None, |path| {
                    storage::write_new_note(path, "")
                })
                .map_err(|e| format!("ノートを作れません: {e}"))?,
                String::new(),
            ),
            Err(error) => return Err(storage::note_read_error(title, &error)),
        };
        let new_body = friday_core::note_editing::append_task(&body, content, self.local_today());
        let (saved, _) = self.save_note_edit(&path.to_string_lossy(), &body, stamp, &new_body)?;
        Ok(Path::new(&saved)
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned())
    }

    fn trash_note(&mut self, id: &str) -> Result<(), String> {
        let path = storage::note_path(&self.notes_root, id)?;
        match fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => win32::trash_note_file(id)?,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Err("ごみ箱へ移せませんでした。".into()),
        }
        self.notes.retain(|n| n.id != id);
        self.tasks = extract_tasks(&self.notes);
        Ok(())
    }

    fn fallback_destinations(&self) -> Vec<(String, String)> {
        friday_core::palette::order_and_filter_fallbacks(
            self.fallback_candidates(""),
            &self.loaded_settings.settings.fallbacks_order,
            &[],
        )
        .into_iter()
        .map(|e| (e.id, e.title))
        .collect()
    }

    fn shared_definitions_loading(&self) -> bool {
        self.shared_loading
    }

    fn shared_definitions_status(&self) -> (usize, usize, Vec<String>) {
        (
            self.shared_defs.commands.len(),
            self.shared_defs.snippets.len(),
            self.shared_defs.warnings.clone(),
        )
    }

    fn reload_shared_definitions(&mut self) {
        self.start_shared_load(shared_key(&self.loaded_settings));
        self.rebuild_manual_catalog();
    }

    fn application_rows(&self) -> Vec<(String, String)> {
        // The Apps page asks on every rebuild; the sorted list only changes with the catalog.
        if let Some(rows) = self
            .app_rows_cache
            .lock()
            .ok()
            .and_then(|rows| rows.clone())
        {
            return rows;
        }
        let store = self.store_apps.lock().ok().and_then(|apps| apps.clone());
        let mut rows: Vec<(String, String)> =
            listed_apps(&self.shortcut_apps, store.as_deref().unwrap_or_default())
                .into_iter()
                .map(|app| (app.id, app.name))
                .collect();
        rows.sort_by(|a, b| {
            a.1.to_lowercase()
                .cmp(&b.1.to_lowercase())
                .then_with(|| a.0.cmp(&b.0))
        });
        if let Ok(mut cache) = self.app_rows_cache.lock() {
            *cache = Some(rows.clone());
        }
        rows
    }

    fn reload_applications(&mut self) {
        if !self.background_index {
            return;
        }
        self.shortcut_apps = discover_start_menu_apps();
        if let Some(wake) = self.wake.clone() {
            self.spawn_store_scan(wake);
        }
        self.rebuild_manual_catalog();
    }

    fn registered_browsers(&self) -> Vec<(String, String)> {
        // The settings page asks on every rebuild; the registry is read once per run.
        static BROWSERS: std::sync::OnceLock<Vec<(String, String)>> = std::sync::OnceLock::new();
        BROWSERS.get_or_init(win32::registered_browsers).clone()
    }

    fn refresh_switcher_windows(&mut self) {
        self.switcher_windows = win32::to_switcher_items(&win32::enumerate_windows());
    }

    fn clear_switcher_windows(&mut self) {
        self.switcher_windows = Vec::new();
    }

    fn take_window_activation(&mut self) -> Option<isize> {
        self.pending_window_activation.take()
    }

    fn resolve_window_thumbnail(
        &self,
        window_id: &str,
        max_width: u32,
        max_height: u32,
    ) -> Option<IconBitmap> {
        self.thumbnails.resolve(window_id, max_width, max_height)
    }

    fn poll_thumbnails_ready(&mut self) -> bool {
        self.thumbnails.poll_ready()
    }

    fn poll_preview_ready(&mut self) -> bool {
        self.preview_dirty.swap(false, Ordering::AcqRel)
    }

    fn poll_keyword_prompt(&mut self) -> Option<ItemId> {
        #[cfg(windows)]
        {
            let prompt = self.raw_input.as_ref()?.take_keyword_prompt()?;
            let settings = &self.loaded_settings.settings;
            if !settings.snippets_enabled || !settings.snippets_global_expand {
                return None;
            }
            let snippet = self
                .snippet_library
                .iter()
                .find(|s| s.id.0 == prompt.snippet_id && s.enabled)?;
            self.pending_keyword = Some((prompt.target, prompt.delete_count));
            Some(snippet.id.clone())
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    fn take_keyword_confirmation(&mut self) -> Option<String> {
        #[cfg(windows)]
        {
            self.raw_input.as_ref()?.take_keyword_confirmation()
        }
        #[cfg(not(windows))]
        {
            None
        }
    }

    fn reset_palette_positions(&mut self) -> Result<String, String> {
        self.clear_palette_positions()
            .map_err(|error| format!("パレットの位置をリセットできません: {error}"))?;
        Ok("パレットの位置を既定（画面中央上部）に戻しました".to_owned())
    }

    fn folder_exists(&self, path: &str) -> bool {
        Path::new(path).is_dir()
    }

    fn release_idle_caches(&mut self) {
        self.release_view_caches();
        self.clipboard.release_idle_caches();
        self.opened_backup = None;
        // A background index reader or writer must not stall the UI thread on hide.
        if let Ok(mut index) = self.index.try_write() {
            index.trim_idle();
        }
    }

    fn local_today(&self) -> friday_core::note_editing::Date {
        let now = win32::local_date_time();
        friday_core::note_editing::Date::new(now.year, u32::from(now.month), u32::from(now.day))
            .unwrap_or_else(|| friday_core::note_editing::Date::from_unix_days(0))
    }

    fn index_status_hint(&self) -> Option<String> {
        #[cfg(windows)]
        if let Some(warning) = &self.raw_input_warning {
            return Some(warning.clone());
        }
        if !self.index_ready.load(Ordering::Acquire) {
            Some("インデックスを読み込み中…".to_owned())
        } else if self.index_scanning.load(Ordering::Acquire) {
            Some("インデックスを再走査中…".to_owned())
        } else {
            None
        }
    }

    fn record_launch(&mut self, id: &ItemId, query: &str) {
        // Destructive power/session actions must never climb via usage learning
        // (design inspired by LingCore/WinShun, MIT License).
        if is_non_learning_system_action(&id.0) {
            return;
        }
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
        let mut next = self.loaded_settings.clone();
        next.registered_folders.push(RegisteredFolder {
            path: trimmed.to_owned(),
            max_depth: 6,
        });
        let snapshot = next.settings.clone();
        next.save(&self.paths, &snapshot)
            .map_err(|error| error.to_string())?;
        self.loaded_settings = next;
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
        let mut next = self.loaded_settings.clone();
        let removed = next.registered_folders.remove(position);
        let snapshot = next.settings.clone();
        next.save(&self.paths, &snapshot)
            .map_err(|error| error.to_string())?;
        self.loaded_settings = next;
        self.registered_folders_changed(Some(&removed.path))?;
        Ok(format!("「{}」を検索フォルダから削除しました", path.trim()))
    }

    fn set_registered_folder_depth(
        &mut self,
        path: &str,
        max_depth: usize,
    ) -> Result<String, String> {
        let max_depth = max_depth.clamp(1, 20);
        let mut next = self.loaded_settings.clone();
        let Some(folder) = next
            .registered_folders
            .iter_mut()
            .find(|f| f.path.eq_ignore_ascii_case(path.trim()))
        else {
            return Err("対象のフォルダが見つかりません".to_owned());
        };
        folder.max_depth = max_depth;
        let snapshot = next.settings.clone();
        next.save(&self.paths, &snapshot)
            .map_err(|error| error.to_string())?;
        self.loaded_settings = next;
        self.registered_folders_changed(None)?;
        Ok(format!(
            "「{}」を {max_depth} 階層まで検索します",
            path.trim()
        ))
    }

    fn ai_providers(&self) -> Vec<AiProviderSummary> {
        self.loaded_settings.ai.summaries()
    }

    fn set_ai_provider_enabled(&mut self, provider_id: &str, enabled: bool) {
        let mut settings = self.loaded_settings.clone();
        settings.ai.set_enabled(provider_id, enabled);
        if enabled && settings.settings.ai_default_provider.is_empty() {
            settings.settings.ai_default_provider = provider_id.to_ascii_lowercase();
        }
        self.persist_ai_settings(settings);
    }

    fn set_ai_default_provider(&mut self, provider_id: &str) {
        let mut settings = self.loaded_settings.clone();
        settings.settings.ai_default_provider = provider_id.trim().to_ascii_lowercase();
        self.persist_ai_settings(settings);
    }

    fn take_settings_notice(&mut self) -> Option<(String, bool)> {
        self.settings_notice.take()
    }

    fn ai_model_choices(&self) -> Vec<AiModelChoice> {
        let listed = self
            .ai_models
            .listed
            .lock()
            .map(|m| m.clone())
            .unwrap_or_default();
        self.loaded_settings
            .ai
            .model_choices(&self.loaded_settings.settings.ai_default_provider, &listed)
    }

    fn set_ai_model_choice(&mut self, provider_id: &str, model: &str) {
        let provider = provider_id.trim().to_ascii_lowercase();
        let mut settings = self.loaded_settings.clone();
        settings.settings.ai_default_provider = provider.clone();
        if !provider.is_empty() {
            settings.ai.set_model(&provider, model);
            // C# `AiModelChoices.SetHidden`: the chosen model is never hidden.
            settings.ai.set_model_hidden(&provider, model, false);
        }
        self.persist_ai_settings(settings);
    }

    fn ai_provider_detail(&self, provider_id: &str) -> Option<AiProviderDetail> {
        let ai = &self.loaded_settings.ai;
        let location = ai.location(provider_id)?;
        let models = if ai::MODEL_PROVIDERS.contains(&provider_id) {
            self.ai_models
                .listed
                .lock()
                .ok()
                .and_then(|m| m.get(provider_id).cloned())
                .unwrap_or_default()
                .into_iter()
                .map(|m| {
                    let visible = ai.model_visible(provider_id, &m);
                    (m, visible)
                })
                .collect()
        } else {
            Vec::new()
        };
        Some(AiProviderDetail {
            id: provider_id.to_owned(),
            location_label: Some(
                if provider_id == "ollama" {
                    "接続先"
                } else {
                    "実行ファイル"
                }
                .to_owned(),
            ),
            location: location.to_owned(),
            models,
        })
    }

    fn set_ai_provider_location(&mut self, provider_id: &str, value: &str) -> Result<(), String> {
        let mut settings = self.loaded_settings.clone();
        settings.ai.set_location(provider_id, value)?;
        let endpoint_changed =
            settings.ai.ollama_endpoint != self.loaded_settings.ai.ollama_endpoint;
        self.persist_ai_settings(settings);
        if endpoint_changed {
            self.refresh_ai_models();
        }
        Ok(())
    }

    fn set_ai_model_hidden(&mut self, provider_id: &str, model: &str, hidden: bool) {
        let mut settings = self.loaded_settings.clone();
        settings.ai.set_model_hidden(provider_id, model, hidden);
        self.persist_ai_settings(settings);
    }

    fn refresh_ai_models(&mut self) {
        let ai = &self.loaded_settings.ai;
        if !ai.ollama_enabled {
            return;
        }
        if self.ai_models.fetching.swap(true, Ordering::AcqRel) {
            return;
        }
        let cache = Arc::clone(&self.ai_models);
        let endpoint = ai.ollama_endpoint.clone();
        let wake = self.wake.clone();
        let spawned = thread::Builder::new()
            .name("friday-ai-models".to_owned())
            .spawn(move || {
                // A failed read keeps the last list (C# keeps the previous status on failure).
                if let Ok(models) = ai::fetch_ollama_models(&endpoint)
                    && let Ok(mut listed) = cache.listed.lock()
                {
                    listed.insert("ollama".to_owned(), models);
                }
                cache.fetching.store(false, Ordering::Release);
                cache.revision.fetch_add(1, Ordering::AcqRel);
                if let Some(wake) = wake {
                    wake();
                }
            });
        if spawned.is_err() {
            self.ai_models.fetching.store(false, Ordering::Release);
        }
    }

    fn ai_models_revision(&self) -> u64 {
        self.ai_models.revision.load(Ordering::Acquire)
    }

    fn stop_ai(&mut self) {
        self.ai_runner.stop(&mut self.ai_turns);
    }

    fn ask_ai_with_provider(&mut self, provider: Option<&str>, prompt: &str) {
        let mut cfg = self.loaded_settings.ai.clone();
        if let Some(p) = provider.filter(|p| !p.trim().is_empty()) {
            cfg.default_provider = p.trim().to_ascii_lowercase();
        }
        self.ai_runner.start_turn(
            self.loaded_settings.settings.ai_enabled,
            &cfg,
            prompt,
            &mut self.ai_turns,
        );
    }

    fn clear_ai_conversation(&mut self) {
        self.ai_runner.clear(&mut self.ai_turns);
    }

    fn forget_recent(&mut self, id: &ItemId) -> Result<(), String> {
        if let Ok(mut idx) = self.index.write() {
            idx.forget_use(&id.0);
        }
        self.persist_usage_and_learning();
        Ok(())
    }

    fn open_log_file(&self) -> Result<String, String> {
        let log_path = self.paths.local.join("friday.log");
        if log_path.exists() {
            win32::shell_open(&log_path.to_string_lossy())?;
            Ok("ログを開きました".to_owned())
        } else {
            let _ = fs::create_dir_all(&self.paths.local);
            win32::shell_open(&self.paths.local.to_string_lossy())?;
            Ok("ログフォルダを開きました".to_owned())
        }
    }

    #[cfg(windows)]
    fn can_uninstall(&self) -> bool {
        setup::can_uninstall()
    }

    #[cfg(windows)]
    fn uninstall(&mut self, remove_data: bool) -> Result<(), String> {
        setup::begin_uninstall(
            remove_data,
            vec![self.paths.roaming.clone(), self.paths.local.clone()],
        )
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
        let removed = self.clipboard.try_clear_unpinned()?;
        Ok(format!("ピン留め以外の履歴 {removed} 件を削除しました"))
    }

    fn backup_suggested_name(&self) -> String {
        backup::suggested_file_name(chrono::Local::now())
    }

    fn export_backup(
        &mut self,
        path: &str,
        categories: &[BackupCategory],
    ) -> Result<String, String> {
        if categories.is_empty() {
            return Err("書き出すものを 1 つ以上選んでください。".into());
        }
        let (usage, learning) = self.usage_snapshot();
        backup::export(&self.paths, Path::new(path), categories, &usage, &learning)
    }

    fn open_backup(&mut self, path: &str) -> Result<BackupOpened, String> {
        let path = PathBuf::from(path.trim().trim_matches('"'));
        let contents = backup::read_file(&path)?;
        let opened = backup::opened(&path, &contents);
        if opened.categories.is_empty() {
            self.opened_backup = None;
            return Err("このファイルには読み込めるものがありません。".into());
        }
        self.opened_backup = Some((path, contents));
        Ok(opened)
    }

    fn preview_backup(&self, categories: &[BackupCategory]) -> Vec<BackupPreviewSection> {
        let Some((_, contents)) = &self.opened_backup else {
            return Vec::new();
        };
        let current = backup::load_current(&self.paths);
        backup::describe(&backup::plan(contents, categories, &current))
    }

    fn import_backup(
        &mut self,
        categories: &[BackupCategory],
    ) -> Result<Vec<BackupResultLine>, String> {
        let Some((_, contents)) = &self.opened_backup else {
            return Err("読み込むファイルがありません。".into());
        };
        if categories.is_empty() {
            return Err("読み込むものを 1 つ以上選んでください。".into());
        }
        let (usage, learning) = self.usage_snapshot();
        let outcome = backup::import(&self.paths, contents, categories, &usage, &learning)?;
        self.opened_backup = None;
        if outcome.snippets_changed {
            self.snippets = load_snippets(&self.paths);
            self.refresh_snippet_library();
            if !outcome.settings_written && snippets_in_launcher(&self.loaded_settings) {
                self.rebuild_manual_catalog();
            }
        }
        if outcome.settings_written {
            // The watcher will see this write too; the reload then finds nothing new.
            self.adopt_settings(LoadedSettings::load(&self.paths))?;
        } else if outcome.snippets_changed {
            self.sync_raw_input();
        }
        if outcome.notes_changed && self.loaded_settings.settings.notes_enabled {
            let _ = self.refresh_notes();
        }
        Ok(outcome.lines)
    }

    fn close_backup(&mut self) {
        self.opened_backup = None;
    }

    fn quicklinks(&self) -> Vec<QuicklinkEntry> {
        self.loaded_settings
            .quicklinks
            .iter()
            .map(|entry| QuicklinkEntry {
                id: entry.id.clone(),
                name: entry.name.clone(),
                link: entry.path.clone(),
                enabled: entry.enabled,
            })
            .collect()
    }

    fn save_quicklink(&mut self, entry: QuicklinkEntry) -> Result<(), String> {
        let name = entry.name.trim();
        let path = entry.link.trim();
        if name.is_empty() || path.is_empty() {
            return Err("名前とリンクを入力してください".to_owned());
        }
        let id = definition_edit_id(entry.id);
        self.change_definition(
            "quicklinks",
            &id,
            Some(serde_json::json!({
                "id": id, "name": name, "path": path, "enabled": entry.enabled,
            })),
        )
    }

    fn delete_quicklink(&mut self, id: &str) -> Result<(), String> {
        self.change_definition("quicklinks", id, None)
    }

    fn custom_commands(&self) -> Vec<CustomCommandEntry> {
        self.loaded_settings
            .commands
            .iter()
            .map(|entry| CustomCommandEntry {
                id: entry.id.clone(),
                name: entry.name.clone(),
                file: entry.command.clone(),
                args: entry.args.clone().unwrap_or_default(),
                working_directory: entry.working_directory.clone().unwrap_or_default(),
                enabled: entry.enabled,
            })
            .collect()
    }

    fn save_custom_command(&mut self, entry: CustomCommandEntry) -> Result<(), String> {
        let name = entry.name.trim();
        let file = entry.file.trim();
        if name.is_empty() || file.is_empty() {
            return Err("名前と起動するファイルを入力してください".to_owned());
        }
        let id = definition_edit_id(entry.id);
        self.change_definition(
            "commands",
            &id,
            Some(serde_json::json!({
                "id": id, "name": name, "file": file, "args": entry.args,
                "workingDirectory": entry.working_directory.trim(), "enabled": entry.enabled,
            })),
        )
    }

    fn delete_custom_command(&mut self, id: &str) -> Result<(), String> {
        self.change_definition("commands", id, None)
    }

    fn all_snippets(&self) -> Vec<SnippetEntry> {
        self.snippets.clone()
    }

    fn save_snippet(&mut self, mut entry: SnippetEntry) -> Result<(), String> {
        entry.name = entry.name.trim().to_owned();
        if entry.name.is_empty() {
            return Err("スニペットの名前を入力してください".to_owned());
        }
        entry.id.0 = definition_edit_id(entry.id.0);
        entry.keyword = entry
            .keyword
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        entry.arguments = parse_placeholders(&entry.template);
        let mut entries = self.snippets.clone();
        if let Some(original) = entries.iter_mut().find(|original| original.id == entry.id) {
            *original = entry;
        } else {
            entries.push(entry);
        }
        self.update_snippets(entries)
    }

    fn delete_snippet(&mut self, id: &str) -> Result<(), String> {
        let mut entries = self.snippets.clone();
        let index = entries
            .iter()
            .position(|entry| entry.id.0 == id)
            .ok_or_else(|| "スニペットが見つかりません".to_owned())?;
        entries.remove(index);
        self.update_snippets(entries)
    }

    fn set_snippet_enabled(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        let mut entries = self.snippets.clone();
        let entry = entries
            .iter_mut()
            .find(|entry| entry.id.0 == id)
            .ok_or_else(|| "スニペットが見つかりません".to_owned())?;
        entry.enabled = enabled;
        self.update_snippets(entries)
    }

    fn remember_foreground_window(&mut self) {
        self.window_management_target = win32::window_management_target();
        if let Some(fg) = win32::foreground_window() {
            self.last_foreground = Some(fg);
        }
    }

    fn paste_target_name(&self) -> Option<String> {
        self.last_foreground.as_ref().map(|(_, name)| name.clone())
    }

    fn capture_selection_for_snippets(&mut self) {
        self.selection_prefetch = None;
        if !self.loaded_settings.settings.snippets_enabled || !self.has_selection_snippets {
            return;
        }
        // Not Friday's own windows (Notes): their provider answers on this thread.
        let Some(hwnd) = self
            .last_foreground
            .as_ref()
            .map(|(hwnd, _)| *hwnd)
            .filter(|hwnd| win32::window_process_id(*hwnd) != Some(std::process::id()))
        else {
            return;
        };
        self.selection_prefetch = selection::Prefetch::start(hwnd);
        if let Some(read) = &self.selection_prefetch {
            read.head_start(selection::SHOW_HEAD_START);
        }
    }

    fn paste_target_matches(&self, hwnd: isize, pid: u32) -> bool {
        self.last_foreground
            .as_ref()
            .is_some_and(|(h, _)| *h == hwnd)
            && win32::window_process_id(hwnd) == Some(pid)
    }

    fn expand_snippet(
        &self,
        id: &ItemId,
        values: &HashMap<String, String>,
    ) -> Option<friday_core::template::SnippetExpansion> {
        let snip = self.snippet_library.iter().find(|s| &s.id == id)?;
        let lib: Vec<_> = self.snippet_library.iter().map(snippet_ref).collect();
        let target = snippet_ref(snip);
        let ctx = friday_core::template::SnippetContext {
            clipboard_history: if friday_core::template::snippet_uses_clipboard(&target, &lib) {
                clipboard::snippet_clipboard_texts(
                    self.clipboard.db_path(),
                    self.loaded_settings.settings.clipboard_enabled,
                )
            } else {
                Vec::new()
            },
            // Read when the palette opened (C# `SnippetSelection.ReadAsync`), waited for once.
            selection: if friday_core::template::snippet_uses_selection(&target, &lib) {
                self.selection_prefetch
                    .as_ref()
                    .map(|read| read.text(selection::SNIPPET_TIMEOUT))
                    .unwrap_or_default()
            } else {
                String::new()
            },
            now: win32::local_date_time(),
            locale: "ja-JP".to_owned(),
            fixed_uuid: None,
        };
        Some(friday_core::template::snippet_expand(
            &target, &lib, &ctx, values,
        ))
    }

    fn open_notes_folder(&self) -> Result<String, String> {
        let _ = fs::create_dir_all(&self.notes_root);
        win32::shell_open(&self.notes_root.to_string_lossy())?;
        Ok(format!(
            "ノートフォルダを開きました ({})",
            self.notes_root.display()
        ))
    }

    fn notes_folder_label(&self) -> String {
        self.notes_root.display().to_string()
    }
}

// ---------- Helpers ----------

fn run_indexed_content_search(
    index: &Arc<RwLock<Index>>,
    cache: &ContentCache,
    key: &ContentSearchKey,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Vec<friday_search::ranking::Hit> {
    let candidate_query = friday_core::file_search::compose(&key.query, key.filter);
    let parsed = friday_search::query::parse(&candidate_query);
    if cancelled() || parsed.text.trim().is_empty() {
        return Vec::new();
    }
    let candidates = match index.read() {
        Ok(idx) => idx.content_candidates(&parsed, &key.folder_scope),
        Err(_) => return Vec::new(),
    };
    content_search_cached(
        candidates.iter(),
        &parsed.text,
        friday_core::file_search::RESULT_LIMIT,
        cancelled,
        cache,
    )
}

#[cfg(windows)]
fn raw_input_warning(error: &std::io::Error) -> String {
    format!("Raw Input を更新できませんでした: {error}")
}

fn matches_file_type_filter(hit: &friday_search::ranking::Hit, filter: FileTypeFilter) -> bool {
    friday_core::file_search::matches_entry(&hit.name, hit.kind == CoreItemKind::Folder, "", filter)
}

#[cfg(test)]
fn starts_with_folder(path: &str, scope: &str) -> bool {
    friday_search::index::within(path, scope.trim_end_matches(['\\', '/']))
}

/// Case-insensitive path key with `\` separators and no trailing separator.
fn trashed_key(path: &str) -> String {
    path.replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn snippet_ref(entry: &SnippetEntry) -> friday_core::template::SnippetRef {
    friday_core::template::SnippetRef {
        id: entry.id.0.clone(),
        name: entry.name.clone(),
        text: entry.template.clone(),
        keyword: entry.keyword.clone(),
        enabled: entry.enabled,
        show_confirmation: entry.show_confirmation,
        is_shared: entry.shared,
    }
}

fn definition_edit_id(id: String) -> String {
    if id.trim().is_empty() {
        static SEQUENCE: AtomicUsize = AtomicUsize::new(0);
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        format!("friday-{}-{}-{sequence}", std::process::id(), now_unix())
    } else {
        id
    }
}

fn copy_failed(error: String) -> ActionResult {
    crate::log_warn!("クリップボードへ書けません: {error}");
    ActionResult::Error {
        message: "コピーできませんでした".to_owned(),
    }
}

fn format_web_search_url(
    engine: &str,
    custom: Option<&str>,
    query: &str,
) -> Result<String, &'static str> {
    let encoded = url_encode(query);
    Ok(match engine.to_ascii_lowercase().as_str() {
        "bing" => format!("https://www.bing.com/search?q={encoded}"),
        "duckduckgo" | "ddg" => format!("https://duckduckgo.com/?q={encoded}"),
        "yahoo" | "yahoojapan" => format!("https://search.yahoo.co.jp/search?p={encoded}"),
        "custom" => {
            let template = custom
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .ok_or("検索エンジンの URL が設定されていません")?;
            let scheme = template.split_once("://").map(|(scheme, _)| scheme);
            if !scheme
                .is_some_and(|s| s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https"))
            {
                return Err("検索エンジンの URL は http:// か https:// で始めてください");
            }
            if !friday_core::template::quicklink_has_arguments(template) {
                return Err("検索エンジンの URL に {query} または {argument} がありません");
            }
            let args = friday_core::template::quicklink_arguments(template);
            let filled =
                if let Some(arg) = args.iter().find(|arg| arg.name.eq_ignore_ascii_case("q")) {
                    friday_core::template::quicklink_try_fill(
                        template,
                        &HashMap::from([(arg.name.clone(), query.to_owned())]),
                    )
                } else {
                    friday_core::template::quicklink_fill_first(template, query)
                };
            filled.map_err(|_| "検索エンジンの URL に必須の引数が不足しています")?
        }
        _ => format!("https://www.google.com/search?q={encoded}"),
    })
}

fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() * 2);
    for b in input.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// Title ranges the query's words hit, for highlighting (C# `MatchHighlight.Ranges`): every
/// folded match of each word (width, kana and case folded, up to 32), else the word's letters in
/// order (word starts first, like an abbreviation `vsc`), merged. UTF-8 byte ranges of `title`.
fn compute_match_ranges(title: &str, query: &str) -> Vec<MatchRange> {
    use friday_search::text::{find_all, fold_unit};

    const MAX_PER_TOKEN: usize = 32;
    if title.is_empty() {
        return Vec::new();
    }
    let units: Vec<u16> = title.encode_utf16().collect();
    let mut folded: Option<Vec<u16>> = None;
    let mut found: Vec<(usize, usize)> = Vec::new();
    // Operator words (`ext:`, `!x`) filter results; they are not in the title.
    for token in query
        .split_whitespace()
        .filter(|t| !t.contains(':') && !t.starts_with('!'))
    {
        let token: Vec<u16> = token.encode_utf16().collect();
        let exact = find_all(&units, &token, MAX_PER_TOKEN);
        if !exact.is_empty() {
            found.extend(exact.into_iter().map(|(s, l)| (s as usize, l as usize)));
            continue;
        }
        let title_folded =
            folded.get_or_insert_with(|| units.iter().map(|u| fold_unit(*u)).collect());
        let token_folded: Vec<u16> = token.iter().map(|u| fold_unit(*u)).collect();
        if let Some(positions) = pick_in_order(title_folded, &token_folded, true)
            .or_else(|| pick_in_order(title_folded, &token_folded, false))
        {
            found.extend(positions.into_iter().map(|p| (p, 1)));
        }
    }
    found.sort_unstable();
    let mut merged: Vec<(usize, usize)> = Vec::new();
    for (start, len) in found {
        match merged.last_mut() {
            Some(last) if start <= last.0 + last.1 => {
                last.1 = last.1.max(start + len - last.0);
            }
            _ => merged.push((start, len)),
        }
    }
    // UTF-16 offsets → UTF-8 byte offsets on character boundaries.
    let mut byte_at = Vec::with_capacity(units.len() + 1);
    for (byte, ch) in title.char_indices() {
        byte_at.push(byte);
        if ch.len_utf16() == 2 {
            byte_at.push(byte);
        }
    }
    byte_at.push(title.len());
    let end_byte = |unit: usize| {
        let unit = unit.min(units.len());
        // A range ending inside a surrogate pair covers the whole character.
        if unit < units.len() && unit > 0 && byte_at[unit] == byte_at[unit - 1] {
            title[byte_at[unit]..]
                .chars()
                .next()
                .map_or(title.len(), |c| byte_at[unit] + c.len_utf8())
        } else {
            byte_at[unit]
        }
    };
    merged
        .into_iter()
        .map(|(start, len)| MatchRange {
            start: byte_at[start.min(units.len())],
            end: end_byte(start + len),
        })
        .filter(|r| r.start < r.end)
        .collect()
}

/// C# `MatchHighlight.Pick`: positions of `token`'s units in `title`, left to right; with
/// `word_starts_only` each must start a word (no letter or digit before it).
fn pick_in_order(title: &[u16], token: &[u16], word_starts_only: bool) -> Option<Vec<usize>> {
    let is_word = |u: u16| char::from_u32(u32::from(u)).is_some_and(char::is_alphanumeric);
    let mut positions = Vec::with_capacity(token.len());
    let mut from = 0;
    for &c in token {
        let mut at = title[from.min(title.len())..]
            .iter()
            .position(|&u| u == c)
            .map(|i| i + from);
        while word_starts_only && let Some(i) = at.filter(|&i| i > 0 && is_word(title[i - 1])) {
            at = title[i + 1..]
                .iter()
                .position(|&u| u == c)
                .map(|j| j + i + 1);
        }
        let at = at?;
        positions.push(at);
        from = at + 1;
    }
    Some(positions)
}

impl RealBackend {
    /// Usage and learning as the search engine holds them now (newer than the files on disk).
    fn usage_snapshot(&self) -> (Vec<UsageRecord>, Vec<LearningRecord>) {
        self.index.read().map_or_else(
            |_| (load_usage(&self.paths), load_learning(&self.paths)),
            |idx| (idx.export_usage(), idx.export_learning().to_vec()),
        )
    }

    /// Makes `loaded` the current settings and applies what depends on them (notes folder,
    /// manual catalog, registered folders). Shared by backup import and the external-edit reload.
    fn adopt_settings(&mut self, loaded: LoadedSettings) -> Result<(), String> {
        self.settings_draft = None;
        let previous = std::mem::replace(&mut self.loaded_settings, loaded);
        let root = notes_dir(&self.paths, &self.loaded_settings.settings.notes_folder);
        if root != self.notes_root
            || previous.settings.notes_enabled != self.loaded_settings.settings.notes_enabled
        {
            self.replace_notes_root(root);
        }
        self.reload_shared_if_changed();
        self.rebuild_manual_catalog();
        if self.background_index
            && previous
                .registered_folders
                .iter()
                .map(|f| (&f.path, f.max_depth))
                .ne(self
                    .loaded_settings
                    .registered_folders
                    .iter()
                    .map(|f| (&f.path, f.max_depth)))
        {
            self.registered_folders_changed(None)?;
        }
        self.apply_settings()
    }

    /// Reads `settings.json` again after `settings_watch` saw it change (S-01, C#
    /// `OnSettingsFileChanged`). Returns `true` when the settings in memory changed.
    ///
    /// - Friday's own atomic save also notifies; the file then parses to the settings already in
    ///   memory and nothing happens.
    /// - A file that does not parse (a half-typed edit) keeps the current settings and stops
    ///   Friday from writing over it until it parses again.
    pub fn reload_settings_if_changed(&mut self) -> bool {
        if !self.settings_file_changed.swap(false, Ordering::AcqRel) {
            return false;
        }
        let path = self.paths.settings_json();
        let Ok(text) = fs::read_to_string(&path) else {
            // Missing or still being written: the next notification looks again.
            return false;
        };
        let loaded = LoadedSettings::from_disk_text(&path, &text);
        if loaded.parse_failed {
            self.loaded_settings.parse_failed = true;
            return false;
        }
        if loaded.raw == self.loaded_settings.raw && !self.loaded_settings.parse_failed {
            return false;
        }
        if let Err(error) = self.adopt_settings(loaded) {
            crate::log_warn!("Friday: 外部で変わった設定を反映できません: {error}");
        }
        true
    }
}

fn is_non_learning_system_action(id: &str) -> bool {
    matches!(
        id,
        "sys:shutdown" | "sys:restart" | "sys:sleep" | "sys:hibernate" | "sys:signout"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn definition_crud_persists_legacy_ids_and_updates_the_catalog() {
        let root = temp_root("definition-crud");
        let paths = FridayPaths::from_root(&root);
        write_atomic(&paths.settings_json(), br#"{
            "quicklinks":[{"name":"First","path":"https://one.test"},{"name":"Second","path":"https://two.test","alias":"second","extra":7}],
            "commands":[{"name":"Editor","file":"editor.exe"}],
            "unknown":{"keep":true}
        }"#).unwrap();
        let mut backend = RealBackend::start_in(paths.clone(), false);
        let links = backend.quicklinks();
        backend.delete_quicklink(&links[0].id).unwrap();
        let mut second = links[1].clone();
        second.enabled = false;
        backend.save_quicklink(second.clone()).unwrap();
        assert_eq!(backend.quicklinks(), [second.clone()]);
        assert!(
            !backend
                .manual_items
                .values()
                .any(|item| item.title == "Second")
        );
        let settings = read_json(paths.settings_json());
        assert_eq!(settings["quicklinks"][0]["extra"], 7);
        assert_eq!(settings["quicklinks"][0]["alias"], "second");
        assert_eq!(settings["unknown"]["keep"], true);
        second.enabled = true;
        backend.save_quicklink(second).unwrap();
        assert!(
            backend
                .manual_items
                .values()
                .any(|item| item.title == "Second")
        );

        let command = backend.custom_commands().remove(0);
        let missing = root.join("missing-work-dir").to_string_lossy().into_owned();
        backend
            .save_custom_command(CustomCommandEntry {
                working_directory: missing.clone(),
                ..command.clone()
            })
            .unwrap();
        assert!(matches!(
            backend.execute("open", &ItemId("cmd:0:Editor".to_owned()), false),
            ActionResult::Error { message } if message.contains(&missing)
        ));
        backend.delete_custom_command(&command.id).unwrap();
        assert!(backend.custom_commands().is_empty());

        let id = ItemId("snippet-test".to_owned());
        backend
            .save_snippet(SnippetEntry {
                id: id.clone(),
                name: "Hello".to_owned(),
                keyword: Some(" hello ".to_owned()),
                template: "World".to_owned(),
                shared: false,
                enabled: true,
                show_confirmation: false,
                arguments: Vec::new(),
            })
            .unwrap();
        backend.set_snippet_enabled(&id.0, false).unwrap();
        assert!(!load_snippets(&paths)[0].enabled);
        assert_eq!(load_snippets(&paths)[0].keyword.as_deref(), Some("hello"));
        backend.delete_snippet(&id.0).unwrap();
        assert!(load_snippets(&paths).is_empty());
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn backend_settings_reports_corruption_and_roundtrips_new_keys() {
        use friday_core::settings::WindowCycleMode;
        let root = temp_root("new-settings");
        let paths = FridayPaths::from_root(&root);
        write_atomic(&paths.settings_json(), b"{broken").unwrap();
        let mut backend = RealBackend::start_in(paths.clone(), false);
        assert!(backend.notify_settings_changed().is_err());
        assert_eq!(fs::read(paths.settings_json()).unwrap(), b"{broken");
        drop(backend);
        write_atomic(&paths.settings_json(), br#"{
            "notes":{"keep":17}, "snippets":{"keep":true}, "windowManagement":{"cycle":"off","extra":true}
        }"#).unwrap();
        let mut backend = RealBackend::start_in(paths.clone(), false);
        assert!(!backend.settings().snippets_global_expand);
        let settings = backend.settings_mut();
        settings.tasks_hotkey = "Ctrl+F9".to_owned();
        settings.ai_hotkey = "Ctrl+F10".to_owned();
        settings.window_cycle_mode = WindowCycleMode::Displays;
        settings.snippets_global_expand = true;
        settings.clipboard_default_action = ClipboardAction::PastePlainText;
        backend.notify_settings_changed().unwrap();
        let reloaded = LoadedSettings::load(&paths);
        assert_eq!(reloaded.settings.tasks_hotkey, "Ctrl+F9");
        assert_eq!(reloaded.settings.ai_hotkey, "Ctrl+F10");
        assert_eq!(
            reloaded.settings.window_cycle_mode,
            WindowCycleMode::Displays
        );
        assert!(reloaded.settings.snippets_global_expand);
        assert_eq!(
            reloaded.settings.clipboard_default_action,
            ClipboardAction::PastePlainText
        );
        assert_eq!(reloaded.raw["clipboard"]["defaultAction"], "PastePlainText");
        assert_eq!(reloaded.raw["windowManagement"]["cycleMode"], "displays");
        assert_eq!(reloaded.raw["windowManagement"]["extra"], true);
        assert_eq!(reloaded.raw["notes"]["keep"], 17);
        fs::remove_file(paths.settings_json()).unwrap();
        fs::create_dir(paths.settings_json()).unwrap();
        assert!(backend.notify_settings_changed().is_err());
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn favoriting_window_commands_does_not_execute_placement() {
        let root = temp_root("window-command-favorite");
        let mut backend = RealBackend::start_in(FridayPaths::from_root(&root), false);
        let target = ItemId::from("friday:window:left-half");
        assert!(!backend.settings().window_management_enabled);
        assert!(matches!(
            backend.execute("favorite", &target, false),
            ActionResult::Success { .. }
        ));
        assert_eq!(backend.favorites.get(&target.0), Some(&true));
        assert!(
            backend
                .actions_for(PaletteMode::Launcher, &target)
                .iter()
                .all(|action| action.id != "copy-path")
        );
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn imports_backups_adding_only_what_is_missing_and_rejects_bad_files() {
        let root = temp_root("backup-import");
        let paths = FridayPaths::from_root(&root);
        write_atomic(&paths.settings_json(), b"{}").unwrap();
        let mut backend = RealBackend::start_in(paths.clone(), false);
        let all = BackupCategory::ALL.to_vec();
        let native = root.join("source.fridaybackup");
        write_atomic(
            &native,
            br#"{
            "format":1, "settings":{"theme":"Light","unknown":{"keep":7}},
            "quicklinks":[{"name":"Local","path":"https://local.test"}],
            "snippets":[{"id":"from-backup","name":"Greeting","text":"Hello"}]
        }"#,
        )
        .unwrap();
        let opened = backend.open_backup(native.to_str().unwrap()).unwrap();
        assert_eq!(opened.categories.len(), 3);
        assert!(!backend.preview_backup(&all).is_empty());
        let lines = backend.import_backup(&all).unwrap();
        assert!(lines.iter().all(|l| !l.failed), "{lines:?}");
        assert_eq!(
            backend.settings().theme,
            friday_core::settings::ThemeMode::Light
        );
        assert_eq!(backend.snippets[0].id.0, "from-backup");
        assert!(
            backend
                .manual_items
                .values()
                .any(|item| item.title == "Local")
        );
        assert!(
            backend.import_backup(&all).is_err(),
            "a file is imported once"
        );

        let bundle = root.join("friday-backup.json");
        write_atomic(&bundle, br#"{"format":2}"#).unwrap();
        assert!(backend.open_backup(bundle.to_str().unwrap()).is_err());
        write_atomic(&bundle, b"not json").unwrap();
        assert!(backend.open_backup(bundle.to_str().unwrap()).is_err());

        // Friday (Rust) v0.2.2 bundles still read; nothing is replaced.
        write_atomic(
            &bundle,
            br#"{
            "format":"friday-backup-v1", "settings":{"theme":"Dark","quicklinks":[]},
            "snippets":{"snippets":[]}
        }"#,
        )
        .unwrap();
        backend.open_backup(bundle.to_str().unwrap()).unwrap();
        backend.import_backup(&all).unwrap();
        assert_eq!(backend.snippets.len(), 1, "existing snippet kept");
        assert_eq!(backend.quicklinks().len(), 1, "existing Quicklink kept");
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn idle_release_clears_browse_and_preview_results_and_starts_with_no_lookup_workers() {
        let root = temp_root("idle-backend");
        let paths = FridayPaths::from_root(&root);
        fs::create_dir_all(&root).unwrap();
        let file = root.join("lookup.txt");
        fs::write(&file, "lookup").unwrap();
        let mut backend = RealBackend::start_inner(paths, false, Some(Arc::new(|| {})));
        assert!(backend.switcher_windows().is_empty());
        assert!(!backend.browse.is_requested());
        assert!(!backend.preview.is_requested());
        assert!(!backend.clipboard_preview.is_requested());

        let path = format!("{}/", root.display());
        let id = ItemId(format!("file:{}", file.display()));
        backend.search_files(1, &path, FileTypeFilter::All, None);
        backend.preview_file(&id, None);
        assert!(backend.browse.is_requested());
        assert!(backend.preview.is_requested());
        backend.release_idle_caches();
        assert!(!backend.browse.is_requested());
        assert!(!backend.preview.is_requested());
        assert!(!backend.clipboard_preview.is_requested());
        assert!(!backend.poll_thumbnails_ready());
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn loads_friday_snippet_wrapper_and_legacy_array() {
        let root = temp_root("snippets-formats");
        let paths = FridayPaths::from_root(&root);
        let snippet = r#"[{"id":"original","name":"挨拶","text":"こんにちは","keyword":"hello","enabled":false}]"#;
        for data in [
            format!("\u{FEFF}{{\"snippets\":{snippet}}}"),
            snippet.to_owned(),
        ] {
            write_atomic(&paths.snippets_json(), data.as_bytes()).unwrap();
            let snippets = load_snippets(&paths);
            assert_eq!(snippets.len(), 1);
            assert_eq!(snippets[0].id.0, "original");
            assert_eq!(snippets[0].name, "挨拶");
            assert_eq!(snippets[0].template, "こんにちは");
            assert_eq!(snippets[0].keyword.as_deref(), Some("hello"));
            assert!(!snippets[0].enabled);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn normalizes_each_snippet_and_preserves_metadata_when_saving() {
        let root = temp_root("snippets-normalize");
        let paths = FridayPaths::from_root(&root);
        write_atomic(
            &paths.snippets_json(),
            br#"{"snippets":[
                {"name":"Given","text":"first","futureKey":1},
                null,
                {"id":"name:Given#2","text":null},
                {"id":"name:Given","name":"  Kept  ","futureKey":2},
                {"id":"invalid","name":42},
                [],
                {"id":"   ","name":"   ","enabled":false},
                {"id":"NAME:Given","name":"Last","template":"legacy"}
            ]}"#,
        )
        .unwrap();

        let snippets = load_snippets(&paths);
        let rows: Vec<_> = snippets
            .iter()
            .map(|s| (s.id.0.as_str(), s.name.as_str(), s.template.as_str()))
            .collect();
        assert_eq!(
            rows,
            [
                ("name:Given", "Given", "first"),
                ("name:Given#2", "無題", ""),
                ("name:Given#3", "  Kept  ", ""),
                ("name:無題", "無題", ""),
                ("NAME:Given", "Last", "legacy"),
            ]
        );
        assert!(!snippets[3].enabled);
        save_snippets(&paths, &snippets).unwrap();
        let saved = read_json(paths.snippets_json());
        assert_eq!(saved["snippets"][0]["futureKey"], 1);
        assert_eq!(saved["snippets"][2]["futureKey"], 2);
        assert_eq!(saved["snippets"][5]["id"], "invalid");
        assert_eq!(load_snippets(&paths), snippets);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn snippet_confirmation_round_trips_and_preserves_unknown_keys() {
        let root = temp_root("snippet-confirmation");
        let paths = FridayPaths::from_root(&root);
        write_atomic(
            &paths.snippets_json(),
            br#"{"snippets":[
                {"id":"on","name":"On","text":"one","showConfirmation":true,"futureKey":42},
                {"id":"default","name":"Default","text":"two"}
            ],"futureFileKey":"keep"}"#,
        )
        .unwrap();
        let mut snippets = load_snippets(&paths);
        assert!(snippets[0].show_confirmation);
        assert!(!snippets[1].show_confirmation);
        snippets[0].show_confirmation = false;
        snippets[1].show_confirmation = true;
        save_snippets(&paths, &snippets).unwrap();

        let saved = read_json(paths.snippets_json());
        assert_eq!(saved["snippets"][0]["showConfirmation"], false);
        assert_eq!(saved["snippets"][1]["showConfirmation"], true);
        assert_eq!(saved["snippets"][0]["futureKey"], 42);
        assert_eq!(saved["futureFileKey"], "keep");
        assert_eq!(load_snippets(&paths), snippets);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn loads_friday_command_file_arguments_and_working_directory() {
        let root = temp_root("friday-commands");
        let paths = FridayPaths::from_root(&root);
        let settings = serde_json::json!({"commands": [
            {"name":"Editor", "alias":"edit", "file":r"C:\Program Files\Editor.exe", "args":r#"--open "my file.txt""#, "workingDirectory":r"C:\Work"},
            {"name":"Legacy command", "command":"legacy.exe"},
            {"name":"Legacy path", "path":"legacy-path.exe"}
        ]});
        write_atomic(
            &paths.settings_json(),
            &serde_json::to_vec(&settings).unwrap(),
        )
        .unwrap();
        let backend = RealBackend::start_in(paths, false);
        let commands = &backend.loaded_settings.commands;
        assert_eq!(commands.len(), 3);
        let canonical = &commands[0];
        assert_eq!(canonical.command, r"C:\Program Files\Editor.exe");
        assert_eq!(canonical.args.as_deref(), Some(r#"--open "my file.txt""#));
        assert_eq!(canonical.working_directory.as_deref(), Some(r"C:\Work"));
        assert_eq!(commands[1].command, "legacy.exe");
        assert_eq!(commands[2].command, "legacy-path.exe");
        let item = &backend.manual_items["cmd:0:Editor"];
        assert_eq!(item.target_path, canonical.command);
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn external_settings_edits_reload_and_own_saves_do_not() {
        // S-01: C# `OnSettingsFileChanged` applies hand edits live; Friday must not overwrite
        // them with its in-memory copy on the next save.
        let root = temp_root("settings-external-edit");
        let paths = FridayPaths::from_root(&root);
        let mut backend = RealBackend::start_in(paths.clone(), false);
        assert!(!backend.reload_settings_if_changed(), "no notification yet");

        write_atomic(
            &paths.settings_json(),
            br#"{"theme":"light","maxResults":7}"#,
        )
        .unwrap();
        backend.settings_file_changed.store(true, Ordering::Release);
        assert!(backend.reload_settings_if_changed());
        assert_eq!(
            backend.settings().theme,
            friday_core::settings::ThemeMode::Light
        );

        // Friday's own save notifies too, but the file matches what is in memory.
        backend.settings_mut().palette_hotkey = "Alt+Q".into();
        backend.notify_settings_changed().unwrap();
        backend.settings_file_changed.store(true, Ordering::Release);
        assert!(!backend.reload_settings_if_changed());
        let saved = fs::read_to_string(paths.settings_json()).unwrap();
        assert!(
            saved.to_lowercase().contains("\"light\""),
            "external edit kept: {saved}"
        );
        assert!(saved.contains("maxResults"), "unknown keys kept: {saved}");

        // A half-typed edit keeps the settings and blocks overwriting until it parses again.
        write_atomic(&paths.settings_json(), b"{\"theme\":").unwrap();
        backend.settings_file_changed.store(true, Ordering::Release);
        assert!(!backend.reload_settings_if_changed());
        assert_eq!(
            backend.settings().theme,
            friday_core::settings::ThemeMode::Light
        );
        assert!(backend.notify_settings_changed().is_err());
        assert_eq!(fs::read(paths.settings_json()).unwrap(), b"{\"theme\":");
        write_atomic(&paths.settings_json(), br#"{"theme":"dark"}"#).unwrap();
        backend.settings_file_changed.store(true, Ordering::Release);
        assert!(backend.reload_settings_if_changed());
        assert_eq!(
            backend.settings().theme,
            friday_core::settings::ThemeMode::Dark
        );
        assert!(backend.notify_settings_changed().is_ok());
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_settings_save_and_invalid_external_edit_keep_committed_settings() {
        let root = temp_root("settings-save-failure");
        let paths = FridayPaths::from_root(&root);
        let mut backend = RealBackend::start_in(paths.clone(), false);
        let original_notes = backend.settings().notes_enabled;
        let path = paths.settings_json();
        fs::remove_file(&path).unwrap();
        fs::create_dir(&path).unwrap();

        backend.settings_mut().notes_enabled = !original_notes;
        assert_eq!(
            backend.loaded_settings.settings.notes_enabled,
            original_notes
        );
        assert!(backend.notify_settings_changed().is_err());
        assert_eq!(backend.settings().notes_enabled, original_notes);

        fs::remove_dir(&path).unwrap();
        write_atomic(&path, br#"{"notes":{"enabled":[]}}"#).unwrap();
        backend.settings_file_changed.store(true, Ordering::Release);
        assert!(!backend.reload_settings_if_changed());
        assert_eq!(backend.settings().notes_enabled, original_notes);
        assert!(backend.loaded_settings.parse_failed);
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn malformed_settings_refuse_to_overwrite_original_bytes() {
        let root = temp_root("corrupt-settings");
        let paths = FridayPaths::from_root(&root);
        for corrupt in [b"{\"theme\":".as_slice(), b"[]", b"\xff"] {
            write_atomic(&paths.settings_json(), corrupt).unwrap();
            let mut loaded = LoadedSettings::load(&paths);
            assert!(loaded.parse_failed);
            let error = loaded.save(&paths, &FridaySettings::default()).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::InvalidData);
            assert_eq!(fs::read(paths.settings_json()).unwrap(), corrupt);
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn password_manager_exclusion_defaults_to_enabled_and_honors_explicit_setting() {
        let root = temp_root("clipboard-password-settings");
        let paths = FridayPaths::from_root(&root);
        assert!(
            LoadedSettings::load(&paths)
                .settings
                .clipboard_exclude_passwords
        );
        write_atomic(
            &paths.settings_json(),
            br#"{"clipboard":{"excludePasswords":false}}"#,
        )
        .unwrap();
        assert!(
            !LoadedSettings::load(&paths)
                .settings
                .clipboard_exclude_passwords
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn windows_folder_scope_checks_boundaries_without_utf8_slicing() {
        assert!(!starts_with_folder(r"C:\日\report.txt", r"C:\a"));
        assert!(!starts_with_folder(r"C:\ab\report.txt", r"C:\a"));
        assert!(starts_with_folder(r"c:\A\日\report.txt", "C:/a/"));
        assert!(starts_with_folder(r"C:\日\report.txt", r"C:\日"));
    }

    #[test]
    fn folder_exists_checks_the_filesystem_and_palette_reset_removes_local_data() {
        let root = temp_root("folder-exists-and-palette-reset");
        let paths = FridayPaths::from_root(&root);
        let mut backend = RealBackend::start_in(paths.clone(), false);
        let file = root.join("plain.txt");
        fs::write(&file, "").unwrap();
        assert!(backend.folder_exists(root.to_str().unwrap()));
        assert!(!backend.folder_exists(file.to_str().unwrap()));
        assert!(!backend.folder_exists(root.join("missing").to_str().unwrap()));

        backend
            .save_palette_positions(&BTreeMap::from([(
                "display1".to_owned(),
                PalettePosition {
                    x: 10.0,
                    y: 20.0,
                    centered: false,
                },
            )]))
            .unwrap();
        assert!(backend.load_palette_positions().contains_key("DISPLAY1"));
        assert!(backend.reset_palette_positions().is_ok());
        assert!(backend.load_palette_positions().is_empty());
        assert!(!paths.palette_positions_path().exists());
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn folder_drilldown_browses_unindexed_children_and_respects_query_and_type() {
        let root = temp_root("unindexed-folder-scope");
        let folder = root.join("Desktop folder");
        let child = folder.join("Pictures");
        fs::create_dir_all(&child).unwrap();
        fs::write(child.join("Nested.txt"), "").unwrap();
        fs::write(folder.join("Annual report.txt"), "Unique budget line").unwrap();
        fs::write(folder.join("Annual photo.png"), "").unwrap();
        let backend = RealBackend::start_in(FridayPaths::from_root(&root), false);
        backend
            .index
            .write()
            .unwrap()
            .replace_all(vec![SearchCoreItem::at_path(
                CoreItemKind::Folder,
                folder.to_str().unwrap().to_owned(),
            )]);
        let scope = folder.to_str();
        let page = backend.search_files(1, "", FileTypeFilter::All, scope);
        assert_eq!(page.total_count, 3);
        assert!(
            page.items
                .iter()
                .all(|item| Path::new(&item.target_path).parent() == Some(folder.as_path()))
        );
        let page = backend.search_files(2, "report", FileTypeFilter::Document, scope);
        assert_eq!(page.total_count, 1);
        assert_eq!(page.items[0].title, "Annual report.txt");
        let page = backend.search_files(3, "annual", FileTypeFilter::Image, scope);
        assert_eq!(page.total_count, 1);
        assert_eq!(page.items[0].title, "Annual photo.png");
        let page = backend.search_files(4, "", FileTypeFilter::Folder, scope);
        assert_eq!(page.total_count, 1);
        assert_eq!(page.items[0].target_path, child.to_str().unwrap());
        let page = backend.search_files(5, "content:budget", FileTypeFilter::Document, scope);
        assert_eq!(page.status, SearchStatus::EmptyNoResults);
        assert_eq!(
            page.status_notice.as_deref(),
            Some(friday_core::file_search::CONTENT_EMPTY_MESSAGE)
        );
        let page = backend.search_files(6, "missing", FileTypeFilter::All, scope);
        assert_eq!(page.status, SearchStatus::EmptyNoResults);
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn folder_drilldown_reads_direct_children_in_natural_order_and_keeps_boundaries() {
        let root = temp_root("indexed-folder-scope");
        let folder = root.join("Folder");
        let sub = folder.join("sub");
        let sibling = root.join("Folder other");
        let empty = root.join("Empty");
        fs::create_dir(&folder).unwrap();
        fs::create_dir(&sub).unwrap();
        fs::create_dir(&sibling).unwrap();
        fs::create_dir(&empty).unwrap();
        let file2 = folder.join("item2.txt");
        let file10 = folder.join("item10.txt");
        let deep = sub.join("deep.txt");
        let outside = sibling.join("Outside report.txt");
        for file in [&file2, &file10, &deep, &outside] {
            fs::write(file, "").unwrap();
        }
        let backend = RealBackend::start_in(FridayPaths::from_root(&root), false);
        backend.index.write().unwrap().replace_all(
            [&file2, &deep, &outside]
                .into_iter()
                .map(|file| {
                    SearchCoreItem::at_path(CoreItemKind::File, file.to_str().unwrap().to_owned())
                })
                .collect(),
        );
        // C# Friday ADR-0019 §9: direct children from disk (folders first, natural order);
        // nested grandchildren (`sub\deep.txt`) and sibling folders (`Folder other`) never leak in.
        let page = backend.search_files(1, "", FileTypeFilter::All, folder.to_str());
        let names: Vec<&str> = page.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(names, ["sub", "item2.txt", "item10.txt"]);

        let page = backend.search_files(2, "item", FileTypeFilter::Document, folder.to_str());
        let names: Vec<&str> = page.items.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(names, ["item2.txt", "item10.txt"]);

        let page = backend.search_files(
            3,
            outside.to_str().unwrap(),
            FileTypeFilter::All,
            folder.to_str(),
        );
        assert!(page.items.is_empty());

        // Empty folder and unreadable/missing folder produce exact C# Friday messages.
        let page = backend.search_files(4, "", FileTypeFilter::All, empty.to_str());
        assert_eq!(page.status, SearchStatus::EmptyNoResults);
        assert_eq!(page.status_notice.as_deref(), Some("このフォルダは空です"));

        let missing = root.join("DoesNotExist");
        let page = backend.search_files(5, "", FileTypeFilter::All, missing.to_str());
        assert_eq!(page.status, SearchStatus::EmptyNoResults);
        assert_eq!(
            page.status_notice.as_deref(),
            Some("このフォルダを開けません")
        );

        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unindexed_folder_drilldown_wakes_async_host_and_reuses_completed_listing() {
        use std::sync::mpsc;
        use std::time::Duration;

        let root = temp_root("unindexed-folder-wake");
        let folder = root.join("Folder");
        fs::create_dir(&folder).unwrap();
        let file = folder.join("Report.txt");
        fs::write(&file, "").unwrap();
        let (wake, events) = mpsc::channel();
        let mut backend = RealBackend::start_inner(
            FridayPaths::from_root(&root),
            false,
            Some(Arc::new(move || wake.send(()).unwrap())),
        );
        let page = backend.search_files(1, "report", FileTypeFilter::All, folder.to_str());
        assert!(page.items.is_empty());
        events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(backend.poll_background());
        let page = backend.search_files(2, "report", FileTypeFilter::All, folder.to_str());
        assert_eq!(page.total_count, 1);
        assert_eq!(page.items[0].target_path, file.to_str().unwrap());
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn yahoo_japan_and_custom_web_fallbacks_encode_the_query() {
        assert_eq!(
            format_web_search_url("YahooJapan", None, "猫 & 犬").unwrap(),
            "https://search.yahoo.co.jp/search?p=%E7%8C%AB%20%26%20%E7%8A%AC"
        );
        let root = temp_root("web-search-custom");
        let paths = FridayPaths::from_root(&root);
        write_atomic(&paths.settings_json(), br#"{"webSearch":{"engine":"Custom","customUrl":"https://example.test/{query}?q={argument}"}}"#).unwrap();
        let backend = RealBackend::start_in(paths, false);
        let web = backend.build_fallbacks("日本 & Rust").remove(0);
        assert_eq!(web.kind, ItemKind::WebFallback);
        assert_eq!(
            web.target_path,
            "https://example.test/%E6%97%A5%E6%9C%AC%20%26%20Rust?q=%E6%97%A5%E6%9C%AC%20%26%20Rust"
        );
        let template = r#"https://example.test/{argument name="site" default="docs"}?q={argument name="q" default="Friday"}"#;
        assert_eq!(
            format_web_search_url("Custom", Some(template), "猫 & 犬").unwrap(),
            "https://example.test/docs?q=%E7%8C%AB%20%26%20%E7%8A%AC"
        );
        assert_eq!(
            format_web_search_url("Custom", Some(template), "").unwrap(),
            "https://example.test/docs?q=Friday"
        );
        for bad in [
            None,
            Some("file://{query}"),
            Some("https://example.test/static"),
        ] {
            assert!(format_web_search_url("Custom", bad, "query").is_err());
        }
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn invalid_custom_web_search_still_offers_a_fallback_and_reports_execution_error() {
        let root = temp_root("web-search-invalid");
        let paths = FridayPaths::from_root(&root);
        write_atomic(
            &paths.settings_json(),
            br#"{"webSearch":{"engine":"Custom"}}"#,
        )
        .unwrap();
        let mut backend = RealBackend::start_in(paths, false);
        let web = backend
            .build_fallbacks("query")
            .into_iter()
            .find(|item| item.kind == ItemKind::WebFallback)
            .unwrap();
        assert!(matches!(
            backend.execute("open", &web.id, false),
            ActionResult::Error { message } if message == "検索エンジンの URL が設定されていません"
        ));
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn new_notes_use_unique_paths_and_keep_them_on_later_saves() {
        let root = temp_root("new-note-collision");
        let dir = FridayPaths::from_root(&root).default_notes_dir();
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("Meeting.md"), "original").unwrap();
        let mut note = NoteDocument {
            id: "note:new-2".to_owned(),
            title: "Meeting".to_owned(),
            body: "second".to_owned(),
            updated_label: String::new(),
            read_error: None,
            stamp: None,
        };
        save_note(&dir, &mut note).unwrap();
        assert_eq!(Path::new(&note.id), dir.join("Meeting 2.md"));
        note.body = "updated".to_owned();
        save_note(&dir, &mut note).unwrap();
        assert_eq!(
            fs::read_to_string(dir.join("Meeting.md")).unwrap(),
            "original"
        );
        assert_eq!(fs::read_to_string(&note.id).unwrap(), "updated");
        assert_eq!(fs::read_dir(dir).unwrap().count(), 2);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn notes_round_trip_winui_files_and_keeps_external_edits() {
        let root = temp_root("notes-winui");
        let paths = FridayPaths::from_root(&root);
        let dir = paths.default_notes_dir();
        fs::create_dir_all(&dir).unwrap();
        let original = dir.join("無題.md");
        fs::write(&original, "\u{feff}# 予定\r\n本文\r末尾").unwrap();
        fs::write(dir.join(".隠し.md"), "hidden").unwrap();
        fs::write(dir.join("壊れた.md"), [0xff]).unwrap();
        let mut backend = RealBackend::start_in(paths, false);
        backend.refresh_notes().unwrap();
        assert_eq!(backend.notes().len(), 2);
        let unreadable = backend
            .notes()
            .iter()
            .find(|n| n.title == "壊れた")
            .unwrap();
        assert_eq!(
            unreadable.read_error.as_deref(),
            Some("「壊れた」は UTF-8 ではないため開けません。")
        );
        let note = backend.notes().iter().find(|n| n.title == "無題").unwrap();
        assert_eq!(note.body, "# 予定\n本文\n末尾");
        assert_eq!(note.display_title(), "予定");
        let (id, stamp) = (note.id.clone(), note.stamp);
        // The normalized text is unchanged, but the C# file stamp detects the BOM and CRLF edit.
        fs::write(&original, "# 予定\n本文\n末尾").unwrap();
        let (saved, notice) = backend
            .save_note_edit(&id, "# 予定\n本文\n末尾", stamp, "アプリ編集")
            .unwrap();
        assert!(notice.unwrap().contains("上書きせずに"));
        assert_eq!(fs::read_to_string(&original).unwrap(), "# 予定\n本文\n末尾");
        assert_eq!(fs::read_to_string(&saved).unwrap(), "アプリ編集");
        assert_eq!(fs::read(dir.join("壊れた.md")).unwrap(), [0xff]);

        let empty = backend.create_note().unwrap();
        assert!(empty.ends_with("無題 2.md"));
        assert_eq!(backend.create_note().unwrap(), empty);
        assert!(backend.rename_note(&empty, "CON").is_err());
        let renamed = backend.rename_note(&empty, " 無題.md ").unwrap();
        assert!(renamed.ends_with("無題 2.md"));
        let renamed = backend.rename_note(&renamed, "計画").unwrap();
        assert!(renamed.ends_with("計画.md"));
        assert!(!Path::new(&empty).exists());
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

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
    fn direct_folder_path_lists_the_folder_itself_before_its_contents() {
        let root = temp_root("direct-path-self");
        let folder = root.join("通常業務");
        fs::create_dir_all(folder.join("Nested")).unwrap();
        fs::create_dir(folder.join("Empty")).unwrap();
        fs::write(folder.join("memo.txt"), "").unwrap();
        let backend = RealBackend::start_in(FridayPaths::from_root(&root), false);
        let titles = |page: &SearchPage| -> Vec<String> {
            page.items.iter().map(|item| item.title.clone()).collect()
        };

        let query = folder.display().to_string();
        for page in [
            backend.search_launcher(1, &query, false),
            backend.search_files(1, &query, FileTypeFilter::All, None),
        ] {
            assert_eq!(titles(&page), ["通常業務", "Empty", "Nested", "memo.txt"]);
            assert_eq!(page.items[0].kind, ItemKind::Folder);
            assert_eq!(page.items[0].target_path, query);
        }
        // A trailing separator asks for the contents only.
        let page = backend.search_launcher(2, &format!("{query}\\"), false);
        assert_eq!(titles(&page), ["Empty", "Nested", "memo.txt"]);

        let page = backend.search_files(3, &query, FileTypeFilter::Folder, None);
        assert_eq!(titles(&page), ["通常業務", "Empty", "Nested"]);
        let page = backend.search_files(4, &query, FileTypeFilter::Image, None);
        assert!(page.items.is_empty());

        let page = backend.search_launcher(5, "~/通常業務/Empty", false);
        assert_eq!(page.status, SearchStatus::Ready);
        assert_eq!(titles(&page), ["Empty"]);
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
        let page = backend.search_files(2, "~/files", FileTypeFilter::All, None);
        assert_eq!(page.items.len(), 200);
        assert_eq!(page.items[0].title, "files");
        assert_eq!(page.items[1].title, "Zulu");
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
    use friday_core::settings::{LightPalette, ThemeMode, WindowMode};

    #[test]
    fn shared_definitions_add_commands_and_snippets_and_ask_before_running() {
        let root = temp_root("shared-backend");
        let paths = FridayPaths::from_root(&root);
        let team = root.join("team.json");
        fs::write(
            &team,
            r#"{"commands":[{"name":"Deploy","file":"Z:\\missing\\deploy.exe","alias":"dep"}],
               "snippets":[{"name":"共有署名","text":"チーム","keyword":";sig"},{"name":"共有挨拶","text":"こんにちは","keyword":";hi"}]}"#,
        )
        .unwrap();
        write_atomic(
            &paths.settings_json(),
            serde_json::json!({ "sharedDefinitionFiles": [team.to_string_lossy()] })
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        write_atomic(
            &paths.snippets_json(),
            r#"{"snippets":[{"id":"mine","name":"個人署名","text":"私","keyword":";SIG"}]}"#
                .as_bytes(),
        )
        .unwrap();
        let mut backend = RealBackend::start_in(paths.clone(), false);
        assert_eq!(backend.shared_definitions_status().0, 1);
        let id = format!("cmd:shared:{}:Deploy", team.to_string_lossy());
        assert!(backend.manual_items.contains_key(&id));
        let target = ItemId(id.clone());
        assert!(matches!(
            backend.execute("open", &target, false),
            ActionResult::NeedsConfirmation { .. }
        ));
        // Confirmed: approved and launched (the program is missing, so the launch fails).
        assert!(matches!(
            backend.execute("open", &target, true),
            ActionResult::Error { .. }
        ));
        let approvals = read_json(paths.local.join("approved-commands.json"));
        assert!(approvals["approved"][&id].is_string());
        assert!(
            !matches!(
                backend.execute("open", &target, false),
                ActionResult::NeedsConfirmation { .. }
            ),
            "approved until the command line changes"
        );

        let found = backend.search_snippets("署名");
        assert_eq!(found.len(), 2);
        let shared = found.iter().find(|s| s.shared).unwrap();
        assert_eq!(shared.keyword, None, "personal ;SIG wins");
        assert!(backend.search_snippets("挨拶")[0].shared);
        assert_eq!(
            backend.all_snippets().len(),
            1,
            "Settings edits personal ones only"
        );

        backend.settings_mut().shared_definitions_enabled = false;
        backend.notify_settings_changed().unwrap();
        assert!(!backend.manual_items.contains_key(&id));
        assert_eq!(backend.search_snippets("署名").len(), 1);
        drop(backend);
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn highlight_follows_csharp_match_highlight() {
        let ranges = |title: &str, query: &str| -> Vec<(usize, usize)> {
            compute_match_ranges(title, query)
                .into_iter()
                .map(|r| (r.start, r.end))
                .collect()
        };
        assert_eq!(
            ranges("Visual Studio Code", "vsc"),
            [(0, 1), (7, 8), (14, 15)]
        );
        assert_eq!(ranges("ＡＢＣ", "abc"), [(0, 9)]);
        assert_eq!(ranges("aaa", "a"), [(0, 3)]);
        assert_eq!(
            ranges("見積書 2026 見積", "見積 ext:pdf"),
            [(0, 6), (15, 21)]
        );
        assert_eq!(ranges("メモ😀帳", "😀"), [(6, 10)]);
        assert!(ranges("Excel", "zz").is_empty());
    }

    #[test]
    fn snippets_are_launcher_items_while_show_in_launcher_is_on() {
        let root = temp_root("snippet-launcher");
        let paths = FridayPaths::from_root(&root);
        write_atomic(
            &paths.settings_json(),
            br#"{"snippets":{"enabled":true,"showInLauncher":true}}"#,
        )
        .unwrap();
        write_atomic(
            &paths.snippets_json(),
            r#"{"snippets":[{"id":"sig","name":"署名テンプレート","text":"山田","keyword":";sig"}]}"#
                .as_bytes(),
        )
        .unwrap();
        let mut backend = RealBackend::start_in(paths.clone(), false);
        let find = |backend: &RealBackend| {
            backend
                .search_launcher(1, "署名テンプレート", false)
                .items
                .into_iter()
                .find(|i| i.id.0 == "snippet:sig")
        };
        let item = find(&backend).expect("listed");
        assert_eq!(item.title, "署名テンプレート (;sig)");
        assert!(matches!(
            backend.execute("open", &item.id, false),
            ActionResult::Success { notice } if notice.contains("署名テンプレート")
        ));

        backend.settings_mut().snippets_show_in_launcher = false;
        backend.notify_settings_changed().unwrap();
        assert!(find(&backend).is_none());
        let saved = read_json(paths.settings_json());
        assert_eq!(saved["snippets"]["showInLauncher"], false);
        assert!(
            !backend.manual_items.contains_key("friday:snippets"),
            "the command goes with it (C#)"
        );
        drop(backend);
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn windows_settings_follow_the_csharp_catalog() {
        let pages = catalog::windows_settings_catalog();
        assert_eq!(pages.len(), 66, "C# WindowsSettingsCatalog.Pages");
        let root = temp_root("ms-settings");
        let backend = RealBackend::start_in(FridayPaths::from_root(&root), false);
        for (query, uri) in [
            ("画面の明るさ", "ms-settings:display"),
            ("音量ミキサー", "ms-settings:apps-volume"),
            ("vpn", "ms-settings:network-vpn"),
        ] {
            let page = backend.search_launcher(1, query, false);
            assert!(
                page.items.iter().any(|i| i.target_path == uri),
                "{query} → {uri}: {:?}",
                page.items.iter().map(|i| &i.title).collect::<Vec<_>>()
            );
        }
        drop(backend);
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn shared_definitions_load_on_a_worker_thread_and_drop_stale_reads() {
        use std::sync::mpsc;
        use std::time::Duration;

        let root = temp_root("shared-async");
        let paths = FridayPaths::from_root(&root);
        let team = root.join("team.json");
        fs::write(
            &team,
            r#"{"commands":[{"name":"Deploy","file":"deploy.exe"}]}"#,
        )
        .unwrap();
        write_atomic(
            &paths.settings_json(),
            serde_json::json!({ "sharedDefinitionFiles": [team.to_string_lossy()] })
                .to_string()
                .as_bytes(),
        )
        .unwrap();
        let (wake, events) = mpsc::channel();
        let mut backend = RealBackend::start_inner(
            paths,
            false,
            Some(Arc::new(move || {
                let _ = wake.send(());
            })),
        );
        let id = format!("cmd:shared:{}:Deploy", team.to_string_lossy());
        assert!(backend.shared_definitions_loading());
        assert!(
            !backend.manual_items.contains_key(&id),
            "not read on the UI thread"
        );
        events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(backend.poll_background());
        assert!(!backend.shared_definitions_loading());
        assert_eq!(backend.shared_definitions_status().0, 1);
        assert!(backend.manual_items.contains_key(&id));

        // A read started before the list changed is dropped.
        backend.reload_shared_definitions();
        backend.settings_mut().shared_definition_files.clear();
        backend.notify_settings_changed().unwrap();
        events.recv_timeout(Duration::from_secs(5)).unwrap();
        backend.poll_background();
        assert_eq!(backend.shared_definitions_status().0, 0);
        assert!(!backend.manual_items.contains_key(&id));
        assert!(matches!(
            backend.execute("open", &ItemId(id), false),
            ActionResult::Error { .. }
        ));
        drop(backend);
        fs::remove_dir_all(root).ok();
    }

    #[test]
    fn hidden_apps_leave_the_launcher_and_aliases_join_it() {
        let root = temp_root("app-prefs");
        let paths = FridayPaths::from_root(&root);
        let mut backend = RealBackend::start_in(paths.clone(), false);
        let app = |id: &str, name: &str| catalog::DiscoveredApp {
            id: id.to_owned(),
            name: name.to_owned(),
            path: format!("C:/x/{name}.lnk"),
            aliases: Vec::new(),
        };
        backend.shortcut_apps = vec![app("app:a", "Alpha"), app("app:b", "Beta")];
        *backend.store_apps.lock().unwrap() = Some(vec![
            store_apps::StoreApp {
                name: "Beta".into(),
                aumid: "Dup_x!App".into(),
            },
            store_apps::StoreApp {
                name: "Gamma".into(),
                aumid: "G_x!App".into(),
            },
        ]);
        backend.rebuild_manual_catalog();
        assert_eq!(
            backend.application_rows(),
            [
                ("app:a".to_owned(), "Alpha".to_owned()),
                ("app:b".to_owned(), "Beta".to_owned()),
                ("store:G_x!App".to_owned(), "Gamma".to_owned()),
            ]
        );
        backend.settings_mut().applications_hidden = vec!["app:a".into()];
        backend
            .settings_mut()
            .applications_aliases
            .insert("app:b".into(), vec!["ベータ".into()]);
        backend.notify_settings_changed().unwrap();
        assert!(!backend.manual_items.contains_key("app:a"), "hidden");
        assert_eq!(
            backend.application_rows().len(),
            3,
            "still listed in Settings"
        );
        let page = backend.search_launcher(1, "ベータ", false);
        assert!(
            page.items.iter().any(|h| h.id.0 == "app:b"),
            "alias finds Beta"
        );
        let saved = read_json(paths.settings_json());
        assert_eq!(
            saved["applications"]["hidden"],
            serde_json::json!(["app:a"])
        );
        assert_eq!(
            saved["applications"]["aliases"]["app:b"],
            serde_json::json!(["ベータ"])
        );
        drop(backend);
        fs::remove_dir_all(root).ok();
    }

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
        write_atomic(&paths.settings_json(), b"{}").unwrap();
        let folder = root.join("registered");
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

    #[test]
    fn changing_a_folders_depth_persists_and_reindexes_it() {
        let root = temp_root("folder-depth");
        let paths = FridayPaths::from_root(&root);
        write_atomic(&paths.settings_json(), b"{}").unwrap();
        let folder = root.join("registered");
        let deep = folder.join("a").join("b");
        fs::create_dir_all(&deep).unwrap();
        fs::write(folder.join("top.txt"), "").unwrap();
        let hidden = deep.join("deep.txt");
        fs::write(&hidden, "").unwrap();
        let mut backend = RealBackend::start_in(paths.clone(), false);
        let folder = folder.to_str().unwrap();
        backend.add_registered_folder(folder).unwrap();
        wait_until(|| !backend.index_status().scanning);
        let listed = |backend: &RealBackend| {
            let index = backend.index();
            let index = index.read().unwrap();
            index.position_of(hidden.to_str().unwrap()).is_some()
        };
        assert!(listed(&backend));

        backend
            .set_registered_folder_depth(&folder.to_ascii_uppercase(), 1)
            .unwrap();
        wait_until(|| !backend.index_status().scanning);
        assert!(!listed(&backend), "deeper files leave the index");
        backend.set_registered_folder_depth(folder, 99).unwrap();
        wait_until(|| !backend.index_status().scanning);
        assert!(listed(&backend));
        assert_eq!(backend.index_status().registered_folders[0].max_depth, 20);
        assert_eq!(
            read_json(paths.settings_json())["registeredFolders"][0]["maxDepth"],
            20
        );
        assert!(
            backend
                .set_registered_folder_depth("Z:\\nowhere", 3)
                .is_err()
        );
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn custom_search_url_is_saved_next_to_the_engine() {
        let root = temp_root("custom-url");
        let paths = FridayPaths::from_root(&root);
        write_atomic(&paths.settings_json(), b"{}").unwrap();
        let mut backend = RealBackend::start_in(paths.clone(), false);
        backend.settings_mut().web_search_engine = "Custom".to_owned();
        backend.settings_mut().web_search_custom_url = "https://example.test/?q={query}".to_owned();
        backend.notify_settings_changed().unwrap();
        let web = read_json(paths.settings_json())["webSearch"].clone();
        assert_eq!(web["engine"], "Custom");
        assert_eq!(web["customUrl"], "https://example.test/?q={query}");
        drop(backend);

        let mut backend = RealBackend::start_in(paths.clone(), false);
        assert_eq!(
            backend.settings().web_search_custom_url,
            "https://example.test/?q={query}"
        );
        assert_eq!(
            backend.build_fallbacks("a b")[0].target_path,
            "https://example.test/?q=a%20b"
        );
        backend.settings_mut().web_search_custom_url.clear();
        backend.notify_settings_changed().unwrap();
        assert!(
            read_json(paths.settings_json())["webSearch"]
                .get("customUrl")
                .is_none()
        );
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
        write_atomic(&FridayPaths::from_root(&root).settings_json(), b"{}").unwrap();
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
    fn export_backup_writes_the_selected_categories() {
        let root = temp_root("export-backup");
        let paths = FridayPaths::from_root(&root);
        let settings = serde_json::json!({"theme": "Light", "customField": "preserved"});
        let snippets = serde_json::json!([{"name": "Greeting", "text": "Hello"}]);
        for (path, value) in [
            (paths.settings_json(), &settings),
            (paths.snippets_json(), &snippets),
        ] {
            write_atomic(&path, &serde_json::to_vec(value).unwrap()).unwrap();
        }

        let mut backend = RealBackend::start_in(paths.clone(), false);
        let out = root.join("out.fridaybackup");
        let selected = [BackupCategory::Settings, BackupCategory::Snippets];
        backend
            .export_backup(out.to_str().unwrap(), &selected)
            .unwrap();
        let backup = read_json(out);
        assert_eq!(backup["format"], 1);
        assert_eq!(backup["settings"]["theme"], "Light");
        assert!(backup["settings"].get("customField").is_none());
        assert_eq!(backup["snippets"][0]["text"], "Hello");
        assert_eq!(backup["counts"]["snippets"], 1);
        assert!(backup.get("usage").is_none());
        assert!(backend.export_backup("x", &[]).is_err());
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
    fn trashed_files_stay_hidden_until_they_exist_again() {
        let root = temp_root("trashed");
        let paths = FridayPaths::from_root(&root);
        let backend = RealBackend::start_in(paths, false);
        let file = root.join("見積.txt");
        let hit = |path: &Path| friday_search::ranking::Hit {
            id: format!("file:{}", path.display()),
            kind: CoreItemKind::File,
            name: "見積.txt".to_owned(),
            path: path.display().to_string(),
            score: 1.0,
            pinned: false,
        };
        // Gone from disk, still in the index: hidden (case and separators do not matter).
        backend.remember_trashed(&file.display().to_string().to_uppercase().replace('\\', "/"));
        let mut hits = vec![hit(&file), hit(&root.join("other.txt"))];
        backend.hide_trashed(&mut hits);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].name, "見積.txt");
        assert!(hits[0].path.ends_with("other.txt"));
        // Restored from the Recycle Bin: shown and forgotten.
        fs::write(&file, "x").unwrap();
        let mut hits = vec![hit(&file)];
        backend.hide_trashed(&mut hits);
        assert_eq!(hits.len(), 1);
        assert!(backend.trashed.lock().unwrap().is_empty());
        drop(backend);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn notes_and_tasks_toggle_persists_to_markdown() {
        let root = temp_root("notes");
        let paths = FridayPaths::from_root(&root);
        let ndir = paths.default_notes_dir();
        fs::create_dir_all(&ndir).unwrap();
        let note_file = ndir.join("会議メモ.md");
        let before = "# 定例\r\n```md\r\n- [ ] fenced\r\n```\r\n~~~\n* [ ] also fenced\r\n~~~\r\n本文 - [ ] inline\r\n  * [X] 見積書を送る - [ ] body\r\n- [ ] 議事録共有";
        fs::write(&note_file, before).unwrap();

        let mut backend = RealBackend::start_in(paths, false);
        assert!(backend.notes().is_empty());
        backend.settings_mut().notes_enabled = true;
        backend.notify_settings_changed().unwrap();
        let open_tasks = backend.search_tasks("", false);
        assert_eq!(open_tasks.len(), 1);
        assert_eq!(open_tasks[0].text, "議事録共有");
        let add = backend.search_launcher(1, "タスクを追加", false);
        assert!(
            add.items
                .iter()
                .any(|item| item.id.0 == "friday:note-task-add")
        );
        let inbox = ndir.join("タスク.md");
        fs::write(&inbox, "~~~rust\ncode").unwrap();
        assert_eq!(
            backend.add_note_task(" 見積     @明日 ",).unwrap(),
            "タスク"
        );
        let tomorrow = backend.local_today().add_days(1).iso();
        assert_eq!(
            fs::read_to_string(inbox).unwrap(),
            format!("~~~rust\ncode\n~~~\n- [ ] 見積 📅 {tomorrow}\n")
        );

        let prefix = format!("task:{}", note_file.display());
        for line in [2, 5, 7] {
            assert!(
                backend
                    .toggle_task_completed(&ItemId(format!("{prefix}#{line}")))
                    .is_err()
            );
            assert_eq!(fs::read_to_string(&note_file).unwrap(), before);
        }
        assert_eq!(
            backend.toggle_task_completed(&ItemId(format!("{prefix}#8"))),
            Ok(false)
        );
        assert_eq!(backend.toggle_task_completed(&open_tasks[0].id), Ok(true));

        let disk = fs::read_to_string(&note_file).unwrap();
        let today = win32::local_date_time();
        let stamp = format!(" ✅ {:04}-{:02}-{:02}", today.year, today.month, today.day);
        // C# `NotesRepository.Load` normalises CRLF/CR to LF and `Save` writes LF.
        assert_eq!(
            disk,
            before
                .replace("\r\n", "\n")
                .replace("* [X] 見積書", "* [ ] 見積書")
                .replace("- [ ] 議事録共有", &format!("- [x] 議事録共有{stamp}"))
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn non_ascii_path_with_different_home_prefix_is_preserved() {
        let paths = FridayPaths::from_root("C:/User");
        assert_eq!(paths.shorten_display("C:/仕事/文書"), "C:/仕事/文書");
        assert_eq!(paths.shorten_display("c:/user/文書"), "~/文書");
    }

    #[test]
    fn path_display_handles_ordinal_case_and_windows_roots() {
        let paths = FridayPaths {
            home: Some(PathBuf::from(r"C:\Users\Érica\")),
            ..FridayPaths::from_root(".")
        };
        assert_eq!(paths.shorten_display(r"c:\users\érica"), "~");
        assert_eq!(paths.shorten_display(r"C:\Users\érica\文書"), r"~\文書");
        assert_eq!(
            paths.shorten_display(r"C:\Users\érica2\文書"),
            r"C:\Users\érica2\文書"
        );
        assert_eq!(
            paths
                .parent_display(r"C:\Users\Érica\文書\report.txt")
                .as_deref(),
            Some(r"~\文書")
        );
        assert_eq!(
            paths.parent_display(r"C:\report.txt").as_deref(),
            Some("C:\\")
        );
        assert_eq!(paths.parent_display(r"C:\"), None);
        assert_eq!(paths.parent_display(r"\\server\share\"), None);
        assert_eq!(
            paths
                .parent_display(r"\\server\share\report.txt")
                .as_deref(),
            Some(r"\\server\share")
        );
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
        for i in 0..500 {
            fs::write(docs.join(format!("a{i:03}.txt")), "No match").unwrap();
        }

        let folder = RegisteredFolder {
            path: docs.to_string_lossy().into_owned(),
            max_depth: 4,
        };
        let mut legacy = Index::new();
        legacy.replace_source(
            &folder.path,
            vec![SearchCoreItem::at_path(
                CoreItemKind::File,
                file_a.to_string_lossy().into_owned(),
            )],
        );
        let snapshot = legacy.to_snapshot();
        assert_eq!(snapshot.sources[0].root, friday_search::index::NO_PARENT);
        write_atomic(&paths.snapshot_bin(), &snapshot.encode().unwrap()).unwrap();

        let backend = RealBackend::start_in(paths.clone(), false);
        load_or_crawl_index(
            &backend.index,
            &paths,
            &[folder],
            IndexUpdate {
                count: &backend.indexed_count,
                revision: &backend.index_revision,
                epoch: &backend.index_epoch,
                expected: 0,
            },
            || {},
        );
        let updated_snapshot = Snapshot::decode(&fs::read(paths.snapshot_bin()).unwrap()).unwrap();
        assert_ne!(
            updated_snapshot.sources[0].root,
            friday_search::index::NO_PARENT
        );
        assert!(
            core_search(
                &backend.index().read().unwrap(),
                "file:",
                now_unix(),
                500,
                &RankingParams::default()
            )
            .iter()
            .all(|hit| hit.name != "mitsumori_2026.txt")
        );

        let page = backend.search_files(1, "mitsumori", FileTypeFilter::All, None);
        assert_eq!(page.items.len(), 1);
        let id = page.items[0].id.clone();

        let content_page = backend.search_files(2, "content:198,000", FileTypeFilter::All, None);
        assert_eq!(content_page.items.len(), 1);
        assert_eq!(content_page.items[0].id, id);
        let scoped = backend.search_files(
            3,
            "content:\"198,000\" ext:txt",
            FileTypeFilter::All,
            docs.to_str(),
        );
        assert_eq!(scoped.items.len(), 1);
        assert!(
            backend
                .search_files(4, "content:198,000 ext:md", FileTypeFilter::All, None)
                .items
                .is_empty()
        );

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

    #[test]
    fn modern_snapshot_publishes_first_and_reconciles_each_registered_source() {
        let root = temp_root("modern-snapshot-reconcile");
        let paths = FridayPaths::from_root(&root);
        let restored = root.join("restored");
        let depth_changed = root.join("depth-changed");
        let new_source = root.join("new-source");
        fs::create_dir(&restored).unwrap();
        fs::create_dir_all(depth_changed.join("nested")).unwrap();
        fs::create_dir(&new_source).unwrap();
        let old = restored.join("old.txt");
        let replacement = restored.join("replacement.txt");
        let new_file = new_source.join("new.txt");
        let deeper = depth_changed.join("nested").join("deeper.txt");
        fs::write(&old, "needle").unwrap();
        fs::write(&deeper, "needle").unwrap();
        let mut targets = [
            RegisteredFolder {
                path: restored.to_string_lossy().into_owned(),
                max_depth: 0,
            },
            RegisteredFolder {
                path: depth_changed.to_string_lossy().into_owned(),
                max_depth: 0,
            },
            RegisteredFolder {
                path: new_source.to_string_lossy().into_owned(),
                max_depth: 0,
            },
        ];
        let mut initial = Index::new();
        for folder in &targets[..2] {
            let options = CrawlOptions {
                max_depth: folder.max_depth,
                ..Default::default()
            };
            let now = now_unix();
            let plan = initial.crawl_plan(&folder.path, now, fingerprint(&options));
            // Give the fixture trustworthy directory mtimes without sleeping in the test.
            let crawled = crawl_directories(
                Path::new(&folder.path),
                &options,
                None,
                std::time::SystemTime::now() + std::time::Duration::from_secs(5),
            );
            initial
                .apply_crawl(&folder.path, PreparedCrawl::new(crawled.dirs, &plan, now))
                .unwrap();
        }
        let snapshot = initial.to_snapshot().encode().unwrap();
        assert!(snapshot.starts_with(friday_search::index::SNAPSHOT_MAGIC));
        write_atomic(&paths.snapshot_bin(), &snapshot).unwrap();

        let backend = RealBackend::start_in(paths.clone(), false);
        fs::remove_file(&old).unwrap();
        fs::write(&replacement, "needle").unwrap();
        fs::write(&new_file, "needle").unwrap();
        targets[1].max_depth = 1;
        let has = |file: &Path| {
            backend
                .index
                .read()
                .unwrap()
                .position_of(&file.to_string_lossy())
                .is_some()
        };
        load_or_crawl_index(
            &backend.index,
            &paths,
            &targets,
            IndexUpdate {
                count: &backend.indexed_count,
                revision: &backend.index_revision,
                epoch: &backend.index_epoch,
                expected: 0,
            },
            || {
                assert!(has(&old));
                assert!(!has(&new_file));
                assert_eq!(backend.index_revision.load(Ordering::Acquire), 1);
            },
        );
        assert!(!has(&old));
        assert!(has(&replacement));
        assert!(has(&new_file));
        assert!(has(&deeper));
        assert!(backend.index_revision.load(Ordering::Acquire) > 1);
        assert_eq!(backend.index_epoch.load(Ordering::Acquire), 0);
        let saved = Snapshot::decode(&fs::read(paths.snapshot_bin()).unwrap()).unwrap();
        let unchanged = saved
            .sources
            .iter()
            .find(|source| source.name == targets[0].path)
            .unwrap();
        let changed = saved
            .sources
            .iter()
            .find(|source| source.name == targets[1].path)
            .unwrap();
        if cache_allowed(&targets[0].path) {
            assert_eq!(unchanged.incremental_runs, 1);
        }
        assert_eq!(changed.incremental_runs, 0);
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn content_search_uses_the_launcher_prefix_and_returns_200_indexed_matches() {
        let root = temp_root("content-parity-limit");
        let paths = FridayPaths::from_root(root.join("profile"));
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        for i in 0..205 {
            fs::write(docs.join(format!("{i:03}.txt")), "Before 納品 予定日 after").unwrap();
        }
        fs::write(docs.join("extra.md"), "納品 予定日").unwrap();
        let registered = RegisteredFolder {
            path: docs.to_string_lossy().into_owned(),
            max_depth: 1,
        };
        let backend = RealBackend::start_in(paths.clone(), false);
        load_or_crawl_index(
            &backend.index,
            &paths,
            &[registered],
            IndexUpdate {
                count: &backend.indexed_count,
                revision: &backend.index_revision,
                epoch: &backend.index_epoch,
                expected: 0,
            },
            || {},
        );
        let page = backend.search_launcher(1, "  CoNtEnT:\"納品 予定日\" ext:txt", false);
        assert_eq!(page.total_count, 200);
        assert!(page.items.iter().all(|item| item.title.ends_with(".txt")));
        let page = backend.search_launcher(2, "content:  ", false);
        assert_eq!(
            page.status_notice.as_deref(),
            Some(friday_core::file_search::CONTENT_BLANK_MESSAGE)
        );
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn previews_match_content_offsets_and_select_eight_naturally_ordered_children() {
        let root = temp_root("preview-parity");
        let paths = FridayPaths::from_root(root.join("profile"));
        let folder = root.join("docs");
        fs::create_dir_all(folder.join("zz folder")).unwrap();
        for n in (1..=10).rev() {
            fs::write(folder.join(format!("file{n}.txt")), "").unwrap();
        }
        let preview = build_file_preview(&paths, folder.to_str().unwrap(), None);
        assert_eq!(preview.info[0].value, "docs");
        assert_eq!(preview.info.last().unwrap().label, "項目数");
        assert_eq!(preview.info.last().unwrap().value, "11 件");
        let PreviewContent::Folder {
            items,
            remaining_count,
        } = preview.content
        else {
            panic!("expected folder preview")
        };
        assert_eq!(remaining_count, 3);
        assert_eq!(
            items
                .iter()
                .map(|child| child.name.as_str())
                .collect::<Vec<_>>(),
            [
                "zz folder",
                "file1.txt",
                "file2.txt",
                "file3.txt",
                "file4.txt",
                "file5.txt",
                "file6.txt",
                "file7.txt"
            ]
        );
        let empty = build_file_preview(&paths, folder.join("zz folder").to_str().unwrap(), None);
        assert!(
            matches!(empty.content, PreviewContent::Folder { items, remaining_count: 0 } if items.is_empty())
        );

        let backend = RealBackend::start_in(paths.clone(), false);
        let absent = folder.join("removed").to_string_lossy().into_owned();
        backend
            .index
            .write()
            .unwrap()
            .replace_all(vec![SearchCoreItem::at_path(
                CoreItemKind::Folder,
                absent.clone(),
            )]);
        assert!(matches!(
            backend.preview_file(&ItemId(absent), None).content,
            PreviewContent::MissingFile { message } if message == friday_core::file_search::FOLDER_UNREADABLE_MESSAGE
        ));
        drop(backend);

        let text_path = folder.join("file7.txt");
        let text = format!("{}猫İ😀納品 予定日", " ".repeat(300 * 1024));
        fs::write(&text_path, format!("\u{feff}{text}")).unwrap();
        let preview = build_file_preview(
            &paths,
            text_path.to_str().unwrap(),
            Some("\"納品 予定日\" ext:txt"),
        );
        let PreviewContent::Text {
            content, matches, ..
        } = preview.content
        else {
            panic!("expected text preview")
        };
        assert_eq!(matches.len(), 1);
        assert_eq!(&content[matches[0].start..matches[0].end], "納品 予定日");
        assert_eq!(content, text);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn file_info_uses_shell_type_and_metadata_order() {
        let root = temp_root("file-info");
        let paths = FridayPaths::from_root(root.join("profile"));
        fs::create_dir_all(&root).unwrap();
        let path = root.join("note.txt");
        fs::write(&path, "test").unwrap();
        let preview = build_file_preview(&paths, path.to_str().unwrap(), None);
        let mut labels = vec!["名前", "場所", "種類", "サイズ"];
        if fs::metadata(&path).unwrap().created().is_ok() {
            labels.push("作成日時");
        }
        labels.push("更新日時");
        assert_eq!(
            preview
                .info
                .iter()
                .map(|row| row.label.as_str())
                .collect::<Vec<_>>(),
            labels
        );
        assert_eq!(preview.info[0].value, "note.txt");
        assert_eq!(preview.info[1].value, root.to_string_lossy());
        #[cfg(windows)]
        assert_eq!(
            Some(preview.info[2].value.clone()),
            crate::icons::shell_type_name("txt", false)
        );
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn clipboard_info_and_copy_action_use_existing_history_data() {
        let root = temp_root("clip-info");
        let paths = FridayPaths::from_root(root.join("profile"));
        let mut backend = RealBackend::start_in(paths, false);
        backend
            .clipboard
            .record_text("first\tsecond\n三番目".to_owned(), "notepad.exe".to_owned());
        let entries = backend.search_clipboard("first", ClipboardTypeFilter::Text);
        let id = &entries[0].id;
        let preview = backend.preview_clipboard(id);
        let info = |label| {
            preview
                .info
                .iter()
                .find(|row| row.label == label)
                .unwrap()
                .value
                .as_str()
        };
        assert_eq!(info("コピー元"), "notepad.exe");
        assert_eq!(info("単語数"), "3");
        assert!(info("コピーした日時").starts_with("今日 "));
        assert!(
            backend
                .actions_for(PaletteMode::Clipboard, id)
                .iter()
                .any(|action| {
                    action.id == "copy-text" && action.label == "クリップボードにコピー"
                })
        );
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn content_preview_caps_markers_at_4096_and_flags_the_rest() {
        // C# MainWindow.FileSearch.cs:249/817: `PreviewMatchLimit` 4096 and a 「+」 beyond it.
        let root = temp_root("preview-match-cap");
        let paths = FridayPaths::from_root(&root);
        fs::create_dir_all(&root).unwrap();
        let many = root.join("many.txt");
        fs::write(&many, "ab ".repeat(4100)).unwrap();
        let few = root.join("few.txt");
        fs::write(&few, "ab ".repeat(4096)).unwrap();
        for (path, truncated) in [(&many, true), (&few, false)] {
            let preview = build_file_preview(&paths, path.to_str().unwrap(), Some("ab"));
            let PreviewContent::Text {
                matches,
                matches_truncated,
                ..
            } = preview.content
            else {
                panic!("expected text preview")
            };
            assert_eq!(matches.len(), 4096);
            assert_eq!(matches_truncated, truncated, "{path:?}");
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn default_root_content_results_are_invalidated_after_a_watcher_edit() {
        let root = temp_root("default-root-content-revision");
        let paths = FridayPaths::from_root(&root);
        let desktop = root.join("Desktop");
        fs::create_dir(&desktop).unwrap();
        write_atomic(&paths.settings_json(), b"{}").unwrap();
        let file = desktop.join("note.txt");
        fs::write(&file, "unique needle").unwrap();
        let backend = RealBackend::start_inner(paths, true, Some(Arc::new(|| {})));
        wait_until(|| !backend.index_status().scanning);
        let search = || backend.search_files(1, "content:needle", FileTypeFilter::All, None);
        wait_until(|| search().total_count == 1);
        let revision = backend.index_revision.load(Ordering::Acquire);

        fs::write(&file, "the file has different contents now").unwrap();
        wait_until(|| backend.index_revision.load(Ordering::Acquire) != revision);
        wait_until(|| {
            let page = search();
            page.status != SearchStatus::LoadingContent && page.total_count == 0
        });
        assert_eq!(backend.index_epoch.load(Ordering::Acquire), 0);
        drop(backend);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn async_content_search_returns_loading_skeleton_immediately_and_wakes_on_completion() {
        let root = temp_root("async-content");
        let paths = FridayPaths::from_root(&root);
        let docs = root.join("docs");
        fs::create_dir_all(&docs).unwrap();
        let file_a = docs.join("report.txt");
        fs::write(&file_a, "İ K Friday 本文検索テスト 合計 98,765円\n").unwrap();

        let (tx, rx) = std::sync::mpsc::channel();
        let wake: Wake = Arc::new(move || {
            let _ = tx.send(());
        });
        let mut backend = RealBackend::start_inner(paths.clone(), false, Some(wake));
        let folder = RegisteredFolder {
            path: docs.to_string_lossy().into_owned(),
            max_depth: 4,
        };
        load_or_crawl_index(
            &backend.index,
            &paths,
            &[folder],
            IndexUpdate {
                count: &backend.indexed_count,
                revision: &backend.index_revision,
                epoch: &backend.index_epoch,
                expected: 0,
            },
            || {},
        );

        let pending = backend.search_files(1, "content:98,765", FileTypeFilter::All, None);
        assert_eq!(pending.status, SearchStatus::LoadingContent);
        assert!(pending.items.is_empty());

        rx.recv_timeout(std::time::Duration::from_secs(3))
            .expect("content search worker should wake host");
        assert!(backend.poll_background());

        let ready = backend.search_files(2, "content:98,765", FileTypeFilter::All, None);
        assert_eq!(ready.status, SearchStatus::Ready);
        assert_eq!(ready.items.len(), 1);

        // Preview highlights on Unicode case-expanding text must never panic.
        let preview = backend.preview_file(&ready.items[0].id, Some("98,765"));
        if let PreviewContent::Text {
            content, matches, ..
        } = preview.content
        {
            assert_eq!(matches.len(), 1);
            assert!(content.is_char_boundary(matches[0].start));
            assert!(content.is_char_boundary(matches[0].end));
        }

        backend.release_idle_caches();
        drop(backend);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn destructive_system_actions_are_excluded_from_usage_learning() {
        for id in [
            "sys:shutdown",
            "sys:restart",
            "sys:sleep",
            "sys:hibernate",
            "sys:signout",
        ] {
            assert!(is_non_learning_system_action(id));
        }
        assert!(!is_non_learning_system_action("sys:lock"));
        assert!(!is_non_learning_system_action(
            "app:C:\\Windows\\notepad.exe"
        ));
    }
}
