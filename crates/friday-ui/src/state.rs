//! Complete interactive UI state for Friday (`FridayUiState`), connecting Rune's view/input
//! pipeline to `friday-core` services and `friday-glass`'s `GlassStateProvider`.

use friday_core::calculator::{CalcCard, ColorCard, try_evaluate_calc, try_parse_color};
use friday_core::mock::MockBackend;
use friday_core::models::{
    ActionEntry, ClipboardEntry, ClipboardTypeFilter, ConfirmDialog, FileTypeFilter,
    FridayWindowKind, HudNotice, ItemId, PaletteMode, PreviewData, SearchItem, SearchPage,
    SnippetEntry, TaskEntry,
};
use friday_core::navigation::{
    EscapeContext, EscapeOutcome, evaluate_empty_backspace, evaluate_escape, is_compact_collapsed,
};
use friday_core::services::{ActionResult, ActionService, PreviewService, SearchService, WorkspaceService};
use friday_glass::backdrop::{BackdropStatus, ScreenRect};
use friday_glass::compositor::GlassStateProvider;
use friday_glass::params::GlassRenderConfig;
use rune::{Key, KeyEvent, TextEdit, Tx};

/// Settings tab enum matching `SettingsCatalog.cs` (all 21 categories across 4 sections).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum SettingsCategory {
    #[default]
    General,
    Permissions,
    Applications,
    WindowsSettings,
    SystemActions,
    Commands,
    Quicklinks,
    Fallbacks,
    TileLauncher,
    Clipboard,
    Snippets,
    FileSearch,
    WindowManagement,
    Navigation,
    Notes,
    Calculator,
    Ai,
    Extensions,
    SharedDefinitions,
    Backup,
    About,
}

/// Complete UI state driven by Rune `App<FridayUiState>`.
pub struct FridayUiState {
    pub backend: MockBackend,
    pub active_window: FridayWindowKind,
    pub mode: PaletteMode,
    pub query: TextEdit,
    pub generation: u64,
    pub selected: usize,
    pub manually_expanded: bool,
    pub simulate_empty_getting_started: bool,

    // Filters & sub-states
    pub file_filter: FileTypeFilter,
    pub clipboard_filter: ClipboardTypeFilter,
    pub filter_menu_open: bool,
    pub folder_drilldown: Option<String>,
    pub quick_look_open: bool,
    pub show_completed_tasks: bool,

    // Inline Quicklink/Snippet arguments
    pub active_args: Vec<(String, TextEdit)>,
    pub focused_arg: Option<usize>,

    // Popover Action Menu (Ctrl+K)
    pub popover_open: bool,
    pub popover_filter: TextEdit,
    pub popover_selected: usize,
    pub popover_actions: Vec<ActionEntry>,

    // Left menu (2-line launcher menu)
    pub left_menu_open: bool,

    // Modal confirmation dialog & HUD
    pub confirm_dialog: Option<ConfirmDialog>,
    pub hud: Option<HudNotice>,

    // Settings window state
    pub settings_tab: SettingsCategory,
    pub settings_search: TextEdit,
    pub settings_history: Vec<SettingsCategory>,
    pub settings_history_pos: usize,
    pub recording_hotkey: bool,

    // Notes window state
    pub active_note_idx: usize,
    pub note_editor: TextEdit,
    pub note_find_open: bool,
    pub note_find_query: TextEdit,
    pub note_toolbar_open: bool,
    pub note_switcher_open: bool,

    // Tile launcher state
    pub active_tile_tab: usize,
    pub selected_tile_slot: usize,
    pub tile_pinned: bool,
    pub tile_hovered_slot: Option<usize>,
    pub tile_search_open: bool,
    pub tile_search: TextEdit,

    // Window switcher state
    pub switcher_selected: usize,

    // Cached current query results
    pub search_page: SearchPage,
    pub calc_card: Option<CalcCard>,
    pub color_card: Option<ColorCard>,
    pub clipboard_items: Vec<ClipboardEntry>,
    pub snippet_items: Vec<SnippetEntry>,
    pub task_items: Vec<TaskEntry>,
    pub preview: PreviewData,

    // Diagnostics & native window placement
    pub backdrop_status: BackdropStatus,
    pub window_visible: bool,
    pub window_rect: Option<ScreenRect>,
    pub ctrl_held: bool,
}

impl Default for FridayUiState {
    fn default() -> Self {
        Self::new()
    }
}

impl FridayUiState {
    pub fn new() -> Self {
        let backend = MockBackend::new();
        let mut query = TextEdit::new("");
        query.focused = true;
        let initial_note_body = backend.notes.first().map(|n| n.body.clone()).unwrap_or_default();
        let mut s = Self {
            backend,
            active_window: FridayWindowKind::Palette,
            mode: PaletteMode::Launcher,
            query,
            generation: 1,
            selected: 0,
            manually_expanded: false,
            simulate_empty_getting_started: false,
            file_filter: FileTypeFilter::All,
            clipboard_filter: ClipboardTypeFilter::All,
            filter_menu_open: false,
            folder_drilldown: None,
            quick_look_open: false,
            show_completed_tasks: true,
            active_args: Vec::new(),
            focused_arg: None,
            popover_open: false,
            popover_filter: TextEdit::new(""),
            popover_selected: 0,
            popover_actions: Vec::new(),
            left_menu_open: false,
            confirm_dialog: None,
            hud: None,
            settings_tab: SettingsCategory::General,
            settings_search: TextEdit::new(""),
            settings_history: vec![SettingsCategory::General],
            settings_history_pos: 0,
            recording_hotkey: false,
            active_note_idx: 0,
            note_editor: TextEdit::new(initial_note_body),
            note_find_open: false,
            note_find_query: TextEdit::new(""),
            note_toolbar_open: false,
            note_switcher_open: false,
            active_tile_tab: 0,
            selected_tile_slot: 0,
            tile_pinned: false,
            tile_hovered_slot: None,
            tile_search_open: false,
            tile_search: TextEdit::new(""),
            switcher_selected: 0,
            search_page: SearchPage {
                generation: 0,
                status: friday_core::models::SearchStatus::Ready,
                items: Vec::new(),
                fallbacks: Vec::new(),
                total_count: 0,
                status_notice: None,
            },
            calc_card: None,
            color_card: None,
            clipboard_items: Vec::new(),
            snippet_items: Vec::new(),
            task_items: Vec::new(),
            preview: PreviewData {
                title: String::new(),
                content: friday_core::models::PreviewContent::None,
                info: Vec::new(),
            },
            backdrop_status: BackdropStatus::Paused,
            window_visible: true,
            window_rect: None,
            ctrl_held: false,
        };
        s.refresh_results();
        s
    }

    pub fn set_query(&mut self, value: &str) {
        let focused = self.query.focused;
        self.query = TextEdit::new(value);
        self.query.focused = focused;
    }

    pub fn is_compact(&self) -> bool {
        self.active_window == FridayWindowKind::Palette
            && is_compact_collapsed(
                self.backend.settings.window_mode,
                self.mode,
                self.query.text.is_empty(),
                false,
                self.manually_expanded,
            )
    }

    pub fn selectable_count(&self) -> usize {
        match self.mode {
            PaletteMode::Launcher => {
                let extra = usize::from(self.calc_card.is_some()) + usize::from(self.color_card.is_some());
                extra + self.search_page.items.len() + self.search_page.fallbacks.len()
            }
            PaletteMode::FileSearch => self.search_page.items.len(),
            PaletteMode::Clipboard => self.clipboard_items.len(),
            PaletteMode::Snippets => self.snippet_items.len(),
            PaletteMode::Tasks => self.task_items.len(),
            PaletteMode::Ai => 0,
        }
    }

    pub fn selected_item_id(&self) -> Option<ItemId> {
        match self.mode {
            PaletteMode::Launcher => {
                let mut offset = 0usize;
                if self.calc_card.is_some() {
                    if self.selected == 0 {
                        return Some(ItemId::from("calc:current"));
                    }
                    offset += 1;
                }
                if self.color_card.is_some() {
                    if self.selected == offset {
                        return Some(ItemId::from("color:current"));
                    }
                    offset += 1;
                }
                let idx = self.selected.saturating_sub(offset);
                if let Some(it) = self.search_page.items.get(idx) {
                    return Some(it.id.clone());
                }
                let fb_idx = idx.saturating_sub(self.search_page.items.len());
                self.search_page.fallbacks.get(fb_idx).map(|f| f.id.clone())
            }
            PaletteMode::FileSearch => self.search_page.items.get(self.selected).map(|i| i.id.clone()),
            PaletteMode::Clipboard => self.clipboard_items.get(self.selected).map(|c| c.id.clone()),
            PaletteMode::Snippets => self.snippet_items.get(self.selected).map(|s| s.id.clone()),
            PaletteMode::Tasks => self.task_items.get(self.selected).map(|t| t.id.clone()),
            PaletteMode::Ai => None,
        }
    }

    pub fn selected_search_item(&self) -> Option<&SearchItem> {
        match self.mode {
            PaletteMode::Launcher => {
                let offset = usize::from(self.calc_card.is_some()) + usize::from(self.color_card.is_some());
                if self.selected < offset {
                    return None;
                }
                let idx = self.selected - offset;
                self.search_page
                    .items
                    .get(idx)
                    .or_else(|| self.search_page.fallbacks.get(idx.saturating_sub(self.search_page.items.len())))
            }
            PaletteMode::FileSearch => self.search_page.items.get(self.selected),
            _ => None,
        }
    }

    pub fn primary_action_label(&self) -> Option<String> {
        match self.mode {
            PaletteMode::Launcher => {
                if self.calc_card.is_some() && self.selected == 0 {
                    return Some("答えをコピー".to_owned());
                }
                if self.color_card.is_some() && self.selected == usize::from(self.calc_card.is_some()) {
                    return Some("HEX をコピー".to_owned());
                }
                self.selected_search_item().map(|i| i.primary_action_label.clone())
            }
            PaletteMode::FileSearch => self.selected_search_item().map(|i| i.primary_action_label.clone()),
            PaletteMode::Clipboard => (!self.clipboard_items.is_empty()).then(|| "エクスプローラー に貼り付け".to_owned()),
            PaletteMode::Snippets => (!self.snippet_items.is_empty()).then(|| "エクスプローラー に貼り付け".to_owned()),
            PaletteMode::Tasks => (!self.task_items.is_empty()).then(|| "完了を切り替え".to_owned()),
            PaletteMode::Ai => Some("答えをコピー".to_owned()),
        }
    }

    pub fn refresh_results(&mut self) {
        self.generation += 1;
        let q = self.query.text.clone();
        match self.mode {
            PaletteMode::Launcher => {
                self.calc_card = try_evaluate_calc(
                    &q,
                    self.backend.settings.calculator_grouping,
                    self.backend.settings.calculator_units,
                );
                self.color_card = try_parse_color(&q);
                self.search_page = self.backend.search_launcher(
                    self.generation,
                    &q,
                    self.simulate_empty_getting_started,
                );
            }
            PaletteMode::FileSearch => {
                self.calc_card = None;
                self.color_card = None;
                self.search_page = self.backend.search_files(
                    self.generation,
                    &q,
                    self.file_filter,
                    self.folder_drilldown.as_deref(),
                );
            }
            PaletteMode::Clipboard => {
                self.clipboard_items = self.backend.search_clipboard(&q, self.clipboard_filter);
            }
            PaletteMode::Snippets => {
                self.snippet_items = self.backend.search_snippets(&q);
            }
            PaletteMode::Tasks => {
                self.task_items = self.backend.search_tasks(&q, self.show_completed_tasks);
            }
            PaletteMode::Ai => {}
        }
        let max_idx = self.selectable_count().saturating_sub(1);
        if self.selected > max_idx {
            self.selected = 0;
        }
        self.refresh_preview();
        self.sync_inline_arguments();
    }

    pub fn refresh_preview(&mut self) {
        let Some(id) = self.selected_item_id() else {
            self.preview = PreviewData {
                title: String::new(),
                content: friday_core::models::PreviewContent::None,
                info: Vec::new(),
            };
            return;
        };
        let content_q = self.query.text.strip_prefix("content:").map(str::trim);
        self.preview = match self.mode {
            PaletteMode::FileSearch => self.backend.preview_file(&id, content_q),
            PaletteMode::Clipboard => self.backend.preview_clipboard(&id),
            PaletteMode::Snippets => self.backend.preview_snippet(&id),
            _ => PreviewData {
                title: String::new(),
                content: friday_core::models::PreviewContent::None,
                info: Vec::new(),
            },
        };
    }

    fn sync_inline_arguments(&mut self) {
        if let Some(item) = self.selected_search_item()
            && !item.arguments.is_empty()
        {
            if self.active_args.len() != item.arguments.len() {
                self.active_args = item
                    .arguments
                    .iter()
                    .map(|a| (a.placeholder.clone(), TextEdit::new("")))
                    .collect();
            }
            return;
        }
        self.active_args.clear();
        self.focused_arg = None;
    }

    pub fn push_mode(&mut self, mode: PaletteMode) {
        self.mode = mode;
        self.query.clear();
        self.selected = 0;
        self.popover_open = false;
        self.left_menu_open = false;
        self.filter_menu_open = false;
        self.quick_look_open = false;
        self.folder_drilldown = None;
        self.refresh_results();
    }

    pub fn open_window(&mut self, window: FridayWindowKind) {
        self.active_window = window;
        self.popover_open = false;
        self.left_menu_open = false;
        self.filter_menu_open = false;
        if window == FridayWindowKind::Notes
            && let Some(doc) = self.backend.notes.get(self.active_note_idx)
        {
            self.note_editor = TextEdit::new(doc.body.clone());
        }
    }

    pub fn open_popover(&mut self) {
        if self.is_compact() {
            return;
        }
        let Some(id) = self.selected_item_id() else { return };
        self.popover_actions = self.backend.actions_for(self.mode, &id);
        self.popover_filter.clear();
        self.popover_selected = 0;
        self.popover_open = true;
        self.left_menu_open = false;
        self.filter_menu_open = false;
    }

    pub fn activate_selected(&mut self) {
        if self.mode == PaletteMode::Ai {
            let prompt = self.query.text.trim().to_owned();
            if !prompt.is_empty() {
                self.backend.ask_ai(&prompt);
                self.query.clear();
            } else {
                self.hud = Some(HudNotice { message: "答えをコピーしました（モック）".into(), is_error: false });
            }
            return;
        }
        if self.mode == PaletteMode::Launcher && self.calc_card.is_some() && self.selected == 0 {
            if let Some(card) = &self.calc_card {
                self.hud = Some(HudNotice {
                    message: format!("答え {} をコピーしました（モック）", card.answer),
                    is_error: false,
                });
            }
            return;
        }
        if self.mode == PaletteMode::Launcher
            && self.color_card.is_some()
            && self.selected == usize::from(self.calc_card.is_some())
        {
            if let Some(card) = &self.color_card {
                self.hud = Some(HudNotice {
                    message: format!("{} をコピーしました（モック）", card.hex),
                    is_error: false,
                });
            }
            return;
        }
        if self.mode == PaletteMode::Tasks
            && let Some(task) = self.task_items.get(self.selected)
        {
            let id = task.id.clone();
            let done = self.backend.toggle_task_completed(&id);
            self.refresh_results();
            self.hud = Some(HudNotice {
                message: if done { "タスクを完了にしました" } else { "タスクを未完了に戻しました" }.into(),
                is_error: false,
            });
            return;
        }
        if let Some(item) = self.selected_search_item().cloned() {
            if let Some(target_mode) = item.opens_mode {
                self.push_mode(target_mode);
                return;
            }
            if let Some(target_win) = item.opens_window {
                self.open_window(target_win);
                return;
            }
            self.run_action("open", &item.id, false);
            return;
        }
        if let Some(id) = self.selected_item_id() {
            let action = match self.mode {
                PaletteMode::Clipboard => "paste",
                PaletteMode::Snippets => "paste_snippet",
                _ => "open",
            };
            self.run_action(action, &id, false);
        }
    }

    pub fn run_action(&mut self, action_id: &str, target: &ItemId, confirmed: bool) {
        if action_id == "quicklook" {
            self.popover_open = false;
            self.quick_look_open = true;
            return;
        }
        match self.backend.execute(action_id, target, confirmed) {
            ActionResult::Success { notice } => {
                self.popover_open = false;
                self.confirm_dialog = None;
                self.hud = Some(HudNotice { message: notice, is_error: false });
                self.refresh_results();
            }
            ActionResult::NeedsConfirmation { title, message, confirm_label, destructive } => {
                self.popover_open = false;
                self.confirm_dialog = Some(ConfirmDialog {
                    title,
                    message,
                    confirm_label,
                    cancel_label: "キャンセル".to_owned(),
                    destructive,
                    pending_action_id: action_id.to_owned(),
                    pending_target_id: target.clone(),
                });
            }
            ActionResult::Error { message } => {
                self.hud = Some(HudNotice { message, is_error: true });
            }
        }
    }

    pub fn navigate_settings(&mut self, tab: SettingsCategory) {
        if self.settings_tab == tab {
            return;
        }
        self.settings_history.truncate(self.settings_history_pos + 1);
        self.settings_history.push(tab);
        self.settings_history_pos = self.settings_history.len() - 1;
        self.settings_tab = tab;
    }

    pub fn settings_back(&mut self) {
        if self.settings_history_pos > 0 {
            self.settings_history_pos -= 1;
            self.settings_tab = self.settings_history[self.settings_history_pos];
        }
    }

    pub fn settings_forward(&mut self) {
        if self.settings_history_pos + 1 < self.settings_history.len() {
            self.settings_history_pos += 1;
            self.settings_tab = self.settings_history[self.settings_history_pos];
        }
    }

    pub fn handle_key(&mut self, ev: &KeyEvent, _tx: &mut Tx) -> bool {
        let ctrl = ev.mods.ctrl;
        let shift = ev.mods.shift;
        let alt = ev.mods.alt;

        // Global UI demo shortcuts (Ctrl+, opens Settings; Alt+1..5 switches preview windows)
        if ctrl && matches!(&ev.key, Key::Text(t) if t == ",") {
            if self.active_window == FridayWindowKind::Settings {
                self.open_window(FridayWindowKind::Palette);
            } else {
                self.open_window(FridayWindowKind::Settings);
            }
            return true;
        }
        if alt && let Key::Text(t) = &ev.key {
            match t.as_str() {
                "1" => { self.open_window(FridayWindowKind::Palette); return true; }
                "2" => { self.open_window(FridayWindowKind::Settings); return true; }
                "3" => { self.open_window(FridayWindowKind::Notes); return true; }
                "4" => { self.open_window(FridayWindowKind::TileLauncher); return true; }
                "5" => { self.open_window(FridayWindowKind::WindowSwitcher); return true; }
                _ => {}
            }
        }

        if self.active_window != FridayWindowKind::Palette {
            if ev.key == Key::Escape {
                self.open_window(FridayWindowKind::Palette);
                return true;
            }
            return false;
        }

        // Palette shortcuts
        if ctrl && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case("k")) {
            if self.popover_open {
                self.popover_open = false;
            } else {
                self.open_popover();
            }
            return true;
        }
        if ctrl
            && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case("y"))
            && matches!(self.mode, PaletteMode::FileSearch | PaletteMode::Clipboard)
        {
            self.quick_look_open = !self.quick_look_open;
            return true;
        }
        if ctrl
            && matches!(&ev.key, Key::Text(t) if t.eq_ignore_ascii_case("p"))
            && matches!(self.mode, PaletteMode::FileSearch | PaletteMode::Clipboard)
        {
            self.filter_menu_open = !self.filter_menu_open;
            return true;
        }
        if shift && ev.key == Key::Escape {
            self.push_mode(PaletteMode::Launcher);
            return true;
        }

        // Modal dialog keys
        if let Some(dlg) = self.confirm_dialog.clone() {
            return match ev.key {
                Key::Escape => { self.confirm_dialog = None; true }
                Key::Enter => { self.run_action(&dlg.pending_action_id, &dlg.pending_target_id, true); true }
                _ => true,
            };
        }

        // Popover keys
        if self.popover_open {
            let n = self.popover_actions.len();
            return match ev.key {
                Key::Escape => { self.popover_open = false; true }
                Key::Down if n > 0 => { self.popover_selected = (self.popover_selected + 1) % n; true }
                Key::Up if n > 0 => { self.popover_selected = (self.popover_selected + n - 1) % n; true }
                Key::Enter => {
                    if let Some(act) = self.popover_actions.get(self.popover_selected).cloned()
                        && let Some(id) = self.selected_item_id()
                    {
                        self.run_action(&act.id, &id, false);
                    }
                    true
                }
                _ => false,
            };
        }

        // Standard palette navigation
        let count = self.selectable_count();
        match ev.key {
            Key::Down => {
                if self.is_compact() {
                    self.manually_expanded = true;
                    return true;
                }
                if count > 0 {
                    self.selected = (self.selected + 1) % count;
                    self.refresh_preview();
                    self.sync_inline_arguments();
                }
                true
            }
            Key::Up => {
                if count > 0 {
                    self.selected = (self.selected + count - 1) % count;
                    self.refresh_preview();
                    self.sync_inline_arguments();
                }
                true
            }
            Key::Enter => {
                self.activate_selected();
                true
            }
            Key::Escape => {
                let ctx = EscapeContext {
                    dialog_open: self.confirm_dialog.is_some(),
                    popover_open: self.popover_open,
                    quick_look_open: self.quick_look_open,
                    in_arguments: self.focused_arg.is_some(),
                    query_non_empty: !self.query.text.is_empty(),
                    in_folder_drilldown: self.folder_drilldown.is_some(),
                    mode: self.mode,
                    is_ime_composing: false,
                };
                match evaluate_escape(&ctx) {
                    EscapeOutcome::CloseDialog => self.confirm_dialog = None,
                    EscapeOutcome::ClosePopover => self.popover_open = false,
                    EscapeOutcome::ExitQuickLook => self.quick_look_open = false,
                    EscapeOutcome::LeaveArguments => self.focused_arg = None,
                    EscapeOutcome::ClearQuery => {
                        self.query.clear();
                        self.refresh_results();
                    }
                    EscapeOutcome::LeaveFolder => {
                        self.folder_drilldown = None;
                        self.refresh_results();
                    }
                    EscapeOutcome::PopMode => self.push_mode(PaletteMode::Launcher),
                    EscapeOutcome::HidePalette => {
                        self.manually_expanded = false;
                        self.hud = Some(HudNotice {
                            message: "Esc: パレットを閉じる動作（Phase 3 で非表示化を接続）".into(),
                            is_error: false,
                        });
                    }
                    EscapeOutcome::NoOp => {}
                }
                true
            }
            Key::Backspace if self.query.text.is_empty() => {
                let ctx = EscapeContext {
                    dialog_open: self.confirm_dialog.is_some(),
                    popover_open: self.popover_open,
                    quick_look_open: self.quick_look_open,
                    in_arguments: self.focused_arg.is_some(),
                    query_non_empty: false,
                    in_folder_drilldown: self.folder_drilldown.is_some(),
                    mode: self.mode,
                    is_ime_composing: false,
                };
                match evaluate_empty_backspace(&ctx) {
                    EscapeOutcome::LeaveArguments => { self.focused_arg = None; true }
                    EscapeOutcome::LeaveFolder => {
                        self.folder_drilldown = None;
                        self.refresh_results();
                        true
                    }
                    EscapeOutcome::PopMode => { self.push_mode(PaletteMode::Launcher); true }
                    _ => false,
                }
            }
            _ => false,
        }
    }
}

impl GlassStateProvider for FridayUiState {
    fn glass_config(&self, system_dark: bool, now: f64, pointer_px: Option<[f32; 2]>) -> GlassRenderConfig {
        let mut cfg = GlassRenderConfig::from_settings(
            &self.backend.settings,
            system_dark,
            self.window_visible,
            now as f32,
            pointer_px,
        );
        // Settings window is intentionally opaque per Friday DESIGN.md / ADR-0104
        if self.active_window == FridayWindowKind::Settings {
            cfg.enabled = false;
        }
        cfg
    }

    fn window_backdrop_sync(&self) -> Option<(ScreenRect, bool, bool)> {
        let rect = self.window_rect?;
        let desktop_enabled = self.active_window != FridayWindowKind::Settings
            && self.backend.settings.liquid_glass_enabled
            && self.backend.settings.desktop_refraction_enabled;
        Some((rect, self.window_visible, desktop_enabled))
    }

    fn on_backdrop_status(&mut self, status: BackdropStatus) {
        self.backdrop_status = status;
    }
}
