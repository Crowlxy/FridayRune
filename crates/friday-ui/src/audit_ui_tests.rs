//! PARITY-PERF-UI-CLAUDE-01: virtualized lists, argument focus / choice validation (M4), settings
//! save errors (M5), duplicate hotkeys and clipboard clear-all (M6), calculator error copy guard
//! (L9), argument width / spring parity (L11), folder level restore (L12), Notes formatting and
//! display titles, real image previews, live switcher thumbnails, tile editing, settings CRUD and
//! idle cache release. A spy over `MockBackend` records every persistence call.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use friday_core::mock::MockBackend;
use friday_core::models::{
    ActionEntry, AiTurn, ClipboardEntry, ClipboardTypeFilter, CustomCommandEntry, FileTypeFilter,
    FridayWindowKind, IconBitmap, ItemId, NoteDocument, PaletteMode, PreviewContent, PreviewData,
    QuicklinkEntry, SearchPage, SearchStatus, SnippetEntry, SwitcherWindowItem, TaskEntry, TileTab,
};
use friday_core::services::{
    ActionResult, ActionService, FridayBackend, PreviewService, SearchService, WorkspaceService,
};
use friday_core::settings::{FridaySettings, WindowCycleMode};
use rune::{Env, Key, KeyEvent, Mods, Runtime};

use crate::palette::rows::LauncherRowDesc;
use crate::palette::split::PREVIEW_IMAGE_TRACE;
use crate::settings_view::catalog;
use crate::state::{
    CLIPBOARD_CLEAR_ALL, FridayUiState, HotkeyTarget, NoteFormat, SettingsCategory,
    SettingsFormKind, normalize_hotkey,
};
use crate::windows_view::WINDOW_THUMB_TRACE;
use crate::{palette_view, root_view, settings_view, switcher_view};

type Log = Rc<RefCell<Vec<String>>>;

fn bitmap(id: u64, w: u32, h: u32) -> IconBitmap {
    IconBitmap {
        id,
        width: w,
        height: h,
        rgba: Arc::from(vec![200u8; (w * h * 4) as usize]),
    }
}

struct Spy {
    inner: MockBackend,
    log: Log,
    fail_settings_save: Rc<RefCell<bool>>,
    image_preview: bool,
    thumbnails: bool,
    quicklinks: Vec<QuicklinkEntry>,
    commands: Vec<CustomCommandEntry>,
    /// Snippets switched off: hidden from search, as the real backend does.
    disabled_snippets: Vec<String>,
    /// `folder_exists` reports every folder as missing (deleted / unplugged share).
    missing_folders: bool,
    /// Settings › アプリ lists this many synthetic apps instead of the mock's two.
    apps: usize,
    /// M20: the chosen `(provider, model)`, hidden models and Claude's executable.
    ai_choice: (String, String),
    ai_hidden: Vec<String>,
    ai_location: String,
}

impl Spy {
    fn push(&self, e: impl Into<String>) {
        self.log.borrow_mut().push(e.into());
    }
}

impl SearchService for Spy {
    fn search_launcher(&self, g: u64, q: &str, e: bool) -> SearchPage {
        self.inner.search_launcher(g, q, e)
    }
    fn search_files(&self, g: u64, q: &str, f: FileTypeFilter, scope: Option<&str>) -> SearchPage {
        self.inner.search_files(g, q, f, scope)
    }
    fn search_clipboard(&self, q: &str, f: ClipboardTypeFilter) -> Vec<ClipboardEntry> {
        self.inner.search_clipboard(q, f)
    }
    fn search_snippets(&self, q: &str) -> Vec<SnippetEntry> {
        let mut out = self.inner.search_snippets(q);
        out.retain(|s| !self.disabled_snippets.contains(&s.id.0));
        out
    }
    fn search_tasks(&self, q: &str, c: bool) -> Vec<TaskEntry> {
        self.inner.search_tasks(q, c)
    }
}

impl PreviewService for Spy {
    fn preview_file(&self, id: &ItemId, q: Option<&str>) -> PreviewData {
        if self.image_preview {
            return PreviewData {
                title: "photo.png".to_owned(),
                content: PreviewContent::Image {
                    bitmap: bitmap(900, 4, 2),
                    caption: "photo.png".to_owned(),
                    width: 1920,
                    height: 1080,
                },
                info: Vec::new(),
            };
        }
        self.inner.preview_file(id, q)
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
        self.inner.ai_turns()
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

impl FridayBackend for Spy {
    fn ai_providers(&self) -> Vec<friday_core::models::AiProviderSummary> {
        vec![friday_core::models::AiProviderSummary {
            id: "claude".to_owned(),
            name: "Claude".to_owned(),
            monogram: "C".to_owned(),
            tone: friday_core::models::TileTone::Slate,
            subtitle: String::new(),
            status: "準備完了".to_owned(),
            available: true,
            enabled: true,
            is_default: true,
        }]
    }
    fn ai_model_choices(&self) -> Vec<friday_core::models::AiModelChoice> {
        let choice =
            |provider: &str, model: &str, title: &str| friday_core::models::AiModelChoice {
                provider: provider.to_owned(),
                model: model.to_owned(),
                title: title.to_owned(),
                selected: self.ai_choice == (provider.to_owned(), model.to_owned()),
            };
        let mut out = vec![
            choice("", "", "自動"),
            choice("claude", "", "Claude · 既定"),
        ];
        if !self.ai_hidden.iter().any(|m| m == "opus") {
            out.push(choice("claude", "opus", "Claude · opus"));
        }
        out
    }
    fn set_ai_model_choice(&mut self, provider_id: &str, model: &str) {
        self.push(format!("ai-model {provider_id} {model}"));
        self.ai_choice = (provider_id.to_owned(), model.to_owned());
    }
    fn ai_provider_detail(
        &self,
        provider_id: &str,
    ) -> Option<friday_core::models::AiProviderDetail> {
        (provider_id == "claude").then(|| friday_core::models::AiProviderDetail {
            id: "claude".to_owned(),
            location_label: Some("実行ファイル".to_owned()),
            location: self.ai_location.clone(),
            models: vec![(
                "opus".to_owned(),
                !self.ai_hidden.iter().any(|m| m == "opus"),
            )],
        })
    }
    fn set_ai_provider_location(&mut self, provider_id: &str, value: &str) -> Result<(), String> {
        if value.contains("bad") {
            return Err("接続先が正しくありません".to_owned());
        }
        self.push(format!("ai-location {provider_id} {value}"));
        self.ai_location = value.trim().to_owned();
        Ok(())
    }
    fn set_ai_model_hidden(&mut self, provider_id: &str, model: &str, hidden: bool) {
        self.push(format!("ai-hidden {provider_id} {model} {hidden}"));
        self.ai_hidden.retain(|m| m != model);
        if hidden {
            self.ai_hidden.push(model.to_owned());
        }
    }
    fn refresh_ai_models(&mut self) {
        self.push("refresh-ai-models");
    }
    fn can_uninstall(&self) -> bool {
        true
    }
    fn uninstall(&mut self, remove_data: bool) -> Result<(), String> {
        self.push(format!("uninstall {remove_data}"));
        Ok(())
    }
    fn ask_ai_with_provider(&mut self, provider: Option<&str>, prompt: &str) {
        self.push(format!(
            "ask-ai {} {}",
            provider.unwrap_or("-"),
            prompt.lines().next().unwrap_or_default()
        ));
        self.inner.ask_ai(prompt);
    }
    fn clear_ai_conversation(&mut self) {
        self.push("clear-ai");
        self.inner.clear_ai_conversation();
    }
    fn paste_target_matches(&self, hwnd: isize, pid: u32) -> bool {
        self.push(format!("paste-target {hwnd} {pid}"));
        (hwnd, pid) == (42, 7)
    }
    fn folder_exists(&self, path: &str) -> bool {
        self.push(format!("folder-exists {path}"));
        !self.missing_folders
    }
    fn reset_palette_positions(&mut self) -> Result<String, String> {
        self.push("reset-palette-positions");
        Ok("パレットの位置を既定に戻しました".to_owned())
    }
    fn notify_settings_changed(&mut self) -> Result<(), String> {
        self.push("settings-saved");
        if *self.fail_settings_save.borrow() {
            Err("settings.json に書き込めません".to_owned())
        } else {
            Ok(())
        }
    }
    fn notify_tiles_changed(&mut self) -> Result<(), String> {
        self.push("tiles-changed");
        self.inner.notify_tiles_changed()
    }
    fn resolve_window_thumbnail(&self, id: &str, max_w: u32, max_h: u32) -> Option<IconBitmap> {
        self.push(format!("thumb {id} {max_w}x{max_h}"));
        let n = self
            .inner
            .switcher_windows()
            .iter()
            .position(|w| w.id == id)? as u64;
        self.thumbnails.then(|| bitmap(1000 + n, 8, 5))
    }
    fn poll_thumbnails_ready(&mut self) -> bool {
        self.thumbnails
    }
    fn release_idle_caches(&mut self) {
        self.push("release-idle");
    }
    fn fallback_destinations(&self) -> Vec<(String, String)> {
        self.inner.fallback_destinations()
    }
    fn registered_browsers(&self) -> Vec<(String, String)> {
        self.inner.registered_browsers()
    }
    fn application_rows(&self) -> Vec<(String, String)> {
        if self.apps == 0 {
            return self.inner.application_rows();
        }
        (0..self.apps)
            .map(|i| (format!("app:{i}.lnk"), format!("アプリ {i:03}")))
            .collect()
    }
    fn reload_applications(&mut self) {
        self.push("reload-apps");
    }
    fn reload_shared_definitions(&mut self) {
        self.push("reload-shared");
    }
    fn clear_clipboard_history(&mut self) -> Result<String, String> {
        self.push("clear-clipboard");
        Ok("クリップボード履歴をクリアしました".to_owned())
    }
    fn open_backup(&mut self, path: &str) -> Result<friday_core::models::BackupOpened, String> {
        use friday_core::models::{BackupCategory, BackupOpened};
        self.push(format!("open {path}"));
        Ok(BackupOpened {
            path: path.to_owned(),
            file_name: "b.fridaybackup".to_owned(),
            created_at: Some("2026-12-01T10:00:00+09:00".to_owned()),
            app_version: Some("1.0.0".to_owned()),
            categories: vec![
                (BackupCategory::Settings, 0),
                (BackupCategory::Quicklinks, 2),
            ],
        })
    }
    fn preview_backup(
        &self,
        categories: &[friday_core::models::BackupCategory],
    ) -> Vec<friday_core::models::BackupPreviewSection> {
        self.push(format!("preview {}", categories.len()));
        vec![friday_core::models::BackupPreviewSection {
            title: "Quicklinks: 2 件を足します".to_owned(),
            items: vec!["Docs — https://docs".to_owned()],
        }]
    }
    fn import_backup(
        &mut self,
        categories: &[friday_core::models::BackupCategory],
    ) -> Result<Vec<friday_core::models::BackupResultLine>, String> {
        self.push(format!("import {}", categories.len()));
        Ok(vec![friday_core::models::BackupResultLine {
            text: "設定: 変わる項目はありませんでした。".to_owned(),
            failed: false,
        }])
    }
    fn quicklinks(&self) -> Vec<QuicklinkEntry> {
        self.quicklinks.clone()
    }
    fn save_quicklink(&mut self, entry: QuicklinkEntry) -> Result<(), String> {
        self.push(format!(
            "save-quicklink {} {} {} {}",
            entry.id, entry.name, entry.link, entry.enabled
        ));
        match self.quicklinks.iter_mut().find(|q| q.id == entry.id) {
            Some(q) => *q = entry,
            None => self.quicklinks.push(entry),
        }
        Ok(())
    }
    fn delete_quicklink(&mut self, id: &str) -> Result<(), String> {
        self.push(format!("delete-quicklink {id}"));
        self.quicklinks.retain(|q| q.id != id);
        Ok(())
    }
    fn custom_commands(&self) -> Vec<CustomCommandEntry> {
        self.commands.clone()
    }
    fn save_custom_command(&mut self, entry: CustomCommandEntry) -> Result<(), String> {
        self.push(format!(
            "save-command {} {} {} {}",
            entry.id, entry.name, entry.file, entry.args
        ));
        if let Some(command) = self.commands.iter_mut().find(|c| c.id == entry.id) {
            *command = entry;
        } else {
            self.commands.push(entry);
        }
        Ok(())
    }
    fn delete_custom_command(&mut self, id: &str) -> Result<(), String> {
        self.push(format!("delete-command {id}"));
        self.commands.retain(|c| c.id != id);
        Ok(())
    }
    fn save_snippet(&mut self, entry: SnippetEntry) -> Result<(), String> {
        self.push(format!(
            "save-snippet {} {} {:?} {} confirmation={}",
            entry.id.0, entry.name, entry.keyword, entry.template, entry.show_confirmation
        ));
        Ok(())
    }
    fn delete_snippet(&mut self, id: &str) -> Result<(), String> {
        self.push(format!("delete-snippet {id}"));
        Ok(())
    }
    fn set_snippet_enabled(&mut self, id: &str, enabled: bool) -> Result<(), String> {
        self.push(format!("snippet-enabled {id} {enabled}"));
        self.disabled_snippets.retain(|d| d != id);
        if !enabled {
            self.disabled_snippets.push(id.to_owned());
        }
        Ok(())
    }
}

struct Ui {
    rt: Runtime<FridayUiState>,
    t: f64,
    log: Log,
    fail_save: Rc<RefCell<bool>>,
    height: f32,
}

#[derive(Default)]
struct Opts {
    image_preview: bool,
    thumbnails: bool,
    /// Runtime surface size (default 750×475, the palette).
    size: Option<(f32, f32)>,
    missing_folders: bool,
    apps: usize,
}

impl Ui {
    fn new() -> Self {
        Self::with(Opts::default())
    }

    fn with(opts: Opts) -> Self {
        let log: Log = Rc::default();
        let fail_save: Rc<RefCell<bool>> = Rc::default();
        let spy = Spy {
            inner: MockBackend::new(),
            log: log.clone(),
            fail_settings_save: fail_save.clone(),
            image_preview: opts.image_preview,
            thumbnails: opts.thumbnails,
            quicklinks: vec![QuicklinkEntry {
                id: "ql:portal".to_owned(),
                name: "社内ポータル".to_owned(),
                link: "https://portal.example.com/?q={q}".to_owned(),
                enabled: true,
            }],
            commands: Vec::new(),
            disabled_snippets: Vec::new(),
            missing_folders: opts.missing_folders,
            apps: opts.apps,
            ai_choice: (String::new(), String::new()),
            ai_hidden: Vec::new(),
            ai_location: String::new(),
        };
        let state = FridayUiState::with_backend(Box::new(spy));
        let size = opts.size.unwrap_or((750.0, 475.0));
        let mut rt = Runtime::new(state, root_view, size, Env::new(true, 1.0));
        rt.frame(0.0);
        Self {
            rt,
            t: 0.0,
            log,
            fail_save,
            height: size.1,
        }
    }

    fn frame(&mut self) {
        self.t += 1.0 / 60.0;
        self.rt.frame(self.t);
    }

    fn settle(&mut self) {
        for _ in 0..60 {
            self.frame();
        }
    }

    fn state(&self) -> &FridayUiState {
        &self.rt.state
    }

    fn run(&mut self, f: impl FnOnce(&mut FridayUiState)) {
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

    /// Selects `row` and scrolls it into view, as keyboard navigation does.
    fn select_and_reveal(&mut self, row: usize) {
        self.rt.update(|s, tx| {
            s.select(row);
            crate::keys::reveal_selection(s, tx);
        });
        self.frame();
    }

    fn has(&self, key: &str) -> bool {
        self.rt
            .elements()
            .iter()
            .any(|e| e.key.as_deref() == Some(key) && !e.exiting)
    }

    fn count_prefix(&self, prefix: &str) -> usize {
        self.rt
            .elements()
            .iter()
            .filter(|e| !e.exiting && e.key.as_deref().is_some_and(|k| k.starts_with(prefix)))
            .count()
    }

    fn count_trace(&self, trace: &str) -> usize {
        self.rt
            .elements()
            .iter()
            .filter(|e| !e.exiting && e.trace_name == Some(trace))
            .count()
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

    /// Wheels `key` fully on screen (below the Settings titlebar), then clicks its center.
    fn click(&mut self, key: &str) {
        self.settle();
        let top = if self.state().active_window == FridayWindowKind::Settings {
            48.0
        } else {
            0.0
        };
        let bottom = self.height;
        let mut sign = 1.0;
        for _ in 0..40 {
            let r = self.rect(key);
            if r[1] >= top && r[1] + r[3] <= bottom {
                break;
            }
            let dy = if r[1] + r[3] > bottom { -120.0 } else { 120.0 } * sign;
            self.rt.pointer_move(r[0] + r[2] / 2.0, bottom / 2.0);
            self.rt.wheel(r[0] + r[2] / 2.0, bottom / 2.0, dy);
            self.settle();
            if self.rect(key) == r {
                sign = -sign;
            }
        }
        let r = self.rect(key);
        assert!(
            r[1] >= top && r[1] + r[3] <= bottom,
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

    fn logged(&self, prefix: &str) -> bool {
        self.log.borrow().iter().any(|e| e.starts_with(prefix))
    }

    fn hud(&self) -> Option<(String, bool)> {
        self.state()
            .hud
            .as_ref()
            .map(|h| (h.message.clone(), h.is_error))
    }
}

fn ctrl() -> Mods {
    Mods {
        ctrl: true,
        cmd: true,
        ..Default::default()
    }
}

fn ctrl_shift() -> Mods {
    Mods {
        ctrl: true,
        cmd: true,
        shift: true,
        ..Default::default()
    }
}

/// Replaces the Launcher results with `n` distinct rows in one section.
fn fill_launcher(s: &mut FridayUiState, n: usize) {
    s.set_query("a");
    s.refresh_results();
    let base = s
        .search_page
        .items
        .first()
        .cloned()
        .or_else(|| s.search_page.fallbacks.first().cloned())
        .expect("mock results");
    s.search_page.items = (0..n)
        .map(|i| {
            let mut it = base.clone();
            it.id = ItemId(format!("v-{i}"));
            it.title = format!("virtual_{i}.txt");
            it.arguments.clear();
            it
        })
        .collect();
    s.search_page.fallbacks.clear();
    s.search_page.status = SearchStatus::Ready;
    s.calc_card = None;
    s.color_card = None;
    s.selected = 0;
    s.generation += 1;
}

// ── Virtualization ──────────────────────────────────────────────────────────

#[test]
fn launcher_builds_only_the_mounted_window_of_200_rows() {
    let mut ui = Ui::new();
    ui.run(|s| fill_launcher(s, 200));
    ui.settle();
    let (_, descs) = ui.state().launcher_row_descs();
    assert_eq!(descs.len(), 201, "one section header + 200 rows");
    assert!(matches!(
        descs[0],
        LauncherRowDesc::Section {
            item: 0,
            first: true
        }
    ));
    let mounted = ui.count_prefix("item-");
    assert!(mounted > 0 && mounted < 60, "{mounted} rows built of 200");
    assert!(ui.has("item-0-v-0"));
    assert!(!ui.has("item-199-v-199"), "far rows are not built");

    // The descriptors are reused until the results change.
    let (k1, a) = ui.state().launcher_row_descs();
    let (k2, b) = ui.state().launcher_row_descs();
    assert_eq!(k1, k2);
    assert!(Rc::ptr_eq(&a, &b), "no rebuild per frame");

    // Selecting an unbuilt row reaches it and shows it.
    ui.select_and_reveal(199);
    ui.settle();
    assert_eq!(ui.state().selected, 199);
    assert!(ui.has("item-199-v-199"));
    assert!(ui.count_prefix("item-") < 60);
}

#[test]
fn launcher_calc_and_fallbacks_are_virtual_rows_with_unique_headers() {
    let mut ui = Ui::new();
    ui.run(|s| {
        s.set_query("2+3");
        s.refresh_results();
    });
    ui.settle();
    assert!(ui.has("calc-card"));
    let (_, descs) = ui.state().launcher_row_descs();
    assert_eq!(descs[0], LauncherRowDesc::CalcHeader);
    assert_eq!(descs[1], LauncherRowDesc::Calc);
    if !ui.state().search_page.fallbacks.is_empty() {
        assert!(
            descs
                .iter()
                .any(|d| matches!(d, LauncherRowDesc::FallbackHeader { .. }))
        );
    }
}

#[test]
fn clipboard_snippet_and_task_lists_build_only_mounted_rows() {
    let mut ui = Ui::new();
    ui.run(|s| {
        s.push_mode(PaletteMode::Clipboard);
        let base = s.clipboard_items[0].clone();
        s.clipboard_items = (0..200)
            .map(|i| {
                let mut c = base.clone();
                c.id = ItemId(format!("clip-{i}"));
                c.pinned = i < 3;
                c.date_group = if i < 100 { "今日" } else { "昨日" }.to_owned();
                c
            })
            .collect();
        s.selected = 0;
    });
    ui.settle();
    let rows = ui.count_prefix("split-row-");
    assert!(rows > 0 && rows < 60, "{rows} clipboard rows built of 200");
    assert!(ui.has("clip-section-0"), "pinned header leads");
    ui.select_and_reveal(199);
    ui.settle();
    assert!(ui.has("split-row-clip-199"));

    ui.run(|s| {
        s.push_mode(PaletteMode::Snippets);
        let base = s.snippet_items[0].clone();
        s.snippet_items = (0..200)
            .map(|i| {
                let mut c = base.clone();
                c.id = ItemId(format!("snip-{i}"));
                c.arguments.clear();
                c
            })
            .collect();
        s.selected = 0;
    });
    ui.settle();
    let rows = ui.count_prefix("split-row-");
    assert!(rows > 0 && rows < 60, "{rows} snippet rows built of 200");

    ui.run(|s| {
        s.push_mode(PaletteMode::Tasks);
        let base = s.task_items[0].clone();
        s.task_items = (0..200)
            .map(|i| {
                let mut c = base.clone();
                c.id = ItemId(format!("task-{i}"));
                c
            })
            .collect();
        s.selected = 0;
    });
    ui.settle();
    let rows = ui.count_prefix("task-row-");
    assert!(rows > 0 && rows < 60, "{rows} task rows built of 200");
}

// ── M4: argument focus & choices ───────────────────────────────────────────

fn select_meeting_snippet(ui: &mut Ui) {
    ui.run(|s| s.push_mode(PaletteMode::Snippets));
    ui.settle();
    ui.run(|s| {
        let idx = s
            .snippet_items
            .iter()
            .position(|x| x.id.0 == "snip:mtg")
            .expect("mock meeting snippet");
        s.select(idx);
    });
    ui.settle();
}

#[test]
fn enter_with_missing_argument_focuses_its_field_and_typing_goes_there() {
    let mut ui = Ui::new();
    select_meeting_snippet(&mut ui);
    assert_eq!(ui.state().active_args.len(), 2);
    ui.key(Key::Enter);
    ui.settle();
    assert_eq!(ui.state().focused_arg, Some(0));
    assert_eq!(ui.rt.presented_focus_key(), Some("arg-input-0"));
    assert!(ui.hud().is_none());

    // A typed key now lands in the argument, not the search field.
    ui.rt.key(KeyEvent {
        key: Key::Text("定例".into()),
        mods: Mods::default(),
    });
    ui.frame();
    assert_eq!(ui.state().active_args[0].1.text, "定例");
    assert!(ui.state().query.text.is_empty());
}

#[test]
fn argument_arrows_switch_fields_only_at_unselected_edges() {
    let mut ui = Ui::new();
    select_meeting_snippet(&mut ui);
    assert_eq!(ui.state().active_args[1].1.text, "第1会議室");
    ui.key(Key::Tab);
    ui.run(|s| {
        let text = &mut s.active_args[0].1;
        text.replace_text("定例".to_owned());
        text.anchor = 0;
    });
    assert!(
        !ui.key(Key::Right),
        "leave a selected range to the text editor"
    );
    assert_eq!(ui.state().focused_arg, Some(0));
    ui.run(|s| {
        let text = &mut s.active_args[0].1;
        text.anchor = text.focus;
    });
    assert!(ui.key(Key::Right));
    ui.settle();
    assert_eq!(ui.rt.presented_focus_key(), Some("arg-input-1"));
    ui.run(|s| {
        let text = &mut s.active_args[1].1;
        text.anchor = 0;
        text.focus = 0;
    });
    assert!(ui.key(Key::Left));
    ui.settle();
    assert_eq!(ui.rt.presented_focus_key(), Some("arg-input-0"));
}

#[test]
fn clipboard_empty_state_uses_filter_or_no_match_message() {
    let mut ui = Ui::new();
    ui.run(|s| {
        s.push_mode(PaletteMode::Clipboard);
        s.clipboard_items.clear();
    });
    ui.settle();
    assert!(ui.shows_text("クリップボードの履歴はありません"));
    for filter in ClipboardTypeFilter::ALL
        .into_iter()
        .filter(|f| *f != ClipboardTypeFilter::All)
    {
        ui.run(|s| s.clipboard_filter = filter);
        assert!(ui.shows_text(&format!("{}の履歴はありません", filter.label())));
    }
    ui.run(|s| s.set_query("no matches"));
    ui.settle();
    assert!(ui.shows_text("一致する履歴はありません"));
}

#[test]
fn ctrl_e_opens_the_selected_launcher_editor() {
    let mut ui = Ui::new();
    let ctrl = Mods {
        ctrl: true,
        ..Mods::default()
    };
    ui.run(|s| {
        s.set_query("社内ポータル");
        s.refresh_results();
        let i = s
            .search_page
            .items
            .iter()
            .position(|item| item.id.0 == "ql:portal")
            .unwrap();
        s.search_page.items[i].id = ItemId::from("quicklink:ql:portal");
        s.select(i);
    });
    assert!(ui.press(Key::Command('e'), ctrl));
    ui.settle();
    assert_eq!(ui.state().settings_tab, SettingsCategory::Quicklinks);
    assert_eq!(ui.state().settings_form, Some(SettingsFormKind::Quicklink));
    assert_eq!(ui.state().settings_form_fields[0].text, "社内ポータル");
    let mut editor = None;
    ui.run(|s| editor = s.take_settings_editor());
    let mut settings = settings_ui();
    open_settings(&mut settings, SettingsCategory::Quicklinks);
    settings.run(|s| s.apply_settings_editor(editor.unwrap()));
    assert_eq!(
        settings.state().settings_form,
        Some(SettingsFormKind::Quicklink)
    );
    assert_eq!(
        settings.state().settings_form_fields[0].text,
        "社内ポータル"
    );
    ui.run(|s| {
        s.settings_form_fields[0].replace_text("新しいポータル名".to_owned());
        assert!(s.submit_settings_form());
    });
    let links = ui.state().backend.quicklinks();
    assert_eq!(links.len(), 1);
    assert_eq!(links[0].name, "新しいポータル名");
    assert_eq!(links[0].id, "ql:portal");

    ui.run(|s| {
        assert!(
            s.backend
                .save_custom_command(CustomCommandEntry {
                    id: "commands-legacy-0".to_owned(),
                    name: "ログ".to_owned(),
                    file: "notepad.exe".to_owned(),
                    args: "app.log".to_owned(),
                    working_directory: "logs".to_owned(),
                    enabled: true,
                })
                .is_ok()
        );
        s.open_window(FridayWindowKind::Palette);
        s.set_query("Visual Studio Code");
        s.refresh_results();
        let i = s
            .search_page
            .items
            .iter()
            .position(|item| item.id.0 == "app:vscode")
            .unwrap();
        s.select(i);
        s.search_page.items[i].id = ItemId::from("app:code.lnk");
    });
    assert!(ui.press(Key::Command('e'), ctrl));
    ui.settle();
    assert_eq!(ui.state().settings_tab, SettingsCategory::Applications);
    assert_eq!(ui.state().app_filter.text, "Visual Studio Code");
    assert!(ui.has("app-app:code.lnk"));
    assert!(!ui.has("app-store:Calc_8w!App"));

    ui.run(|s| {
        s.open_window(FridayWindowKind::Palette);
        let mut item = s.selected_search_item().unwrap().clone();
        item.id = ItemId::from("cmd:0:ログ");
        item.kind = friday_core::models::ItemKind::Command;
        s.search_page.items = vec![item];
        s.select(0);
    });
    assert!(ui.press(Key::Command('e'), ctrl));
    assert_eq!(ui.state().settings_tab, SettingsCategory::Commands);
    assert_eq!(ui.state().settings_form_fields[2].text, "app.log");
    ui.run(|s| {
        s.settings_form_fields[2].replace_text("next.log".to_owned());
        assert!(s.submit_settings_form());
    });
    let commands = ui.state().backend.custom_commands();
    assert_eq!(commands.len(), 1);
    assert_eq!(commands[0].id, "commands-legacy-0");
    assert_eq!(commands[0].args, "next.log");
    assert_eq!(commands[0].working_directory, "logs");

    ui.run(|s| s.open_window(FridayWindowKind::Palette));
    select_meeting_snippet(&mut ui);
    assert!(ui.press(Key::Command('e'), ctrl));
    assert_eq!(ui.state().settings_tab, SettingsCategory::Snippets);
    assert_eq!(
        ui.state().settings_form_edit.as_ref().unwrap().0,
        "snip:mtg"
    );
}

#[test]
fn choice_arguments_must_match_a_choice_exactly() {
    let mut ui = Ui::new();
    select_meeting_snippet(&mut ui);
    ui.run(|s| {
        s.active_args[0].1.replace_text("定例会議".to_owned());
        s.active_args[1].1.replace_text("第3会議室".to_owned());
    });
    ui.key(Key::Enter);
    ui.settle();
    assert!(
        !ui.logged("execute paste_snippet"),
        "invalid choice never pastes"
    );
    assert_eq!(ui.state().focused_arg, Some(1));
    assert_eq!(ui.rt.presented_focus_key(), Some("arg-input-1"));
    let (msg, err) = ui.hud().expect("hud");
    assert!(err && msg.contains("第1会議室"), "{msg}");
    assert!(ui.state().arg_choice_invalid(1));

    // Surrounding spaces are trimmed; the exact choice pastes.
    ui.run(|s| s.active_args[1].1.replace_text(" 第2会議室 ".to_owned()));
    assert!(!ui.state().arg_choice_invalid(1));
    ui.key(Key::Enter);
    assert!(ui.logged("execute paste_snippet"));
}

// ── M5: settings save errors ───────────────────────────────────────────────

#[test]
fn failed_settings_save_shows_an_error_hud() {
    let mut ui = Ui::new();
    *ui.fail_save.borrow_mut() = true;
    ui.run(|s| s.toggle_theme());
    let (msg, err) = ui.hud().expect("error hud");
    assert!(err && msg.contains("settings.json"), "{msg}");

    // The surface toggle never hides the error under its own success notice.
    ui.run(|s| s.toggle_surface_material());
    assert!(ui.hud().is_some_and(|(_, err)| err));

    *ui.fail_save.borrow_mut() = false;
    ui.run(|s| {
        s.hud = None;
        assert!(s.notify_settings_changed());
    });
    assert!(ui.hud().is_none());
}

// ── M6: duplicate hotkeys & clipboard clear-all ────────────────────────────

#[test]
fn hotkey_normalization_ignores_case_and_modifier_order() {
    assert_eq!(
        normalize_hotkey("Shift+Ctrl+K"),
        normalize_hotkey("ctrl+shift+k")
    );
    assert_eq!(normalize_hotkey("Control+Alt+Space"), "ctrl+alt+space");
    assert_eq!(normalize_hotkey(""), "");
}

#[test]
fn recording_a_duplicate_hotkey_is_refused_with_the_conflicting_feature() {
    let mut ui = Ui::new();
    ui.run(|s| {
        s.backend.settings_mut().file_search_hotkey = "Ctrl+Shift+F".to_owned();
        s.open_window(FridayWindowKind::Settings);
        s.toggle_hotkey_recording(HotkeyTarget::Clipboard);
    });
    assert!(ui.state().recording_hotkey);
    ui.press(Key::Command('f'), ctrl_shift());
    let (msg, err) = ui.hud().expect("conflict hud");
    assert!(err && msg.contains("ファイル検索"), "{msg}");
    assert!(ui.state().backend.settings().clipboard_hotkey.is_empty());
    assert!(!ui.state().recording_hotkey);

    // A free chord is saved on the recorded feature only.
    ui.run(|s| s.toggle_hotkey_recording(HotkeyTarget::Tasks));
    ui.press(
        Key::Command('t'),
        Mods {
            alt: true,
            ..ctrl()
        },
    );
    assert_eq!(ui.state().backend.settings().tasks_hotkey, "Ctrl+Alt+T");
    assert!(ui.logged("settings-saved"));
    assert_eq!(
        ui.state()
            .hotkey_conflict(HotkeyTarget::Tasks, "ctrl+alt+t"),
        None,
        "its own chord is no conflict"
    );
    assert_eq!(
        ui.state()
            .hotkey_conflict(HotkeyTarget::Palette, "alt+ctrl+t"),
        Some(HotkeyTarget::Tasks)
    );
}

#[test]
fn every_hotkey_has_a_recorder_row() {
    for target in HotkeyTarget::ALL {
        let found = SettingsCategory::ALL.iter().any(|cat| {
            catalog::rows(*cat).iter().any(|r| {
                matches!(r.control, catalog::Control::Custom(catalog::Custom::Hotkey(t)) if t == target)
            })
        });
        assert!(found, "{target:?} has no recorder");
    }
}

#[test]
fn clipboard_ctrl_shift_delete_confirms_then_clears_and_ctrl_delete_deletes_one() {
    let mut ui = Ui::new();
    ui.run(|s| s.push_mode(PaletteMode::Clipboard));
    ui.press(
        Key::Delete,
        Mods {
            shift: true,
            ..ctrl()
        },
    );
    let dlg = ui.state().confirm_dialog.clone().expect("confirmation");
    assert_eq!(dlg.pending_action_id, CLIPBOARD_CLEAR_ALL);
    assert!(dlg.destructive);
    assert!(
        !ui.logged("clear-clipboard"),
        "nothing clears before confirming"
    );
    ui.key(Key::Enter);
    assert!(ui.logged("clear-clipboard"));
    assert!(ui.state().confirm_dialog.is_none());
    assert!(
        !ui.logged("execute clipboard:"),
        "UI-local action never reaches execute"
    );

    ui.take_log();
    ui.press(Key::Delete, ctrl());
    assert!(!ui.logged("clear-clipboard"));
    assert!(
        ui.logged("execute delete"),
        "Ctrl+Delete deletes the selected clip: {:?}",
        ui.take_log()
    );
}

// ── L9: calculator error copy guard ────────────────────────────────────────

#[test]
fn calculator_error_card_copies_but_never_hides() {
    let q = ["1/0", "2^99999", "(1+"].into_iter().find(|q| {
        friday_core::calculator::try_evaluate_calc(q, false, true).is_some_and(|c| c.is_error)
    });
    let Some(q) = q else {
        return;
    };
    let mut ui = Ui::new();
    ui.run(|s| {
        s.set_query(q);
        s.refresh_results();
    });
    ui.key(Key::Enter);
    ui.press(Key::Enter, ctrl());
    ui.press(Key::Enter, ctrl_shift());
    // C# copies an error card's text like any answer (`BuildCard` puts the error in `Answer`)
    // and `CopyToClipboard` keeps the palette open.
    assert!(ui.logged("execute copy-text"));
    assert!(!ui.state().hide_requested);
}

// ── L11: argument field width ──────────────────────────────────────────────

#[test]
fn argument_width_uses_core_east_asian_units() {
    use friday_core::navigation::argument_field_width;
    assert_eq!(argument_field_width("ünïcödé"), 83.0);
    let mut ui = Ui::new();
    select_meeting_snippet(&mut ui);
    // 「件名」: 4 units → 72 (min); chip adds nothing without choices.
    assert_eq!(ui.rect("arg-chip-0")[2], argument_field_width("件名"));
    // 「会議室」 has choices: +18 for the chevron.
    assert_eq!(
        ui.rect("arg-chip-1")[2],
        argument_field_width("会議室") + 18.0
    );
}

// ── L12: folder levels restore query & selection ───────────────────────────

#[test]
fn leaving_a_folder_restores_its_query_and_selection() {
    let mut ui = Ui::new();
    ui.run(|s| s.push_mode(PaletteMode::FileSearch));
    // A top-level query the mock answers with at least two rows.
    let mut top_query = String::new();
    for q in ["見積", "pdf", "xlsx", "a", ""] {
        let q = q.to_owned();
        let probe = q.clone();
        ui.run(move |s| {
            s.set_query(&probe);
            s.refresh_results();
        });
        if ui.state().selectable_count() >= 2 {
            top_query = q;
            break;
        }
    }
    assert!(ui.state().selectable_count() >= 2, "mock file results");
    ui.run(|s| s.select(1));
    ui.run(|s| s.enter_folder("W:\\営業部"));
    ui.run(|s| {
        s.set_query("2026");
        s.refresh_results();
    });
    let inner_sel = ui.state().selectable_count().saturating_sub(1);
    ui.run(|s| s.select(inner_sel));
    ui.run(|s| s.enter_folder("W:\\営業部\\見積"));
    assert_eq!(ui.state().folder_stack.len(), 2);
    assert_eq!(ui.state().folder_stack[1].query, "2026");

    ui.run(|s| s.leave_folder());
    assert_eq!(ui.state().folder_drilldown.as_deref(), Some("W:\\営業部"));
    assert_eq!(ui.state().query.text, "2026");
    assert_eq!(ui.state().selected, inner_sel);

    ui.run(|s| s.leave_folder());
    assert_eq!(ui.state().folder_drilldown, None);
    assert_eq!(ui.state().query.text, top_query);
    assert_eq!(ui.state().selected, 1);
    assert!(ui.state().folder_stack.is_empty());
}

// ── Notes ──────────────────────────────────────────────────────────────────

fn open_note(ui: &mut Ui, title: &str, body: &str) {
    let (title, body) = (title.to_owned(), body.to_owned());
    ui.run(move |s| {
        s.backend.notes_mut().insert(
            0,
            NoteDocument {
                id: "note:test".to_owned(),
                title,
                body,
                updated_label: "たった今".to_owned(),
                read_error: None,
                stamp: None,
            },
        );
        s.active_note_idx = 0;
        s.open_window(FridayWindowKind::Notes);
    });
    ui.settle();
}

#[test]
fn unnamed_note_shows_its_first_line_in_header_and_switcher() {
    let mut ui = Ui::new();
    open_note(&mut ui, "無題", "# 買い物リスト\n- 牛乳");
    assert_eq!(ui.state().active_note_display_title(), "買い物リスト");
    assert!(ui.shows_text("買い物リスト"));
    // Typing a new first line relabels it at once.
    ui.run(|s| s.note_editor.replace_text("## 旅行の計画\n".to_owned()));
    ui.settle();
    assert!(ui.shows_text("旅行の計画"));
    ui.run(|s| s.note_switcher_open = true);
    ui.settle();
    assert!(ui.has("note-item-0"));
    assert!(ui.shows_text("旅行の計画"));
}

#[test]
fn notes_formatting_shortcuts_wrap_and_unwrap_the_selection() {
    let mut ui = Ui::new();
    open_note(&mut ui, "メモ", "hello world");
    ui.run(|s| s.note_editor.set_selection(6, 11));
    ui.press(Key::Command('b'), ctrl());
    assert_eq!(ui.state().note_editor.text, "hello **world**");
    assert_eq!(ui.state().note_editor.selected(), "world");
    assert!(ui.state().note_dirty);
    // Ctrl+B again unwraps.
    ui.press(Key::Command('b'), ctrl());
    assert_eq!(ui.state().note_editor.text, "hello world");

    ui.run(|s| s.note_editor.set_selection(0, 5));
    ui.press(Key::Command('i'), ctrl());
    assert_eq!(ui.state().note_editor.text, "*hello* world");
    ui.run(|s| s.note_editor.set_selection(8, 13));
    ui.press(Key::Command('x'), ctrl_shift());
    assert_eq!(ui.state().note_editor.text, "*hello* ~~world~~");
    ui.run(|s| s.note_editor.set_caret(0));
    ui.press(Key::Command('e'), ctrl());
    assert!(ui.state().note_editor.text.starts_with("``"));
    assert_eq!(ui.state().note_editor.range(), (1, 1));

    // Link: typing starts in the empty destination.
    ui.run(|s| {
        s.note_editor.replace_text("Friday".to_owned());
        s.note_editor.set_selection(0, 6);
    });
    ui.press(Key::Command('k'), ctrl());
    assert_eq!(ui.state().note_editor.text, "[Friday]()");
    assert_eq!(ui.state().note_editor.range(), (9, 9));

    // Heading toggles on the caret's line.
    ui.run(|s| {
        s.note_editor.replace_text("first\nsecond".to_owned());
        s.note_editor.set_caret(8);
    });
    let ctrl_alt = Mods {
        ctrl: true,
        cmd: true,
        alt: true,
        ..Default::default()
    };
    ui.press(Key::Command('1'), ctrl_alt);
    assert_eq!(ui.state().note_editor.text, "first\n# second");
    ui.press(Key::Command('1'), ctrl_alt);
    assert_eq!(ui.state().note_editor.text, "first\nsecond");
    ui.press(Key::Command('3'), ctrl_alt);
    assert_eq!(ui.state().note_editor.text, "first\n### second");
    ui.press(Key::Command('0'), ctrl_alt);
    assert_eq!(ui.state().note_editor.text, "first\nsecond");
    // WinUI has no Ctrl+Shift+H.
    ui.press(Key::Command('h'), ctrl_shift());
    assert_eq!(ui.state().note_editor.text, "first\nsecond");

    // Plain Ctrl+X (cut) is not taken over.
    assert!(!ui.press(Key::Command('x'), ctrl()));
}

#[test]
fn notes_editor_keys_follow_the_winui_list_helpers() {
    let mut ui = Ui::new();
    let plain = Mods::default();
    let shift = Mods {
        shift: true,
        ..Default::default()
    };
    open_note(&mut ui, "リスト", "* [x] 済み");
    ui.run(|s| s.note_editor.set_caret(s.note_editor.text.len()));
    // Enter keeps the bullet character and starts an open task.
    ui.press(Key::Enter, plain);
    assert_eq!(ui.state().note_editor.text, "* [x] 済み\n* [ ] ");
    // Tab nests the item by four spaces; Shift+Tab takes them back.
    ui.press(Key::Tab, plain);
    assert_eq!(ui.state().note_editor.text, "* [x] 済み\n    * [ ] ");
    ui.press(Key::Tab, shift);
    assert_eq!(ui.state().note_editor.text, "* [x] 済み\n* [ ] ");
    // Enter on the empty item leaves the list.
    ui.press(Key::Enter, plain);
    assert_eq!(ui.state().note_editor.text, "* [x] 済み\n");
    // Ordered lists continue and renumber.
    ui.run(|s| {
        s.note_editor.replace_text("1) a\n2) b".to_owned());
        s.note_editor.set_caret(4);
    });
    ui.press(Key::Enter, plain);
    assert_eq!(ui.state().note_editor.text, "1) a\n2) \n3) b");
    // Backspace at the start of an item's text removes the marker.
    ui.run(|s| {
        s.note_editor.replace_text("- 牛乳".to_owned());
        s.note_editor.set_caret(2);
    });
    assert!(ui.press(Key::Backspace, plain));
    assert_eq!(ui.state().note_editor.text, "牛乳");
    // Ctrl+Enter makes a task, then checks it with today's date.
    ui.run(|s| s.note_editor.set_caret(0));
    ui.press(Key::Enter, ctrl());
    assert_eq!(ui.state().note_editor.text, "- [ ] 牛乳");
    ui.press(Key::Enter, ctrl());
    let today = ui.state().backend.local_today().iso();
    assert_eq!(
        ui.state().note_editor.text,
        format!("- [x] 牛乳 ✅ {today}")
    );
    ui.press(Key::Enter, ctrl());
    assert_eq!(ui.state().note_editor.text, "- [ ] 牛乳");
    // Tab outside a list is a tab character.
    ui.run(|s| {
        s.note_editor.replace_text("x".to_owned());
        s.note_editor.set_caret(1);
    });
    ui.press(Key::Tab, plain);
    assert_eq!(ui.state().note_editor.text, "x\t");
}

#[test]
fn unreadable_note_is_listed_and_leaves_the_editor_untouched() {
    let mut ui = Ui::new();
    open_note(&mut ui, "会議", "この本文を残す");
    let error = "「壊れた」は UTF-8 ではないため開けません。";
    ui.run(|s| {
        s.backend.notes_mut().insert(
            1,
            NoteDocument {
                id: "note:broken".to_owned(),
                title: "壊れた".to_owned(),
                body: String::new(),
                updated_label: String::new(),
                read_error: Some(error.to_owned()),
                stamp: None,
            },
        );
    });
    ui.press(Key::Command('p'), ctrl());
    assert!(ui.shows_text("壊れた"));
    ui.key(Key::Down);
    ui.key(Key::Enter);
    assert_eq!(ui.state().note_editor.text, "この本文を残す");
    assert_eq!(ui.state().active_note_display_title(), "会議");
    assert_eq!(ui.state().hud.as_ref().unwrap().message, error);
}

#[test]
fn notes_typing_space_expands_tasks_and_dates_and_paste_links() {
    let mut ui = Ui::new();
    open_note(&mut ui, "入力", "");
    for character in ["[", "]", " "] {
        ui.rt.update(|s, tx| {
            s.note_editor.insert(character);
            s.note_source_changed(tx);
        });
    }
    assert_eq!(ui.state().note_editor.text, "- [ ] ");
    ui.run(|s| s.note_editor.insert("買う @明日"));
    ui.rt.update(|s, tx| s.note_source_changed(tx));
    ui.run(|s| s.note_editor.insert(" "));
    ui.rt.update(|s, tx| s.note_source_changed(tx));
    let tomorrow = ui.state().backend.local_today().add_days(1).iso();
    assert_eq!(
        ui.state().note_editor.text,
        format!("- [ ] 買う 📅 {tomorrow} ")
    );
    ui.run(|s| {
        s.note_editor.replace_text("Friday".to_owned());
        s.note_editor.set_selection(0, 6);
    });
    let mut pasted = false;
    ui.rt
        .update(|s, tx| pasted = s.paste_into_note("https://example.com", tx));
    assert!(pasted);
    assert_eq!(ui.state().note_editor.text, "[Friday](https://example.com)");
}

#[test]
fn notes_toolbar_buttons_apply_formats() {
    let mut ui = Ui::new();
    open_note(&mut ui, "メモ", "abc");
    ui.run(|s| {
        s.note_toolbar_open = true;
        s.note_editor.set_selection(0, 3);
    });
    ui.settle();
    for id in [
        "heading", "bold", "italic", "strike", "code", "link", "list", "task",
    ] {
        assert!(ui.has(&format!("fmt-{id}")), "{id} button");
    }
    ui.click("fmt-strike");
    assert_eq!(ui.state().note_editor.text, "~~abc~~");
    ui.run(|s| {
        s.apply_note_format(NoteFormat::Heading(2))
            .then_some(())
            .unwrap()
    });
    assert_eq!(ui.state().note_editor.text, "## ~~abc~~");
}

#[test]
fn notes_find_uses_selection_and_wraps_in_both_directions() {
    let mut ui = Ui::new();
    open_note(&mut ui, "検索", "ｶﾞ ガ が");
    ui.run(|s| s.note_editor.set_selection(7, 10));
    ui.press(Key::Command('f'), ctrl());
    assert_eq!(ui.state().note_find_query.text, "ガ");
    assert_eq!(ui.state().note_find_label(), "2 / 3");
    ui.press(Key::Enter, Mods::default());
    assert_eq!(ui.state().note_find_label(), "3 / 3");
    ui.press(Key::Enter, Mods::default());
    assert_eq!(ui.state().note_find_label(), "1 / 3");
    ui.press(
        Key::Enter,
        Mods {
            shift: true,
            ..Mods::default()
        },
    );
    assert_eq!(ui.state().note_find_label(), "3 / 3");
    ui.press(Key::Escape, Mods::default());
    assert!(!ui.state().note_find_open);
    assert_eq!(ui.state().note_editor.selected(), "が");
}

#[test]
fn notes_find_reveals_a_match_below_the_visible_editor() {
    let mut ui = Ui::new();
    let source = format!("head\n{}far away", "filler\n".repeat(80));
    open_note(&mut ui, "長いノート", &source);
    ui.press(Key::Command('f'), ctrl());
    ui.rt.update(|s, tx| {
        s.note_find_query.replace_text("far away");
        s.note_find_query_changed(tx);
    });
    ui.settle();
    assert_eq!(ui.state().note_editor.selected(), "far away");
    let text_top = ui.rect("note-editor")[1];
    let viewport_top = ui.rect("notes-body")[1];
    assert!(
        text_top < viewport_top - 100.0,
        "editor did not scroll: {text_top} vs {viewport_top}"
    );
}

#[test]
fn notes_browser_can_rename_cancel_trash_and_select_the_next_note() {
    let mut ui = Ui::new();
    open_note(&mut ui, "原稿", "編集本文");
    ui.press(Key::Command('p'), ctrl());
    assert!(ui.has("note-switcher-input"));
    ui.press(Key::Function(2), Mods::default());
    ui.run(|s| {
        s.note_rename
            .as_mut()
            .unwrap()
            .1
            .replace_text("改名".to_owned())
    });
    ui.press(Key::Enter, Mods::default());
    assert_eq!(ui.state().active_note_display_title(), "改名");
    let shift = Mods {
        shift: true,
        ..Mods::default()
    };
    ui.press(Key::Delete, shift);
    assert!(ui.has("note-trash-dialog"));
    ui.press(Key::Escape, Mods::default());
    assert_eq!(ui.state().active_note_display_title(), "改名");
    ui.press(Key::Delete, shift);
    ui.click("note-trash-confirm");
    assert!(ui.state().backend.notes().iter().all(|n| n.title != "改名"));
    assert!(ui.state().has_active_note());
}

// ── Image previews & switcher thumbnails ───────────────────────────────────

#[test]
fn file_image_preview_renders_real_pixels_with_dimensions() {
    let mut ui = Ui::with(Opts {
        image_preview: true,
        ..Opts::default()
    });
    ui.run(|s| s.push_mode(PaletteMode::FileSearch));
    ui.settle();
    assert!(ui.state().selectable_count() > 0, "mock recent files");
    assert!(matches!(
        ui.state().preview.content,
        PreviewContent::Image { .. }
    ));
    assert_eq!(ui.count_trace(PREVIEW_IMAGE_TRACE), 1);
    assert!(ui.has("preview-image-dims"));
    assert!(ui.shows_text("1920 × 1080"));
    assert_eq!(ui.state().preview_image_cache.borrow().len(), 1);

    // Quick Look shows the same texture enlarged.
    ui.press(Key::Command('y'), ctrl());
    ui.settle();
    assert!(ui.state().quick_look_open);
    assert_eq!(ui.count_trace(PREVIEW_IMAGE_TRACE), 2);
    assert_eq!(
        ui.state().preview_image_cache.borrow().len(),
        1,
        "one upload"
    );

    // Released while hidden (checked before the next frame would upload it again).
    ui.rt.update(|s, _| {
        s.release_idle_caches();
        assert!(s.preview_image_cache.borrow().is_empty());
    });
    assert!(ui.logged("release-idle"));
}

#[test]
fn switcher_cards_show_live_thumbnails_and_drop_them_on_leave() {
    let mut ui = Ui::with(Opts {
        thumbnails: true,
        ..Opts::default()
    });
    ui.run(|s| s.open_window(FridayWindowKind::WindowSwitcher));
    ui.settle();
    let n = ui.state().backend.switcher_windows().len();
    assert!(n > 0);
    let shown = n.min(6);
    assert_eq!(ui.count_trace(WINDOW_THUMB_TRACE), shown);
    assert!(ui.has("switch-thumb-0"));
    assert!(ui.logged("thumb "), "requested at 320×200");
    assert!(ui.log.borrow().iter().any(|e| e.ends_with("320x200")));
    assert_eq!(ui.state().thumbnail_cache.borrow().len(), shown);
    let mut dirty = false;
    ui.run(|s| dirty = s.poll_backend());
    assert!(dirty, "a finished capture repaints");

    ui.run(|s| s.open_window(FridayWindowKind::Palette));
    assert!(ui.state().thumbnail_cache.borrow().is_empty());
}

#[test]
fn switcher_without_captures_keeps_mock_cards() {
    let mut ui = Ui::new();
    ui.run(|s| s.open_window(FridayWindowKind::WindowSwitcher));
    ui.settle();
    assert_eq!(ui.count_trace(WINDOW_THUMB_TRACE), 0);
    assert!(ui.has("switch-card-0"));
}

// ── Idle cache release ─────────────────────────────────────────────────────

#[test]
fn hiding_releases_idle_caches_once_per_hide() {
    let mut ui = Ui::new();
    ui.run(|s| {
        let mut cache = s.icon_cache.borrow_mut();
        for i in 0..100 {
            cache.pixels_for(&bitmap(i, 2, 2));
        }
    });
    assert_eq!(ui.state().icon_cache.borrow().len(), 100);
    ui.run(|s| {
        s.window_visible = false;
        s.poll_backend();
        s.poll_backend();
    });
    assert_eq!(
        ui.log
            .borrow()
            .iter()
            .filter(|e| *e == "release-idle")
            .count(),
        1
    );
    assert_eq!(
        ui.state().icon_cache.borrow().len(),
        crate::state::IDLE_ICON_CACHE_CAPACITY
    );
    // The most recently used icons survive the trim.
    assert!(ui.state().icon_cache.borrow().contains(99));
    assert!(!ui.state().icon_cache.borrow().contains(0));

    ui.run(|s| {
        s.window_visible = true;
        s.poll_backend();
        s.window_visible = false;
        s.poll_backend();
    });
    assert_eq!(
        ui.log
            .borrow()
            .iter()
            .filter(|e| *e == "release-idle")
            .count(),
        2
    );
}

// ── Tile Launcher editing ──────────────────────────────────────────────────

fn tiles_ui() -> Ui {
    Ui::with(Opts {
        size: Some((
            crate::tokens::dim::TILE_WINDOW_WIDTH,
            crate::tokens::dim::TILE_WINDOW_HEIGHT,
        )),
        ..Opts::default()
    })
}

fn settings_ui() -> Ui {
    Ui::with(Opts {
        size: Some((
            crate::tokens::dim::SETTINGS_WIDTH,
            crate::tokens::dim::SETTINGS_HEIGHT,
        )),
        ..Opts::default()
    })
}

fn open_tiles(ui: &mut Ui) -> usize {
    ui.run(|s| s.open_window(FridayWindowKind::TileLauncher));
    ui.settle();
    ui.state()
        .current_tile_tab()
        .and_then(|t| t.slots.iter().position(Option::is_none))
        .expect("an empty slot")
}

#[test]
fn clicking_an_empty_tile_adds_it_through_the_inline_form() {
    let mut ui = tiles_ui();
    let empty = open_tiles(&mut ui);
    // A plain click offers the two OS pickers (C# `ShowRegisterChoices(includeText: false)`).
    ui.click(&format!("tile-{empty}"));
    ui.settle();
    assert!(ui.has("tile-ctx-pick-file") && ui.has("tile-ctx-pick-folder"));
    assert!(!ui.has("tile-ctx-add"));
    ui.key(Key::Escape);
    // 「URL・パスを入力…」 (right-click / ⋯) opens the 登録 form.
    ui.run(move |s| s.open_tile_register_choices(empty, None, true));
    ui.click("tile-ctx-add");
    ui.settle();
    assert!(ui.has("tile-editor"));
    assert!(ui.state().tile_editor.as_ref().is_some_and(|e| e.is_new));

    // An empty path is refused.
    ui.click("tile-editor-save");
    assert!(
        ui.has("tile-dialog-error"),
        "the message stays in the dialog"
    );
    assert!(ui.state().tile_editor.is_some());

    ui.run(|s| {
        let ed = s.tile_editor.as_mut().unwrap();
        ed.path.replace_text("C:\\Tools\\report.xlsx".to_owned());
    });
    ui.click("tile-editor-save");
    let slot = ui
        .state()
        .current_tile_tab()
        .and_then(|t| t.slots[empty].clone())
        .expect("saved");
    assert_eq!(
        slot.name, "report.xlsx",
        "name defaults to the path's last part"
    );
    assert_eq!(
        slot.icon,
        friday_core::models::IconHint::FileExt("xlsx".to_owned())
    );
    assert!(ui.logged("tiles-changed"));
    assert!(ui.state().tile_editor.is_none());
}

#[test]
fn tiles_edit_delete_and_move_from_keyboard_and_footer() {
    let mut ui = tiles_ui();
    let empty = open_tiles(&mut ui);
    let filled = ui
        .state()
        .current_tile_tab()
        .and_then(|t| t.slots.iter().position(Option::is_some))
        .expect("a filled slot");
    let name = ui.state().current_tile_tab().unwrap().slots[filled]
        .as_ref()
        .unwrap()
        .name
        .clone();

    // 編集 (context menu) opens the form for the tile; F2 is not a Friday key.
    ui.run(|s| s.selected_tile_slot = filled);
    ui.key(Key::Function(2));
    assert!(
        ui.state().tile_editor.is_none(),
        "F2 does nothing (C# has no such key)"
    );
    ui.run(move |s| s.open_tile_editor(filled));
    let ed = ui.state().tile_editor.as_ref().expect("editor");
    assert!(!ed.is_new && ed.name.text == name);
    ui.run(|s| {
        s.tile_editor
            .as_mut()
            .unwrap()
            .name
            .replace_text("改名".to_owned())
    });
    ui.run(|s| {
        s.save_tile_editor();
    });
    assert_eq!(
        ui.state().current_tile_tab().unwrap().slots[filled]
            .as_ref()
            .unwrap()
            .name,
        "改名"
    );

    // 別のマスへ移動 (context menu): the combo picks the empty slot, 移動 swaps the two.
    ui.run(|s| s.selected_tile_slot = filled);
    ui.settle();
    ui.run(move |s| s.open_tile_move_dialog(filled));
    ui.settle();
    assert!(ui.has("tile-move-dialog"));
    ui.run(move |s| {
        s.tile_dialog = Some(crate::state::TileDialog::MoveTile {
            slot: filled,
            target: empty,
            open: false,
        });
    });
    ui.click("tile-move-apply");
    let tab = ui.state().current_tile_tab().unwrap().clone();
    assert!(tab.slots[filled].is_none());
    assert_eq!(tab.slots[empty].as_ref().unwrap().name, "改名");
    ui.run(move |s| s.selected_tile_slot = empty);

    // Ctrl+→ is only a selection step now (C# arrows ignore modifiers); nothing swaps.
    ui.take_log();
    let cols = tab.columns;
    let next = (empty + 1) % (cols * tab.rows);
    ui.press(Key::Right, ctrl());
    assert_eq!(
        ui.state().current_tile_tab().unwrap().slots[empty]
            .as_ref()
            .unwrap()
            .name,
        "改名"
    );
    assert!(!ui.logged("tiles-changed"));
    ui.run(move |s| s.selected_tile_slot = empty);
    let _ = next;

    // Delete asks first: Enter / Esc keep the tile (Cancel is the default), 登録を解除 removes it.
    ui.key(Key::Delete);
    assert!(ui.has("tile-confirm"));
    ui.key(Key::Enter);
    assert!(ui.state().tile_dialog.is_none());
    assert!(ui.state().current_tile_tab().unwrap().slots[empty].is_some());
    ui.key(Key::Delete);
    ui.click("tile-confirm-ok");
    assert!(ui.state().current_tile_tab().unwrap().slots[empty].is_none());
}

#[test]
fn tile_tabs_rename_in_place() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.run(|s| s.begin_tile_tab_rename(0));
    ui.settle();
    assert!(ui.has("tile-tab-rename-input"));
    ui.run(|s| {
        s.tile_tab_rename
            .as_mut()
            .unwrap()
            .1
            .replace_text("仕事".to_owned())
    });
    ui.run(|s| {
        assert!(s.commit_tile_tab_rename());
    });
    assert_eq!(ui.state().backend.tile_tabs()[0].name, "仕事");
    assert!(ui.logged("tiles-changed"));
}

// ── Settings wiring ────────────────────────────────────────────────────────

fn open_settings(ui: &mut Ui, cat: SettingsCategory) {
    ui.run(move |s| {
        s.open_window(FridayWindowKind::Settings);
        s.navigate_settings(cat);
    });
    ui.settle();
}

#[test]
fn quicklinks_list_toggle_add_and_delete() {
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::Quicklinks);
    assert!(ui.has("ql-0") && ui.shows_text("社内ポータル"));
    assert!(!ui.shows_text("モック"));
    ui.run(|s| s.toggle_quicklink_enabled("ql:portal"));
    assert!(ui.logged("save-quicklink ql:portal 社内ポータル"));
    assert!(ui.log.borrow().iter().any(|e| e.ends_with(" false")));

    ui.run(|s| s.toggle_settings_form(SettingsFormKind::Quicklink));
    ui.settle();
    assert!(ui.has("settings-form-Quicklink"));
    // Required fields are checked first.
    ui.run(|s| {
        assert!(!s.submit_settings_form());
    });
    ui.run(|s| {
        s.settings_form_fields[0].replace_text("Wiki".to_owned());
        s.settings_form_fields[1].replace_text("https://wiki.example.com".to_owned());
    });
    ui.run(|s| {
        assert!(s.submit_settings_form());
    });
    assert!(ui.logged("save-quicklink ql:user-1 Wiki https://wiki.example.com true"));
    assert!(ui.state().settings_form.is_none());
    ui.settle();
    assert!(ui.has("ql-1"));

    ui.click("ql-0-delete");
    assert!(ui.logged("delete-quicklink ql:portal"));
}

#[test]
fn commands_and_snippets_are_managed_through_the_backend() {
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::Commands);
    assert!(ui.has("cmd-empty"));
    ui.run(|s| {
        s.toggle_settings_form(SettingsFormKind::Command);
        s.settings_form_fields[0].replace_text("ログ".to_owned());
        s.settings_form_fields[1].replace_text("notepad.exe".to_owned());
        s.settings_form_fields[2].replace_text("app.log".to_owned());
        s.submit_settings_form();
    });
    assert!(ui.logged("save-command cmd:user-1 ログ notepad.exe app.log"));
    ui.settle();
    assert!(ui.has("cmd-0"));
    ui.click("cmd-0-delete");
    assert!(ui.logged("delete-command cmd:user-1"));

    open_settings(&mut ui, SettingsCategory::Snippets);
    assert!(ui.has("snip-0") && ui.has("snip-0-switch"));
    let first = ui.state().backend.search_snippets("")[0].clone();
    assert!(first.enabled);
    ui.click("snip-0-switch");
    assert!(ui.logged(&format!("snippet-enabled {} false", first.id.0)));
    // Search now skips it, but Settings keeps it listed (switch off) so it can come back.
    assert!(
        !ui.state()
            .backend
            .search_snippets("")
            .iter()
            .any(|s| s.id == first.id)
    );
    let listed = ui.state().settings_snippets();
    let pos = listed
        .iter()
        .position(|s| s.id == first.id)
        .expect("still listed");
    assert!(!listed[pos].enabled);
    ui.click(&format!("snip-{pos}-switch"));
    assert!(ui.logged(&format!("snippet-enabled {} true", first.id.0)));
    assert!(
        ui.state()
            .settings_snippets()
            .iter()
            .any(|s| s.id == first.id && s.enabled)
    );
    ui.run(|s| {
        s.toggle_settings_form(SettingsFormKind::Snippet);
        s.settings_form_fields[0].replace_text("挨拶".to_owned());
        s.settings_form_fields[2].replace_text("こんにちは".to_owned());
        s.submit_settings_form();
    });
    assert!(ui.logged("save-snippet snip:user-1 挨拶 None こんにちは"));
    ui.run(|s| s.delete_snippet("snip:sig"));
    assert!(ui.logged("delete-snippet snip:sig"));
}

#[test]
fn snippet_global_expand_and_window_cycle_mode_are_real_settings() {
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::Snippets);
    let idx = catalog::rows(SettingsCategory::Snippets)
        .iter()
        .position(|r| r.title == "キーワードで展開する")
        .unwrap();
    let before = ui.state().backend.settings().snippets_global_expand;
    ui.click(&format!("setting-Snippets-{idx}-control"));
    assert_eq!(
        ui.state().backend.settings().snippets_global_expand,
        !before
    );
    assert!(ui.logged("settings-saved"));

    ui.run(|s| {
        s.backend.settings_mut().window_management_enabled = true;
        s.navigate_settings(SettingsCategory::WindowManagement);
    });
    ui.settle();
    let idx = catalog::rows(SettingsCategory::WindowManagement)
        .iter()
        .position(|r| r.title == "順次切り替え")
        .unwrap();
    assert_eq!(
        ui.state().backend.settings().window_cycle_mode,
        WindowCycleMode::Off
    );
    ui.click(&format!("setting-WindowManagement-{idx}-control"));
    ui.click(&format!("setting-WindowManagement-{idx}-control-1"));
    assert_eq!(
        ui.state().backend.settings().window_cycle_mode,
        WindowCycleMode::Sizes
    );
    ui.click(&format!("setting-WindowManagement-{idx}-control"));
    ui.click(&format!("setting-WindowManagement-{idx}-control-2"));
    assert_eq!(
        ui.state().backend.settings().window_cycle_mode,
        WindowCycleMode::Displays
    );
}

#[test]
fn backup_import_picks_a_file_previews_and_adds() {
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::Backup);
    ui.run(|s| assert!(!s.import_backup(), "nothing open"));
    ui.click("bk-im-pick-button");
    assert_eq!(
        ui.state().backup_pick_requested,
        Some(false),
        "open dialog asked"
    );
    ui.run(|s| s.open_backup("D:\\b.fridaybackup"));
    assert!(ui.logged("open D:\\b.fridaybackup"));
    assert!(
        ui.logged("preview 2"),
        "both categories ticked and previewed"
    );
    assert!(ui.has("bk-im-quicklinks-switch"));
    assert!(ui.has("bk-im-preview-0"));
    ui.click("bk-im-quicklinks-switch");
    assert!(ui.logged("preview 1"));
    ui.click("bk-im-run-button");
    assert!(ui.logged("import 1"));
    assert!(ui.state().backup_opened.is_none());
    assert!(ui.has("bk-im-result-0"));
    assert!(ui.hud().is_some_and(|(_, err)| !err));
}

#[test]
fn clipboard_exclusions_add_by_kind_and_delete() {
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::Clipboard);
    ui.run(|s| {
        s.clip_exclusion_input = rune::TextEdit::new(" KeePass.exe ");
        assert!(s.add_clip_exclusion());
        s.clip_exclusion_input = rune::TextEdit::new("*パスワード*");
        assert!(s.add_clip_exclusion());
        s.clip_exclusion_input = rune::TextEdit::new("keepass.EXE");
        assert!(!s.add_clip_exclusion(), "duplicate ignoring case");
    });
    let st = ui.state().backend.settings();
    assert_eq!(st.clipboard_excluded_apps, ["KeePass.exe"]);
    assert_eq!(st.clipboard_excluded_titles, ["*パスワード*"]);
    assert!(ui.has("clip-excl-app-0"));
    ui.click("clip-excl-app-0-delete");
    assert!(
        ui.state()
            .backend
            .settings()
            .clipboard_excluded_apps
            .is_empty()
    );
    assert!(ui.has("clip-excl-title-0"));
}

#[test]
fn fallbacks_reorder_hide_and_pick_a_browser() {
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::Fallbacks);
    assert!(ui.has("fallback-0"));
    ui.click("fallback-1-up");
    assert_eq!(
        ui.state().backend.settings().fallbacks_order,
        ["files", "web", "ai"]
    );
    ui.click("fallback-2-switch");
    assert_eq!(ui.state().backend.settings().fallbacks_disabled, ["ai"]);
    ui.click("fallback-2-switch");
    assert!(ui.state().backend.settings().fallbacks_disabled.is_empty());
    ui.run(|s| {
        s.cycle_browser();
        assert_eq!(
            s.backend.settings().browser.as_deref(),
            Some("Google Chrome")
        );
        s.cycle_browser();
        s.cycle_browser();
        assert_eq!(
            s.backend.settings().browser,
            None,
            "wraps to Windows' default"
        );
    });
}

#[test]
fn apps_hide_alias_filter_and_reload() {
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::Applications);
    assert!(ui.has("app-app:code.lnk"));
    assert!(ui.has("app-store:Calc_8w!App"));
    ui.click("app-store:Calc_8w!App-switch");
    assert_eq!(
        ui.state().backend.settings().applications_hidden,
        ["store:Calc_8w!App"]
    );
    ui.click("app-app:code.lnk-alias");
    assert!(ui.has("app-app:code.lnk-alias-input-box"));
    ui.run(|s| s.app_alias_input = rune::TextEdit::new("code、vs, code"));
    ui.click("app-app:code.lnk-alias-save");
    assert_eq!(
        ui.state().backend.settings().applications_aliases["app:code.lnk"],
        ["code", "vs"]
    );
    assert!(!ui.has("app-app:code.lnk-alias-input-box"));
    ui.run(|s| s.app_filter = rune::TextEdit::new("VS"));
    ui.settle();
    assert!(
        ui.has("app-app:code.lnk") && !ui.has("app-store:Calc_8w!App"),
        "alias matches the filter"
    );
    ui.run(|s| s.app_filter = rune::TextEdit::new("zzz"));
    ui.settle();
    assert!(ui.has("apps-empty"));
    ui.click("setting-Applications-0-control-run");
    assert!(ui.logged("reload-apps"));
}

/// Settings › アプリ with 400 apps (a full Start Menu): a frame after a toggle stays cheap
/// enough to keep the settings window responsive.
#[test]
fn apps_page_with_many_apps_rebuilds_quickly() {
    let mut ui = Ui::with(Opts {
        size: Some((
            crate::tokens::dim::SETTINGS_WIDTH,
            crate::tokens::dim::SETTINGS_HEIGHT,
        )),
        apps: 400,
        ..Opts::default()
    });
    open_settings(&mut ui, SettingsCategory::Applications);
    ui.settle();
    let started = std::time::Instant::now();
    ui.run(|s| s.toggle_app_hidden("app:5.lnk"));
    ui.frame();
    let elapsed = started.elapsed();
    eprintln!("apps page frame after toggle (400 apps): {elapsed:?}");
    // Virtualized: the first app is mounted, the 400th is not, and only a window of rows exists.
    assert!(ui.has("app-app:0.lnk"));
    assert!(!ui.has("app-app:399.lnk"));
    assert!(
        ui.count_prefix("app-app:") < 120,
        "only mounted rows are built"
    );
    assert!(elapsed.as_millis() < 1500, "{elapsed:?}");
}

/// App rows are keyed by app id, so filtering never hands one app another's row (and its hover
/// or animation state), and the filter text only narrows the mounted rows.
#[test]
fn app_rows_keep_stable_keys_while_filtering() {
    let mut ui = Ui::with(Opts {
        size: Some((
            crate::tokens::dim::SETTINGS_WIDTH,
            crate::tokens::dim::SETTINGS_HEIGHT,
        )),
        apps: 40,
        ..Opts::default()
    });
    open_settings(&mut ui, SettingsCategory::Applications);
    assert!(ui.has("app-app:7.lnk-switch"));
    ui.run(|s| s.app_filter = rune::TextEdit::new("007"));
    ui.settle();
    assert!(
        ui.has("app-app:7.lnk-switch"),
        "same key before and after the filter"
    );
    assert!(!ui.has("app-app:8.lnk"));
    assert_eq!(ui.state().app_list_cache.borrow().shown_len(), 1);
    ui.run(|s| s.app_filter = rune::TextEdit::new(""));
    ui.settle();
    assert!(ui.has("app-app:8.lnk"));
    assert_eq!(ui.state().app_list_cache.borrow().shown_len(), 40);
}

/// The Notes view caches its per-text work: format detection, UTF-16 length and markdown spans
/// are recomputed only when the text, the selection or the theme changes.
#[test]
fn note_view_cache_invalidates_on_text_selection_and_theme() {
    let mut ui = settings_ui();
    ui.run(|s| {
        s.note_editor = rune::TextEdit::new("# Title\nplain\n```\ncode\n```\n日本語");
        let ed = &mut s.note_editor;
        ed.set_selection(2, 2);
        assert_eq!(s.note_heading_level(), 1, "caret in the heading line");
        assert!(!s.note_format_active(NoteFormat::CodeBlock));
        let code = s.note_editor.text.find("code").unwrap();
        s.note_editor.set_selection(code, code);
        assert_eq!(
            s.note_heading_level(),
            0,
            "selection change refreshes the cache"
        );
        assert!(s.note_format_active(NoteFormat::CodeBlock));
        // A text change with the same selection drops the cached formatting.
        s.note_editor = rune::TextEdit::new("## Title\n");
        s.note_editor.set_selection(2, 2);
        assert_eq!(s.note_heading_level(), 2);
        assert!(!s.note_format_active(NoteFormat::CodeBlock));
        assert_eq!(s.note_utf16_len(), 9);
        s.note_editor = rune::TextEdit::new("日本語😀");
        assert_eq!(
            s.note_utf16_len(),
            5,
            "UTF-16 units, surrogate pair counted twice"
        );

        let builds = std::cell::Cell::new(0);
        let build = |_: &str, _: (usize, usize)| {
            builds.set(builds.get() + 1);
            (Vec::new(), Vec::new(), Vec::new())
        };
        let key = (false, rune::Color::BLACK, rune::Color::WHITE);
        s.note_markdown_cached(key, build);
        s.note_markdown_cached(key, build);
        assert_eq!(builds.get(), 1, "a repeat frame reuses the spans");
        s.note_editor.set_selection(1, 2);
        s.note_markdown_cached(key, build);
        assert_eq!(builds.get(), 2, "selection change rebuilds (active line)");
        s.note_markdown_cached((true, rune::Color::BLACK, rune::Color::WHITE), build);
        assert_eq!(builds.get(), 3, "theme change rebuilds");
        s.note_editor = rune::TextEdit::new("changed");
        s.note_markdown_cached((true, rune::Color::BLACK, rune::Color::WHITE), build);
        assert_eq!(builds.get(), 4, "text change rebuilds");
    });
}

#[test]
fn shared_definition_files_add_pick_remove_and_reload() {
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::SharedDefinitions);
    assert!(ui.has("shared-files-empty"));
    assert!(ui.has("shared-status-summary"));
    ui.run(|s| s.shared_file_input = rune::TextEdit::new(r#" "W:\team.json" "#));
    ui.click("shared-file-add-button");
    assert_eq!(
        ui.state().backend.settings().shared_definition_files,
        [r"W:\team.json"]
    );
    ui.run(|s| assert!(!s.add_shared_file(Some(r"w:\TEAM.json")), "duplicate"));
    ui.click("shared-file-pick-button");
    assert!(ui.state().shared_file_pick_requested);
    ui.click("shared-file-0-delete");
    assert!(
        ui.state()
            .backend
            .settings()
            .shared_definition_files
            .is_empty()
    );
    ui.click("shared-status-reload");
    assert!(ui.logged("reload-shared"));
}

#[test]
fn browser_choices_keep_a_missing_browser() {
    let choices = crate::state::browser_choices(
        Some("Gone"),
        vec![("Edge".to_owned(), "Microsoft Edge".to_owned())],
    );
    assert_eq!(choices.len(), 3);
    assert_eq!(choices[2].1, "Gone（見つかりません）");
    assert_eq!(
        crate::state::browser_choices(Some("edge"), vec![("Edge".into(), "E".into())]).len(),
        2
    );
}

#[test]
fn implemented_settings_rows_have_no_mock_controls() {
    use catalog::Control;
    for (cat, title) in [
        (SettingsCategory::Snippets, "キーワードで展開する"),
        (SettingsCategory::WindowManagement, "順次切り替え"),
        (SettingsCategory::Backup, "ファイルから読み込む"),
        (SettingsCategory::Clipboard, "除外するアプリとウィンドウ"),
        (SettingsCategory::Clipboard, "最大件数"),
        (SettingsCategory::Fallbacks, "検索アクションの一覧"),
        (SettingsCategory::Fallbacks, "ブラウザ"),
        (SettingsCategory::Applications, "アプリの一覧"),
        (SettingsCategory::Applications, "アプリを再読み込み"),
        (SettingsCategory::SharedDefinitions, "定義ファイルの一覧"),
        (SettingsCategory::SharedDefinitions, "読み込んだ内容"),
    ] {
        let row = catalog::rows(cat)
            .iter()
            .find(|r| r.title == title)
            .unwrap_or_else(|| panic!("{title}"));
        assert!(
            !matches!(row.control, Control::Mock(..) | Control::Button(_)),
            "{title} is still a stub"
        );
    }
    for cat in [SettingsCategory::Quicklinks, SettingsCategory::Commands] {
        assert!(
            catalog::rows(cat)
                .iter()
                .all(|r| !matches!(r.control, Control::Mock(..) | Control::Button(_))),
            "{cat:?} still has stub rows"
        );
    }
}

// ── Per-window views ───────────────────────────────────────────────────────

#[test]
fn per_window_views_render_their_surface_independently() {
    let mut rt = Runtime::new(
        FridayUiState::new(),
        palette_view,
        (750.0, 475.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("palette-root"))
    );

    let mut rt = Runtime::new(
        FridayUiState::new(),
        settings_view,
        (900.0, 640.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("settings-root"))
    );

    let mut rt = Runtime::new(
        FridayUiState::new(),
        switcher_view,
        (750.0, 440.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    assert!(
        rt.elements()
            .iter()
            .any(|e| e.key.as_deref() == Some("switcher-root"))
    );
}

// ── POLISH-UI-CLAUDE-02: Launcher → folder drill-in + breadcrumb ─────────────

/// Launcher with `query` typed and the mock folder row (`W:\営業部\見積`) selected.
fn launcher_on_folder(ui: &mut Ui, query: &str) -> (usize, String) {
    let q = query.to_owned();
    ui.run(move |s| {
        s.set_query(&q);
        s.refresh_results();
    });
    let idx = (0..ui.state().selectable_count())
        .find(|&i| {
            let mut probe = None;
            ui.rt.update(|s, _| {
                s.selected = i;
                probe = s.selected_folder_path();
            });
            probe.is_some()
        })
        .expect("a folder row in the Launcher results");
    ui.run(move |s| s.select(idx));
    let path = ui.state().selected_folder_path().unwrap();
    // The caret sits at the end of the typed query, as after typing.
    ui.run(|s| {
        let end = s.query.text.len();
        s.query.set_caret(end);
    });
    (idx, path)
}

#[test]
fn launcher_right_arrow_enters_folder_and_left_returns_with_query_and_selection() {
    let mut ui = Ui::new();
    let (idx, path) = launcher_on_folder(&mut ui, "見積");
    assert!(ui.key(Key::Right), "→ at the end of the query is claimed");
    assert_eq!(ui.state().mode, PaletteMode::FileSearch);
    assert_eq!(ui.state().folder_drilldown.as_deref(), Some(path.as_str()));
    assert!(ui.state().folder_from_launcher);
    assert_eq!(ui.state().file_filter, FileTypeFilter::All);
    assert!(ui.state().query.text.is_empty() && ui.state().folder_stack.is_empty());
    assert_eq!(
        ui.state().launcher_return_state,
        Some(("見積".to_owned(), idx))
    );
    ui.settle();
    // C# Friday parity (MainWindow.xaml:685-763, MainWindow.FileSearch.cs:357-358):
    // no breadcrumb bar in the header and no extra back-hint in the footer; the search input
    // stays full-width and the section header shows the folder name.
    assert!(!ui.has("folder-breadcrumb-bar") && !ui.has("folder-crumb-active"));
    assert!(!ui.has("folder-back-hint"));
    assert!(ui.has("search-input") && ui.has("filter-button"));
    assert!(ui.shows_text(crate::state::folder_display_name(&path)));

    // ← at the start of the (empty) query climbs straight back to the Launcher.
    assert!(ui.key(Key::Left));
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
    assert_eq!(ui.state().query.text, "見積");
    assert_eq!(ui.state().selected, idx);
    assert!(ui.state().folder_drilldown.is_none() && !ui.state().folder_from_launcher);
    assert!(ui.state().launcher_return_state.is_none());
}

#[test]
fn launcher_tab_enters_folder_and_shift_tab_or_esc_return() {
    let mut ui = Ui::new();
    let (idx, path) = launcher_on_folder(&mut ui, "見積");
    ui.key(Key::Tab);
    assert_eq!(ui.state().mode, PaletteMode::FileSearch);
    assert_eq!(ui.state().folder_drilldown.as_deref(), Some(path.as_str()));
    ui.press(
        Key::Tab,
        Mods {
            shift: true,
            ..Default::default()
        },
    );
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
    assert_eq!(
        (ui.state().query.text.as_str(), ui.state().selected),
        ("見積", idx)
    );

    // Esc on the empty folder query returns too; a typed filter is cleared first.
    ui.run(|s| {
        let end = s.query.text.len();
        s.query.set_caret(end);
    });
    ui.key(Key::Right);
    assert_eq!(ui.state().mode, PaletteMode::FileSearch);
    ui.run(|s| {
        s.set_query("xlsx");
        s.refresh_results();
    });
    ui.key(Key::Escape);
    assert_eq!(ui.state().mode, PaletteMode::FileSearch, "Esc clears first");
    assert!(ui.state().query.text.is_empty());
    ui.key(Key::Escape);
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
    assert_eq!(ui.state().query.text, "見積");

    // Empty-query Backspace climbs out as well.
    ui.run(|s| {
        let end = s.query.text.len();
        s.query.set_caret(end);
    });
    ui.key(Key::Right);
    ui.key(Key::Backspace);
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
    assert_eq!(ui.state().selected, idx);
}

#[test]
fn launcher_folder_drill_climbs_nested_levels_before_the_launcher() {
    let mut ui = Ui::new();
    let (_, path) = launcher_on_folder(&mut ui, "見積");
    ui.key(Key::Right);
    let child = format!(r"{path}\2026");
    ui.run(|s| s.set_query("見"));
    ui.run(|s| s.enter_folder(&child));
    assert_eq!(ui.state().folder_stack.len(), 1);
    ui.key(Key::Left);
    assert_eq!(ui.state().mode, PaletteMode::FileSearch);
    assert_eq!(ui.state().folder_drilldown.as_deref(), Some(path.as_str()));
    assert_eq!(
        ui.state().query.text,
        "見",
        "the parent level's filter comes back"
    );

    // Jumping directly via state API still works cleanly when invoked programmatically.
    ui.run(|s| s.jump_to_folder(r"W:\営業部"));
    assert_eq!(ui.state().folder_drilldown.as_deref(), Some(r"W:\営業部"));
    ui.run(|s| s.jump_to_folder(&path));
    assert_eq!(ui.state().folder_drilldown.as_deref(), Some(path.as_str()));
}

#[test]
fn right_arrow_mid_query_or_on_a_file_row_keeps_text_editing() {
    let mut ui = Ui::new();
    launcher_on_folder(&mut ui, "見積");
    ui.run(|s| s.query.set_caret(0));
    assert!(
        !ui.key(Key::Right),
        "caret not at the end: the editor moves it"
    );
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
    ui.run(|s| {
        let end = s.query.text.len();
        s.query.set_selection(0, end);
    });
    assert!(!ui.key(Key::Right), "a selection collapses in the editor");
    // ← at position 0 outside a folder is plain caret movement.
    ui.run(|s| s.query.set_caret(0));
    assert!(!ui.key(Key::Left));

    // A non-folder row: → is left to the editor, Tab keeps Quick AI (when it is switched on).
    ui.run(|s| {
        s.backend.settings_mut().ai_quick_ask_tab = true;
        s.set_query("Visual");
        s.refresh_results();
        s.select(0);
        let end = s.query.text.len();
        s.query.set_caret(end);
    });
    assert!(ui.state().selected_folder_path().is_none());
    assert!(!ui.key(Key::Right));
    ui.key(Key::Tab);
    assert_eq!(
        ui.state().mode,
        PaletteMode::Ai,
        "Tab still hands off to AI"
    );
}

#[test]
fn missing_launcher_folder_shows_danger_hud_and_stays() {
    let mut ui = Ui::with(Opts {
        missing_folders: true,
        ..Opts::default()
    });
    let (idx, path) = launcher_on_folder(&mut ui, "見積");
    assert!(ui.key(Key::Right));
    assert!(ui.logged(&format!("folder-exists {path}")));
    assert_eq!(ui.state().mode, PaletteMode::Launcher);
    assert_eq!(ui.state().selected, idx);
    assert!(ui.state().folder_drilldown.is_none() && ui.state().launcher_return_state.is_none());
    assert_eq!(
        ui.hud(),
        Some(("フォルダが見つかりません".to_owned(), true))
    );
}

#[test]
fn folder_breadcrumb_segments_handle_drives_unc_and_trailing_separators() {
    use crate::state::folder_breadcrumb;
    let crumbs = folder_breadcrumb(r"W:\営業部\見積\");
    let labels: Vec<&str> = crumbs.iter().map(|c| c.0.as_str()).collect();
    let paths: Vec<&str> = crumbs.iter().map(|c| c.1.as_str()).collect();
    assert_eq!(labels, ["W:", "営業部", "見積"]);
    assert_eq!(paths, [r"W:\", r"W:\営業部", r"W:\営業部\見積"]);

    let unc = folder_breadcrumb(r"\\fs01\share\部署\2026");
    let paths: Vec<&str> = unc.iter().map(|c| c.1.as_str()).collect();
    assert_eq!(
        paths,
        [
            r"\\fs01\share",
            r"\\fs01\share\部署",
            r"\\fs01\share\部署\2026"
        ]
    );
    assert_eq!(unc[0].0, r"fs01\share");
    assert_eq!(folder_breadcrumb("C:/Users//me").len(), 3);
}

// ── POLISH-UI-CLAUDE-02: Settings polish ────────────────────────────────────

impl Ui {
    /// Every on-screen key ending with `suffix`, in paint order.
    fn keys_ending(&self, suffix: &str) -> Vec<String> {
        self.rt
            .elements()
            .iter()
            .filter(|e| !e.exiting)
            .filter_map(|e| e.key.clone())
            .filter(|k| k.ends_with(suffix))
            .collect()
    }

    fn key_ending(&self, suffix: &str) -> String {
        let keys = self.keys_ending(suffix);
        assert_eq!(keys.len(), 1, "one key ending {suffix}: {keys:?}");
        keys[0].clone()
    }

    /// Scrolls `key` into view (as `click` does) without pressing it, and returns its rect.
    fn reveal(&mut self, key: &str) -> [f32; 4] {
        self.settle();
        let bottom = self.height;
        for _ in 0..40 {
            let r = self.rect(key);
            if r[1] >= 48.0 && r[1] + r[3] <= bottom {
                return r;
            }
            let dy = if r[1] + r[3] > bottom { -120.0 } else { 120.0 };
            self.rt.pointer_move(r[0] + r[2] / 2.0, bottom / 2.0);
            self.rt.wheel(r[0] + r[2] / 2.0, bottom / 2.0, dy);
            self.settle();
        }
        self.rect(key)
    }
}

#[test]
fn theme_mode_cards_switch_the_theme_with_one_selected_card() {
    use friday_core::settings::ThemeMode;
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::General);
    let light = ui.key_ending("-control-Light");
    let system = ui.key_ending("-control-System");
    let dark = ui.key_ending("-control-Dark");
    assert_eq!(ui.state().backend.settings().theme, ThemeMode::Dark);
    ui.click(&light);
    assert_eq!(ui.state().backend.settings().theme, ThemeMode::Light);
    assert!(ui.logged("settings-saved"));
    ui.click(&system);
    assert_eq!(ui.state().backend.settings().theme, ThemeMode::System);
    ui.click(&dark);
    assert_eq!(ui.state().backend.settings().theme, ThemeMode::Dark);
}

#[test]
fn palette_cards_mark_the_applied_row_and_cue_the_other_appearance() {
    use friday_core::settings::{DarkPalette, LightPalette, ThemeMode};
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::General);
    // Dark theme: only the ダーク row is offered, and it is the applied one.
    assert_eq!(ui.keys_ending("-dark-applied").len(), 1);
    assert!(ui.keys_ending("-light-applied").is_empty());
    assert_eq!(ui.keys_ending("-dark-group").len(), 1);
    assert!(ui.keys_ending("-light-group").is_empty());
    assert!(ui.shows_text("適用中"));

    let midnight = ui.key_ending("-dark-midnight");
    ui.click(&midnight);
    assert_eq!(
        ui.state().backend.settings().dark_palette,
        DarkPalette::Midnight
    );
    assert!(
        ui.hud().is_none(),
        "a palette of the shown appearance applies silently"
    );

    // System offers both rows (it switches between them); the other appearance is cued.
    ui.run(|s| s.backend.settings_mut().theme = ThemeMode::System);
    ui.settle();
    assert_eq!(ui.keys_ending("-dark-group").len(), 1);
    assert_eq!(ui.keys_ending("-light-group").len(), 1);

    // A light palette while dark: saved, with a cue saying when it shows.
    let light = LightPalette::ALL[1];
    let key = ui.key_ending(&format!("-light-{}", light.id()));
    ui.click(&key);
    assert_eq!(ui.state().backend.settings().light_palette, light);
    let (msg, err) = ui.hud().expect("cue");
    assert!(
        !err && msg.contains("ライトテーマのときに使われます"),
        "{msg}"
    );

    // Light theme: only the ライト row is offered, and it is the applied one.
    ui.run(|s| s.backend.settings_mut().theme = ThemeMode::Light);
    ui.settle();
    assert!(ui.keys_ending("-dark-group").is_empty());
    assert_eq!(ui.keys_ending("-light-group").len(), 1);
    assert_eq!(ui.keys_ending("-light-applied").len(), 1);
}

#[test]
fn acrylic_slider_click_and_drag_set_clamped_values_and_save_once() {
    use crate::state::AcrylicParam;
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::General);
    let tracks = ui.keys_ending("-track");
    assert_eq!(tracks.len(), 2, "{tracks:?}");
    // The old stepper buttons are still there (2 × − / +).
    assert_eq!(ui.keys_ending("-plus").len(), 2);
    assert_eq!(ui.keys_ending("-minus").len(), 2);

    // A plain click in the middle of アクリルの濃さ (20…90) sets 55 and saves once.
    let r = ui.reveal(&tracks[0]);
    let y = r[1] + r[3] / 2.0;
    ui.take_log();
    ui.rt.pointer_move(r[0] + r[2] * 0.5, y);
    ui.rt.pointer_down(r[0] + r[2] * 0.5, y);
    ui.frame();
    assert_eq!(ui.state().acrylic_dragging, Some(AcrylicParam::Opacity));
    assert_eq!(ui.state().backend.settings().acrylic_opacity, 55.0);
    ui.rt.pointer_up(r[0] + r[2] * 0.5, y);
    ui.frame();
    assert_eq!(ui.state().acrylic_dragging, None);
    assert_eq!(ui.state().backend.settings().acrylic_opacity, 55.0);
    assert_eq!(
        ui.take_log()
            .iter()
            .filter(|e| *e == "settings-saved")
            .count(),
        1
    );

    // Dragging updates live, clamps past the end, and saves once on release.
    ui.rt.pointer_move(r[0] + 4.0, y);
    ui.rt.pointer_down(r[0] + 4.0, y);
    ui.frame();
    for x in [0.25_f32, 0.6, 0.9] {
        ui.rt.pointer_move(r[0] + r[2] * x, y);
        ui.frame();
    }
    let mid = ui.state().backend.settings().acrylic_opacity;
    assert!(
        (mid - (20.0_f32 + 0.9 * 70.0).round()).abs() < 1.01,
        "{mid}"
    );
    ui.rt.pointer_move(r[0] + r[2] + 80.0, y);
    ui.frame();
    assert_eq!(
        ui.state().backend.settings().acrylic_opacity,
        90.0,
        "max 90%"
    );
    ui.rt.pointer_move(r[0] - 200.0, y);
    ui.frame();
    assert_eq!(
        ui.state().backend.settings().acrylic_opacity,
        20.0,
        "min 20%"
    );
    ui.rt.pointer_up(r[0] - 200.0, y);
    ui.frame();
    let saves = ui
        .take_log()
        .iter()
        .filter(|e| *e == "settings-saved")
        .count();
    assert_eq!(saves, 1, "the drag saves once, on release");

    // 輝度バランス (40…100): a click near the right end.
    let r = ui.reveal(&tracks[1]);
    let y = r[1] + r[3] / 2.0;
    ui.rt.pointer_move(r[0] + r[2] - 1.0, y);
    ui.rt.pointer_down(r[0] + r[2] - 1.0, y);
    ui.rt.pointer_up(r[0] + r[2] - 1.0, y);
    ui.frame();
    let lum = ui.state().backend.settings().acrylic_luminosity;
    assert!((99.0..=100.0).contains(&lum), "{lum}");

    // The value helper clamps to the range.
    assert_eq!(
        crate::settings_view::controls::slider_value_at(AcrylicParam::Luminosity, -5.0, 100.0),
        40.0
    );
}

#[test]
fn hotkey_recorder_is_one_compact_capsule_with_inline_actions() {
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::General);
    ui.run(|s| s.backend.settings_mut().palette_hotkey = "Ctrl+Q".to_owned());
    ui.settle();
    let recorder = ui.key_ending("-recorder");
    let field = recorder.trim_end_matches("-recorder").to_owned();

    // The capsule is 28 high at rest (the macOS System Settings height), not a row of its own.
    assert!((ui.rect(&recorder)[3] - 28.0).abs() < 0.5);

    // ↺ appears inside the capsule while the chord differs from Alt+Space.
    ui.click(&format!("{field}-reset"));
    assert_eq!(ui.state().backend.settings().palette_hotkey, "Alt+Space");
    ui.settle();
    assert!(!ui.has(&format!("{field}-reset")), "already the default");

    // ✕ unbinds immediately and the capsule invites a click.
    ui.click(&format!("{field}-clear"));
    assert!(ui.state().backend.settings().palette_hotkey.is_empty());
    ui.settle();
    assert!(ui.shows_text("クリックして記録"));
    assert!(!ui.has(&format!("{field}-clear")));

    // Recording stays inline: no callout, same height, an inline cancel and a live preview.
    ui.click(&field);
    assert!(ui.state().recording_hotkey);
    ui.settle();
    assert!(!ui.has("hotkey-callout") && !ui.has("hotkey-presets"));
    assert!(ui.has("hotkey-cancel"));
    assert!(ui.shows_text("キーを押してください"));
    assert!((ui.rect(&recorder)[3] - 28.0).abs() < 0.5);
    ui.press(
        Key::Modifier {
            modifier: rune::Modifier::ControlLeft,
            pressed: true,
        },
        ctrl(),
    );
    assert!(ui.state().hotkey_held_mods.ctrl && ui.state().recording_hotkey);
    ui.settle();
    assert!(
        !ui.shows_text("キーを押してください"),
        "held keys replace the hint"
    );
    assert!(ui.shows_text("+ …"));

    // Cancel, Esc and a press on empty page space all stop recording, chord untouched.
    ui.click("hotkey-cancel");
    assert!(!ui.state().recording_hotkey);
    ui.click(&field);
    ui.key(Key::Escape);
    assert!(!ui.state().recording_hotkey);
    assert_eq!(ui.state().active_window, FridayWindowKind::Settings);
    ui.click(&field);
    // Empty space at the bottom-right corner of the page (padding, no control).
    let d = ui.rect("settings-detail");
    let (x, y) = (d[0] + d[2] - 3.0, d[1] + d[3] - 3.0);
    ui.rt.pointer_move(x, y);
    ui.rt.pointer_down(x, y);
    ui.rt.pointer_up(x, y);
    ui.frame();
    assert!(!ui.state().recording_hotkey);
    assert!(ui.state().backend.settings().palette_hotkey.is_empty());

    // Moving into the settings search ends recording, so typing reaches the field.
    ui.click(&field);
    assert!(ui.state().recording_hotkey);
    // (The sidebar field sits above the 48pt titlebar line `click` scrolls below.)
    let r = ui.rect("settings-search");
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    ui.rt.pointer_move(x, y);
    ui.rt.pointer_down(x, y);
    ui.rt.pointer_up(x, y);
    ui.frame();
    assert!(!ui.state().recording_hotkey);
}

#[test]
fn hotkey_chord_used_elsewhere_is_refused() {
    let mut ui = settings_ui();
    ui.run(|s| {
        s.backend.settings_mut().file_search_hotkey = "Alt+C".to_owned();
        s.open_window(FridayWindowKind::Settings);
        s.navigate_settings(SettingsCategory::Clipboard);
        s.toggle_hotkey_recording(HotkeyTarget::Clipboard);
    });
    ui.settle();
    ui.run(|s| {
        assert!(!s.apply_hotkey_preset(HotkeyTarget::Clipboard, "Alt+C"));
    });
    let (msg, err) = ui.hud().expect("conflict");
    assert!(err && msg.contains("ファイル検索"), "{msg}");
    assert!(ui.state().backend.settings().clipboard_hotkey.is_empty());
}

#[test]
fn general_resets_palette_positions_and_tiles_add_raw_input_rows() {
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::General);
    assert!(ui.shows_text("パレット位置をリセット"));
    let reset = ui
        .keys_ending("-control-run")
        .into_iter()
        .find(|k| {
            let idx = catalog::rows(SettingsCategory::General)
                .iter()
                .position(|r| r.title == "パレット位置をリセット")
                .unwrap();
            *k == format!("setting-General-{idx}-control-run")
        })
        .expect("reset button");
    ui.click(&reset);
    assert!(ui.logged("reset-palette-positions"));
    assert!(ui.hud().is_some_and(|(_, err)| !err));

    open_settings(&mut ui, SettingsCategory::TileLauncher);
    assert!(ui.shows_text("デスクトップの空き領域をダブルクリックで表示"));
    assert!(ui.shows_text("グローバルフックを使わない安全な Raw Input で検出"));
    assert!(ui.shows_text("カーソル位置を中心に開く"));
    let rows = catalog::rows(SettingsCategory::TileLauncher);
    let dbl = rows
        .iter()
        .position(|r| r.title == "デスクトップの空き領域をダブルクリックで表示")
        .unwrap();
    let cursor = rows
        .iter()
        .position(|r| r.title == "カーソル位置を中心に開く")
        .unwrap();
    assert!(ui.state().backend.settings().tile_desktop_double_click);
    ui.click(&format!("setting-TileLauncher-{dbl}-control"));
    assert!(!ui.state().backend.settings().tile_desktop_double_click);
    assert!(ui.state().backend.settings().tile_open_at_cursor);
    ui.click(&format!("setting-TileLauncher-{cursor}-control"));
    assert!(!ui.state().backend.settings().tile_open_at_cursor);
}

// ── POLISH-UI-CLAUDE-02: Tile Launcher overhaul ─────────────────────────────

#[test]
fn tile_tabs_add_switch_rename_and_close_with_confirmation() {
    use crate::state::TileDialog;
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    let tabs = ui.state().backend.tile_tabs().len();
    ui.click("tile-tab-add");
    ui.click("tile-tab-rename-save");
    assert_eq!(ui.state().backend.tile_tabs().len(), tabs + 1);
    let new = ui.state().active_tile_tab;
    assert_eq!(new, tabs);
    ui.settle();
    assert!(
        ui.has("tile-empty-prompt"),
        "a new tab shows the calm onboarding line"
    );
    // ✕ shows on the active tab only (until another is hovered).
    assert!(ui.has(&format!("tile-tab-close-{new}")) && !ui.has("tile-tab-close-0"));

    ui.click("tile-tab-0");
    assert_eq!(ui.state().active_tile_tab, 0);
    assert!(!ui.has("tile-empty-prompt"));

    // ⋯ › タブ名を変更 opens the in-window rename dialog.
    ui.click("tiles-menu");
    assert!(ui.state().tile_menu_open && ui.has("tile-menu-rename-tab"));
    ui.click("tile-menu-rename-tab");
    assert!(!ui.state().tile_menu_open);
    assert!(ui.has("tile-tab-rename") && ui.has("tile-tab-rename-input"));
    ui.run(|s| {
        s.tile_tab_rename
            .as_mut()
            .unwrap()
            .1
            .replace_text("よく使う".to_owned())
    });
    ui.click("tile-tab-rename-save");
    assert_eq!(ui.state().backend.tile_tabs()[0].name, "よく使う");

    // Closing a tab with registered tiles asks first; キャンセル keeps it.
    ui.settle();
    ui.click("tile-tab-close-0");
    assert_eq!(
        ui.state().tile_dialog,
        Some(TileDialog::ConfirmCloseTab { tab: 0 })
    );
    ui.click("tile-confirm-cancel");
    assert_eq!(ui.state().backend.tile_tabs().len(), tabs + 1);
    ui.run(|s| s.request_close_tile_tab(0));
    ui.click("tile-confirm-ok");
    assert_eq!(ui.state().backend.tile_tabs().len(), tabs);

    // An empty tab closes straight away.
    let empty = ui.state().backend.tile_tabs().len() - 1;
    ui.run(move |s| s.select_tile_tab(empty));
    ui.settle();
    ui.click(&format!("tile-tab-close-{empty}"));
    assert!(ui.state().tile_dialog.is_none());
    assert_eq!(ui.state().backend.tile_tabs().len(), tabs - 1);
}

#[test]
fn tile_tabs_scroll_with_arrows_and_cap_at_64() {
    use crate::state::TILE_MAX_TABS;
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    while ui.state().backend.tile_tabs().len() < 14 {
        ui.run(|s| s.add_tile_tab());
    }
    ui.settle();
    // The tabs overflow: the right button is `>` (not `＋`) while tabs remain on that side, and
    // there is no `<` at the left end (C# `UpdateTabScroll`).
    assert!(
        ui.state().tile_tab_overflow().0,
        "14 tabs overflow the strip"
    );
    assert!(ui.has("tile-tab-next") && !ui.has("tile-tab-add") && !ui.has("tile-tab-prev"));
    for _ in 0..12 {
        if !ui.has("tile-tab-next") {
            break;
        }
        ui.click("tile-tab-next");
        ui.settle();
    }
    assert!(ui.has("tile-tab-add"), "＋ returns at the right end");
    assert!(ui.has("tile-tab-prev"), "< appears once scrolled");
    ui.click("tile-tab-prev");
    ui.settle();
    assert!(ui.has("tile-tab-next"));
    // Ids stay unique.
    let mut ids: Vec<String> = ui
        .state()
        .backend
        .tile_tabs()
        .iter()
        .map(|t| t.id.clone())
        .collect();
    ids.sort();
    ids.dedup();
    assert_eq!(ids.len(), ui.state().backend.tile_tabs().len());

    while ui.state().backend.tile_tabs().len() < TILE_MAX_TABS {
        ui.run(|s| s.add_tile_tab());
    }
    ui.run(|s| s.add_tile_tab());
    assert_eq!(ui.state().backend.tile_tabs().len(), TILE_MAX_TABS);
    assert!(ui.hud().is_some_and(|(m, err)| err && m.contains("64")));
}

#[test]
fn tile_grid_dialog_resizes_keeping_positions_and_refuses_lossy_shrinks() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    let (cols, rows) = {
        let tab = ui.state().current_tile_tab().unwrap();
        (tab.columns, tab.rows)
    };
    let filled: Vec<(usize, usize, String)> = ui
        .state()
        .current_tile_tab()
        .unwrap()
        .slots
        .iter()
        .enumerate()
        .filter_map(|(i, s)| s.as_ref().map(|s| (i / cols, i % cols, s.name.clone())))
        .collect();
    assert!(!filled.is_empty());

    ui.click("tiles-menu");
    ui.click("tile-menu-grid");
    assert!(ui.has("tile-grid-dialog"));
    ui.click("tile-grid-cols-inc");
    ui.click("tile-grid-rows-inc");
    // The dialog edits a draft (C# `Layout_Click`): nothing changes until 適用.
    assert_eq!(ui.state().current_tile_tab().unwrap().columns, cols);
    ui.click("tile-grid-done");
    let tab = ui.state().current_tile_tab().unwrap().clone();
    assert_eq!((tab.columns, tab.rows), (cols + 1, rows + 1));
    assert_eq!(tab.slots.len(), (cols + 1) * (rows + 1));
    for (r, c, name) in &filled {
        assert_eq!(
            tab.slots[r * tab.columns + c]
                .as_ref()
                .map(|s| s.name.as_str()),
            Some(name.as_str()),
            "({r},{c}) keeps its tile"
        );
    }
    assert!(ui.logged("tiles-changed"));

    // The density is part of the same draft.
    ui.click("tiles-menu");
    ui.click("tile-menu-grid");
    ui.click("tile-size-Small");
    ui.click("tile-grid-done");
    assert_eq!(
        ui.state().current_tile_tab().unwrap().size,
        friday_core::models::TileSize::Small
    );

    // Put a tile in the last column, then try to drop that column: refused, nothing lost.
    let last_col = tab.columns - 1;
    ui.run(move |s| {
        let tab = s.active_tile_tab;
        let t = &mut s.backend.tile_tabs_mut()[tab];
        t.slots[last_col] = t.slots.iter().flatten().next().cloned();
    });
    ui.click("tiles-menu");
    ui.click("tile-menu-grid");
    ui.click("tile-grid-cols-dec");
    ui.click("tile-grid-done");
    assert_eq!(ui.state().current_tile_tab().unwrap().columns, cols + 1);
    assert!(ui.has("tile-dialog-error"), "refused, the dialog stays");
    // Rows can still shrink (the extra row is empty); Enter applies.
    ui.click("tile-grid-cols-inc");
    ui.click("tile-grid-rows-dec");
    ui.key(Key::Enter);
    assert!(ui.state().tile_dialog.is_none());
    assert_eq!(ui.state().current_tile_tab().unwrap().rows, rows);
}

#[test]
fn relayout_keeps_row_and_column_and_detects_loss() {
    use crate::state::relayout_tile_slots;
    use friday_core::models::{IconHint, TileSlot};
    let tile = |n: &str| {
        Some(TileSlot {
            name: n.to_owned(),
            path: format!("C:\\{n}"),
            icon: IconHint::Folder,
            folder: Some(true),
        })
    };
    // 3×2: a at (0,0), b at (1,2).
    let slots = vec![tile("a"), None, None, None, None, tile("b")];
    let wide = relayout_tile_slots(&slots, 3, 4, 2).unwrap();
    assert_eq!(wide.len(), 8);
    assert!(wide[0].is_some() && wide[4 + 2].is_some());
    assert!(
        relayout_tile_slots(&slots, 3, 2, 2).is_none(),
        "b would fall off"
    );
    assert!(relayout_tile_slots(&slots, 3, 3, 1).is_none());
    assert_eq!(relayout_tile_slots(&slots, 3, 3, 3).unwrap().len(), 9);
}

#[test]
fn tile_search_is_bottom_anchored_and_esc_exits_search_first() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.press(Key::Command('f'), ctrl());
    assert!(ui.state().tile_search_open);
    ui.settle();
    // C# `UpdateSearch` (TileWindow.xaml.cs:1562): no result list until something is typed.
    assert_eq!(ui.count_prefix("tile-result-"), 0);
    assert!(!ui.has("tile-search-results"));
    ui.run(|s| s.tile_search.replace_text("見積".to_owned()));
    ui.settle();
    assert!(ui.count_prefix("tile-result-") > 0);
    let input = ui.rect("tile-search-input");
    let first = ui.rect("tile-result-0");
    assert!(input[1] > first[1], "the field sits below the results");
    assert!(
        input[1] + input[3] > crate::tokens::dim::TILE_WINDOW_HEIGHT - 60.0,
        "anchored to the bottom edge: {input:?}"
    );
    ui.run(|s| s.tile_search.replace_text("存在しないタイル".to_owned()));
    assert!(ui.has("tile-search-empty"));
    ui.key(Key::Escape);
    assert!(!ui.state().tile_search_open);
    assert_eq!(ui.state().active_window, FridayWindowKind::TileLauncher);
    assert!(!ui.state().hide_requested);
    // The next Esc only hides the window (C# `Hide()`), it does not bring up the palette.
    ui.key(Key::Escape);
    assert!(ui.state().hide_requested);
    assert_eq!(ui.state().active_window, FridayWindowKind::TileLauncher);
}

#[test]
fn tile_pin_toggles_and_hides_without_auto_hide() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    assert!(ui.has("tiles-pin"));
    ui.click("tiles-pin");
    assert!(ui.state().tile_pinned);
    ui.click("tiles-pin");
    assert!(!ui.state().tile_pinned);
    ui.run(|s| s.backend.settings_mut().tile_auto_hide = false);
    ui.settle();
    assert!(
        !ui.has("tiles-pin"),
        "no pin without 「マウスが窓から出たら隠す」"
    );
    assert!(ui.has("tiles-menu") && ui.has("tiles-close"));
}

#[test]
fn tile_context_menu_moves_a_tile_to_another_tab() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    if ui.state().backend.tile_tabs().len() < 2 {
        ui.run(|s| {
            s.add_tile_tab();
            s.select_tile_tab(0);
        });
    }
    let filled = ui
        .state()
        .current_tile_tab()
        .and_then(|t| t.slots.iter().position(Option::is_some))
        .unwrap();
    let name = ui.state().current_tile_tab().unwrap().slots[filled]
        .as_ref()
        .unwrap()
        .name
        .clone();
    ui.run(move |s| s.open_tile_context(filled, [120.0, 160.0]));
    ui.settle();
    assert!(ui.has("tile-context") && ui.has("tile-ctx-delete"));
    // C# `MenuFlyoutSubItem`: the sub-menu lists the other tabs; the tile goes to the first
    // empty slot there and the shown tab does not change.
    let target = ui.state().first_empty_slot(1).expect("empty slot");
    ui.click("tile-ctx-move-tab");
    assert!(ui.has("tile-ctx-sub"));
    ui.take_log();
    ui.click("tile-ctx-move-tab-1");
    assert_eq!(ui.state().active_tile_tab, 0, "the shown tab stays");
    assert_eq!(
        ui.state().backend.tile_tabs()[1].slots[target]
            .as_ref()
            .map(|s| s.name.clone()),
        Some(name)
    );
    assert!(ui.state().backend.tile_tabs()[0].slots[filled].is_none());
    assert!(ui.logged("tiles-changed"));

    // The context menu's 登録を解除 confirms too; Esc closes a context menu.
    ui.run(move |s| s.open_tile_context(target, [100.0, 100.0]));
    ui.key(Key::Escape);
    assert!(ui.state().tile_context.is_none());
}

#[test]
fn tile_menu_items_and_ctrl_comma_open_settings() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.click("tiles-menu");
    for item in crate::state::TileMenuItem::ALL {
        assert!(ui.has(&format!("tile-menu-{}", item.id())), "{item:?}");
    }
    // A press outside closes the menu (it is a dismissible modal).
    ui.click("tiles-lockup");
    assert!(!ui.state().tile_menu_open);
    // 空きマスに登録 offers ファイル / フォルダ / URL・パス for the first empty slot (C# submenu).
    ui.click("tiles-menu");
    ui.click("tile-menu-add-empty");
    assert!(ui.has("tile-menu-sub-file") && ui.has("tile-menu-sub-folder"));
    ui.click("tile-menu-sub-text");
    let ed = ui.state().tile_editor.as_ref().expect("add form");
    assert!(ed.is_new);
    assert!(ui.has("tile-editor"));
    ui.key(Key::Escape);
    ui.press(Key::Command(','), ctrl());
    assert_eq!(ui.state().active_window, FridayWindowKind::Settings);
    assert_eq!(ui.state().settings_tab, SettingsCategory::TileLauncher);
}

#[test]
fn tile_errors_float_in_a_bottom_pill_and_successes_stay_quiet() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    let grid = ui.rect("tile-grid-wrap");
    ui.run(|s| s.set_hud("「メモ」を追加しました", false));
    ui.settle();
    assert!(!ui.has("tiles-status"), "successful actions show no text");
    ui.run(|s| s.set_hud("開けませんでした", true));
    ui.settle();
    assert!(ui.has("tiles-status"));
    assert_eq!(
        ui.rect("tile-grid-wrap"),
        grid,
        "the pill never resizes the grid"
    );
    ui.click("tiles-status");
    assert!(ui.state().hud.is_none());
}

impl Ui {
    fn focused_key(&self) -> Option<String> {
        self.rt
            .elements()
            .iter()
            .find(|e| e.focused && !e.exiting)
            .and_then(|e| e.key.clone())
    }
}

#[test]
fn tile_dialogs_are_modal_and_focus_cancel_or_the_first_field() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    let filled = ui
        .state()
        .current_tile_tab()
        .and_then(|t| t.slots.iter().position(Option::is_some))
        .unwrap();
    ui.run(move |s| s.request_delete_tile(filled));
    ui.settle();
    assert_eq!(ui.focused_key().as_deref(), Some("tile-confirm-cancel"));
    // The grid behind is inert: pressing a tile there does nothing.
    let other = ui
        .state()
        .current_tile_tab()
        .and_then(|t| t.slots.iter().position(Option::is_none))
        .unwrap();
    let r = ui.rect(&format!("tile-{other}"));
    ui.rt.pointer_move(r[0] + 4.0, r[1] + 4.0);
    ui.rt.pointer_down(r[0] + 4.0, r[1] + 4.0);
    ui.rt.pointer_up(r[0] + 4.0, r[1] + 4.0);
    ui.frame();
    assert!(
        ui.state().tile_editor.is_none(),
        "no add form behind the dialog"
    );
    assert!(ui.state().tile_dialog.is_some());
    ui.click("tile-confirm-cancel");
    assert!(ui.state().tile_dialog.is_none());
    assert!(ui.state().current_tile_tab().unwrap().slots[filled].is_some());

    // The add form focuses its first field.
    ui.run(move |s| s.open_tile_editor(other));
    ui.settle();
    assert_eq!(ui.focused_key().as_deref(), Some("tile-editor-name"));
    ui.run(|s| s.dismiss_tile_modal());
    assert!(ui.state().tile_editor.is_none());
}

#[test]
fn file_search_right_arrow_drills_into_a_folder_row() {
    let mut ui = Ui::new();
    ui.run(|s| {
        s.push_mode(PaletteMode::FileSearch);
        s.set_query("見積");
        s.refresh_results();
    });
    let idx = ui
        .state()
        .search_page
        .items
        .iter()
        .position(|i| i.kind == friday_core::models::ItemKind::Folder)
        .expect("a folder row");
    ui.run(move |s| {
        s.select(idx);
        let end = s.query.text.len();
        s.query.set_caret(end);
    });
    let path = ui.state().selected_folder_path().unwrap();
    assert!(ui.key(Key::Right));
    assert_eq!(ui.state().folder_drilldown.as_deref(), Some(path.as_str()));
    assert_eq!(ui.state().folder_stack.len(), 1);
    assert!(!ui.state().folder_from_launcher);
    // ← at the start climbs back to the File Search level with its query.
    assert!(ui.key(Key::Left));
    assert_eq!(ui.state().mode, PaletteMode::FileSearch);
    assert_eq!(ui.state().query.text, "見積");
    assert!(ui.state().folder_drilldown.is_none());
}

// ── UI/UX audit 2: Tile Launcher parity with C# TileWindow ─────────────────

#[test]
fn tile_search_arrows_move_the_hit_and_ctrl_enter_jumps_without_opening() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.press(Key::Command('f'), ctrl());
    ui.run(|s| s.tile_search.replace_text("経".to_owned()));
    ui.settle();
    let hits = crate::windows_view::tiles::tile_search_hits(ui.state());
    assert!(hits.len() >= 2, "{hits:?}");
    // C# `SearchBox_KeyDown` (TileWindow.xaml.cs:1578): Down moves, clamped at the ends.
    assert!(ui.key(Key::Down));
    assert_eq!(ui.state().tile_search_selection(hits.len()), 1);
    ui.settle();
    assert!(ui.has("tile-result-1"));
    for _ in 0..hits.len() + 2 {
        ui.key(Key::Down);
    }
    assert_eq!(ui.state().tile_search_selection(hits.len()), hits.len() - 1);
    ui.key(Key::Up);
    let sel = ui.state().tile_search_selection(hits.len());
    assert_eq!(sel, hits.len() - 2);
    // Ctrl+Enter (C# `JumpTo`): shows that tab and selects the tile, opening nothing.
    ui.take_log();
    ui.press(Key::Enter, ctrl());
    let (tab, slot) = hits[sel];
    assert!(!ui.state().tile_search_open);
    assert_eq!(ui.state().active_tile_tab, tab);
    assert_eq!(ui.state().selected_tile_slot, slot);
    assert!(!ui.state().hide_requested);
    assert_eq!(ui.state().active_window, FridayWindowKind::TileLauncher);
    // A new query starts back at the first hit (C# `UpdateSearch` → `SelectedIndex = 0`).
    ui.press(Key::Command('f'), ctrl());
    ui.run(|s| s.tile_search.replace_text("経".to_owned()));
    ui.key(Key::Down);
    ui.run(|s| s.tile_search.replace_text("経費".to_owned()));
    assert_eq!(ui.state().tile_search_selection(2), 0);
}

#[test]
fn tile_search_panel_uses_csharp_metrics_and_copy() {
    // Theme.xaml:424 `TileSearchResultsMaxHeight` = 200; TileWindow.xaml.cs:1570 copy.
    assert_eq!(crate::tokens::dim::TILE_SEARCH_RESULTS_MAX_HEIGHT, 200.0);
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.press(Key::Command('f'), ctrl());
    ui.settle();
    let bar = ui.rect("tile-search-bar");
    let w = crate::tokens::dim::TILE_WINDOW_WIDTH;
    assert!((bar[0] - 8.0).abs() < 0.5 && (bar[0] + bar[2] - (w - 8.0)).abs() < 0.5);
    assert_eq!(ui.rect("tile-search-field")[3], 28.0, "`TileFieldHeight`");
    ui.run(|s| s.tile_search.replace_text("存在しない".to_owned()));
    ui.settle();
    assert!(ui.shows_text("一致する登録はありません"));
    assert!(!ui.shows_text("一致するタイルはありません"));
}

#[test]
fn tile_menu_labels_match_the_csharp_flyout_and_search_item_opens_search() {
    use crate::state::TileMenuItem;
    let labels: Vec<&str> = TileMenuItem::ALL.iter().map(|i| i.label()).collect();
    // TileWindow.xaml:70-83 (登録を探す… / マスの数と大きさ… / タブ名を変更… / タブを削除… / 設定).
    assert_eq!(
        labels,
        [
            "空きマスに登録",
            "登録を探す…",
            "マスの数と大きさ…",
            "タブを追加…",
            "タブ名を変更…",
            "タブを削除…",
            "設定",
        ]
    );
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.click("tiles-menu");
    ui.click("tile-menu-search");
    assert!(ui.state().tile_search_open && !ui.state().tile_menu_open);
    ui.settle();
    assert!(ui.has("tile-search-input"));
    assert_eq!(ui.focused_key().as_deref(), Some("tile-search-input"));
}

#[test]
fn mouse_wheel_switches_tabs_and_ctrl_wheel_steps_tile_size_like_csharp() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.run(|s| {
        while s.backend.tile_tabs().len() < 3 {
            s.add_tile_tab();
        }
        s.select_tile_tab(0);
    });
    ui.settle();
    let r = ui.rect("tile-0");
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    let wheel = |ui: &mut Ui, dy: f32, mods: Mods| {
        ui.rt.pointer_move(x, y);
        ui.rt.wheel_event(
            rune::WheelEvent::new(0.0, dy)
                .at(x, y)
                .mods(mods)
                .notch(true),
        );
        ui.settle();
    };
    // C# `Root_PointerWheelChanged`: wheel down = next tab, up = previous, clamped at the ends.
    wheel(&mut ui, -40.0, Mods::default());
    assert_eq!(ui.state().active_tile_tab, 1);
    wheel(&mut ui, -40.0, Mods::default());
    wheel(&mut ui, -40.0, Mods::default());
    assert_eq!(ui.state().active_tile_tab, 2);
    wheel(&mut ui, 40.0, Mods::default());
    assert_eq!(ui.state().active_tile_tab, 1);
    // Ctrl + wheel steps the tile size and stays on the tab.
    let before = ui.state().current_tile_tab().map(|t| t.size);
    wheel(&mut ui, 40.0, ctrl());
    let after = ui.state().current_tile_tab().map(|t| t.size);
    assert_eq!(ui.state().active_tile_tab, 1);
    assert_ne!(before, after);
    // A dialog keeps the wheel.
    ui.run(|s| s.begin_tile_tab_rename(1));
    ui.settle();
    wheel(&mut ui, -40.0, Mods::default());
    assert_eq!(ui.state().active_tile_tab, 1);
}

#[test]
fn right_clicking_a_tab_offers_rename_and_delete_like_csharp() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    if ui.state().backend.tile_tabs().len() < 2 {
        ui.run(|s| {
            s.add_tile_tab();
            s.select_tile_tab(0);
        });
        ui.settle();
    }
    // C# `Pages_ContextRequested` (TileWindow.xaml.cs:560): selects the tab, then the menu.
    let r = ui.rect("tile-tab-1");
    let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
    ui.rt.pointer_move(x, y);
    ui.rt.secondary_down(x, y);
    ui.rt.secondary_up(x, y);
    ui.settle();
    assert_eq!(ui.state().active_tile_tab, 1);
    assert!(ui.has("tile-tab-ctx-rename") && ui.has("tile-tab-ctx-delete"));
    ui.key(Key::Escape);
    assert!(ui.state().tile_tab_context.is_none());
    assert_eq!(ui.state().active_window, FridayWindowKind::TileLauncher);
    ui.run(|s| s.open_tile_tab_context(1, [40.0, 60.0]));
    ui.click("tile-tab-ctx-rename");
    assert_eq!(ui.state().tile_tab_rename.as_ref().map(|r| r.0), Some(1));
    // One tab left: no delete entry (ADR-0198).
    ui.key(Key::Escape);
    ui.run(|s| {
        while s.backend.tile_tabs().len() > 1 {
            s.backend.tile_tabs_mut().pop();
        }
        s.select_tile_tab(0);
        s.open_tile_tab_context(0, [40.0, 60.0]);
    });
    ui.settle();
    assert!(ui.has("tile-tab-ctx-rename") && !ui.has("tile-tab-ctx-delete"));
}

#[test]
fn tile_status_bar_spans_the_board_and_wraps_up_to_three_lines() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    let long = "保存できません。変更は反映していません: アクセスが拒否されました。ほかのアプリがファイルを開いていないか確かめてから、もう一度試してください。";
    ui.run(move |s| s.set_hud(long, true));
    ui.settle();
    let bar = ui.rect("tiles-status");
    let w = crate::tokens::dim::TILE_WINDOW_WIDTH;
    // TileWindow.xaml `StatusBar`: full width inside `TileBoardPadding`, `MaxLines="3"`.
    assert!((bar[0] - 8.0).abs() < 0.5 && (bar[0] + bar[2] - (w - 8.0)).abs() < 0.5);
    let line = ui.rect("tiles-status-text");
    assert!(
        line[3] > 20.0,
        "wraps instead of truncating to one line: {line:?}"
    );
    assert!(line[3] <= 16.0 * 3.0 + 0.5, "at most three lines: {line:?}");
    ui.click("tiles-status");
    assert!(ui.hud().is_none());
}

#[test]
fn tile_chrome_metrics_and_labels_follow_theme_xaml() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    // `ToolbarNavButton` 28×28 (Theme.xaml:1123).
    let add = ui.rect("tile-tab-add");
    assert_eq!((add[2], add[3]), (28.0, 28.0));
    // `TileTitleBarInset` left 16 (Theme.xaml:458).
    assert!((ui.rect("tiles-lockup")[0] - 16.0).abs() < 0.5);
    // The selected tab's face is its glass alone (no square fill peeking under the glass's
    // rounded corners), and the glass shares the tab's uniform radius.
    let active = format!("tile-tab-{}", ui.state().active_tile_tab);
    let tab = ui
        .rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref() == Some(active.as_str()))
        .map(|e| (e.fill.a, e.radius))
        .unwrap();
    assert_eq!(tab.0, 0.0, "no opaque face under the glass");
    let glass = ui
        .rt
        .elements()
        .iter()
        .find(|e| e.key.as_deref() == Some("tile-tab-active-glass"))
        .map(|e| e.radius)
        .unwrap();
    assert_eq!(tab.1, glass);
    // Pin names (TileWindow.xaml.cs:341).
    assert!(ui.state().backend.settings().tile_auto_hide);
    let label = |ui: &Ui| {
        ui.rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some("tiles-pin"))
            .and_then(|e| e.label.clone())
    };
    assert_eq!(label(&ui).as_deref(), Some("ピン留め"));
    ui.click("tiles-pin");
    assert_eq!(label(&ui).as_deref(), Some("ピン留めを解除"));
    // Empty tab hint: centred `SettingsSubtitle`.
    ui.run(|s| {
        let tab = s.active_tile_tab;
        s.backend.tile_tabs_mut()[tab].slots.fill(None);
    });
    ui.settle();
    assert!(ui.has("tile-empty-prompt"));
}

#[test]
fn enter_on_a_tile_is_its_click_and_hides_after_launching() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    // C# `TileButton.Click` → `OpenAsync`: an occupied tile launches and the window hides.
    let filled = ui
        .state()
        .current_tile_tab()
        .and_then(|t| t.slots.iter().position(Option::is_some))
        .unwrap();
    ui.run(move |s| s.selected_tile_slot = filled);
    ui.key(Key::Enter);
    assert!(ui.state().hide_requested);
}

#[test]
fn menu_tab_delete_confirms_even_an_empty_tab_but_the_x_does_not() {
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.run(|s| s.add_tile_tab());
    let empty = ui.state().backend.tile_tabs().len() - 1;
    // C# `RemovePage_Click` / tab menu → `RemovePageAsync(confirmEmpty: true)`.
    ui.run(move |s| s.select_tile_tab(empty));
    ui.click("tiles-menu");
    ui.click("tile-menu-close-tab");
    assert_eq!(
        ui.state().tile_dialog,
        Some(crate::state::TileDialog::ConfirmCloseTab { tab: empty })
    );
    ui.settle();
    assert!(ui.shows_text("このタブは空です。"));
    assert!(ui.shows_text("タブを削除"));
    ui.click("tile-confirm-cancel");
    ui.run(move |s| s.open_tile_tab_context(empty, [60.0, 60.0]));
    ui.click("tile-tab-ctx-delete");
    assert_eq!(
        ui.state().tile_dialog,
        Some(crate::state::TileDialog::ConfirmCloseTab { tab: empty })
    );
    ui.click("tile-confirm-cancel");
    // The ✕ removes an empty tab at once (`confirmEmpty: false`).
    let n = ui.state().backend.tile_tabs().len();
    ui.run(move |s| s.request_close_tile_tab(empty));
    assert!(ui.state().tile_dialog.is_none());
    assert_eq!(ui.state().backend.tile_tabs().len(), n - 1);
}

// ── UI/UX audit 3 ────────────────────────────────────────────────────────────

#[test]
fn tile_add_tab_opens_the_name_dialog_like_csharp() {
    // TileWindow.xaml.cs:1288 `PageNameAsync(create: true)`: 「タブを追加」 dialog, 「新しいタブ」
    // prefilled, キャンセル / 保存, empty name → 「タブ名を入力してください。」 and stays open.
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    let tabs = ui.state().backend.tile_tabs().len();
    for open in [
        |ui: &mut Ui| ui.click("tile-tab-add"),
        |ui: &mut Ui| {
            ui.click("tiles-menu");
            ui.click("tile-menu-new-tab");
        },
    ] {
        open(&mut ui);
        ui.settle();
        assert!(ui.has("tile-tab-rename-input"));
        assert!(ui.shows_text("タブを追加") && ui.shows_text("保存"));
        assert_eq!(
            ui.state()
                .tile_tab_rename
                .as_ref()
                .map(|r| r.1.text.as_str()),
            Some("新しいタブ")
        );
        assert_eq!(
            ui.state().backend.tile_tabs().len(),
            tabs,
            "nothing added yet"
        );
        ui.key(Key::Escape);
        assert!(ui.state().tile_tab_rename.is_none());
        assert_eq!(ui.state().backend.tile_tabs().len(), tabs);
    }
    assert_eq!(crate::state::TileMenuItem::NewTab.label(), "タブを追加…");

    ui.click("tile-tab-add");
    ui.run(|s| {
        s.tile_tab_rename
            .as_mut()
            .unwrap()
            .1
            .replace_text("   ".to_owned())
    });
    ui.click("tile-tab-rename-save");
    assert!(ui.state().tile_tab_rename.is_some(), "stays open");
    assert!(ui.shows_text("タブ名を入力してください。"));
    ui.run(|s| {
        s.tile_tab_rename
            .as_mut()
            .unwrap()
            .1
            .replace_text("あ".repeat(40))
    });
    ui.click("tile-tab-rename-save");
    assert!(ui.state().tile_tab_rename.is_none());
    assert_eq!(ui.state().backend.tile_tabs().len(), tabs + 1);
    assert_eq!(ui.state().active_tile_tab, tabs, "the new tab is selected");
    assert_eq!(
        ui.state().backend.tile_tabs()[tabs].name,
        "あ".repeat(30),
        "MaxLength 30"
    );
}

#[test]
fn empty_slot_pickers_register_like_csharp_pick_async() {
    use crate::state::{TilePick, TilePickTarget};
    let mut ui = tiles_ui();
    let empty = open_tiles(&mut ui);
    // Right-click: three choices (C# `ShowRegisterChoices(includeText: true)`).
    ui.run(move |s| s.open_tile_context(empty, [60.0, 120.0]));
    ui.settle();
    for k in ["tile-ctx-pick-file", "tile-ctx-pick-folder", "tile-ctx-add"] {
        assert!(ui.has(k), "{k}");
    }
    assert!(ui.shows_text("ファイルを選ぶ…") && ui.shows_text("URL・パスを入力…"));

    // ファイルを選ぶ… asks the host for a multi-select file picker once.
    ui.click("tile-ctx-pick-file");
    assert!(ui.state().tile_context.is_none());
    assert_eq!(
        ui.state().tile_pick,
        Some(TilePick {
            folder: false,
            multiple: true,
            target: TilePickTarget::Register {
                tab: ui.state().active_tile_tab,
                slot: empty
            },
            shown: false
        })
    );
    ui.run(|s| assert_eq!(s.take_tile_pick_request(), Some((false, true))));
    ui.run(|s| assert_eq!(s.take_tile_pick_request(), None, "shown once"));
    // While it shows, a second pick is ignored (C# `_picking`).
    ui.run(move |s| s.begin_tile_pick(empty, true));
    assert!(ui.state().tile_pick.is_some_and(|p| !p.folder));

    // Two files fill the empty slots from `empty` on; a shortcut stays a shortcut.
    ui.run(|s| {
        s.finish_tile_pick(Ok(vec![
            r"C:\Docs\見積.xlsx".to_owned(),
            r"C:\Tools\Notepad.lnk".to_owned(),
        ]))
    });
    assert!(ui.state().tile_pick.is_none());
    let slots = ui.state().current_tile_tab().unwrap().slots.clone();
    let first = slots[empty].clone().expect("registered");
    assert_eq!(
        (first.name.as_str(), first.path.as_str(), first.folder),
        ("見積.xlsx", r"C:\Docs\見積.xlsx", Some(false))
    );
    let next = (empty + 1..slots.len())
        .chain(0..empty)
        .find(|&i| slots[i].as_ref().is_some_and(|t| t.path.ends_with(".lnk")))
        .expect("second file in the next empty slot");
    assert_eq!(slots[next].as_ref().unwrap().name, "Notepad");
    assert!(ui.logged("tiles-changed"));

    // Folder: single pick, folder kind (into the slot the shortcut just took, freed again).
    let empty2 = next;
    ui.run(move |s| {
        assert!(s.delete_tile(empty2));
        s.hud = None;
    });
    ui.run(move |s| s.begin_tile_pick(empty2, true));
    ui.run(|s| assert_eq!(s.take_tile_pick_request(), Some((true, false))));
    ui.run(|s| s.finish_tile_pick(Ok(vec![r"\\server\share\".to_owned()])));
    let folder = ui.state().current_tile_tab().unwrap().slots[empty2]
        .clone()
        .unwrap();
    assert_eq!((folder.name.as_str(), folder.folder), ("share", Some(true)));

    // Cancel does nothing; failures and unsupported paths explain themselves.
    ui.run(move |s| s.begin_tile_pick(empty2 + 1, false));
    ui.run(|s| s.finish_tile_pick(Ok(Vec::new())));
    assert!(ui.state().tile_pick.is_none() && ui.hud().is_none());
    ui.run(move |s| s.begin_tile_pick(empty2 + 1, false));
    ui.run(|s| s.finish_tile_pick(Err("0x3002".to_owned())));
    assert_eq!(
        ui.hud(),
        Some((
            "選択画面を開けませんでした。パスを入力して登録できます。".to_owned(),
            true
        ))
    );
    ui.run(move |s| s.begin_tile_pick(empty2 + 1, false));
    ui.run(|s| s.finish_tile_pick(Ok(vec![r"\\?\C:\x".to_owned()])));
    assert_eq!(
        ui.hud().map(|h| h.0),
        Some("実際のファイル・フォルダ・ショートカットを選んでください。".to_owned())
    );
}

#[test]
fn tile_editor_pickers_fill_path_and_default_name() {
    let mut ui = tiles_ui();
    let empty = open_tiles(&mut ui);
    ui.run(move |s| s.open_tile_editor(empty));
    ui.settle();
    // C# `EditAsync`: 表示名 / path captions and the ファイル・フォルダ picker pair.
    assert!(ui.shows_text("表示名"));
    assert!(ui.shows_text("ファイル・フォルダ・アプリのパス、または Web の URL"));
    assert!(ui.has("tile-editor-pick-file") && ui.has("tile-editor-pick-folder"));
    ui.click("tile-editor-pick-folder");
    ui.run(|s| assert_eq!(s.take_tile_pick_request(), Some((true, false))));
    ui.run(|s| s.finish_tile_pick(Ok(vec![r"D:\Projects\Friday".to_owned()])));
    let ed = ui.state().tile_editor.as_ref().unwrap();
    assert_eq!(ed.path.text, r"D:\Projects\Friday");
    assert_eq!(ed.name.text, "Friday");
    assert_eq!(ed.known_folder, Some(true));
    // A typed name is kept.
    ui.run(|s| {
        s.tile_editor
            .as_mut()
            .unwrap()
            .name
            .replace_text("作業".to_owned())
    });
    ui.click("tile-editor-pick-file");
    ui.run(|s| s.finish_tile_pick(Ok(vec![r"D:\a.txt".to_owned()])));
    let ed = ui.state().tile_editor.as_ref().unwrap();
    assert_eq!(
        (ed.name.text.as_str(), ed.known_folder),
        ("作業", Some(false))
    );
}

#[test]
fn tile_selection_ring_follows_keyboard_navigation_only() {
    // C# `FocusFirstTile` focuses programmatically (no visual); arrows focus with
    // `FocusState.Keyboard` (visual); a pointer press hides it again.
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    assert!(
        !ui.state().tile_keyboard_focus,
        "no ring when the window opens"
    );
    ui.key(Key::Right);
    assert!(ui.state().tile_keyboard_focus);
    let filled = ui
        .state()
        .current_tile_tab()
        .and_then(|t| t.slots.iter().position(Option::is_some))
        .unwrap();
    ui.run(|s| s.ctrl_held = true);
    ui.click(&format!("tile-{filled}"));
    assert!(
        !ui.state().tile_keyboard_focus,
        "pointer press hides the ring"
    );
    ui.run(|s| {
        s.open_tile_search();
        s.jump_to_tile(0, 1);
    });
    assert!(
        ui.state().tile_keyboard_focus,
        "Ctrl+Enter jump focuses by keyboard"
    );
}

#[test]
fn tile_pin_plays_its_storyboard_only_after_a_press() {
    let mut ui = tiles_ui();
    ui.run(|s| s.backend.settings_mut().tile_auto_hide = true);
    open_tiles(&mut ui);
    // Opening shows the resting pose (C# `UpdatePinButton()` without animate).
    assert!(ui.has("tiles-pin-glyph-0") && ui.has("tiles-pin-upright-0"));
    ui.click("tiles-pin");
    assert!(ui.state().tile_pinned);
    // A press re-keys the layers so the one-shot `Pinned` storyboard plays.
    assert!(ui.has("tiles-pin-glyph-1") && ui.has("tiles-pin-burst-1"));
    ui.click("tiles-pin");
    assert!(!ui.state().tile_pinned && ui.has("tiles-pin-upright-2"));
}

#[test]
fn focused_tab_arrows_move_the_tab_selection() {
    // C# `Pages` is a single-selection ListView: ← / → / Home / End on a focused tab select the
    // neighbouring tab and stop at the ends.
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.run(|s| {
        while s.backend.tile_tabs().len() < 3 {
            s.add_tile_tab();
        }
        s.select_tile_tab(0);
    });
    ui.settle();
    ui.key(Key::Right);
    assert!(ui.state().tile_keyboard_focus, "the grid shows its ring");
    ui.click("tile-tab-0");
    assert!(
        !ui.state().tile_keyboard_focus,
        "a tab press takes the focus"
    );
    ui.run(|s| s.tile_keyboard_focus = true);
    ui.key(Key::Left);
    assert_eq!(ui.state().active_tile_tab, 0, "stops at the first tab");
    assert!(
        !ui.state().tile_keyboard_focus,
        "only the focused tab shows a focus visual"
    );
    ui.key(Key::Right);
    assert_eq!(ui.state().active_tile_tab, 1);
    ui.key(Key::End);
    let last = ui.state().backend.tile_tabs().len() - 1;
    assert_eq!(ui.state().active_tile_tab, last);
    ui.key(Key::Right);
    assert_eq!(ui.state().active_tile_tab, last, "stops at the last tab");
    ui.key(Key::Home);
    assert_eq!(ui.state().active_tile_tab, 0);
}

#[test]
fn tab_close_selects_that_tab_first() {
    // C# ✕: `Pages.SelectedIndex = index` before `RemovePageAsync`, so the confirmation shows over
    // that tab and the tab after it is selected once it is gone.
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.run(|s| {
        while s.backend.tile_tabs().len() < 3 {
            s.add_tile_tab();
        }
        s.select_tile_tab(0);
    });
    let empty_tab = ui.state().backend.tile_tabs().len() - 1;
    let before = ui.state().backend.tile_tabs().len();
    ui.run(move |s| s.request_close_tile_tab(empty_tab));
    assert_eq!(ui.state().backend.tile_tabs().len(), before - 1);
    assert_eq!(ui.state().active_tile_tab, empty_tab - 1);
    let filled = ui
        .state()
        .backend
        .tile_tabs()
        .iter()
        .position(|t| t.slots.iter().any(Option::is_some))
        .unwrap();
    ui.run(move |s| {
        s.select_tile_tab(if filled == 0 { 1 } else { 0 });
        s.request_close_tile_tab(filled);
    });
    assert_eq!(ui.state().active_tile_tab, filled);
    assert!(matches!(
        ui.state().tile_dialog,
        Some(crate::state::TileDialog::ConfirmCloseTab { tab }) if tab == filled
    ));
}

#[test]
fn wheel_switches_tabs_while_the_search_bar_is_open() {
    // C# `OnWheel` leaves only the wheel over `SearchPanel` to the panel.
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    ui.run(|s| {
        if s.backend.tile_tabs().len() < 2 {
            s.add_tile_tab();
        }
        s.select_tile_tab(0);
        s.open_tile_search();
        assert!(s.wheel_tiles(-120.0, false, false, false));
    });
    assert_eq!(ui.state().active_tile_tab, 1);
    assert!(ui.state().tile_search_open);
}

#[test]
fn esc_from_search_focuses_the_first_registered_tile() {
    // C# `CloseSearch(focusTile: true)` -> `FocusFirstTile`; the next Esc hides the window.
    let mut ui = tiles_ui();
    let empty = open_tiles(&mut ui);
    let first = ui
        .state()
        .current_tile_tab()
        .and_then(|t| t.slots.iter().position(Option::is_some))
        .unwrap();
    ui.run(move |s| {
        s.selected_tile_slot = empty;
        s.open_tile_search();
    });
    ui.settle();
    ui.key(Key::Escape);
    assert!(!ui.state().tile_search_open && !ui.state().hide_requested);
    assert_eq!(ui.state().selected_tile_slot, first);
    ui.key(Key::Escape);
    assert!(ui.state().hide_requested);
}

#[test]
fn wheel_over_the_open_search_bar_keeps_the_tab() {
    // C# `OnWheel`: `IsInside(e.OriginalSource, SearchPanel)` leaves the wheel to the panel; the
    // same wheel over the tiles switches tabs.
    fn searching() -> Ui {
        let mut ui = tiles_ui();
        open_tiles(&mut ui);
        ui.run(|s| {
            if s.backend.tile_tabs().len() < 2 {
                s.add_tile_tab();
            }
            s.select_tile_tab(0);
            s.open_tile_search();
            s.tile_search.replace_text("経".to_owned());
        });
        ui.settle();
        assert!(ui.has("tile-result-0"), "results are shown");
        ui
    }
    fn wheel_at(ui: &mut Ui, key: &str, dy: f32) -> usize {
        let r = ui.rect(key);
        let (x, y) = (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0);
        ui.rt.pointer_move(x, y);
        ui.rt
            .wheel_event(rune::WheelEvent::new(0.0, dy).at(x, y).notch(true));
        ui.settle();
        ui.state().active_tile_tab
    }
    for key in ["tile-result-0", "tile-search-input"] {
        for dy in [-40.0, 40.0] {
            let mut ui = searching();
            assert_eq!(
                wheel_at(&mut ui, key, dy),
                0,
                "wheel over {key} keeps the tab"
            );
        }
    }
    let mut ui = searching();
    assert_eq!(
        wheel_at(&mut ui, "tile-0", -40.0),
        1,
        "wheel over the tiles switches tabs"
    );
    assert!(ui.state().tile_search_open);
}

#[test]
fn tiles_stay_usable_while_the_search_bar_is_open() {
    // C# has no click-outside close for `SearchPanel`: a tile under it still opens.
    let mut ui = tiles_ui();
    open_tiles(&mut ui);
    let filled = ui
        .state()
        .current_tile_tab()
        .and_then(|t| t.slots.iter().position(Option::is_some))
        .unwrap();
    ui.run(|s| {
        s.open_tile_search();
        s.ctrl_held = true;
    });
    ui.settle();
    ui.click(&format!("tile-{filled}"));
    assert!(ui.state().tile_search_open, "the bar stays open");
    assert!(!ui.state().hide_requested, "Ctrl keeps the window");
    ui.run(|s| s.ctrl_held = false);
    ui.click(&format!("tile-{filled}"));
    assert!(
        ui.state().hide_requested,
        "the tile opened and the window hides"
    );
}

fn ai_action(ui: &Ui) -> crate::state::AiActionState {
    ui.state().ai_action.clone().expect("AI Actions active")
}

#[test]
fn ai_actions_pick_confirm_send_and_replace_the_selection() {
    let mut ui = Ui::new();
    ui.run(|s| s.show_selected_ai_actions(Some("おはよう ございます".to_owned()), Some((42, 7))));
    assert_eq!(ui.state().mode, PaletteMode::Ai);
    assert_eq!(ui.count_prefix("ai-action-"), 7, "seven operations");
    assert!(ui.shows_text("AI Actions · 10 文字"));
    assert!(ui.state().ai_action_query_read_only(), "typing is ignored");

    // ↓ to 校正, Enter shows the exact text and the provider.
    assert!(ui.key(Key::Down));
    assert!(ui.key(Key::Enter));
    let action = ai_action(&ui);
    let (prompt, provider) = action.prompt.clone().unwrap();
    assert_eq!(provider, "claude");
    assert!(prompt.starts_with("次の文の誤字、脱字、文法を校正してください。"));
    assert!(prompt.ends_with("[対象の文]\nおはよう ございます"));
    assert!(ui.has("ai-action-preview"));
    assert!(ui.shows_text("Claude · 校正"));
    assert!(
        !ui.logged("ask-ai"),
        "nothing is sent before the second Enter"
    );

    // Esc goes back to the list, Enter confirms again, Enter sends.
    assert!(ui.key(Key::Escape));
    assert!(ai_action(&ui).prompt.is_none());
    assert_eq!(ui.count_prefix("ai-action-"), 7);
    ui.key(Key::Enter);
    ui.key(Key::Enter);
    assert!(ui.logged("ask-ai claude 次の文の誤字"));
    assert!(ai_action(&ui).sent);
    assert!(
        !ui.state().ai_action_pending(),
        "the conversation shows the answer"
    );

    // Ctrl+Enter replaces the selection in the window it was read from.
    ui.take_log();
    ui.press(Key::Enter, ctrl());
    assert!(ui.logged("paste-target 42 7"));
    assert!(ui.logged("execute paste_snippet"), "{:?}", ui.take_log());
}

#[test]
fn ai_actions_copy_when_the_target_changed_and_never_paste_history_text() {
    let mut ui = Ui::new();
    ui.run(|s| s.show_selected_ai_actions(Some("本文".to_owned()), Some((99, 1))));
    ui.key(Key::Enter);
    ui.key(Key::Enter);
    ui.take_log();
    ui.press(Key::Enter, ctrl());
    assert!(ui.logged("execute copy-text"));
    assert!(!ui.logged("execute paste"));
    assert_eq!(
        ui.hud(),
        Some((
            "貼り付け先が変わったため、答えをコピーしました".to_owned(),
            false
        ))
    );

    // Clipboard history 「AI で…」: the answer is never pasted over anything.
    ui.run(|s| {
        s.run_action("ai-actions", &ItemId::from("clip:2"), false);
    });
    let action = ai_action(&ui);
    assert_eq!(
        action.entry,
        friday_core::ai_actions::AiActionEntry::ClipboardHistory
    );
    assert!(action.text.starts_with("〒100-0001"));
    ui.key(Key::Enter);
    ui.key(Key::Enter);
    assert!(ui.logged("ask-ai claude 次の文を日本語で簡潔に要約"));
    ui.take_log();
    ui.press(Key::Enter, ctrl());
    assert!(!ui.logged("execute"), "{:?}", ui.take_log());
}

#[test]
fn ai_actions_ask_waits_for_a_question_and_empty_reads_say_so() {
    let mut ui = Ui::new();
    ui.run(|s| s.show_selected_ai_actions(Some("仕様書".to_owned()), Some((42, 7))));
    for _ in 0..6 {
        ui.key(Key::Down);
    }
    ui.key(Key::Enter);
    assert_eq!(
        ai_action(&ui).kind,
        Some(friday_core::ai_actions::AiActionKind::Ask)
    );
    assert!(
        !ui.state().ai_action_query_read_only(),
        "the question is typed"
    );
    assert_eq!(
        ui.state().ai_action_placeholder(),
        Some("選択した文章について聞く…")
    );
    ui.run(|s| s.query = rune::TextEdit::new("要点は？"));
    ui.key(Key::Enter);
    let (prompt, _) = ai_action(&ui).prompt.unwrap();
    assert!(prompt.contains("[質問]\n要点は？"));
    // A second Esc leaves AI Actions (the normal Esc runs after it).
    ui.key(Key::Escape);
    assert!(ai_action(&ui).kind.is_none());
    ui.key(Key::Escape);
    assert!(ui.state().ai_action.is_none());

    ui.run(|s| s.show_selected_ai_actions(None, None));
    assert_eq!(
        ui.hud(),
        Some(("選択中の文字を読めませんでした".to_owned(), true))
    );
    assert!(ui.shows_text("選択中の文字を読めませんでした"));
    ui.key(Key::Enter);
    assert!(
        ui.hud()
            .is_some_and(|(m, e)| m == "対象の文がありません" && e)
    );
}

#[test]
fn snippet_actions_edit_duplicate_and_create_in_settings() {
    let mut ui = Ui::new();
    // Personal: 「スニペットを編集」 fills the form and saves under the same ID.
    ui.run(|s| {
        s.run_action("snippet-edit", &ItemId::from("snip:thx"), false);
    });
    assert_eq!(ui.state().active_window, FridayWindowKind::Settings);
    assert_eq!(ui.state().settings_tab, SettingsCategory::Snippets);
    assert_eq!(
        ui.state().settings_form_edit,
        Some(ItemId::from("snip:thx"))
    );
    let name = ui.state().settings_form_fields[0].text.clone();
    assert!(!name.is_empty());
    ui.run(|s| s.settings_form_fields[2] = rune::TextEdit::new("新しい本文"));
    assert!(!ui.state().snippet_form_show_confirmation);
    ui.click("settings-form-snippet-confirmation-switch");
    assert!(ui.state().snippet_form_show_confirmation);
    ui.run(|s| {
        s.submit_settings_form();
    });
    assert!(ui.logged(&format!(
        "save-snippet snip:thx {name} Some(\";thx\") 新しい本文 confirmation=true"
    )));
    assert_eq!(ui.hud(), Some((format!("「{name}」を保存しました"), false)));

    // Shared: only 「個人用に複製」, which saves a new personal 「…（コピー）」.
    ui.run(|s| {
        s.run_action("snippet-edit", &ItemId::from("snip:sig"), false);
    });
    assert!(
        ui.state().settings_form.is_none(),
        "a shared one is not edited"
    );
    ui.run(|s| {
        s.run_action(
            "snippet-duplicate",
            &ItemId::from("snippet:snip:sig"),
            false,
        );
    });
    assert!(ui.state().settings_form_edit.is_none());
    assert!(
        ui.state().settings_form_fields[0]
            .text
            .ends_with("（コピー）")
    );
    ui.take_log();
    ui.run(|s| {
        s.submit_settings_form();
    });
    assert!(ui.logged("save-snippet snip:user-"), "a new ID");

    // Launcher 「スニペットを作成」: an empty form.
    ui.run(|s| {
        s.run_action("open", &ItemId::from("friday:snippet-create"), false);
    });
    assert_eq!(
        ui.state().settings_form,
        Some(crate::state::SettingsFormKind::Snippet)
    );
    assert!(ui.state().settings_form_fields[0].text.is_empty());
}

// ── M6: keyword expansion asks for arguments ───────────────────────────────

#[test]
fn keyword_with_arguments_selects_the_snippet_and_focuses_its_first_argument() {
    let mut ui = Ui::new();
    ui.run(|s| {
        s.navigate_to(PaletteMode::Snippets, false);
        s.set_query("お礼");
        s.refresh_results();
    });
    ui.rt
        .update(|s, tx| s.select_keyword_snippet(&ItemId::from("snip:mtg"), tx));
    ui.settle();
    let s = ui.state();
    assert!(
        s.query.text.is_empty(),
        "a filter hiding the snippet is cleared"
    );
    assert_eq!(s.snippet_items[s.selected].id, ItemId::from("snip:mtg"));
    assert_eq!(s.active_args.len(), 2);
    assert_eq!(s.focused_arg, Some(0));
    assert_eq!(ui.rt.presented_focus_key(), Some("arg-input-0"));
}

// ── M7: Alt+Enter pastes and keeps the palette open ────────────────────────

#[test]
fn alt_enter_in_clipboard_pastes_in_place_and_keeps_the_palette() {
    let mut ui = Ui::new();
    ui.run(|s| s.push_mode(PaletteMode::Clipboard));
    ui.take_log();
    let alt = Mods {
        alt: true,
        ..Default::default()
    };
    assert!(ui.press(Key::Enter, alt));
    assert!(ui.logged("execute paste-keep-open"), "{:?}", ui.take_log());
    assert!(!ui.state().hide_requested, "the palette stays");
    assert!(
        ui.state().paste_in_place_requested,
        "the host takes the foreground back"
    );
}

// ── M8: a failed task toggle reports the error ─────────────────────────────

#[test]
fn failed_task_toggle_reports_the_error_instead_of_a_toggle() {
    let mut ui = Ui::new();
    ui.run(|s| {
        s.push_mode(PaletteMode::Tasks);
        s.task_items[0].id = ItemId::from("task:missing#1");
        s.toggle_task_at(0);
    });
    let (msg, err) = ui.hud().expect("hud");
    assert!(err, "{msg}");
    assert!(!msg.contains("未完了に戻しました"), "{msg}");
}

// ── M10: picking an argument choice closes the list ────────────────────────

#[test]
fn picking_an_argument_choice_closes_the_list_until_the_text_changes() {
    let mut ui = Ui::new();
    select_meeting_snippet(&mut ui);
    ui.run(|s| s.focused_arg = Some(1));
    ui.settle();
    assert!(ui.has("arg-choices"));
    ui.click("arg-choice-1");
    ui.settle();
    assert_eq!(ui.state().active_args[1].1.text, "第2会議室");
    assert!(!ui.has("arg-choices"), "the picked choice closes the list");
    ui.run(|s| s.active_args[1].1.replace_text("第".to_owned()));
    ui.settle();
    assert!(ui.has("arg-choices"), "editing the field opens it again");
}

// ── M11: a settings group name lists the whole group ───────────────────────

#[test]
fn settings_search_by_group_name_lists_its_categories() {
    use crate::settings_view::catalog::{SearchHit, search};
    use crate::state::SettingsCategory;
    let cats: Vec<SettingsCategory> = search("機能")
        .into_iter()
        .filter_map(|h| match h {
            SearchHit::Category(c) => Some(c),
            _ => None,
        })
        .collect();
    assert!(cats.contains(&SettingsCategory::TileLauncher), "{cats:?}");
    assert!(cats.contains(&SettingsCategory::Extensions), "{cats:?}");
    assert!(cats.contains(&SettingsCategory::Ai), "{cats:?}");
}

// ── M21: a browser AI question is confirmed and copied, never sent in a URL ─

#[test]
fn ai_screen_hands_browser_questions_off_through_the_confirmation() {
    let mut ui = Ui::new();
    ui.run(|s| {
        s.push_mode(PaletteMode::Ai);
        s.set_query("@chatgpt 秘密の質問");
    });
    let before = ui.state().backend.ai_turns().len();
    ui.key(Key::Enter);
    let dialog = ui.state().confirm_dialog.clone().expect("confirmation");
    assert_eq!(dialog.pending_action_id, crate::state::AI_BROWSER_OPEN);
    assert_eq!(dialog.pending_target_id.0, "chatgpt\n秘密の質問");
    assert_eq!(
        ui.state().backend.ai_turns().len(),
        before,
        "nothing was sent"
    );
}

// ── M20: 既定のモデル, the executable path and hidden models ────────────────

#[test]
fn ai_settings_choose_models_edit_locations_and_hide_models() {
    use crate::state::SettingsCategory;
    let mut ui = Ui::new();
    ui.run(|s| s.open_settings_tab(SettingsCategory::Ai));
    ui.settle();
    assert!(ui.log.borrow().iter().any(|e| e == "refresh-ai-models"));
    assert!(ui.has("ai-provider-claude-location-input-box"));
    assert!(ui.has("ai-model-claude-opus-switch"));

    // 自動 → Claude · 既定 → Claude · opus → 自動.
    ui.run(|s| s.cycle_ai_model_choice());
    ui.run(|s| s.cycle_ai_model_choice());
    assert!(ui.log.borrow().iter().any(|e| e == "ai-model claude opus"));
    ui.run(|s| s.cycle_ai_model_choice());
    assert_eq!(
        ui.log.borrow().last().map(String::as_str),
        Some("ai-model  ")
    );

    ui.run(|s| {
        s.ai_location_edits
            .get_mut("claude")
            .unwrap()
            .replace_text(r"C:/tools\claude.exe".to_owned());
        s.save_ai_location("claude");
    });
    assert!(
        ui.log
            .borrow()
            .iter()
            .any(|e| e.starts_with("ai-location claude C:"))
    );
    ui.run(|s| {
        s.ai_location_edits
            .get_mut("claude")
            .unwrap()
            .replace_text("bad".to_owned());
        s.save_ai_location("claude");
    });
    let (msg, err) = ui.hud().expect("hud");
    assert!(err, "{msg}");

    ui.click("ai-model-claude-opus-switch");
    assert!(
        ui.log
            .borrow()
            .iter()
            .any(|e| e == "ai-hidden claude opus true")
    );
}

// ── M22: 「アンインストール…」 asks inline, then quits ─────────────────────────

#[test]
fn uninstall_asks_with_the_remove_data_choice_then_quits() {
    use crate::state::SettingsCategory;
    let mut ui = Ui::new();
    ui.run(|s| s.open_settings_tab(SettingsCategory::About));
    ui.settle();
    let run = "setting-About-4-run";
    assert!(ui.has(run));
    ui.click(run);
    assert!(ui.has("uninstall-confirm"));
    assert!(
        !ui.state().exit_requested,
        "nothing happens before confirming"
    );
    ui.click("uninstall-remove-data");
    ui.click("uninstall-confirm-run");
    assert!(ui.log.borrow().iter().any(|e| e == "uninstall true"));
    assert!(ui.state().exit_requested);
    assert!(!ui.has("uninstall-confirm"));
}

#[test]
fn disabled_window_management_blocks_hotkey_recording() {
    use crate::state::{HotkeyTarget, SettingsCategory};
    let mut ui = settings_ui();
    open_settings(&mut ui, SettingsCategory::WindowManagement);
    ui.run(|s| s.backend.settings_mut().window_management_enabled = false);
    ui.settle();

    let key = "wm-hotkey-left-half";
    assert!(ui.has(key));
    ui.click(key);
    assert!(
        !ui.state().recording_hotkey,
        "clicking a disabled window command hotkey row must not start recording"
    );
    ui.run(|s| s.toggle_hotkey_recording(HotkeyTarget::WindowCommand("window.left-half")));
    assert!(
        !ui.state().recording_hotkey,
        "toggle_hotkey_recording must refuse disabled window commands"
    );
}
