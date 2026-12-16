//! Real OS icons (`rune::Pixels`) across Launcher, File Search (rows + folder preview), Tile
//! Launcher (grid + Ctrl+F results) and Window Switcher, driven by a backend that serves
//! `IconBitmap`s the way `RealBackend` does: non-blocking lookups, a one-shot "icons ready"
//! flag, and no search re-run for a repaint.

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use friday_core::mock::MockBackend;
use friday_core::models::{
    ActionEntry, AiTurn, ClipboardEntry, ClipboardTypeFilter, FileTypeFilter, FridayWindowKind,
    IconBitmap, ItemId, ItemKind, NoteDocument, PaletteMode, PreviewContent, PreviewData,
    SearchPage, SearchStatus, SnippetEntry, SwitcherWindowItem, TaskEntry, TileTab,
};
use friday_core::services::{
    ActionResult, ActionService, FridayBackend, PreviewService, SearchService, WorkspaceService,
};
use friday_core::settings::FridaySettings;
use rune::{Env, Runtime};

use crate::palette::rows::{CLIP_THUMB_TRACE, OS_ICON_TRACE};
use crate::state::{ICON_CACHE_CAPACITY, IconTextureCache};
use crate::{FridayUiState, root_view};

/// Shared probes into the fake backend (the state owns it as `Box<dyn FridayBackend>`).
#[derive(Clone, Default)]
struct Probe {
    launcher_searches: Arc<AtomicUsize>,
    file_searches: Arc<AtomicUsize>,
    /// Icons resolve only once "extracted".
    available: Arc<AtomicBool>,
    /// One-shot `poll_icons_ready` flag.
    ready: Arc<AtomicBool>,
    requested: Arc<Mutex<Vec<(ItemKind, String)>>>,
    /// Clip ids asked for a Clipboard row thumbnail.
    clip_thumbs: Arc<Mutex<Vec<String>>>,
}

impl Probe {
    fn requested_paths(&self) -> Vec<String> {
        self.requested
            .lock()
            .unwrap()
            .iter()
            .map(|(_, p)| p.clone())
            .collect()
    }
}

struct IconBackend {
    inner: MockBackend,
    probe: Probe,
    windows: Vec<SwitcherWindowItem>,
}

impl IconBackend {
    fn new(probe: Probe) -> Self {
        let inner = MockBackend::new();
        let windows = inner
            .switcher_windows()
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let mut w = w.clone();
                w.exe_path = Some(format!(r"C:\Program Files\App{i}\app{i}.exe"));
                w
            })
            .collect();
        Self {
            inner,
            probe,
            windows,
        }
    }
}

/// Same eligibility and sharing as the real icon service: one bitmap per folder, per file
/// extension, or per application path; nothing for URLs, `friday://`, commands, settings.
fn fake_icon_id(kind: ItemKind, path: &str) -> Option<u64> {
    let p = path.trim().to_ascii_lowercase();
    if p.is_empty()
        || ["http://", "https://", "friday://", "ms-settings:"]
            .iter()
            .any(|pre| p.starts_with(pre))
    {
        return None;
    }
    let key = match kind {
        ItemKind::Folder => "folder".to_owned(),
        ItemKind::Application => format!("app:{p}"),
        ItemKind::File | ItemKind::Quicklink => match p.rsplit_once('.') {
            Some((_, ext)) if !ext.contains('\\') => format!("ext:{ext}"),
            _ => "file".to_owned(),
        },
        _ => return None,
    };
    let mut h = DefaultHasher::new();
    key.hash(&mut h);
    Some(h.finish())
}

fn bitmap(id: u64, side: u32) -> IconBitmap {
    let rgba: Vec<u8> = (0..side * side)
        .flat_map(|_| [40u8, 120, 220, 255])
        .collect();
    IconBitmap {
        id,
        width: side,
        height: side,
        rgba: rgba.into(),
    }
}

impl SearchService for IconBackend {
    fn search_launcher(&self, generation: u64, query: &str, simulate_empty: bool) -> SearchPage {
        self.probe.launcher_searches.fetch_add(1, Ordering::Relaxed);
        self.inner
            .search_launcher(generation, query, simulate_empty)
    }
    fn search_files(
        &self,
        generation: u64,
        query: &str,
        filter: FileTypeFilter,
        folder_scope: Option<&str>,
    ) -> SearchPage {
        self.probe.file_searches.fetch_add(1, Ordering::Relaxed);
        self.inner
            .search_files(generation, query, filter, folder_scope)
    }
    fn search_clipboard(&self, query: &str, filter: ClipboardTypeFilter) -> Vec<ClipboardEntry> {
        self.inner.search_clipboard(query, filter)
    }
    fn search_snippets(&self, query: &str) -> Vec<SnippetEntry> {
        self.inner.search_snippets(query)
    }
    fn search_tasks(&self, query: &str, show_completed: bool) -> Vec<TaskEntry> {
        self.inner.search_tasks(query, show_completed)
    }
}

impl PreviewService for IconBackend {
    fn preview_file(&self, id: &ItemId, content_query: Option<&str>) -> PreviewData {
        self.inner.preview_file(id, content_query)
    }
    fn preview_clipboard(&self, id: &ItemId) -> PreviewData {
        self.inner.preview_clipboard(id)
    }
    fn preview_snippet(&self, id: &ItemId) -> PreviewData {
        self.inner.preview_snippet(id)
    }
}

impl ActionService for IconBackend {
    fn actions_for(&self, mode: PaletteMode, id: &ItemId) -> Vec<ActionEntry> {
        self.inner.actions_for(mode, id)
    }
    fn execute(&mut self, action_id: &str, target: &ItemId, confirmed: bool) -> ActionResult {
        self.inner.execute(action_id, target, confirmed)
    }
}

impl WorkspaceService for IconBackend {
    fn settings(&self) -> &FridaySettings {
        self.inner.settings()
    }
    fn settings_mut(&mut self) -> &mut FridaySettings {
        self.inner.settings_mut()
    }
    fn notes(&self) -> &[NoteDocument] {
        self.inner.notes()
    }
    fn notes_mut(&mut self) -> &mut Vec<NoteDocument> {
        self.inner.notes_mut()
    }
    fn tile_tabs(&self) -> &[TileTab] {
        self.inner.tile_tabs()
    }
    fn tile_tabs_mut(&mut self) -> &mut Vec<TileTab> {
        self.inner.tile_tabs_mut()
    }
    fn switcher_windows(&self) -> &[SwitcherWindowItem] {
        &self.windows
    }
    fn ai_turns(&self) -> &[AiTurn] {
        self.inner.ai_turns()
    }
    fn ask_ai(&mut self, prompt: &str) {
        self.inner.ask_ai(prompt);
    }
    fn toggle_pin_clipboard(&mut self, id: &ItemId) -> bool {
        self.inner.toggle_pin_clipboard(id)
    }
    fn toggle_favorite_item(&mut self, id: &ItemId) -> bool {
        self.inner.toggle_favorite_item(id)
    }
    fn toggle_task_completed(&mut self, id: &ItemId) -> Result<bool, String> {
        self.inner.toggle_task_completed(id)
    }
}

impl FridayBackend for IconBackend {
    fn poll_background(&mut self) -> bool {
        self.inner.poll_background()
    }
    fn poll_icons_ready(&mut self) -> bool {
        self.probe.ready.swap(false, Ordering::AcqRel)
    }
    fn resolve_icon(
        &self,
        kind: ItemKind,
        target_path: &str,
        target_px: u32,
    ) -> Option<IconBitmap> {
        self.probe
            .requested
            .lock()
            .unwrap()
            .push((kind, target_path.to_owned()));
        let id = fake_icon_id(kind, target_path)?;
        self.probe
            .available
            .load(Ordering::Acquire)
            .then(|| bitmap(id, target_px))
    }
    fn resolve_clipboard_thumbnail(&self, id: &ItemId, target_px: u32) -> Option<IconBitmap> {
        self.probe.clip_thumbs.lock().unwrap().push(id.0.clone());
        let mut h = DefaultHasher::new();
        id.0.hash(&mut h);
        self.probe
            .available
            .load(Ordering::Acquire)
            .then(|| bitmap(h.finish(), target_px))
    }
    fn tile_browser_executable(&self) -> Option<String> {
        Some(TEST_BROWSER.to_owned())
    }
}

/// The browser a web tile opens with in these tests (its icon stands for the web tiles).
const TEST_BROWSER: &str = r"C:\Browsers\browser.exe";

fn state_with(probe: &Probe) -> FridayUiState {
    let s = FridayUiState::with_backend(Box::new(IconBackend::new(probe.clone())));
    // Headless runs pin the scale so requested sizes are deterministic.
    s.icon_scale.set(Some(1.0));
    s
}

fn runtime(probe: &Probe) -> Runtime<FridayUiState> {
    let mut rt = Runtime::new(
        state_with(probe),
        root_view,
        (750.0, 475.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt
}

fn os_icons(rt: &Runtime<FridayUiState>) -> usize {
    rt.elements()
        .iter()
        .filter(|e| e.trace_name == Some(OS_ICON_TRACE) && !e.exiting)
        .count()
}

fn step(rt: &mut Runtime<FridayUiState>, f: impl FnOnce(&mut FridayUiState)) {
    rt.update(|s, _| f(s));
    for i in 1..=30 {
        rt.frame(f64::from(i) / 60.0);
    }
}

fn file_search(s: &mut FridayUiState, q: &str) {
    s.push_mode(PaletteMode::FileSearch);
    s.set_query(q);
    s.refresh_results();
}

#[test]
fn texture_cache_dedups_by_bitmap_id() {
    let mut cache = IconTextureCache::default();
    let a = cache.pixels_for(&bitmap(7, 16)).expect("valid bitmap");
    let uploaded = a.signature();
    let b = cache.pixels_for(&bitmap(7, 16)).expect("cached");
    // Same handle, and a hit never re-sets the image (no new generation / re-upload / wake).
    assert_eq!(a.signature(), b.signature());
    assert_eq!(b.signature(), uploaded, "a cache hit re-set the image");
    assert_eq!(a.size(), (16, 16));
    assert_eq!(cache.len(), 1);
    let c = cache.pixels_for(&bitmap(8, 16)).expect("second icon");
    assert_ne!(a.signature().0, c.signature().0);
    assert_eq!(cache.len(), 2);

    // Malformed or empty bitmaps keep the glyph fallback instead of drawing an empty image.
    let mut bad = bitmap(9, 16);
    bad.rgba = vec![0u8; 10].into();
    assert!(cache.pixels_for(&bad).is_none());
    assert!(cache.pixels_for(&bitmap(10, 0)).is_none());
    assert_eq!(cache.len(), 2);
}

#[test]
fn texture_cache_is_bounded_lru() {
    let mut cache = IconTextureCache::default();
    for id in 0..ICON_CACHE_CAPACITY as u64 {
        cache.pixels_for(&bitmap(id, 4));
    }
    assert_eq!(cache.len(), ICON_CACHE_CAPACITY);
    // Touch the oldest entry so it is the most recently used.
    let kept = cache.pixels_for(&bitmap(0, 4)).unwrap().signature();
    for id in 1000..1100u64 {
        cache.pixels_for(&bitmap(id, 4));
    }
    assert_eq!(cache.len(), ICON_CACHE_CAPACITY);
    assert!(cache.contains(0), "recently used icon was evicted");
    assert_eq!(cache.pixels_for(&bitmap(0, 4)).unwrap().signature(), kept);
    assert!(!cache.contains(1), "least recently used icon survived");
    assert!(cache.contains(1099));
}

#[test]
fn icons_ready_repaints_without_searching() {
    let probe = Probe::default();
    let mut s = state_with(&probe);
    file_search(&mut s, "見積");
    let (launch, files) = (
        probe.launcher_searches.load(Ordering::Relaxed),
        probe.file_searches.load(Ordering::Relaxed),
    );
    let (generation, epoch) = (s.generation, s.icon_epoch);
    assert!(!s.poll_backend(), "nothing pending");

    probe.ready.store(true, Ordering::Release);
    assert!(s.poll_backend(), "icons ready must request a repaint");
    assert_eq!(s.icon_epoch, epoch + 1);
    assert_eq!(s.generation, generation, "no new search generation");
    assert_eq!(probe.launcher_searches.load(Ordering::Relaxed), launch);
    assert_eq!(probe.file_searches.load(Ordering::Relaxed), files);
    assert!(!s.poll_backend(), "the ready flag is one-shot");
}

fn clip_thumbs(rt: &Runtime<FridayUiState>) -> usize {
    rt.elements()
        .iter()
        .filter(|e| e.trace_name == Some(CLIP_THUMB_TRACE) && !e.exiting)
        .count()
}

#[test]
fn clipboard_image_rows_show_real_thumbnails_once_decoded() {
    let probe = Probe::default();
    let mut rt = runtime(&probe);
    step(&mut rt, |s| {
        s.push_mode(PaletteMode::Clipboard);
        s.refresh_results();
    });
    let images: Vec<String> = rt
        .state
        .clipboard_items
        .iter()
        .filter(|c| c.kind == ClipboardTypeFilter::Image)
        .map(|c| c.id.0.clone())
        .collect();
    assert!(!images.is_empty(), "mock history has an image clip");
    assert_eq!(clip_thumbs(&rt), 0, "placeholder tile while decoding");
    let asked: std::collections::HashSet<String> =
        probe.clip_thumbs.lock().unwrap().iter().cloned().collect();
    assert_eq!(
        asked,
        images.iter().cloned().collect(),
        "only image clips ask for a thumbnail"
    );

    // The decode finishes: a repaint (no new search) swaps the placeholder for the picture.
    let generation = rt.state.generation;
    probe.available.store(true, Ordering::Release);
    probe.ready.store(true, Ordering::Release);
    step(&mut rt, |s| assert!(s.poll_backend()));
    assert_eq!(rt.state.generation, generation);
    assert_eq!(clip_thumbs(&rt), images.len());
    // One texture per clip, shared by every later frame.
    assert_eq!(rt.state.icon_cache.borrow().len(), images.len());
}

#[test]
fn clipboard_image_rows_keep_the_placeholder_without_a_thumbnail() {
    // A backend with no thumbnails (the mock) or a missing image never shows a broken picture.
    let mut s = FridayUiState::new();
    s.icon_scale.set(Some(1.0));
    s.push_mode(PaletteMode::Clipboard);
    s.refresh_results();
    let image = s
        .clipboard_items
        .iter()
        .find(|c| c.kind == ClipboardTypeFilter::Image)
        .expect("image clip")
        .clone();
    assert!(s.clipboard_thumb_pixels(&image.id, 24.0).is_none());
}

#[test]
fn mock_backend_keeps_vector_icons() {
    let mut rt = Runtime::new(
        FridayUiState::new(),
        root_view,
        (750.0, 475.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    step(&mut rt, |s| {
        s.set_query("見積");
        s.refresh_results();
    });
    assert_eq!(os_icons(&rt), 0);
    assert!(rt.state.icon_cache.borrow().is_empty());
}

#[test]
fn launcher_rows_and_headers_show_real_icons() {
    let probe = Probe::default();
    probe.available.store(true, Ordering::Release);
    let mut rt = runtime(&probe);
    step(&mut rt, |s| {
        s.set_query("見積");
        s.refresh_results();
    });
    let eligible = rt
        .state
        .search_page
        .items
        .iter()
        .filter(|i| fake_icon_id(i.kind, &i.target_path).is_some())
        .count();
    assert!(eligible > 0, "mock query has file/folder rows");
    assert!(os_icons(&rt) >= eligible, "launcher rows keep glyphs");
    // Unique icons only: every `.xlsx` row (on every frame) shares one handle.
    let requested = probe.requested.lock().unwrap().clone();
    let unique: std::collections::HashSet<u64> = requested
        .iter()
        .filter_map(|(kind, path)| fake_icon_id(*kind, path))
        .collect();
    assert!(requested.len() > unique.len(), "rows share icons");
    assert_eq!(rt.state.icon_cache.borrow().len(), unique.len());

    // Ctrl+K popover header for the selected file row.
    let row = rt
        .state
        .search_page
        .items
        .iter()
        .position(|i| i.kind == ItemKind::File)
        .expect("file row");
    let offset =
        usize::from(rt.state.calc_card.is_some()) + usize::from(rt.state.color_card.is_some());
    let before = os_icons(&rt);
    step(&mut rt, |s| {
        s.select(offset + row);
        s.open_popover();
    });
    assert!(rt.state.popover_open);
    // C# `PopoverMenu` header is text only (`HeaderText`): opening it adds no icon.
    assert_eq!(os_icons(&rt), before, "popover header is text only");
}

#[test]
fn file_search_rows_and_folder_preview_show_real_icons() {
    let probe = Probe::default();
    probe.available.store(true, Ordering::Release);
    let mut rt = runtime(&probe);
    step(&mut rt, |s| file_search(s, "見積"));
    let folder = rt
        .state
        .search_page
        .items
        .iter()
        .position(|i| i.kind == ItemKind::Folder)
        .expect("mock folder result");
    step(&mut rt, |s| s.select(folder));
    let PreviewContent::Folder { items, .. } = &rt.state.preview.content else {
        panic!("folder preview");
    };
    let children = items.len().min(8);
    let rows = rt.state.search_page.items.len();
    assert!(
        os_icons(&rt) >= rows + children,
        "{} os icons for {rows} rows + {children} children",
        os_icons(&rt)
    );
    let paths = probe.requested_paths();
    assert!(paths.iter().any(|p| p == "folder"));
    assert!(paths.iter().any(|p| p == "file.md"));
}

#[test]
fn file_search_rows_swap_in_icons_when_extraction_finishes() {
    let probe = Probe::default();
    let mut rt = runtime(&probe);
    step(&mut rt, |s| file_search(s, "見積"));
    assert_eq!(os_icons(&rt), 0, "glyph fallback while extracting");
    let searches = probe.file_searches.load(Ordering::Relaxed);

    // Extraction lands: the backend raises its one-shot flag; the app's poll repaints.
    probe.available.store(true, Ordering::Release);
    probe.ready.store(true, Ordering::Release);
    let mut dirty = false;
    step(&mut rt, |s| dirty = s.poll_backend());
    assert!(dirty);
    let rows = rt.state.search_page.items.len();
    assert!(
        os_icons(&rt) >= rows,
        "virtual rows must pick up the extracted icons on the repaint"
    );
    assert_eq!(probe.file_searches.load(Ordering::Relaxed), searches);
}

#[test]
fn tile_launcher_grid_and_search_show_real_icons() {
    let probe = Probe::default();
    probe.available.store(true, Ordering::Release);
    let mut rt = runtime(&probe);
    step(&mut rt, |s| s.open_window(FridayWindowKind::TileLauncher));
    let tab = rt.state.current_tile_tab().expect("mock tab").clone();
    let eligible = tab
        .slots
        .iter()
        .flatten()
        .filter(|slot| {
            fake_icon_id(crate::windows_view::tiles::tile_icon_kind(slot), &slot.path).is_some()
        })
        .count();
    assert!(eligible > 0);
    assert!(os_icons(&rt) >= eligible, "tile grid keeps glyphs");
    // Web tiles show the browser's icon (C# `BrowserIcon`), never one for the URL itself.
    let requested = probe.requested_paths();
    assert!(requested.iter().any(|p| p == TEST_BROWSER));
    assert!(!requested.iter().any(|p| p.starts_with("https://")));

    step(&mut rt, |s| s.tile_search_open = true);
    assert!(os_icons(&rt) > 0, "Ctrl+F results keep glyphs");
}

#[test]
fn window_switcher_shows_real_app_icons() {
    let probe = Probe::default();
    probe.available.store(true, Ordering::Release);
    let mut rt = runtime(&probe);
    step(&mut rt, |s| s.open_window(FridayWindowKind::WindowSwitcher));
    let wins = rt.state.backend.switcher_windows().len();
    assert!(wins > 0);
    assert!(
        os_icons(&rt) >= wins.min(6),
        "switcher cards keep glyph badges"
    );
    assert!(
        probe
            .requested
            .lock()
            .unwrap()
            .iter()
            .any(|(k, p)| *k == ItemKind::Application && p.ends_with("app0.exe"))
    );
}

/// Runtime frames still animating (and backend repaints) in the last second of three at 180 Hz,
/// polling the backend every frame as `friday-app`'s `on_poll` does. Also fails if any cached
/// icon image changed generation (re-set / re-uploaded) or was evicted during that second.
fn idle_frames(probe: &Probe, setup: impl FnOnce(&mut FridayUiState)) -> (usize, usize) {
    let mut rt = runtime(probe);
    rt.window_focus(true);
    rt.update(|s, _| setup(s));
    let (mut animating, mut repaints) = (0, 0);
    let mut settled = Vec::new();
    let dt = 1.0 / 180.0;
    for i in 0..540 {
        if i == 360 {
            settled = rt.state.icon_cache.borrow().signatures();
            assert!(!settled.is_empty(), "no real icons were drawn");
        }
        let now = f64::from(i) * dt;
        let mut dirty = false;
        rt.update(|s, tx| {
            dirty = s.step_animations(now, tx);
            dirty |= s.poll_backend();
        });
        let anim = rt.frame(dt);
        if i >= 360 {
            animating += usize::from(anim);
            repaints += usize::from(dirty);
        }
    }
    assert_eq!(
        rt.state.icon_cache.borrow().signatures(),
        settled,
        "icon images changed while idle"
    );
    (animating, repaints)
}

#[test]
fn real_icons_stay_idle_on_every_surface() {
    type Setup = fn(&mut FridayUiState);
    let cases: [(&str, Setup); 5] = [
        ("launcher", |s| {
            s.set_query("見積");
            s.refresh_results();
        }),
        ("files", |s| file_search(s, "見積")),
        ("files-200", |s| {
            file_search(s, "見積");
            let base = s.search_page.items[0].clone();
            s.search_page.items = (0..200)
                .map(|i| {
                    let mut it = base.clone();
                    it.id = ItemId(format!("idle-{i}"));
                    it.kind = ItemKind::File;
                    it.title = format!("idle_{i}.rs");
                    it.target_path = format!(r"C:\src\idle_{i}.rs");
                    it
                })
                .collect();
            s.search_page.status = SearchStatus::Ready;
            s.generation += 1;
        }),
        ("tiles", |s| s.open_window(FridayWindowKind::TileLauncher)),
        ("switcher", |s| {
            s.open_window(FridayWindowKind::WindowSwitcher)
        }),
    ];
    for (name, setup) in cases {
        let probe = Probe::default();
        probe.available.store(true, Ordering::Release);
        // One extraction batch lands right after the surface opens.
        probe.ready.store(true, Ordering::Release);
        let (animating, repaints) = idle_frames(&probe, setup);
        assert_eq!(animating, 0, "{name}: runtime kept animating while idle");
        assert_eq!(repaints, 0, "{name}: icons kept requesting repaints");
    }
}
