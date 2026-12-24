//! UI/UX parity fixes (AUDIT-UI-CLAUDE-01, C1–C4 + High): real paste / copy / focus / open
//! actions instead of mock HUDs, Notes edits that survive leaving the window, pinned clipboard
//! number slots, snippet / Quicklink argument expansion, folder drill-down by full path, card
//! actions, and the keyboard chords Friday binds. A spy over `MockBackend` records every action
//! the UI runs so each test asserts the exact backend call.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;

use friday_core::mock::MockBackend;
use friday_core::models::{
    ActionEntry, AiTurn, AiTurnStatus, ClipboardEntry, ClipboardTypeFilter, FileTypeFilter,
    FridayWindowKind, ItemId, NoteDocument, PaletteMode, PreviewData, SearchPage, SnippetEntry,
    SwitcherWindowItem, TaskEntry, UpdateStatus,
};
use friday_core::services::{
    ActionResult, ActionService, FridayBackend, PreviewService, SearchService, WorkspaceService,
};
use friday_core::settings::FridaySettings;
use friday_core::template::SnippetExpansion;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::state::{CALC_CONTINUE, CALC_COPY, CALC_COPY_EXPRESSION, COLOR_COPY_PREFIX};
use crate::{FridayUiState, root_view};

type Log = Rc<RefCell<Vec<String>>>;

const PASTE_TARGET: &str = "メモ帳";
const AI_ANSWER: &str = "東京の人口は約 1,400 万人です。";

struct Spy {
    inner: MockBackend,
    log: Log,
    turns: Vec<AiTurn>,
    /// Settings › 情報 update state the test drives (`update_status` returns a copy).
    update: Rc<RefCell<UpdateStatus>>,
    /// Folder previews come back with no children (「空のフォルダ」).
    empty_folder_preview: bool,
}

/// Folder paths the spy lists as empty / unreadable when browsed.
const EMPTY_FOLDER: &str = "\\空のフォルダ";
const UNREADABLE_FOLDER: &str = "\\開けないフォルダ";

impl Spy {
    fn push(&self, entry: impl Into<String>) {
        self.log.borrow_mut().push(entry.into());
    }
}

impl SearchService for Spy {
    fn search_launcher(&self, generation: u64, query: &str, simulate_empty: bool) -> SearchPage {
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
        self.push(format!(
            "search_files scope={}",
            folder_scope.unwrap_or("-")
        ));
        // Sentinel folders: an empty one and one that can't be read (the mock ignores scopes).
        if let Some(scope) = folder_scope
            && (scope.ends_with(EMPTY_FOLDER) || scope.ends_with(UNREADABLE_FOLDER))
        {
            return SearchPage {
                generation,
                status: friday_core::models::SearchStatus::EmptyNoResults,
                items: Vec::new(),
                fallbacks: Vec::new(),
                total_count: 0,
                status_notice: scope
                    .ends_with(UNREADABLE_FOLDER)
                    .then(|| friday_core::file_search::FOLDER_UNREADABLE_MESSAGE.to_owned()),
            };
        }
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

impl PreviewService for Spy {
    fn preview_file(&self, id: &ItemId, content_query: Option<&str>) -> PreviewData {
        let mut data = self.inner.preview_file(id, content_query);
        // The first mock folder previews as empty when the test asks for it.
        if self.empty_folder_preview
            && let friday_core::models::PreviewContent::Folder {
                items,
                remaining_count,
            } = &mut data.content
        {
            items.clear();
            *remaining_count = 0;
        }
        data
    }
    fn preview_clipboard(&self, id: &ItemId) -> PreviewData {
        self.inner.preview_clipboard(id)
    }
    fn preview_snippet(&self, id: &ItemId) -> PreviewData {
        self.inner.preview_snippet(id)
    }
}

impl ActionService for Spy {
    fn actions_for(&self, mode: PaletteMode, id: &ItemId) -> Vec<ActionEntry> {
        self.inner.actions_for(mode, id)
    }
    fn execute(&mut self, action_id: &str, target: &ItemId, confirmed: bool) -> ActionResult {
        self.push(format!("execute {action_id} {}", target.0));
        self.inner.execute(action_id, target, confirmed)
    }
}

impl WorkspaceService for Spy {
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
    fn switcher_windows(&self) -> &[SwitcherWindowItem] {
        self.inner.switcher_windows()
    }
    fn ai_turns(&self) -> &[AiTurn] {
        &self.turns
    }
    fn ask_ai(&mut self, prompt: &str) {
        self.push(format!("ask {prompt}"));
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

impl FridayBackend for Spy {
    fn notify_note_saved(&mut self, index: usize) -> Result<(), String> {
        self.push(format!("note-saved {index}"));
        Ok(())
    }
    fn remember_foreground_window(&mut self) {
        self.push("remember-foreground");
    }
    fn paste_target_name(&self) -> Option<String> {
        Some(PASTE_TARGET.to_owned())
    }
    fn expand_snippet(
        &self,
        id: &ItemId,
        values: &HashMap<String, String>,
    ) -> Option<SnippetExpansion> {
        self.inner.expand_snippet(id, values)
    }
    fn open_notes_folder(&self) -> Result<String, String> {
        self.push("open-notes-folder");
        Ok("ノートフォルダを開きました".to_owned())
    }
    fn set_simulate_content_loading(&mut self, enabled: bool) {
        self.inner.set_simulate_content_loading(enabled);
    }
    fn update_status(&self) -> UpdateStatus {
        self.update.borrow().clone()
    }
    fn check_for_updates(&mut self, user_initiated: bool) {
        self.push(format!("check-updates {user_initiated}"));
        let mut st = self.update.borrow_mut();
        st.busy = true;
        st.status_text = "更新を確認しています…".to_owned();
    }
    fn restart_into_update(&mut self) -> Result<(), String> {
        self.push("restart-update");
        if self.update.borrow().ready_version.is_some() {
            Ok(())
        } else {
            Err("用意できた更新はありません".to_owned())
        }
    }
}

struct Ui {
    rt: Runtime<FridayUiState>,
    t: f64,
    log: Log,
    update: Rc<RefCell<UpdateStatus>>,
}

impl Ui {
    fn new() -> Self {
        Self::build(false)
    }

    /// `empty_folder_preview`: folder previews list no children.
    fn build(empty_folder_preview: bool) -> Self {
        let log: Log = Rc::default();
        let update: Rc<RefCell<UpdateStatus>> = Rc::new(RefCell::new(UpdateStatus {
            current_version: "0.2.0".to_owned(),
            ..UpdateStatus::default()
        }));
        let spy = Spy {
            inner: MockBackend::new(),
            log: log.clone(),
            update: update.clone(),
            empty_folder_preview,
            turns: vec![AiTurn {
                question: "東京の人口は？".to_owned(),
                answer_markdown: AI_ANSWER.to_owned(),
                provider: "Claude".to_owned(),
                status: AiTurnStatus::Done,
            }],
        };
        let state = FridayUiState::with_backend(Box::new(spy));
        crate::rune_compat::ensure_runtime_hooks();
        let mut rt = Runtime::new(state, root_view, (750.0, 475.0), Env::new(true, 1.0));
        rt.frame(0.0);
        Self {
            rt,
            t: 0.0,
            log,
            update,
        }
    }

    fn has(&self, key: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    /// The right preview column and its stage (whichever variant the selection shows).
    /// Re-renders after the test changed backend state behind the UI (the app's poll does this).
    fn refresh(&mut self) {
        self.with(|_| {});
        self.settle();
    }

    fn pane_and_stage(&self) -> ([f32; 4], [f32; 4]) {
        let stage = ["preview-stage", "preview-text", "skel-stage"]
            .into_iter()
            .find(|k| self.has(k))
            .unwrap_or_else(|| panic!("no preview stage"));
        (self.rect("preview-pane"), self.rect(stage))
    }

    fn frame(&mut self) {
        self.t += 1.0 / 60.0;
        self.rt.frame(self.t);
    }

    fn settle(&mut self) {
        for _ in 0..90 {
            self.frame();
        }
    }

    fn state(&self) -> &FridayUiState {
        &self.rt.state
    }

    fn with(&mut self, f: impl FnOnce(&mut FridayUiState)) {
        self.rt.update(|s, _| f(s));
        self.frame();
    }

    fn press(&mut self, key: Key, mods: Mods) -> bool {
        let ev = KeyEvent { key, mods };
        let mut handled = false;
        self.rt.update(|s, tx| handled = s.handle_key(&ev, tx));
        self.frame();
        handled
    }

    fn key(&mut self, key: Key) -> bool {
        self.press(key, Mods::default())
    }

    fn ctrl_key(&mut self, key: Key) -> bool {
        self.press(key, ctrl())
    }

    fn ctrl(&mut self, c: char) -> bool {
        self.press(Key::Command(c), ctrl())
    }

    fn mode(&mut self, m: PaletteMode) {
        self.with(|s| s.push_mode(m));
        self.settle();
    }

    fn query(&mut self, q: &str) {
        let q = q.to_owned();
        self.with(move |s| {
            s.set_query(&q);
            s.refresh_results();
        });
    }

    /// Selects the Launcher / File Search row whose item id is `id`.
    fn select_id(&mut self, id: &str) {
        let id = id.to_owned();
        self.with(move |s| {
            let offset = match s.mode {
                PaletteMode::Launcher => {
                    usize::from(s.calc_card.is_some()) + usize::from(s.color_card.is_some())
                }
                _ => 0,
            };
            let pos = s
                .search_page
                .items
                .iter()
                .chain(&s.search_page.fallbacks)
                .position(|i| i.id.0 == id)
                .unwrap_or_else(|| panic!("{id} not listed"));
            s.select(offset + pos);
        });
    }

    fn log(&self) -> Vec<String> {
        self.log.borrow().clone()
    }

    fn executed(&self, prefix: &str) -> bool {
        self.log.borrow().iter().any(|e| e.starts_with(prefix))
    }

    fn clear_log(&self) {
        self.log.borrow_mut().clear();
    }

    fn rect(&self, key: &str) -> [f32; 4] {
        self.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("no element keyed {key}"))
    }

    fn click(&mut self, key: &str) {
        self.settle();
        let r = self.rect(key);
        let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        self.rt.pointer_move(x, y);
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.frame();
    }

    fn shows_text(&self, needle: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains(needle)))
    }
}

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        cmd: true,
        ..Default::default()
    }
}

fn shift() -> Mods {
    Mods {
        shift: true,
        ..Default::default()
    }
}

// ── C1 Notes ────────────────────────────────────────────────────────────────

#[test]
fn notes_edit_survives_leaving_the_window() {
    let mut ui = Ui::new();
    ui.with(|s| s.open_window(FridayWindowKind::Notes));
    ui.with(|s| {
        s.note_editor.replace_text("書きかけのメモ".to_owned());
        s.note_dirty = true;
    });
    // Alt+1 (any window switch) leaves Notes: the edit is saved, not dropped.
    ui.press(
        Key::Text("1".into()),
        Mods {
            alt: true,
            ..Default::default()
        },
    );
    assert_eq!(ui.state().active_window, FridayWindowKind::Palette);
    assert_eq!(ui.state().backend.notes()[0].body, "書きかけのメモ");
    assert!(ui.executed("note-saved 0"));

    // Re-opening Notes while it is already open keeps the edit too.
    ui.with(|s| s.open_window(FridayWindowKind::Notes));
    ui.with(|s| s.note_editor.replace_text("二回目".to_owned()));
    ui.with(|s| s.open_window(FridayWindowKind::Notes));
    assert_eq!(ui.state().note_editor.text, "二回目");
    assert_eq!(ui.state().backend.notes()[0].body, "二回目");
}

#[test]
fn notes_leaving_from_elsewhere_never_writes_a_stale_buffer() {
    let mut ui = Ui::new();
    // Not in Notes: a stale editor buffer must not overwrite note 0.
    ui.with(|s| s.note_editor.replace_text("古いバッファ".to_owned()));
    let before = ui.state().backend.notes()[0].body.clone();
    ui.with(|s| s.open_window(FridayWindowKind::Settings));
    ui.with(|s| s.commit_note_if_open());
    assert_eq!(ui.state().backend.notes()[0].body, before);
}

#[test]
fn notes_view_has_no_mock_labels_and_opens_the_real_folder() {
    let mut ui = Ui::new();
    ui.with(|s| s.open_window(FridayWindowKind::Notes));
    ui.settle();
    assert!(!ui.shows_text("モック"), "no fake mock labels in Notes");
    assert!(!ui.shows_text("保存済み"));
    ui.click("note-folder");
    assert!(ui.executed("open-notes-folder"));
    assert!(!ui.state().hud.as_ref().is_some_and(|h| h.is_error));
}

#[test]
fn new_note_titles_never_collide() {
    let mut ui = Ui::new();
    ui.with(|s| s.open_window(FridayWindowKind::Notes));
    ui.with(|s| {
        let n = s.backend.notes().len() + 1;
        s.backend.notes_mut()[0].title = format!("新しいメモ {n}");
    });
    ui.with(|s| s.new_note());
    ui.with(|s| s.new_note());
    let notes = ui.state().backend.notes();
    let mut titles: Vec<&str> = notes.iter().map(|n| n.title.as_str()).collect();
    let mut ids: Vec<&str> = notes.iter().map(|n| n.id.as_str()).collect();
    let (nt, ni) = (titles.len(), ids.len());
    titles.sort_unstable();
    titles.dedup();
    ids.sort_unstable();
    ids.dedup();
    assert_eq!(titles.len(), nt, "unique titles: {titles:?}");
    assert_eq!(ids.len(), ni, "unique ids: {ids:?}");
}

// ── C2 Clipboard ────────────────────────────────────────────────────────────

#[test]
fn clipboard_enter_pastes_into_the_remembered_app_and_hides() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Clipboard);
    assert!(ui.shows_text(&format!("{PASTE_TARGET} に貼り付け")));
    assert!(!ui.shows_text("エクスプローラー に貼り付け"));
    let id = ui.state().clipboard_items[1].id.0.clone();
    ui.with(|s| s.select(1));
    ui.key(Key::Enter);
    assert!(
        ui.executed(&format!("execute paste {id}")),
        "{:?}",
        ui.log()
    );
    assert!(ui.state().hide_requested);

    ui.with(|s| s.hide_requested = false);
    ui.clear_log();
    ui.ctrl_key(Key::Enter);
    assert!(
        ui.executed(&format!("execute copy-text {id}")),
        "{:?}",
        ui.log()
    );
    assert!(!ui.executed("execute paste "));
    assert!(
        ui.state().hide_requested,
        "copy-only dismisses too (Friday)"
    );
}

#[test]
fn clipboard_popover_names_the_paste_target() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Clipboard);
    ui.ctrl('k');
    ui.settle();
    assert!(ui.state().popover_open);
    assert!(ui.shows_text(&format!("{PASTE_TARGET} に貼り付け")));
}

#[test]
fn clipboard_ctrl_period_pins_and_ctrl_delete_deletes() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Clipboard);
    let id = ui.state().clipboard_items[1].id.0.clone();
    ui.with(|s| s.select(1));
    ui.ctrl('.');
    assert!(ui.executed(&format!("execute pin {id}")), "{:?}", ui.log());
    ui.clear_log();
    let sel = ui.state().selected;
    let id = ui.state().clipboard_items[sel].id.0.clone();
    ui.ctrl_key(Key::Delete);
    assert!(
        ui.executed(&format!("execute delete_clip {id}")),
        "{:?}",
        ui.log()
    );
    assert!(ui.state().confirm_dialog.is_some(), "mock asks first");
}

#[test]
fn ctrl_c_copies_the_selected_clip_unless_text_is_selected() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Clipboard);
    let id = ui.state().clipboard_items[1].id.0.clone();
    ui.with(|s| s.select(1));
    ui.clear_log();
    assert!(ui.ctrl('c'), "Ctrl+C on a clip is taken");
    assert!(
        ui.executed(&format!("execute copy-text {id}")),
        "{:?}",
        ui.log()
    );
    assert!(ui.state().hide_requested, "copy dismisses like Ctrl+Enter");

    // Selected text in the search box: the field's own text copy wins; no item copy runs.
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Clipboard);
    ui.with(|s| {
        s.query.replace_text("abc");
        s.query.set_selection(0, 3);
    });
    ui.clear_log();
    assert!(!ui.ctrl('c'), "left to the text field");
    assert!(!ui.executed("execute copy-text"), "{:?}", ui.log());
    assert!(!ui.state().hide_requested);
}

#[test]
fn ctrl_c_copies_file_search_rows_and_calculator_results() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    ui.clear_log();
    assert!(ui.ctrl('c'));
    assert!(ui.executed("execute copy-file "), "{:?}", ui.log());

    let mut ui = Ui::new();
    ui.query("12*3");
    assert!(ui.state().selected_calc_card().is_some());
    ui.clear_log();
    assert!(ui.ctrl('c'));
    assert!(ui.executed("execute copy-text "), "{:?}", ui.log());

    // Plain Launcher rows have no plain-copy action: Ctrl+C is left alone.
    let mut ui = Ui::new();
    ui.query("chro");
    ui.clear_log();
    assert!(!ui.ctrl('c'));
    assert!(!ui.executed("execute"), "{:?}", ui.log());
}

// ── C3 Snippets & Quicklinks ────────────────────────────────────────────────

#[test]
fn snippet_without_arguments_pastes_or_copies_and_hides() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Snippets);
    let idx = ui
        .state()
        .snippet_items
        .iter()
        .position(|s| s.arguments.is_empty())
        .expect("a snippet without arguments");
    let id = ui.state().snippet_items[idx].id.0.clone();
    ui.with(|s| s.select(idx));
    ui.key(Key::Enter);
    assert!(ui.executed(&format!("execute paste_snippet {id}")));
    assert!(ui.state().hide_requested);

    ui.with(|s| s.hide_requested = false);
    ui.clear_log();
    ui.ctrl_key(Key::Enter);
    assert!(ui.executed(&format!("execute copy-text {id}")));
    assert!(ui.state().hide_requested);
}

#[test]
fn snippet_arguments_expand_and_paste_the_filled_text() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Snippets);
    let idx = ui
        .state()
        .snippet_items
        .iter()
        .position(|s| s.id.0 == "snip:mtg")
        .expect("mock meeting snippet");
    ui.with(|s| s.select(idx));
    assert_eq!(ui.state().active_args.len(), 2);

    // Missing values: nothing runs, the first empty field is flagged.
    ui.key(Key::Enter);
    assert!(!ui.executed("execute "));
    assert_eq!(ui.state().focused_arg, Some(0));
    assert!(!ui.state().hide_requested);

    ui.with(|s| {
        s.active_args[0].1.replace_text("定例会議".to_owned());
        s.active_args[1].1.replace_text("第2会議室".to_owned());
    });
    ui.key(Key::Enter);
    let log = ui.log();
    let pasted = log
        .iter()
        .find_map(|e| e.strip_prefix("execute paste_snippet "))
        .unwrap_or_else(|| panic!("paste_snippet ran: {log:?}"));
    assert!(pasted.contains("件名: 定例会議 のご案内"), "{pasted}");
    assert!(pasted.contains("場所: 第2会議室"), "{pasted}");
    assert!(!pasted.contains("{date}"), "dates expand: {pasted}");
    assert!(ui.state().hide_requested);
    assert!(ui.state().active_args[0].1.text.is_empty());
    assert_eq!(ui.state().active_args[1].1.text, "第1会議室");
}

#[test]
fn snippet_preview_shows_the_live_expansion() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Snippets);
    let idx = ui
        .state()
        .snippet_items
        .iter()
        .position(|s| s.id.0 == "snip:mtg")
        .expect("mock meeting snippet");
    ui.with(|s| s.select(idx));
    ui.settle();
    assert!(ui.shows_text("日時: "), "preview shows the snippet");
    assert!(
        !ui.shows_text("{date}"),
        "the preview is expanded, not the raw template"
    );
}

#[test]
fn quicklink_arguments_fill_the_template_and_open_it() {
    let mut ui = Ui::new();
    ui.query("社内ポータル");
    ui.select_id("ql:portal");
    assert_eq!(ui.state().active_args.len(), 1);
    ui.key(Key::Enter);
    assert!(
        !ui.executed("execute "),
        "a required argument blocks the launch"
    );
    assert_eq!(ui.state().focused_arg, Some(0));
    assert!(ui.state().hud.is_none());

    ui.with(|s| s.active_args[0].1.replace_text("rust book".to_owned()));
    ui.key(Key::Enter);
    assert!(
        ui.executed("execute open https://portal.example.com/search?q=rust%20book"),
        "{:?}",
        ui.log()
    );
}

// ── C4 Window switcher ──────────────────────────────────────────────────────

#[test]
fn switcher_retains_search_after_release_and_hops_to_the_prior_window() {
    let mut ui = Ui::new();
    ui.with(|s| {
        s.open_window(FridayWindowKind::WindowSwitcher);
        assert_eq!(s.switcher_selected, 1);
        s.switcher.holding = true;
    });
    ui.key(Key::Text("3".into()));
    assert_eq!(ui.state().switcher_selected, 2);
    assert!(!ui.executed("execute focus"));
    ui.with(|s| s.switcher_release());
    assert!(ui.executed("execute focus w3"));

    ui.clear_log();
    ui.with(|s| {
        s.open_window(FridayWindowKind::WindowSwitcher);
        s.switcher.holding = true;
        s.switcher.monitor = 2;
        s.switcher_toggle_filter(true);
        assert_eq!(s.switcher_matches().len(), 2);
        s.switcher_set_query("ＦＲＩＤＡＹ".into());
        assert_eq!(s.switcher_matches()[0].id, "w4");
        s.switcher_release();
    });
    assert_eq!(ui.state().active_window, FridayWindowKind::WindowSwitcher);
    assert!(!ui.executed("execute focus"));
    ui.key(Key::Enter);
    assert!(ui.executed("execute focus w4"));
}

#[test]
fn switcher_geometry_centers_in_a_negative_origin_scaled_work_area() {
    use friday_core::window_layout::{PixelRect, WorkArea};

    let mut ui = Ui::new();
    ui.with(|s| {
        s.open_window(FridayWindowKind::WindowSwitcher);
        s.switcher.work_area = Some(WorkArea {
            bounds: PixelRect::new(-1920, -140, 0, 940),
            dpi: 144,
        });
        let size = s.switcher_size();
        assert_eq!(size, (1075.0, 514.0));
        assert_eq!(s.switcher_position(size), Some((-1766, 14)));
    });
}

#[test]
fn switcher_number_keys_and_clicks_focus_the_real_window() {
    let mut ui = Ui::new();
    ui.with(|s| s.open_window(FridayWindowKind::WindowSwitcher));
    ui.settle();
    let wins: Vec<String> = ui
        .state()
        .backend
        .switcher_windows()
        .iter()
        .map(|w| w.id.clone())
        .collect();
    assert!(wins.len() >= 2);
    ui.key(Key::Text("2".into()));
    assert!(
        ui.executed(&format!("execute focus {}", wins[1])),
        "{:?}",
        ui.log()
    );
    assert!(ui.state().hide_requested);
    assert_eq!(ui.state().active_window, FridayWindowKind::Palette);

    ui.with(|s| {
        s.hide_requested = false;
        s.open_window(FridayWindowKind::WindowSwitcher);
    });
    ui.clear_log();
    ui.click("switch-card-0");
    assert!(
        ui.executed(&format!("execute focus {}", wins[0])),
        "{:?}",
        ui.log()
    );
    assert!(ui.state().hide_requested);
    assert!(
        !ui.state()
            .hud
            .as_ref()
            .is_some_and(|h| h.message.contains("モック"))
    );

    // A number past the last card does nothing.
    ui.with(|s| {
        s.hide_requested = false;
        s.open_window(FridayWindowKind::WindowSwitcher);
    });
    ui.clear_log();
    if wins.len() < 10 {
        ui.key(Key::Text("0".into()));
        assert!(!ui.executed("execute focus"));
    }
}

#[test]
fn switcher_ime_number_uses_the_list_before_inserting_the_digit() {
    let mut ui = Ui::new();
    ui.with(|s| {
        s.open_window(FridayWindowKind::WindowSwitcher);
        // A collapsed header (zero height, opacity 0) cannot take Rune focus, so show the field
        // the way the C# box is when the user is typing, then focus it for the IME commit.
        s.switcher.searching = true;
    });
    ui.rt.window_focus(true);
    ui.rt
        .update(|_, tx| tx.focus_when_shown("switcher-query", false));
    ui.frame();
    ui.rt.ime(rune::Ime::Commit("2".into()));
    ui.frame();
    assert!(ui.executed("execute focus w2"), "{:?}", ui.log());
    assert!(ui.state().switcher.query.text.is_empty());
}

#[test]
fn switcher_drops_alt_code_text_while_waiting_for_modifier_release() {
    let mut ui = Ui::new();
    ui.with(|s| {
        s.open_window(FridayWindowKind::WindowSwitcher);
        s.switcher.holding = true;
        s.switcher.shortcut = Some("Alt+F19".parse().unwrap());
    });
    for text in ["A", " "] {
        ui.rt.key(KeyEvent {
            key: Key::Text(text.into()),
            mods: Mods::default(),
        });
        ui.frame();
    }
    assert!(ui.state().switcher.holding);
    assert!(ui.state().switcher.query.text.is_empty());
    ui.with(|s| s.switcher_release());
    assert!(ui.executed("execute focus w2"));
}

#[test]
fn switcher_palette_menu_action_opens_the_switcher() {
    let mut ui = Ui::new();
    ui.with(|s| {
        s.popover_open = true;
        let id = ItemId::from(friday_core::window_switch::COMMAND_ID);
        assert!(s.run_action("open", &id, false));
        assert!(!s.popover_open);
        assert_eq!(s.active_window, FridayWindowKind::WindowSwitcher);
    });
}

// ── High: cards, fallbacks, folders, AI ─────────────────────────────────────

#[test]
fn calculator_card_copies_continues_and_offers_actions() {
    let mut ui = Ui::new();
    ui.query("2+3*4");
    assert!(ui.state().calc_card.is_some());
    ui.key(Key::Enter);
    assert!(ui.executed("execute copy-text 14"), "{:?}", ui.log());
    // C# `CopyToClipboard(c.Answer, "答えをコピーしました")` keeps the palette open.
    assert!(!ui.state().hide_requested);

    ui.with(|s| s.hide_requested = false);
    ui.ctrl('k');
    let ids: Vec<String> = ui
        .state()
        .popover_actions
        .iter()
        .map(|a| a.id.clone())
        .collect();
    assert_eq!(ids, [CALC_COPY, CALC_CONTINUE, CALC_COPY_EXPRESSION]);
    ui.clear_log();
    ui.with(|s| s.popover_selected = 2);
    ui.key(Key::Enter);
    assert!(
        ui.executed("execute copy-text 2+3*4 = 14"),
        "{:?}",
        ui.log()
    );

    // Ctrl+Shift+Enter (the chord the menu shows) copies 「式 = 答え」 too.
    ui.with(|s| s.hide_requested = false);
    ui.clear_log();
    ui.press(
        Key::Enter,
        Mods {
            ctrl: true,
            cmd: true,
            shift: true,
            ..Default::default()
        },
    );
    assert!(
        ui.executed("execute copy-text 2+3*4 = 14"),
        "{:?}",
        ui.log()
    );
    assert!(
        !ui.state().hide_requested,
        "C# `CopyToClipboard` stays open"
    );

    ui.ctrl_key(Key::Enter);
    let next = friday_core::calculator::continuation_query("14").expect("continuable");
    assert_eq!(
        ui.state().query.text,
        next,
        "Ctrl+Enter continues from the answer"
    );
    assert_eq!(
        ui.state().calc_card.as_ref().map(|c| c.answer.as_str()),
        Some("14")
    );
    assert!(
        !ui.state().hide_requested,
        "continuing keeps the palette open"
    );
}

#[test]
fn calculator_unit_conversion_offers_copy_with_unit() {
    let mut ui = Ui::new();
    let found = ["1 km to m", "1km to m", "1 km in m", "1km m"]
        .into_iter()
        .find(|q| {
            friday_core::calculator::try_evaluate_calc(q, false, true)
                .is_some_and(|c| c.unit.is_some())
        })
        .expect("a unit conversion query");
    ui.query(found);
    ui.ctrl('k');
    assert!(
        ui.state()
            .popover_actions
            .iter()
            .any(|a| a.id == crate::state::CALC_COPY_UNIT)
    );
}

#[test]
fn calculator_error_is_copied_like_an_answer() {
    let mut ui = Ui::new();
    let q = ["1/0", "2^99999", "(1+"].into_iter().find(|q| {
        friday_core::calculator::try_evaluate_calc(q, false, true).is_some_and(|c| c.is_error)
    });
    let Some(q) = q else {
        return;
    };
    ui.query(q);
    ui.key(Key::Enter);
    // C# `CalculatorQuery.BuildCard` puts the error text in `Answer`; Enter copies it as usual.
    assert!(ui.executed("execute copy-text"));
    assert!(!ui.state().hide_requested);
}

#[test]
fn color_card_copies_primary_and_offers_every_format() {
    let mut ui = Ui::new();
    ui.query("#ff8000");
    assert!(ui.state().color_card.is_some());
    ui.key(Key::Enter);
    assert!(ui.executed("execute copy-text #FF8000"), "{:?}", ui.log());
    assert!(ui.state().hide_requested);

    ui.with(|s| s.hide_requested = false);
    ui.ctrl('k');
    let offered = ui
        .state()
        .color_card
        .as_ref()
        .unwrap()
        .offered_conversions();
    assert_eq!(ui.state().popover_actions.len(), offered.len());
    assert!(
        ui.state()
            .popover_actions
            .iter()
            .all(|a| a.id.starts_with(COLOR_COPY_PREFIX))
    );
    let oklch = offered
        .iter()
        .position(|(f, _)| *f == friday_core::calculator::ColorFormat::Oklch)
        .expect("Oklch offered");
    ui.clear_log();
    ui.with(|s| s.popover_selected = oklch);
    ui.key(Key::Enter);
    assert!(
        ui.executed(&format!("execute copy-text {}", offered[oklch].1)),
        "{:?}",
        ui.log()
    );
}

#[test]
fn file_search_fallback_keeps_the_query() {
    let mut ui = Ui::new();
    ui.query("見積書");
    ui.select_id("fb:files");
    ui.key(Key::Enter);
    assert_eq!(ui.state().mode, PaletteMode::FileSearch);
    assert_eq!(ui.state().query.text, "見積書");
}

#[test]
fn folder_drilldown_uses_full_paths_and_climbs_one_level_at_a_time() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    ui.query("見積");
    let folder = ui
        .state()
        .search_page
        .items
        .iter()
        .find(|i| i.kind == friday_core::models::ItemKind::Folder)
        .cloned()
        .expect("a folder result");
    ui.select_id(&folder.id.0.clone());
    ui.key(Key::Tab);
    assert_eq!(
        ui.state().folder_drilldown.as_deref(),
        Some(folder.target_path.as_str())
    );
    assert!(ui.executed(&format!("search_files scope={}", folder.target_path)));
    ui.settle();
    assert!(ui.shows_text(crate::state::folder_display_name(&folder.target_path)));

    // A child folder drills in by its full path; the parent stays on the stack.
    let child = format!("{}\\2026", folder.target_path);
    ui.with(|s| s.enter_folder(&child));
    assert_eq!(ui.state().folder_drilldown.as_deref(), Some(child.as_str()));
    let levels: Vec<Option<&str>> = ui
        .state()
        .folder_stack
        .iter()
        .map(|e| e.folder_path.as_deref())
        .collect();
    assert_eq!(levels, [None, Some(folder.target_path.as_str())]);

    ui.key(Key::Escape);
    assert_eq!(
        ui.state().folder_drilldown.as_deref(),
        Some(folder.target_path.as_str()),
        "Esc climbs one level"
    );
    ui.key(Key::Backspace);
    assert_eq!(
        ui.state().folder_drilldown,
        None,
        "Backspace climbs to the top"
    );
    assert_eq!(ui.state().mode, PaletteMode::FileSearch);
    assert_eq!(
        ui.state().query.text,
        "見積",
        "the top level's query comes back"
    );
}

#[test]
fn folder_preview_children_open_and_drill_by_full_path() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    ui.query("見積");
    let folder = ui
        .state()
        .search_page
        .items
        .iter()
        .find(|i| i.kind == friday_core::models::ItemKind::Folder)
        .cloned()
        .expect("a folder result");
    ui.select_id(&folder.id.0.clone());
    ui.settle();
    let preview = ui.state().preview.clone();
    let friday_core::models::PreviewContent::Folder { items, .. } = &preview.content else {
        panic!("folder preview, got {:?}", preview.content);
    };
    let file = items.iter().position(|c| !c.is_dir).expect("a child file");
    let name = items[file].name.clone();
    ui.click(&format!("folder-child-{file}"));
    assert!(
        ui.executed(&format!("execute open {}\\{name}", folder.target_path)),
        "{:?}",
        ui.log()
    );
    assert!(
        ui.state().hide_requested,
        "opening a file dismisses the palette"
    );
    if let Some(dir) = items.iter().position(|c| c.is_dir) {
        let dir_name = items[dir].name.clone();
        ui.with(|s| s.hide_requested = false);
        ui.click(&format!("folder-child-{dir}"));
        assert_eq!(
            ui.state().folder_drilldown.as_deref(),
            Some(format!("{}\\{dir_name}", folder.target_path).as_str())
        );
    }
}

#[test]
fn ai_empty_enter_copies_the_last_answer() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Ai);
    ui.key(Key::Enter);
    assert!(
        ui.executed(&format!("execute copy-text {AI_ANSWER}")),
        "{:?}",
        ui.log()
    );
    assert!(
        !ui.state()
            .hud
            .as_ref()
            .is_some_and(|h| h.message.contains("モック"))
    );
}

// ── High: keyboard ──────────────────────────────────────────────────────────

#[test]
fn shortcut_recorder_captures_global_chords() {
    let mut ui = Ui::new();
    ui.with(|s| {
        s.open_window(FridayWindowKind::Settings);
        s.recording_hotkey = true;
    });
    ui.ctrl(',');
    assert_eq!(ui.state().active_window, FridayWindowKind::Settings);
    assert_eq!(ui.state().backend.settings().palette_hotkey, "Ctrl+,");

    ui.with(|s| s.recording_hotkey = true);
    ui.press(
        Key::Text("3".into()),
        Mods {
            alt: true,
            ..Default::default()
        },
    );
    assert_eq!(ui.state().active_window, FridayWindowKind::Settings);
    assert_eq!(ui.state().backend.settings().palette_hotkey, "Alt+3");
}

#[test]
fn shift_escape_returns_to_root_from_any_depth() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    ui.with(|s| {
        s.enter_folder("W:\\営業部");
        s.enter_folder("W:\\営業部\\見積");
    });
    ui.query("abc");
    ui.ctrl('k');
    ui.press(Key::Escape, shift());
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
    assert!(ui.state().folder_drilldown.is_none() && ui.state().folder_stack.is_empty());
    assert!(ui.state().query.text.is_empty() && !ui.state().popover_open);

    // Arguments focused in the Launcher: Shift+Esc still lands on the root search.
    ui.query("社内ポータル");
    ui.select_id("ql:portal");
    ui.with(|s| s.focused_arg = Some(0));
    ui.press(Key::Escape, shift());
    assert_eq!(ui.state().focused_arg, None);
    assert!(ui.state().query.text.is_empty());
    assert!(!ui.state().hide_requested, "Shift+Esc never hides");
}

#[test]
fn launcher_ctrl_enter_reveals_and_ctrl_shift_c_copies_the_path() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    ui.query("見積");
    let id = ui.state().search_page.items[0].id.0.clone();
    ui.ctrl_key(Key::Enter);
    assert!(
        ui.executed(&format!("execute reveal {id}")),
        "{:?}",
        ui.log()
    );
    assert!(!ui.executed("execute open"), "Ctrl+Enter is not Enter");
    ui.clear_log();
    ui.press(
        Key::Command('c'),
        Mods {
            ctrl: true,
            cmd: true,
            shift: true,
            ..Default::default()
        },
    );
    assert!(
        ui.executed(&format!("execute copy_path {id}")),
        "{:?}",
        ui.log()
    );
    ui.clear_log();
    ui.ctrl_key(Key::Delete);
    assert!(
        ui.executed(&format!("execute trash {id}")),
        "{:?}",
        ui.log()
    );
    assert!(ui.state().confirm_dialog.is_some());
}

#[test]
fn tasks_tab_opens_the_source_note() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Tasks);
    // C# `_showDoneTasks` starts false; note:2's task is done, so show done tasks (Ctrl+D).
    ui.ctrl('d');
    let idx = ui
        .state()
        .task_items
        .iter()
        .position(|t| t.note_id == "note:2")
        .expect("a task from note:2");
    ui.with(|s| s.select(idx));
    let note0 = ui.state().backend.notes()[0].body.clone();
    ui.with(|s| s.note_editor.replace_text("無関係なバッファ".to_owned()));
    ui.key(Key::Tab);
    assert_eq!(ui.state().active_window, FridayWindowKind::Notes);
    let note_idx = ui.state().active_note_idx;
    assert_eq!(ui.state().backend.notes()[note_idx].id, "note:2");
    assert_eq!(
        ui.state().note_editor.text,
        ui.state().backend.notes()[note_idx].body
    );
    assert_eq!(ui.state().backend.notes()[0].body, note0, "no stale write");
}

// ---- Right preview pane: one size in every File Search state (C# `FilePane`, ADR-0019) ----

/// Asserts the split's list column is `FILE_LIST_WIDTH` and the preview column / fixed-aspect stage
/// match `want` (the first state measured).
fn assert_same_pane(ui: &Ui, what: &str, want: &mut Option<([f32; 4], [f32; 4])>) {
    let left = ui.rect("split-left");
    assert_eq!(
        left[2],
        crate::tokens::dim::FILE_LIST_WIDTH,
        "{what}: list width"
    );
    let (pane, stage) = ui.pane_and_stage();
    assert!(
        (stage[3] - stage[2] / crate::palette::split::PREVIEW_ASPECT).abs() < 1.0,
        "{what}: stage {stage:?} lost its aspect"
    );
    match want {
        None => *want = Some((pane, stage)),
        Some((p, st)) => {
            assert_eq!(
                (pane[0], pane[2]),
                (p[0], p[2]),
                "{what}: preview column moved"
            );
            assert_eq!(
                (stage[0], stage[1], stage[2], stage[3]),
                (st[0], st[1], st[2], st[3]),
                "{what}: preview stage changed size"
            );
        }
    }
}

#[test]
fn right_pane_keeps_one_size_for_files_folders_drill_in_and_loading() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    // Blank query: recent items (files and a folder), as the 「files」 scene.
    let items = ui.state().search_page.items.clone();
    let file = items
        .iter()
        .find(|i| i.kind != friday_core::models::ItemKind::Folder)
        .expect("a file result")
        .clone();
    let folder = items
        .iter()
        .find(|i| i.kind == friday_core::models::ItemKind::Folder)
        .expect("a folder result")
        .clone();
    let mut want = None;

    ui.select_id(&file.id.0);
    ui.settle();
    assert_same_pane(&ui, "file selected", &mut want);
    ui.select_id(&folder.id.0);
    ui.settle();
    assert!(ui.has("preview-folder"), "folder contents in the stage");
    assert_same_pane(&ui, "folder selected", &mut want);
    assert!(ui.shows_text("Tab で中を見る"));

    // Drill into the folder (Tab): the right column stays where it was.
    ui.key(Key::Tab);
    assert_eq!(
        ui.state().folder_drilldown.as_deref(),
        Some(folder.target_path.as_str())
    );
    ui.settle();
    ui.with(|s| s.select(0));
    ui.settle();
    assert_same_pane(&ui, "drill-in, first row", &mut want);
    let folder_row = ui
        .state()
        .search_page
        .items
        .iter()
        .position(|i| i.kind == friday_core::models::ItemKind::Folder);
    if let Some(idx) = folder_row {
        ui.with(|s| s.select(idx));
        ui.settle();
        assert_same_pane(&ui, "drill-in, folder row", &mut want);
    }

    // Content search skeleton (File Search and Launcher) keeps the same column and stage.
    ui.with(|s| s.backend.set_simulate_content_loading(true));
    ui.query("content:見積");
    ui.settle();
    assert!(ui.has("skel-stage"));
    assert_same_pane(&ui, "file search skeleton", &mut want);
    ui.mode(PaletteMode::Launcher);
    ui.query("content:見積");
    ui.settle();
    assert_same_pane(&ui, "launcher content skeleton", &mut want);
    ui.with(|s| s.backend.set_simulate_content_loading(false));
    ui.query("content:売上");
    ui.settle();
    assert_same_pane(&ui, "launcher content results", &mut want);
}

#[test]
fn rowless_file_states_span_the_list_without_a_preview_column() {
    // C# `ApplyListWidth` / `UpdatePreview`: no selectable row → full-width message, no pane.
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    for q in ["該当しない語zzqx", "content:", "content:該当しない語zzqx"] {
        ui.query(q);
        ui.settle();
        assert!(ui.has("split-empty"), "{q}: full-width message");
        assert!(!ui.has("preview-pane"), "{q}: no preview column");
        assert!(!ui.has("split-left"), "{q}: no narrowed list");
    }
}

// ---- `content:` in the Launcher (C# `IsContentSearch` / `HasFilePreview`) ----

#[test]
fn launcher_content_query_searches_file_text_without_leaving_the_launcher() {
    let mut ui = Ui::new();
    // Quick AI is opt-in: enable it so the absence below is the content-search rule, not the default.
    ui.with(|s| s.backend.settings_mut().ai_quick_ask_tab = true);
    ui.mode(PaletteMode::Launcher);
    ui.clear_log();
    ui.query("content:売上");
    assert_eq!(ui.state().mode, PaletteMode::Launcher, "no mode switch");
    assert!(ui.state().is_content_search());
    assert!(
        ui.log().iter().any(|e| e == "search_files scope=-"),
        "content search without a folder scope: {:?}",
        ui.log()
    );
    assert!(ui.state().calc_card.is_none() && ui.state().color_card.is_none());
    assert!(ui.state().search_page.fallbacks.is_empty());
    ui.settle();
    assert!(ui.has("split-left") && ui.has("preview-pane"));
    assert!(!ui.has("launcher-list"));
    assert!(ui.shows_text("検索結果"), "C# FileSearch.Rows heading");
    // The preview highlights the needle like File Search's content search.
    let friday_core::models::PreviewContent::Text { matches, .. } = &ui.state().preview.content
    else {
        panic!("text preview, got {:?}", ui.state().preview.content);
    };
    assert!(!matches.is_empty(), "content matches highlighted");
    assert_eq!(
        ui.state().selected_row_key(),
        Some(("split-left", "row-f:report_sep".to_owned())),
        "keyboard reveal targets the split list"
    );
    // No type filter button: the Launcher search is always 「すべての種類」 (C# FilterButton).
    assert!(!ui.has("filter-button"));
    // A file search is never handed to AI: no 「AI に聞く」 pill.
    assert!(!ui.has("quick-ai"));

    // Case-insensitive prefix with leading blanks, as `FileSearch.ContentQuery`.
    ui.query("  CONTENT:売上");
    assert!(ui.state().is_content_search());

    // Loading: skeleton list with the C# heading, then results replace it.
    ui.with(|s| s.backend.set_simulate_content_loading(true));
    ui.query("content:見積");
    ui.settle();
    assert!(ui.shows_text(crate::palette::split::SEARCHING_CONTENT_TITLE));
    assert!(ui.has("skel-stage"));
    ui.with(|s| s.backend.set_simulate_content_loading(false));

    // Esc clears the query: back to the normal Launcher list.
    ui.query("content:売上");
    ui.key(Key::Escape);
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
    assert!(ui.state().query.text.is_empty());
    assert!(!ui.state().is_content_search());
    ui.settle();
    assert!(!ui.has("split-left"));
    assert!(!ui.has("preview-pane"));
}

#[test]
fn launcher_content_prefix_alone_shows_the_content_hint() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Launcher);
    ui.query("content:");
    ui.settle();
    assert!(ui.state().is_content_search());
    assert!(ui.shows_text(friday_core::file_search::CONTENT_BLANK_MESSAGE));
    assert!(!ui.has("preview-pane"));
}

// ---- Settings › 情報 / 一般: updates (C# `RefreshUpdateStatus`, ADR-0031) ----

fn about_row_key(title: &str) -> String {
    let cat = crate::state::SettingsCategory::About;
    let idx = crate::settings_view::catalog::rows(cat)
        .iter()
        .position(|r| r.title == title)
        .unwrap_or_else(|| panic!("no row {title}"));
    format!("setting-{cat:?}-{idx}")
}

fn open_settings(ui: &mut Ui, cat: crate::state::SettingsCategory) {
    ui.with(move |s| {
        s.open_window(FridayWindowKind::Settings);
        s.navigate_settings(cat);
    });
    ui.settle();
}

#[test]
fn about_update_row_renders_every_status() {
    use crate::state::SettingsCategory;
    let mut ui = Ui::new();
    let button = format!("{}-control-run", about_row_key("バージョン"));

    // Unavailable (dev build): version and status shown, button disabled.
    ui.update.borrow_mut().status_text = "開発版では更新を確認できません".to_owned();
    open_settings(&mut ui, SettingsCategory::About);
    assert!(ui.shows_text("バージョン 0.2.0"));
    assert!(ui.shows_text("開発版では更新を確認できません"));
    assert!(ui.shows_text("更新を確認"));
    ui.click(&button);
    assert!(
        !ui.log().iter().any(|e| e.starts_with("check-updates")),
        "disabled button does nothing"
    );

    // Idle and enabled: 「更新を確認」 starts a user-initiated check.
    {
        let mut st = ui.update.borrow_mut();
        st.enabled = true;
        st.status_text = "最新です".to_owned();
    }
    ui.refresh();
    assert!(ui.shows_text("最新です"));
    assert!(!ui.has("update-busy"));
    ui.click(&button);
    assert!(ui.log().iter().any(|e| e == "check-updates true"));

    // Busy: loader leads the status line; the button is disabled.
    ui.refresh();
    assert!(ui.has("update-busy"), "brand loader while busy");
    assert!(ui.shows_text("更新を確認しています…"));
    ui.clear_log();
    ui.click(&button);
    assert!(ui.log().is_empty(), "no second check while busy");

    // Ready: 「再起動して更新」 relaunches into the staged version.
    {
        let mut st = ui.update.borrow_mut();
        st.busy = false;
        st.ready_version = Some("0.3.0".to_owned());
        st.status_text = "0.3.0 を用意しました。再起動すると切り替わります".to_owned();
    }
    ui.refresh();
    assert!(ui.shows_text("再起動して更新"));
    assert!(!ui.has("update-busy"));
    ui.click(&button);
    assert!(ui.log().iter().any(|e| e == "restart-update"));

    // Changelog opens the release page; without one it reports an error.
    let changelog = format!("{}-control-run", about_row_key("変更履歴"));
    ui.click(&changelog);
    let hud = ui.state().hud.clone().expect("HUD");
    assert!(hud.is_error && hud.message.contains("変更履歴を開けません"));
}

#[test]
fn update_button_quits_only_after_a_successful_restart() {
    let mut ui = Ui::new();
    ui.update.borrow_mut().enabled = true;
    let mut quit = true;
    ui.with(|s| quit = s.press_update_button());
    assert!(!quit, "no staged version: a check, not a restart");
    assert_eq!(ui.log(), ["check-updates true"]);
    {
        let mut st = ui.update.borrow_mut();
        st.busy = false;
        st.ready_version = Some("0.3.0".to_owned());
    }
    ui.clear_log();
    ui.with(|s| quit = s.press_update_button());
    assert!(quit, "Ok from restart_into_update means quit now");
    assert_eq!(ui.log(), ["restart-update"]);
}

#[test]
fn general_auto_update_toggle_is_the_real_setting() {
    use crate::state::SettingsCategory;
    let cat = SettingsCategory::General;
    let idx = crate::settings_view::catalog::rows(cat)
        .iter()
        .position(|r| r.title == "更新を自動で確認する")
        .expect("auto update row");
    let start = crate::settings_view::catalog::rows(cat)
        .iter()
        .position(|r| r.title == "サインイン時に開く")
        .expect("start row");
    assert_eq!(idx, start + 1, "right under the sign-in toggle, as in C#");
    let key = format!("setting-{cat:?}-{idx}-control");

    let mut ui = Ui::new();
    open_settings(&mut ui, cat);
    assert!(ui.shows_text("オフにしても、「情報」から手動で確認できます。"));
    assert!(ui.state().backend.settings().update_check_automatically);
    ui.click(&key);
    assert!(
        ui.state().backend.settings().update_check_automatically,
        "disabled while updating is unavailable"
    );
    ui.update.borrow_mut().enabled = true;
    ui.refresh();
    ui.click(&key);
    assert!(!ui.state().backend.settings().update_check_automatically);

    // Both rows are found by the settings search (C# indexes the XAML row titles).
    let hits = crate::settings_view::catalog::search("更新を自動");
    assert!(hits.iter().any(|h| matches!(
        h,
        crate::settings_view::catalog::SearchHit::Row {
            title: "更新を自動で確認する",
            ..
        }
    )));
    let hits = crate::settings_view::catalog::search("変更履歴");
    assert!(hits.iter().any(|h| matches!(
        h,
        crate::settings_view::catalog::SearchHit::Row {
            title: "変更履歴",
            ..
        }
    )));
}

#[test]
fn launcher_folder_expansion_keeps_the_same_right_pane() {
    // Reference: File Search with a file selected.
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    ui.with(|s| s.select(0));
    ui.settle();
    let mut want = None;
    assert_same_pane(&ui, "file search", &mut want);

    // Launcher → folder row → Tab opens it in File Search (C# `TryEnterFolder`).
    ui.mode(PaletteMode::Launcher);
    ui.query("見積");
    let folder = ui
        .state()
        .search_page
        .items
        .iter()
        .find(|i| i.kind == friday_core::models::ItemKind::Folder)
        .expect("a folder in the launcher")
        .clone();
    ui.select_id(&folder.id.0);
    ui.key(Key::Tab);
    assert_eq!(ui.state().mode, PaletteMode::FileSearch);
    assert!(ui.state().folder_from_launcher);
    assert_eq!(
        ui.state().folder_drilldown.as_deref(),
        Some(folder.target_path.as_str())
    );
    ui.settle();
    ui.with(|s| s.select(0));
    ui.settle();
    assert_same_pane(&ui, "launcher folder expansion", &mut want);
}

#[test]
fn empty_and_unreadable_folders_show_a_full_width_message() {
    // C# `QueryFilesAsync`: 「このフォルダは空です」 / 「このフォルダを開けません」 as the only row;
    // `ApplyListWidth` keeps it full width and `FilePane` stays collapsed.
    for (folder, message) in [
        (
            format!("W:\\営業部{EMPTY_FOLDER}"),
            friday_core::file_search::FOLDER_EMPTY_MESSAGE,
        ),
        (
            format!("W:\\営業部{UNREADABLE_FOLDER}"),
            friday_core::file_search::FOLDER_UNREADABLE_MESSAGE,
        ),
    ] {
        let mut ui = Ui::new();
        ui.mode(PaletteMode::FileSearch);
        ui.with(move |s| s.enter_folder(&folder));
        ui.settle();
        assert!(ui.has("split-empty"), "{message}: full-width message");
        assert!(!ui.has("preview-pane"), "{message}: no preview column");
        assert!(ui.shows_text(message), "{message}");
    }
}

#[test]
fn empty_folder_preview_keeps_the_16_9_stage() {
    let mut ui = Ui::build(true);
    ui.mode(PaletteMode::FileSearch);
    let folder = ui
        .state()
        .search_page
        .items
        .iter()
        .find(|i| i.kind == friday_core::models::ItemKind::Folder)
        .expect("a folder")
        .clone();
    let mut want = None;
    ui.with(|s| s.select(0));
    ui.settle();
    assert_same_pane(&ui, "file", &mut want);
    ui.select_id(&folder.id.0);
    ui.settle();
    assert!(ui.shows_text("空のフォルダ"));
    assert!(
        !ui.shows_text("Tab で中を見る"),
        "C# stops after 「空のフォルダ」"
    );
    assert_same_pane(&ui, "empty folder preview", &mut want);
}

// ---- UI/UX audit 2: Settings 情報 / 一般 (C# SettingsWindow.xaml) ----

#[test]
fn about_update_and_changelog_are_real_buttons_like_winui() {
    use crate::state::SettingsCategory;
    // C# SettingsWindow.xaml:1690/1703: `<Button Content="更新を確認">` / `<Button Content="開く">`,
    // i.e. a filled, stroked face, dimmed (not hidden) while `IsEnabled = false`.
    let face = |ui: &Ui, key: &str| {
        ui.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .map(|e| (e.fill.a, e.border_color.map_or(0.0, |c| c.a), e.opacity))
            .unwrap_or_else(|| panic!("no element keyed {key}"))
    };
    let mut ui = Ui::new();
    let button = format!("{}-control-run", about_row_key("バージョン"));
    let changelog = format!("{}-control-run", about_row_key("変更履歴"));
    open_settings(&mut ui, SettingsCategory::About);
    let (fill, stroke, opacity) = face(&ui, &button);
    assert!(fill > 0.0 && stroke > 0.0, "filled face even when disabled");
    assert!(opacity < 1.0, "disabled reads dimmed");
    ui.update.borrow_mut().enabled = true;
    ui.refresh();
    let (fill, stroke, opacity) = face(&ui, &button);
    assert!(fill > 0.0 && stroke > 0.0 && opacity >= 1.0);
    let (fill, stroke, _) = face(&ui, &changelog);
    assert!(fill > 0.0 && stroke > 0.0);
}

#[test]
fn general_card_copy_matches_csharp() {
    use crate::state::SettingsCategory;
    let rows = crate::settings_view::catalog::rows(SettingsCategory::General);
    let find = |title: &str| {
        rows.iter()
            .find(|r| r.title == title)
            .unwrap_or_else(|| panic!("no row {title}"))
    };
    // SettingsWindow.xaml:268-300 (「一般」 card).
    assert_eq!(find("サインイン時に開く").section, "一般");
    assert_eq!(find("更新を自動で確認する").section, "一般");
    let pop = find("最初の画面に戻す");
    assert_eq!(pop.section, "一般");
    assert_eq!(pop.subtitle, "ランチャーを閉じてからの時間です。");
}

#[test]
fn about_page_matches_csharp_rows_without_internal_tech_terms() {
    let mut ui = Ui::new();
    open_settings(&mut ui, crate::state::SettingsCategory::About);
    // SettingsWindow.xaml:1672-1757: no lockup card, no framework / font rows.
    assert!(!ui.has("about-header"));
    for e in ui.rt.elements().iter().filter(|e| !e.exiting) {
        let text = e.text.as_deref().unwrap_or("");
        for term in [
            "Rune",
            "wgpu",
            "Windfoil",
            "HostBackdropBrush",
            "Native Rust",
        ] {
            assert!(!text.contains(term), "internal term {term} in {text:?}");
        }
    }
    let rows = crate::settings_view::catalog::rows(crate::state::SettingsCategory::About);
    let titles: Vec<_> = rows.iter().map(|r| (r.section, r.title)).collect();
    assert_eq!(
        titles,
        [
            ("Friday", "バージョン"),
            ("Friday", "変更履歴"),
            ("Friday", "設定ファイル"),
            ("Friday", "ログ"),
            ("Friday", "アンインストール")
        ]
    );
    assert!(ui.has("about-hint"));
}

#[test]
fn settings_pages_open_with_their_name_and_master_switch() {
    // DEC-0043: every page is headed by its name; a feature that can be turned off has its switch
    // there instead of in a first row.
    use crate::state::SettingsCategory;
    let mut ui = Ui::new();
    for cat in SettingsCategory::ALL {
        open_settings(&mut ui, cat);
        assert!(ui.has("settings-page-header"), "{cat:?} has no heading");
        assert!(ui.shows_text(crate::settings_view::catalog::info(cat).title));
    }
    open_settings(&mut ui, SettingsCategory::Clipboard);
    let (header, switch) = (
        ui.rect("settings-page-header"),
        ui.rect("setting-Clipboard-0-control"),
    );
    assert!(switch[1] >= header[1] && switch[1] + switch[3] <= header[1] + header[3]);
    let was = ui.rt.state.backend.settings().clipboard_enabled;
    ui.click("setting-Clipboard-0-control");
    assert_ne!(ui.rt.state.backend.settings().clipboard_enabled, was);
}

// ---- UI/UX audit 2: `content:` preview match status (C# `PreviewMatchStatus`) ----

#[test]
fn content_preview_status_marks_truncated_matches_with_plus() {
    // MainWindow.FileSearch.cs:844: 「一致 i / n+」 when more than `PreviewMatchLimit` matched.
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Launcher);
    ui.query("content:売上");
    ui.settle();
    let n = match &ui.state().preview.content {
        friday_core::models::PreviewContent::Text { matches, .. } => matches.len(),
        other => panic!("text preview, got {other:?}"),
    };
    ui.with(|s| {
        if let friday_core::models::PreviewContent::Text {
            matches_truncated, ..
        } = &mut s.preview.content
        {
            *matches_truncated = true;
        }
    });
    ui.settle();
    assert!(ui.shows_text(&format!("一致 1 / {n}+ · 拡大中 Enter で次へ")));
}

#[test]
fn content_preview_shows_the_match_status_and_quick_look_enter_steps_matches() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::Launcher);
    ui.query("content:売上");
    ui.settle();
    let n = match &ui.state().preview.content {
        friday_core::models::PreviewContent::Text { matches, .. } => matches.len(),
        other => panic!("text preview, got {other:?}"),
    };
    assert!(n > 0);
    // MainWindow.FileSearch.cs:844 — 「一致 i / n · 拡大中 Enter で次へ」 above 情報.
    assert!(ui.has("preview-match-status"));
    assert!(ui.shows_text(&format!("一致 1 / {n} · 拡大中 Enter で次へ")));
    let status = ui.rect("preview-match-status");
    let info = ui.rect("preview-info");
    assert!(
        status[1] >= info[1] && status[1] < info[1] + 20.0,
        "heads the info block"
    );

    // MainWindow.Palette.cs:848 — in Quick Look, Enter / Shift+Enter step the matches.
    ui.ctrl('y');
    assert!(ui.state().quick_look_open);
    ui.settle();
    // C# `QuickLookTitle` (MainWindow.FileSearch.cs:850): 「name · status」.
    let title = format!("{} · 一致 1 / {n}", ui.state().preview.title);
    assert!(ui.shows_text(&title), "{title}");
    ui.clear_log();
    ui.key(Key::Enter);
    let active = |ui: &Ui| match &ui.state().preview.content {
        friday_core::models::PreviewContent::Text { active_match, .. } => *active_match,
        _ => usize::MAX,
    };
    assert_eq!(active(&ui), 1 % n);
    assert!(ui.state().quick_look_open, "Enter does not open the file");
    assert!(!ui.executed("open"), "{:?}", ui.log());
    ui.press(
        Key::Enter,
        Mods {
            shift: true,
            ..Default::default()
        },
    );
    assert_eq!(active(&ui), 0);
    ui.settle();
    assert!(ui.shows_text(&format!("一致 1 / {n}")));

    // Outside a content search there is no match status.
    ui.key(Key::Escape);
    ui.query("売上");
    ui.mode(PaletteMode::FileSearch);
    ui.query("売上");
    ui.settle();
    assert!(!ui.has("preview-match-status"));
}

#[test]
fn folder_preview_rows_explain_what_a_click_does() {
    let mut ui = Ui::new();
    ui.mode(PaletteMode::FileSearch);
    ui.query("見積");
    let idx = ui
        .state()
        .search_page
        .items
        .iter()
        .position(|i| i.kind == friday_core::models::ItemKind::Folder)
        .expect("a folder row");
    ui.with(move |s| {
        s.select(idx);
        s.refresh_preview();
    });
    ui.settle();
    // MainWindow.FileSearch.cs:1041 tooltips.
    let helps: Vec<String> = ui
        .rt
        .elements()
        .iter()
        .filter(|e| {
            !e.exiting
                && e.key
                    .as_deref()
                    .is_some_and(|k| k.starts_with("folder-child-"))
        })
        .filter_map(|e| e.help.clone())
        .collect();
    assert!(!helps.is_empty(), "folder children shown");
    assert!(
        helps
            .iter()
            .all(|h| h == "Friday で中を見る" || h == "既定のアプリで開く"),
        "{helps:?}"
    );
}

/// Every chord the C# `HotkeyParser` accepts (and the C# recorder writes into
/// `windowManagement.hotkeys` / `navigation.*Hotkey`) must register here too.
#[test]
fn csharp_hotkey_strings_parse_as_shortcuts() {
    for chord in [
        "Ctrl+Alt+Space",
        "Alt+Enter",
        "Ctrl+Tab",
        "Ctrl+Esc",
        "Ctrl+Escape",
        "Ctrl+Backspace",
        "Ctrl+Insert",
        "Ctrl+Delete",
        "Ctrl+Home",
        "Ctrl+End",
        "Ctrl+PageUp",
        "Ctrl+PageDown",
        "Win+Shift+A",
        "Control+Alt+0",
        "Alt+F24",
        "Ctrl+Shift+F1",
        "Shift+Space",
        "F03 + Control + + Ctrl",
    ] {
        assert!(crate::state::window_shortcut(chord).is_ok(), "{chord}");
    }
    assert!(crate::state::window_shortcut("Space").is_err());
    assert_eq!(
        crate::state::normalize_hotkey("F03 + Control + + Ctrl"),
        "ctrl+f3"
    );
}

/// C# `ExecuteWindowCommand(fromPalette: true)`: the palette closes after placing (or
/// minimizing) the target window, and no notice is shown.
#[test]
fn palette_window_command_hides_the_palette_without_a_notice() {
    let mut s = FridayUiState::with_backend(Box::new(MockBackend::new()));
    s.hud = None;
    assert!(s.run_action("open", &ItemId::from("friday:window:minimize"), false));
    assert!(s.hide_requested);
    assert!(s.hud.is_none());
}
