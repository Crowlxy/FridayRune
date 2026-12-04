//! A visible palette at rest asks Rune's runtime for no frames: no animation track, loop,
//! virtual fill or spring keeps running once input stops. This guards the UI side only; the
//! live window host's own redraw loop (swap-chain alpha switch on a transparent window) is
//! outside what a headless runtime can see.

use friday_core::models::{ItemId, PaletteMode, SearchStatus};
use rune::{Env, Runtime};

use crate::{FridayUiState, root_view};

/// Frames the runtime still reports as animating, and the wakes the palette spring asked for,
/// in the last second of three at 180 Hz, with the app's per-frame `step_animations` hook run
/// as `friday-app`'s `poll` runs it.
fn idle_frames(setup: impl FnOnce(&mut FridayUiState)) -> (usize, usize) {
    let mut rt = Runtime::new(
        FridayUiState::new(),
        root_view,
        (750.0, 475.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.window_focus(true);
    rt.update(|s, _| setup(s));
    let (mut animating, mut spring_moving) = (0, 0);
    let dt = 1.0 / 180.0;
    for i in 0..540 {
        let now = f64::from(i) * dt;
        let mut moved = false;
        rt.update(|s, tx| moved = s.step_animations(now, tx));
        let anim = rt.frame(dt);
        if i >= 360 {
            animating += usize::from(anim);
            spring_moving += usize::from(moved);
        }
    }
    (animating, spring_moving)
}

fn many_results(s: &mut FridayUiState, n: usize) {
    let base = s
        .search_page
        .items
        .first()
        .or(s.search_page.fallbacks.first())
        .cloned()
        .expect("mock results");
    s.search_page.items = (0..n)
        .map(|i| {
            let mut it = base.clone();
            it.id = ItemId(format!("idle-{i}"));
            it.title = format!("idle_{i}.rs");
            it.arguments.clear();
            it
        })
        .collect();
    s.search_page.status = SearchStatus::Ready;
    s.generation += 1;
}

#[test]
fn visible_idle_palette_requests_no_frames() {
    let cases: [(&str, PaletteMode, &str); 6] = [
        ("launcher-empty", PaletteMode::Launcher, ""),
        ("launcher-query", PaletteMode::Launcher, "見積"),
        ("files-empty", PaletteMode::FileSearch, ""),
        ("files-200", PaletteMode::FileSearch, "*"),
        ("launcher-200", PaletteMode::Launcher, "*"),
        ("clipboard", PaletteMode::Clipboard, ""),
    ];
    for (name, mode, q) in cases {
        let (animating, spring) = idle_frames(|s| {
            s.push_mode(mode);
            if q == "*" {
                s.set_query("a");
                s.refresh_results();
                if s.search_page.items.is_empty() && s.search_page.fallbacks.is_empty() {
                    s.set_query("");
                    s.refresh_results();
                }
                many_results(s, 200);
            } else {
                s.set_query(q);
                s.refresh_results();
            }
        });
        assert_eq!(animating, 0, "{name}: runtime kept animating while idle");
        assert_eq!(spring, 0, "{name}: palette spring kept moving while idle");
    }
}

#[test]
fn visible_idle_tile_launcher_and_settings_request_no_frames() {
    use friday_core::models::FridayWindowKind;

    use crate::state::{HotkeyTarget, SettingsCategory, TileDialog};
    type Setup = fn(&mut FridayUiState);
    let cases: [(&str, Setup); 7] = [
        ("tiles", |s| s.open_window(FridayWindowKind::TileLauncher)),
        ("tiles-pinned", |s| {
            s.open_window(FridayWindowKind::TileLauncher);
            s.tile_pinned = true;
        }),
        ("tiles-menu", |s| {
            s.open_window(FridayWindowKind::TileLauncher);
            s.tile_menu_open = true;
        }),
        ("tiles-grid-dialog", |s| {
            s.open_window(FridayWindowKind::TileLauncher);
            s.open_tile_grid_dialog();
        }),
        ("tiles-confirm", |s| {
            s.open_window(FridayWindowKind::TileLauncher);
            s.tile_dialog = Some(TileDialog::ConfirmCloseTab { tab: 0 });
        }),
        ("tiles-search", |s| {
            s.open_window(FridayWindowKind::TileLauncher);
            s.tile_search_open = true;
        }),
        ("settings-recording", |s| {
            s.open_window(FridayWindowKind::Settings);
            s.navigate_settings(SettingsCategory::General);
            s.toggle_hotkey_recording(HotkeyTarget::Palette);
        }),
    ];
    for (name, setup) in cases {
        let (animating, spring) = idle_frames(setup);
        assert_eq!(animating, 0, "{name}: runtime kept animating while idle");
        assert_eq!(spring, 0, "{name}: spring kept moving while idle");
    }
}

#[test]
fn visible_idle_folder_drilldown_requests_no_frames() {
    let (animating, spring) = idle_frames(|s| {
        s.set_query("見積");
        s.refresh_results();
        let idx = (0..s.selectable_count()).find(|&i| {
            s.selected = i;
            s.selected_folder_path().is_some()
        });
        if let Some(i) = idx {
            s.select(i);
            s.enter_selected_folder();
        }
        assert!(s.folder_drilldown.is_some());
    });
    assert_eq!(animating, 0, "breadcrumb kept animating while idle");
    assert_eq!(spring, 0);
}

#[test]
fn preview_ready_refreshes_preview_without_re_running_search() {
    use std::cell::Cell;
    use std::rc::Rc;

    use friday_core::mock::MockBackend;
    use friday_core::models::{
        ActionEntry, AiTurn, ClipboardEntry, ClipboardTypeFilter, FileTypeFilter, NoteDocument,
        PreviewData, SearchPage, SnippetEntry, SwitcherWindowItem, TaskEntry, TileTab,
    };
    use friday_core::services::{
        ActionResult, ActionService, FridayBackend, PreviewService, SearchService, WorkspaceService,
    };
    use friday_core::settings::FridaySettings;

    struct CountingPreviewBackend {
        inner: MockBackend,
        file_searches: Rc<Cell<usize>>,
        previews: Rc<Cell<usize>>,
        preview_ready: Rc<Cell<bool>>,
        background_ready: Rc<Cell<bool>>,
    }

    impl SearchService for CountingPreviewBackend {
        fn search_launcher(&self, g: u64, q: &str, e: bool) -> SearchPage {
            self.inner.search_launcher(g, q, e)
        }
        fn search_files(&self, g: u64, q: &str, f: FileTypeFilter, d: Option<&str>) -> SearchPage {
            self.file_searches.set(self.file_searches.get() + 1);
            self.inner.search_files(g, q, f, d)
        }
        fn search_clipboard(&self, q: &str, f: ClipboardTypeFilter) -> Vec<ClipboardEntry> {
            self.inner.search_clipboard(q, f)
        }
        fn search_snippets(&self, q: &str) -> Vec<SnippetEntry> {
            self.inner.search_snippets(q)
        }
        fn search_tasks(&self, q: &str, c: bool) -> Vec<TaskEntry> {
            self.inner.search_tasks(q, c)
        }
    }
    impl PreviewService for CountingPreviewBackend {
        fn preview_file(&self, id: &ItemId, cq: Option<&str>) -> PreviewData {
            self.previews.set(self.previews.get() + 1);
            self.inner.preview_file(id, cq)
        }
        fn preview_clipboard(&self, id: &ItemId) -> PreviewData {
            self.inner.preview_clipboard(id)
        }
        fn preview_snippet(&self, id: &ItemId) -> PreviewData {
            self.inner.preview_snippet(id)
        }
    }
    impl ActionService for CountingPreviewBackend {
        fn actions_for(&self, m: PaletteMode, id: &ItemId) -> Vec<ActionEntry> {
            self.inner.actions_for(m, id)
        }
        fn execute(&mut self, a: &str, id: &ItemId, ctrl: bool) -> ActionResult {
            self.inner.execute(a, id, ctrl)
        }
    }
    impl WorkspaceService for CountingPreviewBackend {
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
            self.inner.switcher_windows()
        }
        fn ai_turns(&self) -> &[AiTurn] {
            self.inner.ai_turns()
        }
        fn ask_ai(&mut self, p: &str) {
            self.inner.ask_ai(p)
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
    impl FridayBackend for CountingPreviewBackend {
        fn poll_background(&mut self) -> bool {
            self.background_ready.replace(false)
        }

        fn poll_preview_ready(&mut self) -> bool {
            self.preview_ready.replace(false)
        }
    }

    let file_searches = Rc::new(Cell::new(0));
    let previews = Rc::new(Cell::new(0));
    let preview_ready = Rc::new(Cell::new(false));
    let background_ready = Rc::new(Cell::new(false));
    let backend = CountingPreviewBackend {
        inner: MockBackend::new(),
        file_searches: Rc::clone(&file_searches),
        previews: Rc::clone(&previews),
        preview_ready: Rc::clone(&preview_ready),
        background_ready: Rc::clone(&background_ready),
    };
    let mut state = FridayUiState::with_backend(Box::new(backend));
    state.push_mode(PaletteMode::FileSearch);
    let searches_before = file_searches.get();
    let previews_before = previews.get();

    preview_ready.set(true);
    assert!(state.poll_backend());
    assert_eq!(
        file_searches.get(),
        searches_before,
        "async preview completion must never re-run a full file index search"
    );
    assert_eq!(
        previews.get(),
        previews_before + 1,
        "async preview completion should refresh only the preview pane"
    );

    state.window_visible = false;
    state.release_idle_caches();
    preview_ready.set(true);
    background_ready.set(true);
    assert!(!state.poll_backend());
    assert!(state.search_page.items.is_empty());
    assert_eq!(file_searches.get(), searches_before);
    assert_eq!(previews.get(), previews_before + 1);

    state.window_visible = true;
    assert!(state.poll_backend());
    assert_eq!(file_searches.get(), searches_before + 1);
    assert_eq!(previews.get(), previews_before + 2);
    assert!(!state.poll_backend());
}
