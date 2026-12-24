//! Phase 5 live backend wiring: Settings › ファイル検索 / AI / ウィンドウ管理 / クリップボード /
//! 検索アクション / バックアップ / 情報 and the Palette AI stop button call the real
//! `FridayBackend` hooks. A recording spy wraps `MockBackend` so every hook is observable headless.

use std::cell::RefCell;
use std::rc::Rc;

use friday_core::mock::MockBackend;
use friday_core::models::{
    ActionEntry, AiProviderSummary, AiTurn, AiTurnStatus, ClipboardEntry, ClipboardTypeFilter,
    FileTypeFilter, FridayWindowKind, IndexStatus, ItemId, NoteDocument, PaletteMode, PreviewData,
    RegisteredFolderItem, SearchPage, SnippetEntry, SwitcherWindowItem, TaskEntry, TileTone,
};
use friday_core::services::{
    ActionResult, ActionService, FridayBackend, PreviewService, SearchService, WorkspaceService,
};
use friday_core::settings::FridaySettings;
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::settings_view::catalog::{self, SearchHit};
use crate::settings_view::controls::{group_thousands, index_summary};
use crate::state::SettingsCategory;
use crate::{FridayUiState, root_view};

type Log = Rc<RefCell<Vec<String>>>;

/// `MockBackend` plus seeded Phase 5 data; every Phase 5 hook appends to the shared log.
struct SpyBackend {
    inner: MockBackend,
    log: Log,
    index: IndexStatus,
    providers: Vec<AiProviderSummary>,
    turns: Vec<AiTurn>,
}

fn provider(id: &str, name: &str, status: &str, enabled: bool) -> AiProviderSummary {
    AiProviderSummary {
        id: id.to_owned(),
        name: name.to_owned(),
        monogram: name[..1].to_owned(),
        tone: TileTone::Slate,
        subtitle: format!("@{id}"),
        status: status.to_owned(),
        available: status != "CLI 未検出",
        enabled,
        is_default: false,
    }
}

impl SpyBackend {
    fn new(log: Log) -> Self {
        Self {
            inner: MockBackend::new(),
            log,
            index: IndexStatus {
                item_count: 307_824,
                scanning: false,
                registered_folders: vec![
                    RegisteredFolderItem {
                        path: "C:\\Work".to_owned(),
                        max_depth: 8,
                    },
                    RegisteredFolderItem {
                        path: "W:\\Share".to_owned(),
                        max_depth: 3,
                    },
                ],
            },
            providers: vec![
                provider("claude", "Claude", "検出済み", true),
                provider("codex", "Codex", "CLI 未検出", false),
                provider("ollama", "Ollama", "ローカル HTTP", true),
                provider("chatgpt", "ChatGPT", "ブラウザ", false),
            ],
            turns: vec![AiTurn {
                question: "要約して".to_owned(),
                answer_markdown: "途中まで…".to_owned(),
                provider: "Claude".to_owned(),
                status: AiTurnStatus::Streaming,
            }],
        }
    }

    fn push(&self, entry: impl Into<String>) {
        self.log.borrow_mut().push(entry.into());
    }
}

impl SearchService for SpyBackend {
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

impl PreviewService for SpyBackend {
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

impl ActionService for SpyBackend {
    fn actions_for(&self, mode: PaletteMode, id: &ItemId) -> Vec<ActionEntry> {
        self.inner.actions_for(mode, id)
    }
    fn execute(&mut self, action_id: &str, target: &ItemId, confirmed: bool) -> ActionResult {
        self.push(format!("execute {action_id} {}", target.0));
        if target.0.starts_with("win:") {
            return ActionResult::Success {
                notice: "ウィンドウを配置しました".to_owned(),
            };
        }
        self.inner.execute(action_id, target, confirmed)
    }
}

impl WorkspaceService for SpyBackend {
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
        self.inner.ask_ai(prompt)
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

impl FridayBackend for SpyBackend {
    fn notify_settings_changed(&mut self) -> Result<(), String> {
        let st = self.inner.settings();
        let entry = format!(
            "settings gap={} keep={} engine={}",
            st.window_gap, st.clipboard_retention_days, st.web_search_engine
        );
        self.push(entry);
        Ok(())
    }

    fn index_status(&self) -> IndexStatus {
        self.index.clone()
    }

    fn trigger_index_rescan(&mut self) -> Result<String, String> {
        self.push("rescan");
        self.index.scanning = true;
        Ok("インデックスの再走査を開始しました".to_owned())
    }

    fn add_registered_folder(&mut self, path: &str) -> Result<String, String> {
        self.push(format!("add {path}"));
        if self.index.registered_folders.iter().any(|f| f.path == path) {
            return Err("このフォルダはすでに登録されています".to_owned());
        }
        self.index.registered_folders.push(RegisteredFolderItem {
            path: path.to_owned(),
            max_depth: 8,
        });
        Ok("検索フォルダを追加しました".to_owned())
    }

    fn remove_registered_folder(&mut self, path: &str) -> Result<String, String> {
        self.push(format!("remove {path}"));
        self.index.registered_folders.retain(|f| f.path != path);
        Ok("検索フォルダを削除しました".to_owned())
    }

    fn ai_providers(&self) -> Vec<AiProviderSummary> {
        let default = &self.inner.settings().ai_default_provider;
        self.providers
            .iter()
            .cloned()
            .map(|mut p| {
                p.is_default = p.id == *default;
                p
            })
            .collect()
    }

    fn set_ai_provider_enabled(&mut self, provider_id: &str, enabled: bool) {
        self.push(format!("enable {provider_id} {enabled}"));
        if let Some(p) = self.providers.iter_mut().find(|p| p.id == provider_id) {
            p.enabled = enabled;
        }
    }

    fn set_ai_default_provider(&mut self, provider_id: &str) {
        self.push(format!("default {provider_id}"));
        self.inner.settings_mut().ai_default_provider = provider_id.to_owned();
    }

    fn stop_ai(&mut self) {
        self.push("stop");
        for t in &mut self.turns {
            if matches!(t.status, AiTurnStatus::Sending | AiTurnStatus::Streaming) {
                t.status = AiTurnStatus::Stopped;
            }
        }
    }

    fn open_data_folder(&self) -> Result<String, String> {
        self.push("open-data");
        Ok("C:\\Users\\me\\AppData\\Roaming\\Friday を開きました".to_owned())
    }

    fn clear_clipboard_history(&mut self) -> Result<String, String> {
        self.push("clear-clipboard");
        Ok("クリップボード履歴をクリアしました".to_owned())
    }

    fn export_backup(
        &mut self,
        path: &str,
        categories: &[friday_core::models::BackupCategory],
    ) -> Result<String, String> {
        self.push(format!("export {path} {}", categories.len()));
        Ok("Friday-backup.fridaybackup に書き出しました".to_owned())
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
        let state = FridayUiState::with_backend(Box::new(SpyBackend::new(log.clone())));
        crate::rune_compat::ensure_runtime_hooks();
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

    fn key(&mut self, key: Key) {
        let ev = KeyEvent {
            key,
            mods: Mods::default(),
        };
        self.rt.update(|s, tx| {
            s.handle_key(&ev, tx);
        });
        self.frame();
    }

    fn settings(&mut self, cat: SettingsCategory) {
        self.with(|s| {
            s.open_window(FridayWindowKind::Settings);
            s.navigate_settings(cat);
        });
        self.settle();
    }

    fn has(&self, key: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    fn shows_text(&self, needle: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|e| !e.exiting && e.text.as_deref().is_some_and(|t| t.contains(needle)))
    }

    fn rect(&self, key: &str) -> [f32; 4] {
        self.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .map(|e| e.rect)
            .unwrap_or_else(|| panic!("no element keyed {key}"))
    }

    /// Scrolls the element into view, then clicks its centre.
    /// Opens the dropdown `key` and picks its entry `index`.
    fn choose(&mut self, key: &str, index: usize) {
        self.settle();
        self.click(key);
        self.settle();
        self.click(&format!("{key}-{index}"));
        self.settle();
    }

    fn click(&mut self, key: &str) {
        self.settle();
        // Settings draws its 48px titlebar over the scrolled page: a row under it is hidden.
        let top = if self.state().active_window == FridayWindowKind::Settings {
            48.0
        } else {
            0.0
        };
        let mut sign = 1.0;
        for _ in 0..40 {
            let r = self.rect(key);
            if r[1] >= top && r[1] + r[3] <= 475.0 {
                break;
            }
            let dy = if r[1] + r[3] > 475.0 { -120.0 } else { 120.0 } * sign;
            self.rt.pointer_move(r[0] + r[2] / 2.0, 240.0);
            self.rt.wheel(r[0] + r[2] / 2.0, 240.0, dy);
            self.settle();
            if self.rect(key) == r {
                sign = -sign;
            }
        }
        let r = self.rect(key);
        assert!(
            r[1] >= top && r[1] + r[3] <= 475.0,
            "{key} not scrolled into view: {r:?}"
        );
        let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        self.rt.pointer_move(x, y);
        self.rt.pointer_down(x, y);
        self.rt.pointer_up(x, y);
        self.frame();
    }

    fn take_log(&self) -> Vec<String> {
        std::mem::take(&mut *self.log.borrow_mut())
    }

    fn hud(&self) -> (String, bool) {
        let h = self.state().hud.as_ref().expect("HUD notice");
        (h.message.clone(), h.is_error)
    }
}

/// Key of the catalog row titled `title` on `cat`'s page (`setting-{cat:?}-{idx}`).
fn row_key(cat: SettingsCategory, title: &str) -> String {
    let idx = catalog::rows(cat)
        .iter()
        .position(|r| r.title == title)
        .unwrap_or_else(|| panic!("no row {title} on {cat:?}"));
    format!("setting-{cat:?}-{idx}")
}

#[test]
fn thousands_and_index_summary_labels() {
    assert_eq!(group_thousands(0), "0");
    assert_eq!(group_thousands(999), "999");
    assert_eq!(group_thousands(1_000), "1,000");
    assert_eq!(group_thousands(307_824), "307,824");
    assert_eq!(group_thousands(12_345_678), "12,345,678");
    assert_eq!(index_summary(&IndexStatus::default()), "待機中");
    let scanning = IndexStatus {
        scanning: true,
        ..IndexStatus::default()
    };
    assert_eq!(index_summary(&scanning), "0 件");
}

#[test]
fn file_search_renders_live_index_and_manages_folders() {
    let mut ui = Ui::new();
    let cat = SettingsCategory::FileSearch;
    ui.settings(cat);
    assert!(ui.shows_text("307,824 件"), "real formatted item count");
    assert!(ui.shows_text("最新"));
    assert!(!ui.shows_text("モック"), "no mock copy on the page");
    assert!(ui.has("fs-folder-0") && ui.has("fs-folder-1"));
    assert!(ui.shows_text("C:\\Work") && ui.shows_text("8 階層"));
    assert!(ui.shows_text("W:\\Share") && ui.shows_text("3 階層"));

    // 今すぐ再走査する → trigger_index_rescan, notice in the HUD, live 走査中… badge.
    ui.click(&format!("{}-control-run", row_key(cat, "今すぐ再走査する")));
    assert_eq!(ui.take_log(), ["rescan"]);
    assert_eq!(
        ui.hud(),
        ("インデックスの再走査を開始しました".to_owned(), false)
    );
    ui.settle();
    assert!(ui.shows_text("走査中…"));

    // Trash on the second folder → remove_registered_folder.
    ui.click("fs-folder-1-delete");
    assert_eq!(ui.take_log(), ["remove W:\\Share"]);
    ui.settle();
    assert!(ui.has("fs-folder-0") && !ui.has("fs-folder-1"));

    // フォルダを追加… toggles the inline path row; 追加 submits and clears on success.
    let add = row_key(cat, "フォルダを追加…");
    assert!(!ui.has("fs-folder-input"));
    ui.click(&add);
    assert!(ui.state().folder_input_open);
    ui.settle();
    assert!(ui.has("fs-folder-input") && ui.has("fs-folder-submit"));
    ui.with(|s| s.folder_input.replace_text("D:\\Projects"));
    ui.click("fs-folder-submit");
    assert_eq!(ui.take_log(), ["add D:\\Projects"]);
    assert_eq!(ui.hud(), ("検索フォルダを追加しました".to_owned(), false));
    assert!(ui.state().folder_input.text.is_empty());
    assert!(!ui.state().folder_input_open);
    ui.settle();
    assert!(ui.has("fs-folder-1") && ui.shows_text("D:\\Projects"));

    // Errors surface in the HUD and keep the typed path; Esc closes the row, not Settings.
    ui.click(&add);
    ui.with(|s| s.folder_input.replace_text("C:\\Work"));
    ui.with(|s| s.submit_folder_input());
    assert_eq!(ui.take_log(), ["add C:\\Work"]);
    assert!(ui.hud().1, "duplicate folder is an error");
    assert_eq!(ui.state().folder_input.text, "C:\\Work");
    ui.key(Key::Escape);
    assert!(!ui.state().folder_input_open);
    assert_eq!(ui.state().active_window, FridayWindowKind::Settings);

    // Sidebar search still indexes the rows.
    let hits = catalog::search("再走査");
    assert!(hits.iter().any(|h| matches!(
        h,
        SearchHit::Row {
            cat: SettingsCategory::FileSearch,
            title: "今すぐ再走査する",
            ..
        }
    )));
    assert!(!catalog::search("フォルダを追加").is_empty());
}

#[test]
fn ai_settings_render_live_providers_toggle_and_default() {
    let mut ui = Ui::new();
    ui.settings(SettingsCategory::Ai);
    for id in ["claude", "codex", "ollama", "chatgpt"] {
        assert!(ui.has(&format!("ai-provider-{id}")), "{id} row");
        assert!(ui.has(&format!("ai-provider-{id}-switch")), "{id} switch");
        assert!(ui.has(&format!("ai-default-{id}")), "{id} default button");
    }
    assert!(!ui.has("ai-provider-gemini"), "static catalog replaced");
    assert!(ui.shows_text("検出済み") && ui.shows_text("ローカル HTTP"));
    assert!(ui.shows_text("CLI 未検出") && ui.shows_text("ブラウザ"));
    assert!(!ui.shows_text("モック"), "no mock badge");

    ui.click("ai-provider-codex-switch");
    assert_eq!(ui.take_log(), ["enable codex true"]);
    ui.click("ai-provider-claude-switch");
    assert_eq!(ui.take_log(), ["enable claude false"]);

    ui.click("ai-default-ollama");
    assert_eq!(ui.take_log(), ["default ollama"]);
    assert_eq!(ui.state().backend.settings().ai_default_provider, "ollama");
    assert_eq!(ui.state().default_ai_provider().unwrap().id, "ollama");
    ui.settle();
    assert!(ui.shows_text("既定にする"));

    // 既定のモデル lists the enabled providers (codex, ollama now enabled).
    let model = format!("{}-control", row_key(SettingsCategory::Ai, "既定のモデル"));
    assert!(ui.shows_text("Ollama"));
    ui.choose(&model, 0);
    assert_eq!(ui.take_log(), ["default codex"]);
    ui.choose(&model, 1);
    assert_eq!(ui.take_log(), ["default ollama"]);
}

#[test]
fn mock_backend_ai_page_keeps_static_catalog_without_mock_badge() {
    crate::rune_compat::ensure_runtime_hooks();
    let mut rt = Runtime::new(
        FridayUiState::new(),
        root_view,
        (750.0, 475.0),
        Env::new(true, 1.0),
    );
    rt.update(|s, _| {
        s.open_window(FridayWindowKind::Settings);
        s.navigate_settings(SettingsCategory::Ai);
    });
    rt.frame(0.1);
    let els = rt.elements();
    let rows = els
        .iter()
        .filter(|e| {
            e.key
                .as_deref()
                .is_some_and(|k| k.starts_with("ai-provider-") && !k.ends_with("-switch"))
        })
        .count();
    assert_eq!(rows, 6);
    assert!(
        !els.iter()
            .any(|e| e.text.as_deref().is_some_and(|t| t == "モック")),
        "provider header has no モック badge"
    );
}

#[test]
fn palette_ai_stop_button_and_escape_call_stop_ai() {
    let mut ui = Ui::new();
    ui.with(|s| s.push_mode(PaletteMode::Ai));
    ui.settle();
    assert!(ui.state().ai_in_flight());
    assert!(ui.has("ai-stop"));
    ui.click("ai-stop");
    assert_eq!(ui.take_log(), ["stop"]);
    ui.settle();
    assert!(!ui.has("ai-stop") && !ui.state().ai_in_flight());

    // Esc: an in-flight answer stops first even with a typed follow-up (C# `QueryBox_KeyDown`
    // `Escape when IsAi && _ai.IsBusy`, Palette.cs:688), then the text clears, then the mode pops.
    let mut ui = Ui::new();
    ui.with(|s| {
        s.push_mode(PaletteMode::Ai);
        s.set_query("続き");
    });
    ui.key(Key::Escape);
    assert_eq!(ui.take_log(), ["stop"]);
    assert_eq!(ui.state().query.text, "続き");
    assert_eq!(ui.state().mode, PaletteMode::Ai);
    ui.key(Key::Escape);
    assert!(ui.state().query.text.is_empty());
    assert_eq!(ui.state().mode, PaletteMode::Ai);
    ui.key(Key::Escape);
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
}

#[test]
fn window_management_recorders_and_gap_persist() {
    let mut ui = Ui::new();
    let cat = SettingsCategory::WindowManagement;
    ui.settings(cat);
    assert!(!ui.state().backend.settings().window_management_enabled);
    ui.click("setting-WindowManagement-0-control");
    ui.take_log();
    let gap = format!("{}-control", row_key(cat, "ウィンドウの間隔"));
    ui.click(&format!("{gap}-up"));
    assert_eq!(ui.state().backend.settings().window_gap, 1);
    ui.click(&format!("{gap}-down"));
    assert_eq!(ui.state().backend.settings().window_gap, 0);
    let log = ui.take_log();
    assert_eq!(log.len(), 2);
    assert!(log[0].starts_with("settings gap=1") && log[1].starts_with("settings gap=0"));
    ui.click("wm-hotkey-left-half");
    assert_eq!(
        ui.state().hotkey_target,
        crate::state::HotkeyTarget::WindowCommand("friday:window:left-half")
    );
    ui.with(|s| {
        assert!(s.assign_hotkey(s.hotkey_target, "Ctrl+Alt+Left"));
        assert_eq!(
            s.backend.settings().window_management_hotkeys["left-half"],
            "Ctrl+Alt+Left"
        );
    });
}

#[test]
fn clipboard_search_backup_and_about_hooks() {
    let mut ui = Ui::new();

    let cat = SettingsCategory::Clipboard;
    ui.settings(cat);
    assert!(ui.shows_text("7 日"), "default retention from settings");
    ui.choose(&format!("{}-control", row_key(cat, "保存期間")), 2);
    assert_eq!(ui.state().backend.settings().clipboard_retention_days, 30);
    assert_eq!(ui.take_log(), ["settings gap=0 keep=30 engine=Google"]);
    // Clearing cannot be undone, so it asks first.
    ui.click(&format!("{}-control-run", row_key(cat, "履歴をクリア")));
    assert!(ui.take_log().is_empty());
    ui.settle();
    ui.click("dlg-confirm");
    assert_eq!(ui.take_log(), ["clear-clipboard"]);
    assert_eq!(
        ui.hud(),
        ("クリップボード履歴をクリアしました".to_owned(), false)
    );

    let cat = SettingsCategory::Fallbacks;
    ui.settings(cat);
    let engine = format!("{}-control", row_key(cat, "検索エンジン"));
    for (index, want) in [
        (1, "Bing"),
        (2, "DuckDuckGo"),
        (3, "YahooJapan"),
        (0, "Google"),
    ] {
        ui.choose(&engine, index);
        assert_eq!(ui.state().backend.settings().web_search_engine, want);
    }
    assert_eq!(ui.take_log().len(), 4);

    let cat = SettingsCategory::Backup;
    ui.settings(cat);
    ui.click("bk-ex-run-button");
    assert_eq!(
        ui.state().backup_pick_requested,
        Some(true),
        "save dialog asked"
    );
    assert!(ui.take_log().is_empty());
    ui.click("bk-ex-notes-switch");
    ui.with(|s| s.export_backup_to("C:\\b.fridaybackup"));
    assert_eq!(ui.take_log(), ["export C:\\b.fridaybackup 5"]);
    assert!(ui.hud().0.contains("Friday-backup.fridaybackup"));

    let cat = SettingsCategory::About;
    ui.settings(cat);
    ui.click(&format!("{}-control-run", row_key(cat, "設定ファイル")));
    assert_eq!(ui.take_log(), ["open-data"]);
    assert!(ui.hud().0.contains("Friday"));
    assert!(!ui.hud().1);
}

/// Frames the runtime still reports as animating in the last second of three at 180 Hz.
fn idle_frames(setup: impl FnOnce(&mut FridayUiState)) -> usize {
    let log: Log = Rc::default();
    let state = FridayUiState::with_backend(Box::new(SpyBackend::new(log)));
    crate::rune_compat::ensure_runtime_hooks();
    let mut rt = Runtime::new(state, root_view, (750.0, 475.0), Env::new(true, 1.0));
    rt.frame(0.0);
    rt.window_focus(true);
    rt.update(|s, _| setup(s));
    let mut animating = 0;
    let dt = 1.0 / 180.0;
    for i in 0..540 {
        let now = f64::from(i) * dt;
        rt.update(|s, tx| {
            s.step_animations(now, tx);
        });
        if rt.frame(dt) && i >= 360 {
            animating += 1;
        }
    }
    animating
}

#[test]
fn live_settings_and_ai_views_idle_at_zero_redraws() {
    for cat in [
        SettingsCategory::FileSearch,
        SettingsCategory::Ai,
        SettingsCategory::WindowManagement,
        SettingsCategory::Clipboard,
    ] {
        let n = idle_frames(|s| {
            s.open_window(FridayWindowKind::Settings);
            s.navigate_settings(cat);
            if cat == SettingsCategory::FileSearch {
                s.rescan_index();
                s.toggle_folder_input();
            }
        });
        assert_eq!(n, 0, "{cat:?}: settings kept animating while idle");
    }
    let n = idle_frames(|s| s.push_mode(PaletteMode::Ai));
    assert_eq!(n, 0, "AI palette with a streaming turn kept animating");
}
