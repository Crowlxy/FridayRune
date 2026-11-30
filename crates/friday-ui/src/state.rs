//! Complete interactive UI state for Friday (`FridayUiState`), connecting Rune's view/input
//! pipeline to `friday-core` services and `friday-glass`'s `GlassStateProvider`.
//!
//! Keyboard routing lives in `crate::keys`; this file owns data and the operations views call.

use std::collections::HashMap;

use friday_core::calculator::{CalcCard, ColorCard, try_evaluate_calc, try_parse_color};
use friday_core::mock::MockBackend;
use friday_core::models::{
    ActionEntry, ClipboardEntry, ClipboardTypeFilter, ConfirmDialog, FileTypeFilter,
    FridayWindowKind, HudNotice, IconHint, ItemId, PaletteMode, PreviewContent, PreviewData,
    SearchItem, SearchPage, SearchStatus, SnippetEntry, TaskEntry, TileSize,
};
use friday_core::navigation::is_compact_collapsed;
use friday_core::services::{
    ActionResult, ActionService, PreviewService, SearchService, WorkspaceService,
};
use friday_core::settings::ThemeMode;
use friday_glass::backdrop::{BackdropStatus, ScreenRect};
use friday_glass::compositor::GlassStateProvider;
use friday_glass::params::GlassRenderConfig;
use rune::{KeyEvent, TextEdit, Tx};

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

impl SettingsCategory {
    /// Catalog order (sidebar order).
    pub const ALL: [Self; 21] = [
        Self::General,
        Self::Permissions,
        Self::Applications,
        Self::WindowsSettings,
        Self::SystemActions,
        Self::Commands,
        Self::Quicklinks,
        Self::Fallbacks,
        Self::TileLauncher,
        Self::Clipboard,
        Self::Snippets,
        Self::FileSearch,
        Self::WindowManagement,
        Self::Navigation,
        Self::Notes,
        Self::Calculator,
        Self::Ai,
        Self::Extensions,
        Self::SharedDefinitions,
        Self::Backup,
        Self::About,
    ];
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
    pub filter_menu_selected: usize,
    pub folder_drilldown: Option<String>,
    pub quick_look_open: bool,
    pub show_completed_tasks: bool,

    // Inline Quicklink/Snippet arguments
    pub active_args: Vec<(String, TextEdit)>,
    pub active_arg_choices: Vec<Vec<String>>,
    pub focused_arg: Option<usize>,
    pub args_attempted: bool,
    /// Fallback edit target so `on_edit` closures never index out of range during a rebuild.
    pub scratch_edit: TextEdit,

    // Popover Action Menu (Ctrl+K)
    pub popover_open: bool,
    pub popover_filter: TextEdit,
    pub popover_selected: usize,
    pub popover_actions: Vec<ActionEntry>,

    // Left menu (2-line launcher menu)
    pub left_menu_open: bool,
    pub left_menu_selected: usize,

    // Modal confirmation dialog & HUD
    pub confirm_dialog: Option<ConfirmDialog>,
    pub hud: Option<HudNotice>,

    // Settings window state
    pub settings_tab: SettingsCategory,
    pub settings_search: TextEdit,
    pub settings_history: Vec<SettingsCategory>,
    pub settings_history_pos: usize,
    pub recording_hotkey: bool,
    /// Row title highlighted after choosing a row search result (Friday's one-shot pulse).
    pub settings_pulse: Option<&'static str>,
    /// Mock-backed settings rows (Phase 3+ wiring) keyed by catalog id.
    pub mock_toggles: HashMap<&'static str, bool>,
    pub mock_choices: HashMap<&'static str, usize>,

    // Notes window state
    pub active_note_idx: usize,
    pub note_editor: TextEdit,
    pub note_find_open: bool,
    pub note_find_query: TextEdit,
    pub note_toolbar_open: bool,
    pub note_switcher_open: bool,
    pub note_dirty: bool,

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

fn empty_preview() -> PreviewData {
    PreviewData {
        title: String::new(),
        content: PreviewContent::None,
        info: Vec::new(),
    }
}

impl FridayUiState {
    pub fn new() -> Self {
        let backend = MockBackend::new();
        let mut query = TextEdit::new("");
        query.focused = true;
        let initial_note_body = backend
            .notes
            .first()
            .map(|n| n.body.clone())
            .unwrap_or_default();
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
            filter_menu_selected: 0,
            folder_drilldown: None,
            quick_look_open: false,
            show_completed_tasks: true,
            active_args: Vec::new(),
            active_arg_choices: Vec::new(),
            focused_arg: None,
            args_attempted: false,
            scratch_edit: TextEdit::new(""),
            popover_open: false,
            popover_filter: TextEdit::new(""),
            popover_selected: 0,
            popover_actions: Vec::new(),
            left_menu_open: false,
            left_menu_selected: 0,
            confirm_dialog: None,
            hud: None,
            settings_tab: SettingsCategory::General,
            settings_search: TextEdit::new(""),
            settings_history: vec![SettingsCategory::General],
            settings_history_pos: 0,
            recording_hotkey: false,
            settings_pulse: None,
            mock_toggles: HashMap::new(),
            mock_choices: HashMap::new(),
            active_note_idx: 0,
            note_editor: TextEdit::new(initial_note_body),
            note_find_open: false,
            note_find_query: TextEdit::new(""),
            note_toolbar_open: false,
            note_switcher_open: false,
            note_dirty: false,
            active_tile_tab: 0,
            selected_tile_slot: 0,
            tile_pinned: false,
            tile_hovered_slot: None,
            tile_search_open: false,
            tile_search: TextEdit::new(""),
            switcher_selected: 0,
            search_page: SearchPage {
                generation: 0,
                status: SearchStatus::Ready,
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
            preview: empty_preview(),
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
                self.query.is_composing(),
                self.manually_expanded,
            )
    }

    /// Interface size multiplier (`InterfaceSize::scale`) applied to the palette only (DESIGN §6).
    pub fn interface_scale(&self) -> f32 {
        self.backend.settings.interface_size.scale()
    }

    pub fn selectable_count(&self) -> usize {
        match self.mode {
            PaletteMode::Launcher => {
                let extra =
                    usize::from(self.calc_card.is_some()) + usize::from(self.color_card.is_some());
                extra + self.search_page.items.len() + self.search_page.fallbacks.len()
            }
            PaletteMode::FileSearch => self.search_page.items.len(),
            PaletteMode::Clipboard => self.clipboard_items.len(),
            PaletteMode::Snippets => self.snippet_items.len(),
            PaletteMode::Tasks => self.task_items.len(),
            PaletteMode::Ai => 0,
        }
    }

    fn launcher_offset(&self) -> usize {
        usize::from(self.calc_card.is_some()) + usize::from(self.color_card.is_some())
    }

    pub fn selected_item_id(&self) -> Option<ItemId> {
        match self.mode {
            PaletteMode::Launcher => {
                if self.calc_card.is_some() && self.selected == 0 {
                    return Some(ItemId::from("calc:current"));
                }
                if self.color_card.is_some()
                    && self.selected == usize::from(self.calc_card.is_some())
                {
                    return Some(ItemId::from("color:current"));
                }
                self.selected_search_item().map(|i| i.id.clone())
            }
            PaletteMode::FileSearch => self
                .search_page
                .items
                .get(self.selected)
                .map(|i| i.id.clone()),
            PaletteMode::Clipboard => self
                .clipboard_items
                .get(self.selected)
                .map(|c| c.id.clone()),
            PaletteMode::Snippets => self.snippet_items.get(self.selected).map(|s| s.id.clone()),
            PaletteMode::Tasks => self.task_items.get(self.selected).map(|t| t.id.clone()),
            PaletteMode::Ai => None,
        }
    }

    pub fn selected_search_item(&self) -> Option<&SearchItem> {
        match self.mode {
            PaletteMode::Launcher => {
                let offset = self.launcher_offset();
                if self.selected < offset {
                    return None;
                }
                let idx = self.selected - offset;
                let n = self.search_page.items.len();
                if idx < n {
                    self.search_page.items.get(idx)
                } else {
                    self.search_page.fallbacks.get(idx - n)
                }
            }
            PaletteMode::FileSearch => self.search_page.items.get(self.selected),
            _ => None,
        }
    }

    /// Title + icon shown in the Ctrl+K popover header and Quick Look caption.
    pub fn selected_title(&self) -> Option<(String, IconHint)> {
        match self.mode {
            PaletteMode::Launcher => {
                if self.calc_card.is_some() && self.selected == 0 {
                    return Some((
                        "計算".to_owned(),
                        IconHint::Glyph {
                            codepoint: '\u{E233}',
                            tone: Some(friday_core::models::TileTone::Ink),
                        },
                    ));
                }
                if let Some(c) = &self.color_card
                    && self.selected == usize::from(self.calc_card.is_some())
                {
                    let [r, g, b, a] = c.rgba;
                    return Some((
                        c.hex.clone(),
                        IconHint::ColorSwatch(u32::from_be_bytes([r, g, b, a])),
                    ));
                }
                self.selected_search_item()
                    .map(|i| (i.title.clone(), i.icon.clone()))
            }
            PaletteMode::FileSearch => self
                .selected_search_item()
                .map(|i| (i.title.clone(), i.icon.clone())),
            PaletteMode::Clipboard => self
                .clipboard_items
                .get(self.selected)
                .map(|c| (c.title.clone(), clipboard_icon(c))),
            PaletteMode::Snippets => self.snippet_items.get(self.selected).map(|s| {
                (
                    s.name.clone(),
                    IconHint::Glyph {
                        codepoint: '\u{F2F0}',
                        tone: None,
                    },
                )
            }),
            PaletteMode::Tasks => self.task_items.get(self.selected).map(|t| {
                (
                    t.text.clone(),
                    IconHint::Glyph {
                        codepoint: '\u{F28D}',
                        tone: None,
                    },
                )
            }),
            PaletteMode::Ai => None,
        }
    }

    pub fn primary_action_label(&self) -> Option<String> {
        match self.mode {
            PaletteMode::Launcher => {
                if self.search_page.status == SearchStatus::EmptyGettingStarted {
                    return None;
                }
                if self.calc_card.is_some() && self.selected == 0 {
                    return Some("答えをコピー".to_owned());
                }
                if self.color_card.is_some()
                    && self.selected == usize::from(self.calc_card.is_some())
                {
                    return Some("HEX をコピー".to_owned());
                }
                self.selected_search_item()
                    .map(|i| i.primary_action_label.clone())
            }
            PaletteMode::FileSearch => self
                .selected_search_item()
                .map(|i| i.primary_action_label.clone()),
            PaletteMode::Clipboard => {
                (!self.clipboard_items.is_empty()).then(|| "エクスプローラー に貼り付け".to_owned())
            }
            PaletteMode::Snippets => {
                (!self.snippet_items.is_empty()).then(|| "エクスプローラー に貼り付け".to_owned())
            }
            PaletteMode::Tasks => {
                (!self.task_items.is_empty()).then(|| "完了を切り替え".to_owned())
            }
            PaletteMode::Ai => Some(
                if self.query.text.trim().is_empty() {
                    "答えをコピー"
                } else {
                    "送信"
                }
                .to_owned(),
            ),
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
                // Pinned first, then date groups in mock order (`ピン留め` section leads, DESIGN §6).
                self.clipboard_items.sort_by_key(|c| !c.pinned);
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
            self.preview = empty_preview();
            return;
        };
        let content_q = self.query.text.strip_prefix("content:").map(str::trim);
        self.preview = match self.mode {
            PaletteMode::FileSearch => self.backend.preview_file(&id, content_q),
            PaletteMode::Clipboard => self.backend.preview_clipboard(&id),
            PaletteMode::Snippets => self.backend.preview_snippet(&id),
            _ => empty_preview(),
        };
    }

    /// Moves the list selection and keeps preview + inline arguments in sync.
    pub fn select(&mut self, idx: usize) {
        self.selected = idx;
        self.refresh_preview();
        self.sync_inline_arguments();
    }

    pub fn sync_inline_arguments(&mut self) {
        let specs = match self.mode {
            PaletteMode::Launcher | PaletteMode::FileSearch => self
                .selected_search_item()
                .map(|i| i.arguments.clone())
                .unwrap_or_default(),
            PaletteMode::Snippets => self
                .snippet_items
                .get(self.selected)
                .map(|s| s.arguments.clone())
                .unwrap_or_default(),
            _ => Vec::new(),
        };
        if specs.is_empty() {
            self.active_args.clear();
            self.active_arg_choices.clear();
            self.focused_arg = None;
            self.args_attempted = false;
            return;
        }
        let same = self.active_args.len() == specs.len()
            && self
                .active_args
                .iter()
                .zip(&specs)
                .all(|((p, _), spec)| p == &spec.name);
        if !same {
            self.active_args = specs
                .iter()
                .map(|a| (a.name.clone(), TextEdit::new("")))
                .collect();
            self.active_arg_choices = specs.iter().map(|a| a.choices.clone()).collect();
            self.focused_arg = None;
            self.args_attempted = false;
        }
    }

    pub fn push_mode(&mut self, mode: PaletteMode) {
        self.mode = mode;
        self.query.clear();
        self.selected = 0;
        self.close_transients();
        self.folder_drilldown = None;
        self.refresh_results();
    }

    /// Closes every palette overlay (popover, menus, Quick Look) without touching the dialog.
    pub fn close_transients(&mut self) {
        self.popover_open = false;
        self.left_menu_open = false;
        self.filter_menu_open = false;
        self.quick_look_open = false;
    }

    pub fn open_window(&mut self, window: FridayWindowKind) {
        self.active_window = window;
        self.popover_open = false;
        self.left_menu_open = false;
        self.filter_menu_open = false;
        self.recording_hotkey = false;
        if window == FridayWindowKind::Notes
            && let Some(doc) = self.backend.notes.get(self.active_note_idx)
        {
            self.note_editor = TextEdit::new(doc.body.clone());
            self.note_dirty = false;
        }
    }

    pub fn open_popover(&mut self) {
        if self.is_compact() {
            return;
        }
        let Some(id) = self.selected_item_id() else {
            return;
        };
        self.popover_actions = self.backend.actions_for(self.mode, &id);
        self.popover_filter.clear();
        self.popover_selected = 0;
        self.popover_open = true;
        self.left_menu_open = false;
        self.filter_menu_open = false;
    }

    /// Popover actions after the `アクションを検索…` filter (subsequence match, order kept — ADR-0094).
    pub fn filtered_popover_actions(&self) -> Vec<ActionEntry> {
        let q = crate::settings_view::catalog::normalize(&self.popover_filter.text);
        let terms: Vec<&str> = q.split_whitespace().collect();
        self.popover_actions
            .iter()
            .filter(|a| {
                let label = crate::settings_view::catalog::normalize(&a.label);
                terms.iter().all(|t| is_subsequence(t, &label))
            })
            .cloned()
            .collect()
    }

    pub fn toggle_left_menu(&mut self) {
        self.left_menu_open = !self.left_menu_open;
        self.left_menu_selected = 0;
        if self.left_menu_open {
            self.popover_open = false;
            self.filter_menu_open = false;
        }
    }

    pub fn toggle_filter_menu(&mut self) {
        if !matches!(self.mode, PaletteMode::FileSearch | PaletteMode::Clipboard) {
            return;
        }
        self.filter_menu_open = !self.filter_menu_open;
        if self.filter_menu_open {
            self.popover_open = false;
            self.left_menu_open = false;
            self.filter_menu_selected = match self.mode {
                PaletteMode::FileSearch => FileTypeFilter::ALL
                    .iter()
                    .position(|f| *f == self.file_filter)
                    .unwrap_or(0),
                _ => ClipboardTypeFilter::ALL
                    .iter()
                    .position(|f| *f == self.clipboard_filter)
                    .unwrap_or(0),
            };
        }
    }

    pub fn filter_option_count(&self) -> usize {
        match self.mode {
            PaletteMode::FileSearch => FileTypeFilter::ALL.len(),
            PaletteMode::Clipboard => ClipboardTypeFilter::ALL.len(),
            _ => 0,
        }
    }

    pub fn apply_filter_index(&mut self, idx: usize) {
        match self.mode {
            PaletteMode::FileSearch => {
                if let Some(f) = FileTypeFilter::ALL.get(idx) {
                    self.file_filter = *f;
                }
            }
            PaletteMode::Clipboard => {
                if let Some(f) = ClipboardTypeFilter::ALL.get(idx) {
                    self.clipboard_filter = *f;
                }
            }
            _ => {}
        }
        self.filter_menu_open = false;
        self.selected = 0;
        self.refresh_results();
    }

    /// Enters a folder from File Search (`Tab` on a folder row or a folder preview child).
    pub fn enter_folder(&mut self, name: &str) {
        self.folder_drilldown = Some(name.to_owned());
        self.query.clear();
        self.selected = 0;
        self.refresh_results();
    }

    pub fn leave_folder(&mut self) {
        self.folder_drilldown = None;
        self.selected = 0;
        self.refresh_results();
    }

    pub fn toggle_task_at(&mut self, idx: usize) {
        if let Some(task) = self.task_items.get(idx) {
            let id = task.id.clone();
            let done = self.backend.toggle_task_completed(&id);
            self.selected = idx;
            self.refresh_results();
            self.hud = Some(HudNotice {
                message: if done {
                    "タスクを完了にしました"
                } else {
                    "タスクを未完了に戻しました"
                }
                .into(),
                is_error: false,
            });
        }
    }

    pub fn toggle_show_completed(&mut self) {
        self.show_completed_tasks = !self.show_completed_tasks;
        self.refresh_results();
        self.hud = Some(HudNotice {
            message: if self.show_completed_tasks {
                "完了したタスクを表示しています"
            } else {
                "完了したタスクを隠しました"
            }
            .into(),
            is_error: false,
        });
    }

    pub fn toggle_theme(&mut self) {
        let st = &mut self.backend.settings;
        st.theme = match st.theme {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light | ThemeMode::System => ThemeMode::Dark,
        };
    }

    pub fn toggle_window_mode(&mut self) {
        use friday_core::settings::WindowMode;
        let st = &mut self.backend.settings;
        st.window_mode = match st.window_mode {
            WindowMode::Expanded => WindowMode::Compact,
            WindowMode::Compact => WindowMode::Expanded,
        };
        self.manually_expanded = false;
    }

    pub fn paste_clipboard_index(&mut self, idx: usize) {
        if let Some(id) = self.clipboard_items.get(idx).map(|c| c.id.clone()) {
            self.selected = idx;
            self.run_action("paste", &id, false);
        }
    }

    pub fn activate_selected(&mut self) {
        if self.mode == PaletteMode::Ai {
            let prompt = self.query.text.trim().to_owned();
            if !prompt.is_empty() {
                self.backend.ask_ai(&prompt);
                self.query.clear();
            } else {
                self.hud = Some(HudNotice {
                    message: "答えをコピーしました（モック）".into(),
                    is_error: false,
                });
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
        if self.mode == PaletteMode::Tasks {
            self.toggle_task_at(self.selected);
            return;
        }
        if !self.active_args.is_empty() {
            let missing = self
                .active_args
                .iter()
                .any(|(_, e)| e.text.trim().is_empty());
            if missing {
                self.args_attempted = true;
                self.focused_arg = self
                    .active_args
                    .iter()
                    .position(|(_, e)| e.text.trim().is_empty());
                self.hud = Some(HudNotice {
                    message: "引数を入力してください".into(),
                    is_error: true,
                });
                return;
            }
            let values: Vec<String> = self
                .active_args
                .iter()
                .map(|(_, e)| e.text.trim().to_owned())
                .collect();
            let title = self.selected_title().map(|(t, _)| t).unwrap_or_default();
            self.hud = Some(HudNotice {
                message: format!("{title}: {}（モック）", values.join(" / ")),
                is_error: false,
            });
            for (_, e) in &mut self.active_args {
                e.clear();
            }
            self.focused_arg = None;
            self.args_attempted = false;
            return;
        }
        if let Some(item) = self.selected_search_item().cloned() {
            if let Some(target_mode) = item.opens_mode {
                let carry = self.query.text.clone();
                self.push_mode(target_mode);
                if target_mode == PaletteMode::Ai && item.id.0 == "fb:ai" {
                    self.backend.ask_ai(&carry);
                }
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
                self.hud = Some(HudNotice {
                    message: notice,
                    is_error: false,
                });
                self.refresh_results();
            }
            ActionResult::NeedsConfirmation {
                title,
                message,
                confirm_label,
                destructive,
            } => {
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
                self.hud = Some(HudNotice {
                    message,
                    is_error: true,
                });
            }
        }
    }

    // ── Settings ───────────────────────────────────────────────────────────────

    pub fn navigate_settings(&mut self, tab: SettingsCategory) {
        self.recording_hotkey = false;
        if self.settings_tab == tab {
            return;
        }
        self.settings_pulse = None;
        self.settings_history
            .truncate(self.settings_history_pos + 1);
        self.settings_history.push(tab);
        self.settings_history_pos = self.settings_history.len() - 1;
        self.settings_tab = tab;
    }

    pub fn settings_back(&mut self) {
        if self.settings_history_pos > 0 {
            self.settings_history_pos -= 1;
            self.settings_tab = self.settings_history[self.settings_history_pos];
            self.settings_pulse = None;
        }
    }

    pub fn settings_forward(&mut self) {
        if self.settings_history_pos + 1 < self.settings_history.len() {
            self.settings_history_pos += 1;
            self.settings_tab = self.settings_history[self.settings_history_pos];
            self.settings_pulse = None;
        }
    }

    pub fn mock_toggle(&self, id: &'static str, default: bool) -> bool {
        self.mock_toggles.get(id).copied().unwrap_or(default)
    }

    pub fn mock_choice(&self, id: &'static str, default: usize) -> usize {
        self.mock_choices.get(id).copied().unwrap_or(default)
    }

    /// Steps a Liquid Glass parameter (`0..=100`) by `delta`, clamped.
    pub fn step_glass(&mut self, which: GlassParam, delta: f32) {
        let st = &mut self.backend.settings;
        let v = match which {
            GlassParam::Density => &mut st.glass_density,
            GlassParam::Refraction => &mut st.glass_refraction,
            GlassParam::Dispersion => &mut st.glass_dispersion,
        };
        *v = (*v + delta).clamp(0.0, 100.0);
    }

    // ── Notes ─────────────────────────────────────────────────────────────────

    pub fn switch_note(&mut self, idx: usize) {
        self.commit_note();
        if let Some(doc) = self.backend.notes.get(idx) {
            self.active_note_idx = idx;
            self.note_editor = TextEdit::new(doc.body.clone());
            self.note_dirty = false;
        }
        self.note_switcher_open = false;
    }

    pub fn commit_note(&mut self) {
        if let Some(doc) = self.backend.notes.get_mut(self.active_note_idx)
            && doc.body != self.note_editor.text
        {
            doc.body = self.note_editor.text.clone();
            doc.updated_label = "たった今".into();
        }
        self.note_dirty = false;
    }

    pub fn new_note(&mut self) {
        self.commit_note();
        let n = self.backend.notes.len() + 1;
        self.backend.notes.push(friday_core::models::NoteDocument {
            id: format!("note:new-{n}"),
            title: format!("新しいメモ {n}"),
            body: String::new(),
            updated_label: "たった今".into(),
        });
        self.switch_note(self.backend.notes.len() - 1);
    }

    /// Inserts a Markdown snippet from the formatting bar at the caret.
    pub fn insert_markdown(&mut self, snippet: &str) {
        let at_line_start = self.note_editor.range().0 == 0
            || self.note_editor.text[..self.note_editor.range().0].ends_with('\n');
        if snippet.ends_with(' ') && !at_line_start {
            self.note_editor.insert("\n");
        }
        self.note_editor.insert(snippet);
        self.note_dirty = true;
    }

    pub fn note_find_matches(&self) -> usize {
        let q = self.note_find_query.text.trim();
        if q.is_empty() {
            return 0;
        }
        self.note_editor.text.matches(q).count()
    }

    // ── Tiles ─────────────────────────────────────────────────────────────────

    pub fn current_tile_tab(&self) -> Option<&friday_core::models::TileTab> {
        self.backend.tile_tabs.get(
            self.active_tile_tab
                .min(self.backend.tile_tabs.len().saturating_sub(1)),
        )
    }

    pub fn set_tile_size(&mut self, size: TileSize) {
        let idx = self.active_tile_tab;
        if let Some(tab) = self.backend.tile_tabs.get_mut(idx) {
            tab.size = size;
        }
    }

    pub fn add_tile_tab(&mut self) {
        let n = self.backend.tile_tabs.len() + 1;
        self.backend.tile_tabs.push(friday_core::models::TileTab {
            id: format!("tab:new-{n}"),
            name: format!("タブ {n}"),
            columns: 5,
            rows: 3,
            size: TileSize::Standard,
            slots: vec![None; 15],
        });
        self.active_tile_tab = self.backend.tile_tabs.len() - 1;
        self.selected_tile_slot = 0;
    }

    pub fn close_tile_tab(&mut self, idx: usize) {
        if self.backend.tile_tabs.len() <= 1 || idx >= self.backend.tile_tabs.len() {
            self.hud = Some(HudNotice {
                message: "最後のタブは閉じられません".into(),
                is_error: true,
            });
            return;
        }
        self.backend.tile_tabs.remove(idx);
        if self.active_tile_tab >= self.backend.tile_tabs.len() || self.active_tile_tab > idx {
            self.active_tile_tab = self.active_tile_tab.saturating_sub(1);
        }
        self.selected_tile_slot = 0;
    }

    pub fn select_tile_tab(&mut self, idx: usize) {
        self.active_tile_tab = idx;
        self.selected_tile_slot = 0;
        self.tile_hovered_slot = None;
    }

    pub fn activate_tile(&mut self, idx: usize) {
        self.selected_tile_slot = idx;
        let name = self
            .current_tile_tab()
            .and_then(|t| t.slots.get(idx).cloned().flatten())
            .map(|s| s.name);
        self.hud = Some(HudNotice {
            message: match name {
                Some(n) => format!("{n} を開きました（モック）"),
                None => "空きマス: ファイル・フォルダを登録（モック）".into(),
            },
            is_error: false,
        });
    }

    /// Delegates to the keyboard router (kept here so `friday-app` keeps calling the same method).
    pub fn handle_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        crate::keys::handle_key(self, ev, tx)
    }
}

/// Liquid Glass slider parameters in Settings › 一般.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GlassParam {
    Density,
    Refraction,
    Dispersion,
}

pub fn clipboard_icon(c: &ClipboardEntry) -> IconHint {
    match c.color_rgba {
        Some([r, g, b, a]) => IconHint::ColorSwatch(u32::from_be_bytes([r, g, b, a])),
        None => match c.kind {
            ClipboardTypeFilter::Image => IconHint::ImageThumb,
            ClipboardTypeFilter::Link => IconHint::Glyph {
                codepoint: '\u{F4E5}',
                tone: None,
            },
            ClipboardTypeFilter::File => IconHint::Glyph {
                codepoint: '\u{F379}',
                tone: None,
            },
            _ => IconHint::Glyph {
                codepoint: '\u{F7E5}',
                tone: None,
            },
        },
    }
}

fn is_subsequence(needle: &str, hay: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}

impl GlassStateProvider for FridayUiState {
    fn glass_config(
        &self,
        system_dark: bool,
        now: f64,
        pointer_px: Option<[f32; 2]>,
    ) -> GlassRenderConfig {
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
