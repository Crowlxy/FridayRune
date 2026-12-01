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
    SwitcherWindowItem, TaskEntry, TileTab,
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
}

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
        self.inner.preview_file(id, content_query)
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
    fn toggle_task_completed(&mut self, id: &ItemId) -> bool {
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
}

struct Ui {
    rt: Runtime<FridayUiState>,
    t: f64,
    log: Log,
}

impl Ui {
    fn new() -> Self {
        let log: Log = Rc::default();
        let spy = Spy {
            inner: MockBackend::new(),
            log: log.clone(),
            turns: vec![AiTurn {
                question: "東京の人口は？".to_owned(),
                answer_markdown: AI_ANSWER.to_owned(),
                provider: "Claude".to_owned(),
                status: AiTurnStatus::Done,
            }],
        };
        let state = FridayUiState::with_backend(Box::new(spy));
        let mut rt = Runtime::new(state, root_view, (750.0, 475.0), Env::new(true, 1.0));
        rt.frame(0.0);
        Self { rt, t: 0.0, log }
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
    assert!(ui.shows_text("保存済み"));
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
    assert!(
        ui.state()
            .active_args
            .iter()
            .all(|(_, e)| e.text.is_empty())
    );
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
    assert!(ui.state().args_attempted);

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

// ── High: cards, fallbacks, folders, AI ─────────────────────────────────────

#[test]
fn calculator_card_copies_continues_and_offers_actions() {
    let mut ui = Ui::new();
    ui.query("2+3*4");
    assert!(ui.state().calc_card.is_some());
    ui.key(Key::Enter);
    assert!(ui.executed("execute copy-text 14"), "{:?}", ui.log());
    assert!(ui.state().hide_requested);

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
    assert!(ui.state().hide_requested);

    ui.with(|s| s.hide_requested = false);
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
fn calculator_error_is_not_copied() {
    let mut ui = Ui::new();
    let q = ["1/0", "2^99999", "(1+"].into_iter().find(|q| {
        friday_core::calculator::try_evaluate_calc(q, false, true).is_some_and(|c| c.is_error)
    });
    let Some(q) = q else {
        return;
    };
    ui.query(q);
    ui.key(Key::Enter);
    assert!(!ui.executed("execute copy-text"));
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
