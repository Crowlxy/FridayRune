//! Complete interactive UI state for Friday (`FridayUiState`), connecting Rune's view/input
//! pipeline to `friday-core` services.
//!
//! Keyboard routing lives in `crate::keys`; this file owns data and the operations views call.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

use friday_core::calculator::{
    CalcCard, ColorCard, continuation_query, try_evaluate_calc, try_parse_color,
};
use friday_core::mock::MockBackend;
use friday_core::models::{
    ActionEntry, AiProviderSummary, AiTurnStatus, BackupCategory, BackupOpened,
    BackupPreviewSection, BackupResultLine, ClipboardEntry, ClipboardTypeFilter, ConfirmDialog,
    FileTypeFilter, FridayWindowKind, HudNotice, IconBitmap, IconHint, ItemId, ItemKind,
    PaletteMode, PreviewContent, PreviewData, SearchItem, SearchPage, SearchStatus, SnippetEntry,
    TaskEntry, TileSize,
};
use friday_core::navigation::{PaletteNavigation, is_compact_collapsed};
use friday_core::palette::{
    AiAsk, ai_ask_title, ai_provider_name, clipboard_landing_index, is_browser_ai_provider,
    parse_ai_query,
};
use friday_core::services::{ActionResult, FridayBackend};
use friday_core::settings::{ClipboardAction, ClipboardChord, SurfaceMaterial, ThemeMode};
use friday_core::template::{quicklink_arguments, quicklink_try_fill};
use rune::{KeyEvent, TextEdit, Tx};

use crate::motion::DampedSpring;
use crate::palette::rows::{LauncherRowDesc, build_launcher_rows};
use crate::tokens::dim;

mod ai_actions;
mod notes;

pub use ai_actions::AiActionState;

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

/// Calculator card Ctrl+K actions (UI-local: they act on the card, not on a backend item).
pub const CALC_COPY: &str = "calc:copy";
pub const CALC_CONTINUE: &str = "calc:continue";
pub const CALC_COPY_UNIT: &str = "calc:copy-unit";
pub const CALC_COPY_EXPRESSION: &str = "calc:copy-expression";
/// Color card Ctrl+K actions: `color:copy:<index into ColorCard::offered_conversions>`.
pub const COLOR_COPY_PREFIX: &str = "color:copy:";
/// UI-local confirm-dialog action: clear every unpinned clipboard entry (Ctrl+Shift+Delete).
pub const CLIPBOARD_CLEAR_ALL: &str = "clipboard:clear-all";
/// Confirmed AI browser hand-off (`@gemini` / `@chatgpt-web` / `@copilot-web`).
pub const AI_BROWSER_OPEN: &str = "ai:browser-open";

/// Most unique OS icons kept as live `rune::Pixels` handles (each one owns an atlas slot).
pub const ICON_CACHE_CAPACITY: usize = 192;
/// Icons kept after `release_idle_caches` while every window is hidden.
pub const IDLE_ICON_CACHE_CAPACITY: usize = 64;
/// Decoded preview images (File Search / Clipboard) kept as textures: the selected one and a few
/// neighbours, since each can be megabytes.
pub const PREVIEW_IMAGE_CACHE_CAPACITY: usize = 4;
/// Live window thumbnails kept while the Window Switcher is open (dropped when it closes).
pub const THUMBNAIL_CACHE_CAPACITY: usize = 24;

/// Bounded LRU map from `IconBitmap::id` to the `rune::Pixels` handle that shows it.
///
/// Every row sharing an icon (all `.rs` files, all folders) gets the same `Pixels`, so Rune
/// uploads each unique icon once and reuses its atlas slot across rows and frames. A hit never
/// calls `Pixels::set` again: that would bump the image generation, re-upload, and wake the
/// window every frame.
pub struct IconTextureCache {
    entries: HashMap<u64, (rune::Pixels, u64)>,
    tick: u64,
    capacity: usize,
}

impl Default for IconTextureCache {
    fn default() -> Self {
        Self::with_capacity(ICON_CACHE_CAPACITY)
    }
}

impl IconTextureCache {
    /// An empty cache holding at most `capacity` textures (least recently used evicted first).
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: HashMap::new(),
            tick: 0,
            capacity: capacity.max(1),
        }
    }

    /// Drops the least recently used entries until at most `keep` remain.
    pub fn trim_to(&mut self, keep: usize) {
        if self.entries.len() > keep {
            let mut by_use: Vec<(u64, u64)> = self
                .entries
                .iter()
                .map(|(id, (_, used))| (*used, *id))
                .collect();
            by_use.sort_unstable_by(|a, b| b.cmp(a));
            for (_, id) in by_use.into_iter().skip(keep) {
                self.entries.remove(&id);
            }
        }
        self.entries.shrink_to_fit();
    }

    /// Drops every texture.
    pub fn clear(&mut self) {
        self.entries.clear();
        self.entries.shrink_to_fit();
    }
    /// The cached handle for `bitmap`, uploading it on a miss (evicting the least recently used
    /// entry past [`ICON_CACHE_CAPACITY`]). `None` for an empty or malformed bitmap.
    pub fn pixels_for(&mut self, bitmap: &IconBitmap) -> Option<rune::Pixels> {
        self.tick += 1;
        if let Some((px, used)) = self.entries.get_mut(&bitmap.id) {
            *used = self.tick;
            return Some(px.clone());
        }
        let expected = (bitmap.width as usize)
            .checked_mul(bitmap.height as usize)
            .and_then(|n| n.checked_mul(4));
        if bitmap.width == 0 || bitmap.height == 0 || expected != Some(bitmap.rgba.len()) {
            return None;
        }
        if self.entries.len() >= self.capacity
            && let Some(oldest) = self
                .entries
                .iter()
                .min_by_key(|(_, (_, used))| *used)
                .map(|(id, _)| *id)
        {
            self.entries.remove(&oldest);
        }
        let px = rune::Pixels::new();
        px.set(bitmap.width, bitmap.height, bitmap.rgba.to_vec());
        self.entries.insert(bitmap.id, (px.clone(), self.tick));
        Some(px)
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn contains(&self, id: u64) -> bool {
        self.entries.contains_key(&id)
    }

    /// `(bitmap id, Pixels signature)` of every entry, sorted: a changed generation means the
    /// image was set again (re-uploaded).
    #[cfg(test)]
    pub(crate) fn signatures(&self) -> Vec<(u64, (u64, u64))> {
        let mut out: Vec<_> = self
            .entries
            .iter()
            .map(|(id, (px, _))| (*id, px.signature()))
            .collect();
        out.sort_unstable();
        out
    }
}

/// Complete UI state driven by Rune `App<FridayUiState>`.
pub struct FridayUiState {
    pub backend: Box<dyn FridayBackend>,
    /// Rune's OS preference from the last view, shared with the window's animation polls.
    pub(crate) system_reduced_motion: Cell<bool>,
    pub active_window: FridayWindowKind,
    pub mode: PaletteMode,
    /// True Palette navigation stack matching `Friday.Core.Palette.PaletteNavigation`.
    pub nav: PaletteNavigation,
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
    /// Full path of the folder File Search is drilled into (`None` at the top level).
    pub folder_drilldown: Option<String>,
    /// Levels left behind by each drill-in (outermost first): Esc / Backspace climbs one level
    /// at a time and restores that level's folder, query text and selected row.
    pub folder_stack: Vec<FolderStackEntry>,
    /// File Search was entered straight from a Launcher folder row (→ / Tab): leaving its
    /// outermost folder returns to the Launcher rather than to top-level File Search.
    pub folder_from_launcher: bool,
    /// Launcher query text and selected row saved by a Launcher folder drill-in, restored when
    /// the user climbs back out (← / Shift+Tab / Esc / empty Backspace).
    pub launcher_return_state: Option<(String, usize)>,
    pub quick_look_open: bool,
    pub show_completed_tasks: bool,

    // Inline Quicklink/Snippet arguments
    inline_argument_item: Option<ItemId>,
    pub active_args: Vec<(String, TextEdit)>,
    pub active_arg_choices: Vec<Vec<String>>,
    /// Choice picked from the list of argument `.0` (C# `ArgumentFields.OpensChoicesOnEdit`): the
    /// list stays closed while the field still holds that value.
    pub arg_choice_committed: Option<(usize, String)>,
    pub focused_arg: Option<usize>,
    pub args_attempted: bool,
    /// Element key to focus after the current handler (an argument field flagged on Enter).
    pub pending_focus: Option<String>,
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
    /// AI Actions on the AI screen (C# `MainWindow.AiActions`, audit H10).
    pub ai_action: Option<AiActionState>,
    /// The AI Actions hotkey is reading the selection (C# `_readingAction`).
    pub ai_action_reading: bool,
    pub hud: Option<HudNotice>,
    /// Monotonic counter bumped whenever `hud` is updated, used to reset the 2.4s auto-dismiss timer.
    pub hud_generation: u64,
    pub hud_seen_generation: u64,
    pub hud_shown_at: Option<f64>,

    // Settings window state
    pub settings_tab: SettingsCategory,
    pub settings_search: TextEdit,
    pub window_gap_input: TextEdit,
    pub window_cycle_menu_open: bool,
    pub settings_history: Vec<SettingsCategory>,
    pub settings_history_pos: usize,
    pub recording_hotkey: bool,
    /// Which feature's shortcut the recorder writes while `recording_hotkey` is on.
    pub hotkey_target: HotkeyTarget,
    /// Modifiers held right now while recording (live `Ctrl` / `Alt` / `Shift` keycap preview).
    pub hotkey_held_mods: rune::Mods,
    /// Acrylic slider being dragged (its thumb draws in the active state).
    pub acrylic_dragging: Option<AcrylicParam>,
    /// Row title highlighted after choosing a row search result (Friday's one-shot pulse).
    pub settings_pulse: Option<&'static str>,
    /// Mock-backed settings rows (Phase 3+ wiring) keyed by catalog id.
    pub mock_toggles: HashMap<&'static str, bool>,
    pub mock_choices: HashMap<&'static str, usize>,
    /// Settings › ファイル検索: inline 「フォルダを追加…」 path row and its text.
    pub folder_input_open: bool,
    pub folder_input: TextEdit,
    /// Settings › Quicklinks / Commands / スニペット inline 「〜を追加…」 form (`None` = closed).
    pub settings_form: Option<SettingsFormKind>,
    pending_settings_editor: Option<SettingsEditor>,
    /// The definition the open form edits (`None`: the form adds a new one).
    pub settings_form_edit: Option<ItemId>,
    pub snippet_form_show_confirmation: bool,
    /// Field drafts of `settings_form` (meaning per kind, see [`SettingsFormKind::fields`]).
    pub settings_form_fields: [TextEdit; 3],
    /// Settings › クリップボード 「除外」 add field (`KeePass.exe` or a title pattern).
    pub clip_exclusion_input: TextEdit,
    /// Settings › 共有定義: path field for 「追加」.
    pub shared_file_input: TextEdit,
    /// Settings › 共有定義 「参照…」: the app shell opens the `.json` picker on a worker thread.
    pub shared_file_pick_requested: bool,
    /// Settings › アプリ: filter over names and aliases (C# `ApplicationFilter`).
    pub app_filter: TextEdit,
    /// Settings › アプリ: the app whose aliases are being edited in `app_alias_input`.
    pub app_alias_id: Option<String>,
    /// Filtered Settings › アプリ rows between frames.
    pub(crate) app_list_cache: RefCell<crate::settings_view::controls::AppListCache>,
    pub app_alias_input: TextEdit,
    /// Settings › バックアップ: categories ticked for 「書き出す…」 (C# `ExportChecks`).
    pub backup_export: Vec<BackupCategory>,
    /// The app shows the 「保存」 (`Some(true)`) or 「開く」 (`Some(false)`) dialog on its next poll.
    pub backup_pick_requested: Option<bool>,
    /// Backup file chosen for import (`None` = nothing open).
    pub backup_opened: Option<BackupOpened>,
    /// Categories of `backup_opened` ticked for import.
    pub backup_import: Vec<BackupCategory>,
    /// What importing `backup_import` would do.
    pub backup_preview: Vec<BackupPreviewSection>,
    /// Lines of the last import (C# `ResultLines`).
    pub backup_result: Vec<BackupResultLine>,
    /// Snippets switched off in Settings this session (see [`Self::settings_snippets`]).
    pub snippets_disabled_here: Vec<SnippetEntry>,

    // Notes window state
    pub active_note_idx: usize,
    pub note_editor: TextEdit,
    pub note_find_open: bool,
    pub note_find_query: TextEdit,
    pub note_toolbar_open: bool,
    pub note_switcher_open: bool,
    pub note_dirty: bool,
    note_active_id: Option<String>,
    note_original: String,
    note_stamp: Option<friday_core::notes::NoteStamp>,
    note_save_due: Option<f64>,
    pub note_switcher_query: TextEdit,
    pub note_switcher_rows: Vec<usize>,
    pub note_switcher_selected: usize,
    pub note_switcher_hovered: Option<usize>,
    note_search_due: Option<f64>,
    /// Text length after the last edit the Notes state saw (detects a single typed space).
    note_seen_len: usize,
    /// Derived per-note data (UTF-16 length, line formatting, markdown spans) for the view.
    pub(crate) note_view_cache: RefCell<notes::NoteViewCache>,
    pub note_rename: Option<(String, TextEdit)>,
    pub note_trash: Option<String>,
    note_find_anchor: usize,
    pub note_heading_open: bool,
    pub note_heading_selected: usize,
    pub note_window_width: f32,
    pub note_window_height: f32,
    note_notice_due: Option<f64>,
    note_empty_since: Option<f64>,
    pub note_empty_eyes: u8,
    pub note_open_action: Option<NoteOpenAction>,
    pub notes_inbox_edit: TextEdit,
    /// Settings › AI 「実行ファイル」/「接続先」 fields by provider id (C# `AiProviderLocation`).
    pub ai_location_edits: HashMap<String, TextEdit>,
    /// Last `ai_models_revision` painted (a finished model list read repaints Settings › AI).
    ai_models_seen: u64,
    pub notes_folder_pick_requested: bool,
    pub notes_folder_pending: Option<String>,

    // Tile launcher state
    pub active_tile_tab: usize,
    pub selected_tile_slot: usize,
    /// The selected slot shows its ring: only after keyboard navigation, like WinUI's keyboard
    /// focus visual (C# `Focus(FocusState.Keyboard)` in `OnKeyDown` / `JumpTo`); a pointer press
    /// or opening the window (`FocusFirstTile`, Programmatic) hides it.
    pub tile_keyboard_focus: bool,
    pub tile_pinned: bool,
    /// Pin presses since the window opened: keys the pin's one-shot `Pinned` / `Unpinned`
    /// storyboard (C# `UpdatePinButton(animate: true)` only runs from `Pin_Click`).
    pub tile_pin_anim: u32,
    /// Pointer over the pin (C# `HoverScale` 1.15).
    pub tile_pin_hovered: bool,
    pub tile_hovered_slot: Option<usize>,
    pub tile_search_open: bool,
    pub tile_search: TextEdit,
    /// Highlighted Ctrl+F result and the query it was chosen for: a new query starts back at the
    /// first hit (C# `UpdateSearch` sets `SelectedIndex = 0`).
    pub tile_search_selected: (usize, String),
    /// Inline add / edit form for one tile slot (`None` while closed).
    pub tile_editor: Option<TileEditor>,
    /// A tile being dragged with the mouse (C# `_dragSource`); `None` outside a drag.
    pub tile_drag: Option<TileDrag>,
    /// The 「別のタブへ移動」 submenu of the tile menu is open (C# `MenuFlyoutSubItem`).
    pub tile_context_sub: bool,
    /// Tab being renamed in place and its draft name.
    pub tile_tab_rename: Option<(usize, TextEdit)>,
    /// Titlebar ⋯ overflow menu (登録 / マスの数と大きさ / タブ / 設定).
    pub tile_menu_open: bool,
    /// In-window glass dialog over the grid (grid size, move, destructive confirmations).
    pub tile_dialog: Option<TileDialog>,
    /// 「マスの数と大きさ」 draft (columns, rows, size) until 適用.
    pub tile_grid_draft: Option<(usize, usize, TileSize)>,
    /// Inline validation message of the open tile dialog (red, the dialog stays open).
    pub tile_dialog_error: Option<String>,
    /// Right-click menu on a tile: its slot and anchor in window points.
    pub tile_context: Option<(usize, [f32; 2])>,
    /// An empty slot's register menu also offers 「URL・パスを入力…」 (right-click and ⋯; a plain
    /// click offers only the two pickers — C# `ShowRegisterChoices(includeText)`).
    pub tile_context_text: bool,
    /// OS picker requested or showing for the Tile Launcher (C# `_picking`): the window stays up
    /// and ignores further picks until it answers.
    pub tile_pick: Option<TilePick>,
    /// Right-click menu on a tab (ADR-0198): its index and anchor in window points.
    pub tile_tab_context: Option<(usize, [f32; 2])>,
    /// The tab list's viewport and its content as last laid out, `[x, y, w, h]` in window points
    /// (C# `Pages` ScrollViewer: `HorizontalOffset` / `ExtentWidth`). Their difference is the scroll
    /// offset; the `<` / `>` buttons follow it ([`Self::tile_tab_scroll`]).
    pub tile_tab_view: [f32; 4],
    pub tile_tab_content: [f32; 4],
    /// The chosen tab is brought into view on the next poll (C# `SettleTabScroll`).
    pub tile_tab_reveal: bool,
    /// Tab under the pointer: shows its ✕ and hides the separators next to it.
    pub tile_hovered_tab: Option<usize>,
    /// The tile grid is taller than its viewport (a grid bigger than the screen), so the wheel
    /// over it scrolls instead of switching tabs (C# `TileScroll.ScrollableHeight > 0.5`).
    pub tile_grid_overflow: bool,
    /// Pending point-precise wheel travel (trackpads) toward the next tab step.
    pub tile_wheel_accum: f32,

    // Window switcher state
    pub switcher_selected: usize,
    pub switcher: crate::windows_view::SwitcherSession,

    // Cached current query results
    pub search_page: SearchPage,
    pub calc_card: Option<CalcCard>,
    pub color_card: Option<ColorCard>,
    pub ai_ask: Option<AiAsk>,
    pub clipboard_items: Vec<ClipboardEntry>,
    pub snippet_items: Vec<SnippetEntry>,
    pub task_items: Vec<TaskEntry>,
    pub preview: PreviewData,
    /// Item `preview` was just built for; the next `select` of that same item skips rebuilding it.
    preview_synced: Option<ItemId>,

    // Native window state reported by `friday-app`
    pub window_visible: bool,
    pub ctrl_held: bool,
    /// Set when the user requests dismissing the launcher (Esc at root or after launch).
    pub hide_requested: bool,
    /// Set when the user chooses 「Friday を終了」 from the app menu.
    pub exit_requested: bool,
    /// Settings › 情報 「アンインストール…」 confirmation is open (C# `Uninstall_Click` dialog).
    pub uninstall_open: bool,
    /// 「設定とデータも削除する」 in that confirmation.
    pub uninstall_remove_data: bool,
    /// Set after a successful Alt+Enter 「開いたまま貼り付け」: the host must not hide the palette when
    /// focus briefly moves to the paste target, and brings the palette back to the front
    /// (C# `MainWindow.Clipboard.PasteInPlaceAsync` / `_pastingInPlace`).
    pub paste_in_place_requested: bool,

    // Compact (64px) ↔ Expanded (475px) palette spring, stepped by `step_animations`.
    pub expansion_spring: DampedSpring,
    /// Frame clock of the previous animated step (`None` while nothing is moving).
    pub last_frame_time: Option<f64>,
    /// `false` until the first `step_animations`: un-stepped (headless `--scene`, unit-test)
    /// views render the target height directly.
    pub has_animated_frame: bool,
    /// Palette height the view drew last, so the first live step springs from what is on screen.
    pub last_drawn_height: Cell<Option<f32>>,
    /// Window the spring last stepped for: a window switch lands the height at once.
    pub spring_window: FridayWindowKind,

    // Real OS icons (ADR-0023)
    /// Unique icon bitmaps shown as `rune::Pixels`, keyed by `IconBitmap::id`.
    pub icon_cache: RefCell<IconTextureCache>,
    /// Primary display scale read once (`rune::primary_display_scale` re-queries monitors).
    pub icon_scale: Cell<Option<f32>>,
    /// Bumped when the backend reports newly extracted icons (a version for any `rune::memo`
    /// subtree that shows them; plain rows, `virtual_rows` included, rebuild on the repaint).
    pub icon_epoch: u64,

    // Virtualized lists
    /// Flat Launcher row descriptors for the current results, rebuilt only when the result
    /// fingerprint ([`LauncherRowsKey`]) changes, never per keypress or scroll frame.
    pub launcher_rows_cache: RefCell<Option<(LauncherRowsKey, Rc<[LauncherRowDesc]>)>>,

    /// Decoded File Search / Clipboard preview images (`PreviewContent::Image`) as textures.
    pub preview_image_cache: RefCell<IconTextureCache>,
    /// Live Window Switcher thumbnails, dropped when the Switcher closes or Friday idles.
    pub thumbnail_cache: RefCell<IconTextureCache>,
    /// Set once `release_idle_caches` ran for the current hidden period.
    pub idle_caches_released: bool,
    needs_refresh_on_show: bool,
    backend_update_pending: bool,
}

/// What the Launcher's flat rows depend on: results generation, item / fallback counts,
/// calculator / color / AI-ask presence and the search status.
pub type LauncherRowsKey = (u64, usize, usize, bool, bool, bool, u8);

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
        Self::with_backend(Box::new(MockBackend::new()))
    }

    /// Creates UI state backed by any `FridayBackend` (e.g. `RealBackend` in live desktop mode).
    pub fn with_backend(backend: Box<dyn FridayBackend>) -> Self {
        let mut s = Self::with_backend_inner(backend);
        s.refresh_results();
        s
    }

    /// Creates state initialized directly for an independent secondary native window (Settings,
    /// Notes, Tile Launcher, Window Switcher) without running an unnecessary initial Launcher search.
    pub fn for_window(backend: Box<dyn FridayBackend>, window: FridayWindowKind) -> Self {
        let mut s = Self::with_backend_inner(backend);
        s.open_window(window);
        if window == FridayWindowKind::Palette {
            s.refresh_results();
        }
        s
    }

    fn with_backend_inner(backend: Box<dyn FridayBackend>) -> Self {
        let window_gap_input = TextEdit::new(backend.settings().window_gap.to_string());
        let mut query = TextEdit::new("");
        query.focused = true;
        let notes_inbox_edit = TextEdit::new(backend.settings().notes_task_inbox.clone());
        Self {
            backend,
            system_reduced_motion: Cell::new(false),
            active_window: FridayWindowKind::Palette,
            mode: PaletteMode::Launcher,
            nav: PaletteNavigation::new(),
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
            folder_stack: Vec::new(),
            folder_from_launcher: false,
            launcher_return_state: None,
            quick_look_open: false,
            show_completed_tasks: false,
            inline_argument_item: None,
            active_args: Vec::new(),
            active_arg_choices: Vec::new(),
            arg_choice_committed: None,
            focused_arg: None,
            args_attempted: false,
            pending_focus: None,
            scratch_edit: TextEdit::new(""),
            popover_open: false,
            popover_filter: TextEdit::new(""),
            popover_selected: 0,
            popover_actions: Vec::new(),
            left_menu_open: false,
            left_menu_selected: 0,
            confirm_dialog: None,
            ai_action: None,
            ai_action_reading: false,
            hud: None,
            hud_generation: 0,
            hud_seen_generation: 0,
            hud_shown_at: None,
            settings_tab: SettingsCategory::General,
            settings_search: TextEdit::new(""),
            window_gap_input,
            window_cycle_menu_open: false,
            settings_history: vec![SettingsCategory::General],
            settings_history_pos: 0,
            recording_hotkey: false,
            hotkey_target: HotkeyTarget::Palette,
            hotkey_held_mods: rune::Mods::default(),
            acrylic_dragging: None,
            settings_pulse: None,
            mock_toggles: HashMap::new(),
            mock_choices: HashMap::new(),
            folder_input_open: false,
            folder_input: TextEdit::new(""),
            settings_form: None,
            pending_settings_editor: None,
            settings_form_edit: None,
            snippet_form_show_confirmation: false,
            settings_form_fields: [TextEdit::new(""), TextEdit::new(""), TextEdit::new("")],
            backup_export: BackupCategory::ALL
                .into_iter()
                .filter(|c| c.included_by_default())
                .collect(),
            backup_pick_requested: None,
            clip_exclusion_input: TextEdit::new(""),
            app_filter: TextEdit::new(""),
            shared_file_input: TextEdit::new(""),
            shared_file_pick_requested: false,
            app_alias_id: None,
            app_list_cache: RefCell::default(),
            app_alias_input: TextEdit::new(""),
            backup_opened: None,
            backup_import: Vec::new(),
            backup_preview: Vec::new(),
            backup_result: Vec::new(),
            snippets_disabled_here: Vec::new(),
            active_note_idx: 0,
            note_editor: TextEdit::new(""),
            note_find_open: false,
            note_find_query: TextEdit::new(""),
            note_toolbar_open: false,
            note_switcher_open: false,
            note_dirty: false,
            note_active_id: None,
            note_original: String::new(),
            note_stamp: None,
            note_save_due: None,
            note_switcher_query: TextEdit::new(""),
            note_switcher_rows: Vec::new(),
            note_switcher_selected: 0,
            note_switcher_hovered: None,
            note_search_due: None,
            note_seen_len: 0,
            note_view_cache: RefCell::default(),
            note_rename: None,
            note_trash: None,
            note_find_anchor: 0,
            note_heading_open: false,
            note_heading_selected: 0,
            note_window_width: dim::NOTES_WIDTH,
            note_window_height: dim::NOTES_HEIGHT,
            note_notice_due: None,
            note_empty_since: None,
            note_empty_eyes: 0,
            note_open_action: None,
            notes_inbox_edit,
            ai_location_edits: HashMap::new(),
            ai_models_seen: 0,
            notes_folder_pick_requested: false,
            notes_folder_pending: None,
            active_tile_tab: 0,
            selected_tile_slot: 0,
            tile_keyboard_focus: false,
            tile_pinned: false,
            tile_pin_anim: 0,
            tile_pin_hovered: false,
            tile_hovered_slot: None,
            tile_search_open: false,
            tile_search: TextEdit::new(""),
            tile_search_selected: (0, String::new()),
            tile_editor: None,
            tile_drag: None,
            tile_grid_draft: None,
            tile_context_sub: false,
            tile_tab_rename: None,
            tile_menu_open: false,
            tile_dialog: None,
            tile_dialog_error: None,
            tile_context: None,
            tile_context_text: true,
            tile_pick: None,
            tile_tab_view: [0.0; 4],
            tile_tab_content: [0.0; 4],
            tile_tab_reveal: false,
            tile_tab_context: None,
            tile_hovered_tab: None,
            tile_grid_overflow: false,
            tile_wheel_accum: 0.0,
            switcher_selected: 0,
            switcher: Default::default(),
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
            ai_ask: None,
            clipboard_items: Vec::new(),
            snippet_items: Vec::new(),
            task_items: Vec::new(),
            preview: empty_preview(),
            preview_synced: None,
            window_visible: true,
            ctrl_held: false,
            hide_requested: false,
            exit_requested: false,
            uninstall_open: false,
            uninstall_remove_data: false,
            paste_in_place_requested: false,
            expansion_spring: DampedSpring::palette_expansion(dim::PANEL_HEIGHT),
            last_frame_time: None,
            has_animated_frame: false,
            last_drawn_height: Cell::new(None),
            spring_window: FridayWindowKind::Palette,
            icon_cache: RefCell::new(IconTextureCache::default()),
            icon_scale: Cell::new(None),
            icon_epoch: 0,
            launcher_rows_cache: RefCell::new(None),
            preview_image_cache: RefCell::new(IconTextureCache::with_capacity(
                PREVIEW_IMAGE_CACHE_CAPACITY,
            )),
            thumbnail_cache: RefCell::new(IconTextureCache::with_capacity(
                THUMBNAIL_CACHE_CAPACITY,
            )),
            idle_caches_released: false,
            needs_refresh_on_show: false,
            backend_update_pending: false,
        }
    }

    /// Polls background backend updates (index load completion, clipboard changes) and refreshes UI.
    pub fn poll_backend(&mut self) -> bool {
        if !self.window_visible && (!self.idle_caches_released || !self.needs_refresh_on_show) {
            self.release_idle_caches();
        }
        let background = self.backend.poll_background();
        let preview = self.backend.poll_preview_ready();
        let update = self.backend.poll_update();
        self.backend_update_pending |= update;
        let ai_models = self.backend.ai_models_revision();
        let models_changed = ai_models != self.ai_models_seen;
        self.ai_models_seen = ai_models;
        let textures = self.backend.poll_icons_ready() | self.backend.poll_thumbnails_ready();
        if !self.window_visible {
            self.needs_refresh_on_show |= background || preview;
            return false;
        }
        self.needs_refresh_on_show |= background;
        let refreshed = self.restore_visible_caches();
        // An async preview alone never re-runs a search.
        if preview && !refreshed && self.active_window == FridayWindowKind::Palette {
            self.refresh_preview();
        }
        if textures {
            self.icon_epoch = self.icon_epoch.wrapping_add(1);
        }
        refreshed || preview || update || models_changed || textures
    }

    pub fn take_backend_update(&mut self) -> bool {
        std::mem::take(&mut self.backend_update_pending)
    }

    /// Restores dropped data before the first visible frame.
    pub fn restore_visible_caches(&mut self) -> bool {
        self.idle_caches_released = false;
        if !std::mem::take(&mut self.needs_refresh_on_show) {
            return false;
        }
        match self.active_window {
            FridayWindowKind::Palette => self.refresh_results(),
            FridayWindowKind::Notes => self.sync_note_buffer(),
            _ => {}
        }
        true
    }

    /// Frees transient textures while every Friday window is hidden: preview images and window
    /// thumbnails are dropped, the icon cache keeps only its 64 most recent icons, and the
    /// backend shrinks its own caches.
    pub fn release_idle_caches(&mut self) {
        if self.idle_caches_released && self.needs_refresh_on_show {
            return;
        }
        self.idle_caches_released = true;
        self.needs_refresh_on_show = true;
        self.preview_image_cache.borrow_mut().clear();
        self.thumbnail_cache.borrow_mut().clear();
        self.icon_cache
            .borrow_mut()
            .trim_to(IDLE_ICON_CACHE_CAPACITY);
        self.launcher_rows_cache.borrow_mut().take();
        self.preview = empty_preview();
        self.preview_synced = None;
        self.search_page.items = Vec::new();
        self.search_page.fallbacks = Vec::new();
        self.search_page.status_notice = None;
        self.search_page.total_count = 0;
        self.clipboard_items = Vec::new();
        self.snippet_items = Vec::new();
        self.task_items = Vec::new();
        self.popover_open = false;
        self.popover_actions = Vec::new();
        if self.backup_opened.is_some() {
            self.close_backup();
        }
        self.backup_preview = Vec::new();
        self.backup_result = Vec::new();
        self.backend.release_idle_caches();
    }

    /// Texture for a decoded preview image (`None` for an empty or malformed bitmap).
    pub fn preview_image_pixels(&self, bitmap: &IconBitmap) -> Option<rune::Pixels> {
        self.preview_image_cache.borrow_mut().pixels_for(bitmap)
    }

    /// Live thumbnail of switcher window `window_id` (≤ 320×200), or `None` while it is being
    /// captured (or when the backend has none).
    pub fn window_thumbnail_pixels(&self, window_id: &str) -> Option<(rune::Pixels, u32, u32)> {
        let bitmap = self.backend.resolve_window_thumbnail(window_id, 320, 200)?;
        let px = self.thumbnail_cache.borrow_mut().pixels_for(&bitmap)?;
        Some((px, bitmap.width, bitmap.height))
    }

    /// Device pixels per point used to size OS icon requests (clamped to 1–3×).
    pub fn icon_scale(&self) -> f32 {
        if let Some(area) = self.switcher.work_area {
            return area.dpi as f32 / 96.0;
        }
        if let Some(scale) = self.icon_scale.get() {
            return scale;
        }
        let scale = rune::primary_display_scale()
            .filter(|s| s.is_finite() && *s > 0.0)
            .unwrap_or(1.0)
            .clamp(1.0, 3.0);
        self.icon_scale.set(Some(scale));
        scale
    }

    /// The real OS icon for `target_path` drawn at `size_pt` points, or `None` while it is
    /// still being extracted (or when the item keeps its vector glyph).
    pub fn resolve_icon_pixels(
        &self,
        kind: ItemKind,
        target_path: &str,
        size_pt: f32,
    ) -> Option<rune::Pixels> {
        let target_px = (size_pt * self.icon_scale()).round().clamp(16.0, 128.0) as u32;
        let bitmap = self.backend.resolve_icon(kind, target_path, target_px)?;
        self.icon_cache.borrow_mut().pixels_for(&bitmap)
    }

    /// The thumbnail of image clip `id` drawn at `size_pt` points, or `None` while it is still
    /// being decoded (or when the clip has no readable image).
    pub fn clipboard_thumb_pixels(&self, id: &ItemId, size_pt: f32) -> Option<rune::Pixels> {
        let target_px = (size_pt * self.icon_scale()).round().clamp(16.0, 128.0) as u32;
        let bitmap = self.backend.resolve_clipboard_thumbnail(id, target_px)?;
        self.icon_cache.borrow_mut().pixels_for(&bitmap)
    }

    /// Kind and path of the selected Launcher / File Search item (for its real OS icon);
    /// `None` on the calculator / color cards and in other modes.
    pub fn selected_icon_target(&self) -> Option<(ItemKind, &str)> {
        match self.mode {
            PaletteMode::Launcher | PaletteMode::FileSearch => self
                .selected_search_item()
                .map(|i| (i.kind, i.target_path.as_str())),
            _ => None,
        }
    }

    /// Returns and clears any pending hide request (triggered by Esc at root or item launch).
    pub fn take_hide_request(&mut self) -> bool {
        let hide = std::mem::take(&mut self.hide_requested);
        if hide {
            // The host hides every window on this request: free transient textures now rather
            // than on the next hidden poll.
            self.release_idle_caches();
        }
        hide
    }

    /// Persists settings changes through the active backend. A failed save (I/O error, corrupt
    /// `settings.json` protection) shows an error HUD instead of silently losing the edit.
    /// Returns whether the save succeeded.
    pub fn notify_settings_changed(&mut self) -> bool {
        match self.backend.notify_settings_changed() {
            Ok(()) => true,
            Err(err) => {
                self.set_hud(format!("設定を保存できませんでした: {err}"), true);
                false
            }
        }
    }

    /// Returns and clears any pending exit request (「Friday を終了」 in the left app menu).
    pub fn take_exit_request(&mut self) -> bool {
        std::mem::take(&mut self.exit_requested)
    }

    /// Returns and clears a pending 「開いたまま貼り付け」 (Alt+Enter) handoff for the host.
    pub fn take_paste_in_place_request(&mut self) -> bool {
        std::mem::take(&mut self.paste_in_place_requested)
    }

    /// Opens the Settings window directly on `tab`.
    pub fn open_settings_tab(&mut self, tab: SettingsCategory) {
        self.navigate_settings(tab);
        self.open_window(FridayWindowKind::Settings);
    }

    /// `tiles.json` could not be read: the Tile Launcher shows what it has but edits nothing
    /// (C# `TileWindow._readOnly`; every change, drag, drop and register entry is a no-op).
    #[must_use]
    pub fn tiles_read_only(&self) -> bool {
        self.backend.tiles_read_only()
    }

    /// Shows a transient HUD toast (`is_error` tints it as an error). Auto-dismisses after 2.4s.
    pub fn set_hud(&mut self, message: impl Into<String>, is_error: bool) {
        self.hud = Some(HudNotice {
            message: message.into(),
            is_error,
        });
        self.hud_generation = self.hud_generation.wrapping_add(1);
        self.hud_shown_at = None;
    }

    /// Clears the current HUD toast and resets its auto-dismiss timer.
    pub fn clear_hud(&mut self) {
        self.hud = None;
        self.hud_shown_at = None;
    }

    /// Whether the AI screen currently has at least one completed/stopped non-empty answer.
    pub fn has_ai_answer(&self) -> bool {
        self.backend.ai_turns().iter().any(|t| {
            matches!(t.status, AiTurnStatus::Done | AiTurnStatus::Stopped)
                && !t.answer_markdown.trim().is_empty()
        })
    }

    pub fn set_query(&mut self, value: &str) {
        let focused = self.query.focused;
        self.query = TextEdit::new(value);
        self.query.focused = focused;
    }

    /// `content:` typed in the Launcher (C# `MainWindow.IsContentSearch`): the Launcher stays the
    /// current screen but lists and previews files like File Search.
    pub fn is_content_search(&self) -> bool {
        self.mode == PaletteMode::Launcher
            && friday_core::file_search::content_query(&self.query.text).is_some()
    }

    /// The screen shows the file list + right preview split (C# `HasFilePreview`): File Search,
    /// or a Launcher `content:` search.
    pub fn has_file_preview(&self) -> bool {
        self.mode == PaletteMode::FileSearch || self.is_content_search()
    }

    pub fn is_compact(&self) -> bool {
        self.active_window == FridayWindowKind::Palette
            && self.nav.is_root()
            && is_compact_collapsed(
                self.backend.settings().window_mode,
                self.mode,
                self.query.text.trim().is_empty(),
                self.query.is_composing(),
                self.manually_expanded,
            )
    }

    pub(crate) fn reduced_motion(&self) -> bool {
        self.system_reduced_motion.get() || self.backend.settings().reduced_motion
    }

    /// Height the palette is heading to: 64 when collapsed to the Compact bar, 475 otherwise.
    pub fn target_palette_height(&self) -> f32 {
        if self.is_compact() {
            dim::PANEL_COMPACT_HEIGHT
        } else {
            dim::PANEL_HEIGHT
        }
    }

    /// Spring position of the palette height (may overshoot slightly past either end).
    /// Before the first animated frame it is simply the target, so static scenes render settled.
    pub fn current_palette_height(&self) -> f32 {
        if self.has_animated_frame {
            self.expansion_spring.value
        } else {
            self.target_palette_height()
        }
    }

    /// Lands the palette height at its target with no animation. C# `ShowPalette` runs
    /// `UpdateShape()` before `AppWindow.Show()`, and `ResizeToPanel(animate: … && IsVisible)`
    /// never animates a hidden window, so a shape change made while hidden (Pop to Root, a
    /// screen hotkey) is already in place on the first shown frame.
    pub fn land_palette_shape(&mut self) {
        let target = self.target_palette_height();
        self.expansion_spring.snap_to(target);
        self.last_frame_time = None;
        self.last_drawn_height.set(Some(target));
        self.has_animated_frame = true;
    }

    /// Advances the expansion spring to frame time `now` (seconds). Returns `true` while it moves.
    ///
    /// The first call seeds the spring from what the view last drew (or the target). A change of
    /// target after a quiet period restarts the frame clock so idle time is never integrated.
    /// Reduce Motion lands the height at once, and so does a collapse to the Compact bar: C#
    /// `UpdateShape` animates only the expansion (`ResizeToPanel(animate: !collapsed && …)`).
    pub fn step_expansion(&mut self, now: f64) -> bool {
        let target = self.target_palette_height();
        if !self.has_animated_frame {
            self.has_animated_frame = true;
            let start = self.last_drawn_height.get().unwrap_or(target);
            self.expansion_spring.snap_to(start);
        }
        // Only the palette animates its height; leaving it or coming back (Settings, Notes, Tiles,
        // Switcher) lands at once while the native window resizes.
        let switched = self.spring_window != self.active_window;
        self.spring_window = self.active_window;
        if self.reduced_motion()
            || switched
            || self.active_window != FridayWindowKind::Palette
            || !self.window_visible
            || target <= dim::PANEL_COMPACT_HEIGHT
        {
            let moved = self.expansion_spring.value != target;
            self.expansion_spring.snap_to(target);
            self.last_frame_time = None;
            return moved;
        }
        if self.expansion_spring.target != target {
            if self.expansion_spring.is_settled() {
                // Starting from rest: count time from this frame, not from the last motion.
                self.last_frame_time = Some(now);
            }
            self.expansion_spring.retarget_palette(target);
        }
        if self.expansion_spring.is_settled() {
            self.last_frame_time = None;
            return false;
        }
        let dt = self
            .last_frame_time
            .map_or(0.0, |last| (now - last).clamp(0.0, 0.05)) as f32;
        self.last_frame_time = Some(now);
        let moving = self.expansion_spring.step(dt);
        if !moving {
            self.last_frame_time = None;
        }
        // A step that landed this frame still changed the drawn height.
        true
    }

    /// Per-frame animation hook called from the app's `poll`. Keeps asking for the next frame
    /// while the palette spring moves or a HUD toast is counting down (2.4 s, ADR-0192), then stops.
    pub fn step_animations(&mut self, now: f64, tx: &mut Tx) -> bool {
        const HUD_DURATION_SEC: f64 = 2.4;
        let mut changed = false;

        if self.hud.is_some() {
            let started = match self.hud_shown_at {
                Some(t) if self.hud_seen_generation == self.hud_generation => t,
                _ => {
                    self.hud_shown_at = Some(now);
                    self.hud_seen_generation = self.hud_generation;
                    now
                }
            };
            let elapsed = (now - started).max(0.0);
            if elapsed >= HUD_DURATION_SEC {
                self.hud = None;
                self.hud_shown_at = None;
                changed = true;
            } else {
                let remaining = (HUD_DURATION_SEC - elapsed).max(0.05);
                tx.wake_after(std::time::Duration::from_secs_f64(remaining));
            }
        } else {
            self.hud_shown_at = None;
        }

        let at_rest = self.has_animated_frame
            && self.expansion_spring.is_settled()
            && self.expansion_spring.target == self.target_palette_height();
        if !at_rest {
            if self.step_expansion(now) {
                changed = true;
            }
            if !self.expansion_spring.is_settled() {
                tx.wake_after(std::time::Duration::ZERO);
            }
        }
        changed
    }

    /// Native OS window size for the active window & palette spring state.
    ///
    /// While the palette spring is in flight, the native window temporarily adds
    /// `SPRING_OVERSHOOT_HEADROOM` (24px transparent canvas below the panel) so the spring can
    /// overshoot past 475px at 120fps with zero Win32 per-frame resize jank, then trims back to
    /// exact 750×475 (or 750×64 in Compact mode) scaled by `interface_scale()` the instant it settles.
    pub fn desired_window_size(&self) -> (f32, f32) {
        match self.active_window {
            FridayWindowKind::Palette => {
                let in_flight = self.has_animated_frame
                    && (!self.expansion_spring.is_settled()
                        || self.expansion_spring.target != self.target_palette_height());
                let h = if in_flight {
                    if self.target_palette_height() > dim::PANEL_COMPACT_HEIGHT
                        || self.expansion_spring.value > dim::PANEL_HEIGHT
                    {
                        dim::PANEL_HEIGHT + dim::SPRING_OVERSHOOT_HEADROOM
                    } else {
                        dim::PANEL_HEIGHT
                    }
                } else {
                    self.target_palette_height()
                };
                let scale = self.interface_scale();
                ((dim::PANEL_WIDTH * scale).round(), (h * scale).round())
            }
            FridayWindowKind::Settings => (dim::SETTINGS_WIDTH, dim::SETTINGS_HEIGHT),
            FridayWindowKind::Notes => (dim::NOTES_WIDTH, dim::NOTES_HEIGHT),
            FridayWindowKind::TileLauncher => (dim::TILE_WINDOW_WIDTH, dim::TILE_WINDOW_HEIGHT),
            FridayWindowKind::WindowSwitcher => self.switcher_size(),
        }
    }

    /// Interface size multiplier (`InterfaceSize::scale`) applied to the palette only (DESIGN §6).
    pub fn interface_scale(&self) -> f32 {
        self.backend.settings().interface_size.scale()
    }

    pub fn selectable_count(&self) -> usize {
        match self.mode {
            PaletteMode::Launcher => {
                if self.ai_ask.is_some() {
                    return 1;
                }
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

    /// Key of the scroll viewport holding the active palette list (see `palette::rows` /
    /// `palette::split` / `palette::modes`), or `None` when the mode has no selectable list.
    pub fn list_viewport_key(&self) -> Option<&'static str> {
        if self.active_window != FridayWindowKind::Palette {
            return None;
        }
        match self.mode {
            PaletteMode::Launcher if self.is_content_search() => Some("split-left"),
            PaletteMode::Launcher => Some("launcher-list"),
            PaletteMode::FileSearch | PaletteMode::Clipboard | PaletteMode::Snippets => {
                Some("split-left")
            }
            PaletteMode::Tasks => Some("tasks-list"),
            PaletteMode::Ai => None,
        }
    }

    /// Viewport key and row key of the selected row, as the views key them, so keyboard
    /// navigation can scroll it into view. File Search rows are `virtual_rows` keyed `row-{item id}`.
    pub fn selected_row_key(&self) -> Option<(&'static str, String)> {
        let list = self.list_viewport_key()?;
        if self.selected >= self.selectable_count() {
            return None;
        }
        let i = self.selected;
        let row = match self.mode {
            PaletteMode::Launcher if self.is_content_search() => {
                format!("row-{}", self.selected_search_item()?.id.0)
            }
            PaletteMode::Launcher => {
                if self.ai_ask.is_some() && i == 0 {
                    "ai-ask-row".to_owned()
                } else if self.search_page.status == SearchStatus::EmptyGettingStarted {
                    return None;
                } else if self.calc_card.is_some() && i == 0 {
                    "calc-card".to_owned()
                } else if self.color_card.is_some() && i == usize::from(self.calc_card.is_some()) {
                    "color-card".to_owned()
                } else {
                    format!("item-{i}-{}", self.selected_search_item()?.id.0)
                }
            }
            PaletteMode::FileSearch => format!("row-{}", self.selected_search_item()?.id.0),
            PaletteMode::Clipboard => format!("split-row-{}", self.clipboard_items.get(i)?.id.0),
            PaletteMode::Snippets => format!("split-row-{}", self.snippet_items.get(i)?.id.0),
            PaletteMode::Tasks => format!("task-row-{i}"),
            PaletteMode::Ai => return None,
        };
        Some((list, row))
    }

    /// The Launcher's flat row descriptors (headers, cards, items, fallbacks) and the
    /// fingerprint they were built for (the `virtual_rows_version` of the list).
    pub fn launcher_row_descs(&self) -> (LauncherRowsKey, Rc<[LauncherRowDesc]>) {
        let key: LauncherRowsKey = (
            self.generation,
            self.search_page.items.len(),
            self.search_page.fallbacks.len(),
            self.calc_card.is_some(),
            self.color_card.is_some(),
            self.ai_ask.is_some(),
            self.search_page.status as u8,
        );
        if let Some((k, rows)) = self.launcher_rows_cache.borrow().as_ref()
            && *k == key
        {
            return (key, rows.clone());
        }
        let rows: Rc<[LauncherRowDesc]> = build_launcher_rows(self).into();
        *self.launcher_rows_cache.borrow_mut() = Some((key, rows.clone()));
        (key, rows)
    }

    fn launcher_offset(&self) -> usize {
        usize::from(self.calc_card.is_some()) + usize::from(self.color_card.is_some())
    }

    pub fn selected_item_id(&self) -> Option<ItemId> {
        match self.mode {
            PaletteMode::Launcher => {
                if self.ai_ask.is_some() && self.selected == 0 {
                    return Some(ItemId::from("ai:ask"));
                }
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
            PaletteMode::Ai => Some(ItemId::from("ai:pane")),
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
                if let Some(ask) = &self.ai_ask
                    && self.selected == 0
                {
                    return Some((
                        ai_ask_title(ask, &self.backend.settings().ai_default_provider),
                        IconHint::Glyph {
                            codepoint: '\u{EB34}',
                            tone: Some(friday_core::models::TileTone::Purple),
                        },
                    ));
                }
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
            PaletteMode::Ai => {
                let provider = self
                    .backend
                    .ai_turns()
                    .last()
                    .map(|t| t.provider.clone())
                    .filter(|p| !p.is_empty())
                    .unwrap_or_else(|| {
                        ai_provider_name(Some(self.backend.settings().ai_default_provider.as_str()))
                            .to_owned()
                    });
                Some((
                    provider,
                    IconHint::Glyph {
                        codepoint: '\u{EB34}',
                        tone: Some(friday_core::models::TileTone::Purple),
                    },
                ))
            }
        }
    }

    pub fn primary_action_label(&self) -> Option<String> {
        match self.mode {
            PaletteMode::Launcher => {
                if let Some(ask) = &self.ai_ask {
                    return Some(
                        if is_browser_ai_provider(ask.provider.as_deref()) {
                            "開く"
                        } else {
                            "送る"
                        }
                        .to_owned(),
                    );
                }
                if self.search_page.status == SearchStatus::EmptyGettingStarted {
                    return None;
                }
                if self.calc_card.is_some() && self.selected == 0 {
                    return Some("答えをコピー".to_owned());
                }
                if self.color_card.is_some()
                    && self.selected == usize::from(self.calc_card.is_some())
                {
                    return Some("色をコピー".to_owned());
                }
                self.selected_search_item()
                    .map(|i| i.primary_action_label.clone())
            }
            PaletteMode::FileSearch => self
                .selected_search_item()
                .map(|i| i.primary_action_label.clone()),
            PaletteMode::Clipboard => (!self.clipboard_items.is_empty()).then(|| {
                let has_plain = self
                    .clipboard_items
                    .get(self.selected)
                    .is_none_or(|c| c.kind != ClipboardTypeFilter::Image);
                match ClipboardAction::resolve(
                    self.backend.settings().clipboard_default_action,
                    ClipboardChord::Enter,
                    has_plain,
                ) {
                    Some(ClipboardAction::Copy) => "クリップボードにコピー".to_owned(),
                    Some(ClipboardAction::PastePlainText) => match self.backend.paste_target_name()
                    {
                        Some(app) if !app.trim().is_empty() => {
                            format!("{app} にプレーンテキストで貼り付け")
                        }
                        _ => "プレーンテキストで貼り付け".to_owned(),
                    },
                    _ => self.paste_action_label(),
                }
            }),
            PaletteMode::Snippets => {
                (!self.snippet_items.is_empty()).then(|| self.paste_action_label())
            }
            PaletteMode::Tasks => self.task_items.get(self.selected).map(|t| {
                if t.completed {
                    "未完了に戻す"
                } else {
                    "済みにする"
                }
                .to_owned()
            }),
            PaletteMode::Ai => {
                if self.ai_in_flight() {
                    None
                } else if !self.query.text.trim().is_empty() {
                    Some("追いの質問を送る".to_owned())
                } else if self.has_ai_answer() {
                    Some("答えをコピー".to_owned())
                } else {
                    None
                }
            }
        }
    }

    /// 「<app> に貼り付け」 for the app that was in front before Friday opened, else 「貼り付け」.
    /// Backend action for `chord` on clip `id` (C# `ClipboardActions.Resolve`); `None` when the
    /// key does nothing for that row (plain text of an image).
    pub fn clipboard_chord_action(
        &self,
        id: &ItemId,
        chord: ClipboardChord,
    ) -> Option<&'static str> {
        let has_plain = self
            .clipboard_items
            .iter()
            .find(|c| &c.id == id)
            .is_none_or(|c| c.kind != ClipboardTypeFilter::Image);
        ClipboardAction::resolve(
            self.backend.settings().clipboard_default_action,
            chord,
            has_plain,
        )
        .map(ClipboardAction::action_id)
    }

    pub fn paste_action_label(&self) -> String {
        match self.backend.paste_target_name() {
            Some(app) if !app.trim().is_empty() => format!("{app} に貼り付け"),
            _ => "貼り付け".to_owned(),
        }
    }

    pub fn refresh_results(&mut self) {
        self.needs_refresh_on_show = false;
        self.generation += 1;
        let q = self.query.text.clone();
        #[cfg(feature = "bench")]
        let searches_index = matches!(self.mode, PaletteMode::Launcher | PaletteMode::FileSearch);
        #[cfg(feature = "bench")]
        if searches_index {
            friday_core::bench::record(
                "search_begin",
                friday_core::bench::Detail::Input {
                    generation: self.generation,
                    query_length: q.chars().count(),
                },
            );
        }
        match self.mode {
            // `content:` with nothing after it reads no file (C# `QueryFilesAsync` returns no rows
            // and `ContentBlankMessage`, in File Search, a folder, or the Launcher).
            _ if self.has_file_preview()
                && friday_core::file_search::content_query(&q).is_some_and(str::is_empty) =>
            {
                self.calc_card = None;
                self.color_card = None;
                self.search_page = SearchPage {
                    generation: self.generation,
                    status: SearchStatus::EmptyNoResults,
                    items: Vec::new(),
                    fallbacks: Vec::new(),
                    total_count: 0,
                    status_notice: None,
                };
            }
            // `content:` typed in the Launcher reads file text through the File Search path
            // without leaving the Launcher (C# `IsContentSearch` → `QueryFilesAsync` with
            // `FileSearchFilter.All` and no folder scope): no cards, no fallbacks.
            PaletteMode::Launcher if self.is_content_search() => {
                self.ai_ask = None;
                self.calc_card = None;
                self.color_card = None;
                self.search_page =
                    self.backend
                        .search_files(self.generation, &q, FileTypeFilter::All, None);
            }
            PaletteMode::Launcher => {
                let ask = parse_ai_query(&q, self.backend.settings().ai_enabled);
                self.ai_ask = ask;
                if self.ai_ask.is_some() {
                    self.calc_card = None;
                    self.color_card = None;
                    self.search_page = SearchPage {
                        generation: self.generation,
                        status: SearchStatus::Ready,
                        items: Vec::new(),
                        fallbacks: Vec::new(),
                        total_count: 0,
                        status_notice: None,
                    };
                } else {
                    self.calc_card = try_evaluate_calc(
                        &q,
                        self.backend.settings().calculator_grouping,
                        self.backend.settings().calculator_units,
                    );
                    // C# `PaletteRows.Build`: the color card only when there is no calculator card.
                    self.color_card = if self.calc_card.is_some() {
                        None
                    } else {
                        try_parse_color(&q)
                    };
                    self.search_page = self.backend.search_launcher(
                        self.generation,
                        &q,
                        self.simulate_empty_getting_started,
                    );
                }
            }
            PaletteMode::FileSearch => {
                self.ai_ask = None;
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
                self.ai_ask = None;
                self.clipboard_items = self.backend.search_clipboard(&q, self.clipboard_filter);
                // Pinned first, then date groups in mock order (`ピン留め` section leads, DESIGN §6).
                self.clipboard_items.sort_by_key(|c| !c.pinned);
            }
            PaletteMode::Snippets => {
                self.ai_ask = None;
                self.snippet_items = self.backend.search_snippets(&q);
            }
            PaletteMode::Tasks => {
                self.ai_ask = None;
                self.task_items = self.backend.search_tasks(&q, self.show_completed_tasks);
            }
            PaletteMode::Ai => {
                self.ai_ask = None;
            }
        }
        #[cfg(feature = "bench")]
        if searches_index {
            friday_core::bench::record(
                "search_end",
                friday_core::bench::Detail::Search {
                    generation: self.generation,
                    hits: self.search_page.items.len(),
                },
            );
        }
        let max_idx = self.selectable_count().saturating_sub(1);
        if self.selected > max_idx {
            self.selected = 0;
        }
        self.refresh_preview();
        self.sync_inline_arguments();
        if self.mode == PaletteMode::Launcher && !self.is_content_search() {
            // Precompute the flat rows once per result set.
            self.launcher_row_descs();
        }
        #[cfg(feature = "bench")]
        if searches_index {
            friday_core::bench::record(
                "results_committed",
                friday_core::bench::Detail::Generation {
                    generation: self.generation,
                },
            );
        }
    }

    pub fn refresh_preview(&mut self) {
        let Some(id) = self.selected_item_id() else {
            self.preview = empty_preview();
            self.preview_synced = None;
            return;
        };
        // Same `content:` parse as the search (case-insensitive, leading blanks ignored).
        let content_q = friday_core::file_search::content_query(&self.query.text);
        self.preview = match self.mode {
            _ if self.has_file_preview() => self.backend.preview_file(&id, content_q),
            PaletteMode::Clipboard => self.backend.preview_clipboard(&id),
            PaletteMode::Snippets => self.backend.preview_snippet(&id),
            _ => empty_preview(),
        };
        self.preview_synced = Some(id);
    }

    /// Moves the list selection and keeps preview + inline arguments in sync.
    pub fn select(&mut self, idx: usize) {
        // `refresh_results` just built the preview of this very item: do not build it twice.
        let synced = self.preview_synced.take();
        self.selected = idx;
        if synced.is_none() || synced != self.selected_item_id() {
            self.refresh_preview();
        }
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
            self.inline_argument_item = None;
            self.active_args.clear();
            self.active_arg_choices.clear();
            self.arg_choice_committed = None;
            self.focused_arg = None;
            self.args_attempted = false;
            return;
        }
        let item = self.selected_item_id();
        let same = self.inline_argument_item == item
            && self.active_args.len() == specs.len()
            && self
                .active_args
                .iter()
                .zip(&specs)
                .all(|((p, _), spec)| p == &spec.name);
        if !same {
            self.inline_argument_item = item;
            self.active_args = specs
                .iter()
                .map(|a| (a.name.clone(), TextEdit::new(&a.initial_value)))
                .collect();
            self.active_arg_choices = specs.iter().map(|a| a.choices.clone()).collect();
            self.arg_choice_committed = None;
            self.focused_arg = None;
            self.args_attempted = false;
        }
    }

    /// Navigates to `mode`: when `push_current` is `true` and `mode != Launcher`, pushes the
    /// current screen (`mode`, `query`, `selected`) onto `self.nav`; otherwise prepares `mode` as
    /// the root of a fresh navigation stack (`PaletteNavigation.Navigate`).
    pub fn navigate_mode(&mut self, mode: PaletteMode, push_current: bool) {
        self.nav
            .update_current(self.query.text.clone(), self.selected);
        if push_current && mode != PaletteMode::Launcher {
            self.nav.push(mode);
        } else {
            self.nav.prepare(mode);
        }
        self.apply_mode_entry(mode);
    }

    pub fn push_mode(&mut self, mode: PaletteMode) {
        let should_push = mode != PaletteMode::Launcher && self.mode != mode;
        self.navigate_mode(mode, should_push);
    }

    /// C# `MainWindow.NavigateTo`: moves to `mode` with an empty query and reset type filters.
    /// While the palette is visible on another screen the current screen is pushed as the back
    /// target; when hidden (or already on `mode`) `mode` becomes the root (`PaletteNavigation.Navigate`).
    pub fn navigate_to(&mut self, mode: PaletteMode, palette_visible: bool) {
        self.file_filter = FileTypeFilter::All;
        self.clipboard_filter = ClipboardTypeFilter::All;
        let push = palette_visible && self.mode != mode;
        self.navigate_mode(mode, push);
    }

    /// Pops one screen from `self.nav`, restoring its `mode`, `query`, and `selected` row.
    pub fn pop_mode(&mut self) -> bool {
        let Some(frame) = self.nav.pop() else {
            return false;
        };
        if frame.mode != PaletteMode::Ai {
            self.ai_action = None;
        }
        self.mode = frame.mode;
        self.close_transients();
        self.focused_arg = None;
        self.folder_drilldown = None;
        self.folder_stack.clear();
        self.folder_from_launcher = false;
        self.launcher_return_state = None;
        self.restore_level(frame.query, frame.selection);
        true
    }

    fn apply_mode_entry(&mut self, mode: PaletteMode) {
        if mode != PaletteMode::Ai {
            self.ai_action = None;
        }
        self.mode = mode;
        self.query.clear();
        self.selected = 0;
        self.focused_arg = None;
        self.close_transients();
        self.folder_drilldown = None;
        self.folder_stack.clear();
        self.folder_from_launcher = false;
        self.launcher_return_state = None;
        if mode == PaletteMode::Tasks {
            self.show_completed_tasks = false;
        }
        self.refresh_results();
        if mode == PaletteMode::Clipboard {
            let landing = clipboard_landing_index(&self.clipboard_items, &self.query.text);
            if landing != self.selected {
                self.select(landing);
            }
        }
    }

    /// C# `ShowPalette` ends with `RunQueryAsync()` (keepSelection: false) on every show, also
    /// when the closed state is restored: recent items and the index may have changed, and the
    /// selection goes back to the top (the Clipboard landing row in Clipboard).
    pub fn requery_on_show(&mut self) {
        self.refresh_results();
        let top = if self.mode == PaletteMode::Clipboard {
            clipboard_landing_index(&self.clipboard_items, &self.query.text)
        } else {
            0
        };
        if top != self.selected {
            self.select(top);
        }
    }

    /// Shift+Esc: back to the Launcher root from any depth (mode, folder, arguments, overlays).
    pub fn return_to_root(&mut self) {
        self.focused_arg = None;
        self.nav.return_to_root();
        self.apply_mode_entry(PaletteMode::Launcher);
    }

    /// Full reset on pop-to-root timeout or `EscapeKeyBehavior::CloseAndPopToRoot`:
    /// collapses Compact manual expansion and returns to a clean Launcher root.
    pub fn pop_to_root(&mut self) {
        self.manually_expanded = false;
        self.file_filter = FileTypeFilter::All;
        self.clipboard_filter = ClipboardTypeFilter::All;
        self.close_transients_and_dialog();
        self.return_to_root();
    }

    /// Closes every palette overlay (popover, menus, Quick Look) without touching the dialog.
    pub fn close_transients(&mut self) {
        self.popover_open = false;
        self.left_menu_open = false;
        self.filter_menu_open = false;
        self.quick_look_open = false;
    }

    /// Closes every overlay AND cancels any open confirmation dialog (used when hiding the palette).
    pub fn close_transients_and_dialog(&mut self) {
        self.close_transients();
        self.confirm_dialog = None;
    }

    pub fn open_window(&mut self, window: FridayWindowKind) {
        // Leaving (or re-opening) Notes must never drop what was typed in the editor.
        self.commit_note_if_open();
        if self.active_window == FridayWindowKind::Notes && self.note_dirty {
            return;
        }
        self.active_window = window;
        self.popover_open = false;
        self.left_menu_open = false;
        self.filter_menu_open = false;
        self.recording_hotkey = false;
        if window == FridayWindowKind::Notes {
            self.load_note_index(self.active_note_idx);
        }
        if window == FridayWindowKind::Settings
            && self.settings_tab == SettingsCategory::Ai
            && self.ai_location_edits.is_empty()
        {
            self.show_ai_settings();
        }
        // C# `ShowBoard`: `SetStatus(_readOnly ? ReadOnlyMessage : "")` on every show.
        if window == FridayWindowKind::TileLauncher && self.tiles_read_only() {
            self.set_hud(TILE_READ_ONLY_MESSAGE, true);
        }
        if window == FridayWindowKind::WindowSwitcher {
            self.backend.refresh_switcher_windows();
            self.switcher = Default::default();
            self.switcher_land(false, 0);
        } else {
            // Leaving (or not showing) the Switcher: its thumbnails are stale next time.
            self.thumbnail_cache.borrow_mut().clear();
        }
    }

    pub fn open_popover(&mut self) {
        if self.is_compact() {
            return;
        }
        let Some(id) = self.selected_item_id() else {
            return;
        };
        let mut actions = self
            .card_actions()
            .unwrap_or_else(|| self.backend.actions_for(self.mode, &id));
        // C# `CanForgetRecent`: only rows of the empty-query recent list (not favourites, not a
        // folder listing) offer 「最近使った項目から削除」.
        let can_forget = self.query.text.trim().is_empty()
            && self.folder_drilldown.is_none()
            && !self.selected_search_item().is_some_and(|i| i.pinned);
        if !can_forget {
            actions.retain(|a| a.id != "forget-recent");
        }
        if actions.is_empty() {
            return;
        }
        self.popover_actions = actions;
        self.popover_filter.clear();
        self.popover_selected = 0;
        self.popover_open = true;
        self.left_menu_open = false;
        self.filter_menu_open = false;
    }

    /// Opens the application log file (C# left app menu 「ログを開く」).
    pub fn open_log_file(&mut self) {
        let res = self.backend.open_log_file();
        if res.is_ok() {
            self.hide_requested = true;
        }
        self.show_result(res);
    }

    /// The selected Launcher calculator card (`None` on any other row or mode).
    pub fn selected_calc_card(&self) -> Option<&CalcCard> {
        (self.mode == PaletteMode::Launcher && self.selected == 0)
            .then_some(self.calc_card.as_ref())
            .flatten()
    }

    /// The selected Launcher color card (`None` on any other row or mode).
    pub fn selected_color_card(&self) -> Option<&ColorCard> {
        (self.mode == PaletteMode::Launcher
            && self.selected == usize::from(self.calc_card.is_some()))
        .then_some(self.color_card.as_ref())
        .flatten()
    }

    /// Ctrl+K entries for the calculator / color cards, built here because they act on the card
    /// itself, not on a backend item (Friday `MainWindow.Palette.OpenActions` /
    /// `OpenColorActions`). Ids use the `calc:` / `color:` prefixes handled by `run_action`.
    pub fn card_actions(&self) -> Option<Vec<ActionEntry>> {
        let entry = |id: String, label: String, glyph: char, shortcut: &[&str]| ActionEntry {
            id,
            label,
            glyph,
            shortcut: shortcut.iter().map(|k| (*k).to_owned()).collect(),
            destructive: false,
            requires_confirm: false,
            separator_before: false,
        };
        if self.mode == PaletteMode::Ai {
            let mut out = Vec::new();
            if self.ai_in_flight() {
                out.push(entry(
                    "ai:stop".to_owned(),
                    "止める".to_owned(),
                    '\u{F36D}',
                    &["Esc"],
                ));
            }
            if self.has_ai_answer() {
                out.push(entry(
                    "ai:copy".to_owned(),
                    "答えをコピー".to_owned(),
                    '\u{F32C}',
                    &["↵"],
                ));
                let paste_label = match self.backend.paste_target_name() {
                    Some(name) if !name.trim().is_empty() => format!("{name} に貼り付け"),
                    _ => "前のアプリに貼り付け".to_owned(),
                };
                out.push(entry(
                    "ai:paste".to_owned(),
                    paste_label,
                    '\u{F2D6}',
                    &["Ctrl", "↵"],
                ));
            }
            if !self.ai_in_flight() && !self.backend.ai_turns().is_empty() {
                let mut follow = entry(
                    "ai:followup".to_owned(),
                    "追いの質問".to_owned(),
                    '\u{F3DE}',
                    &[],
                );
                follow.separator_before = !out.is_empty();
                out.push(follow);
            }
            let mut cfg = entry(
                "open-ai-settings".to_owned(),
                "AI を設定…".to_owned(),
                '\u{F6AA}',
                &[],
            );
            cfg.separator_before = !out.is_empty();
            out.push(cfg);
            return Some(out);
        }
        if let Some(ask) = &self.ai_ask
            && self.mode == PaletteMode::Launcher
            && self.selected == 0
        {
            let title = ai_ask_title(ask, &self.backend.settings().ai_default_provider);
            let mut cfg = entry(
                "open-ai-settings".to_owned(),
                "AI を設定…".to_owned(),
                '\u{F6AA}',
                &[],
            );
            cfg.separator_before = true;
            return Some(vec![
                entry("ai:ask-send".to_owned(), title, '\u{EB34}', &["↵"]),
                cfg,
            ]);
        }
        // C# `OpenActions` builds the same menu for an error card (its `Answer` is the message).
        if let Some(card) = self.selected_calc_card() {
            let mut out = vec![entry(
                CALC_COPY.to_owned(),
                "答えをコピー".to_owned(),
                '\u{F32C}',
                &["↵"],
            )];
            if continuation_query(&card.raw_answer).is_some() {
                out.push(entry(
                    CALC_CONTINUE.to_owned(),
                    "答えで続けて計算".to_owned(),
                    '\u{F3DE}',
                    &["Ctrl", "↵"],
                ));
            }
            if card.unit.is_some() {
                out.push(entry(
                    CALC_COPY_UNIT.to_owned(),
                    "単位付きでコピー".to_owned(),
                    '\u{F32C}',
                    &[],
                ));
            }
            out.push(entry(
                CALC_COPY_EXPRESSION.to_owned(),
                "式と答えをコピー".to_owned(),
                '\u{F32C}',
                &["Ctrl", "Shift", "↵"],
            ));
            return Some(out);
        }
        let card = self.selected_color_card()?;
        let primary = card.value.primary_format();
        Some(
            card.offered_conversions()
                .into_iter()
                .enumerate()
                .map(|(i, (format, value))| {
                    let keys: &[&str] = if format == primary { &["↵"] } else { &[] };
                    entry(
                        format!("{COLOR_COPY_PREFIX}{i}"),
                        format!("{}  {value}", format.title()),
                        '\u{E5FE}',
                        keys,
                    )
                })
                .collect(),
        )
    }

    /// Answer text without the unit suffix (Friday `CalculatorRow.Answer`).
    fn calc_answer_value(card: &CalcCard) -> String {
        match &card.unit {
            Some(unit) => card
                .answer
                .strip_suffix(unit.as_str())
                .map_or(card.answer.as_str(), str::trim_end)
                .to_owned(),
            None => card.answer.clone(),
        }
    }

    /// Writes `text` to the clipboard (`copy-text`); on success shows `notice` and hides the palette.
    fn copy_and_hide(&mut self, text: &str, notice: String) -> bool {
        let copied = self.copy_and_stay(text, notice);
        if copied {
            self.hide_requested = true;
        }
        copied
    }

    /// C# `MainWindow.CopyToClipboard`: writes `text`, shows `notice`, and keeps the palette open.
    fn copy_and_stay(&mut self, text: &str, notice: String) -> bool {
        match self
            .backend
            .execute("copy-text", &ItemId(text.to_owned()), false)
        {
            ActionResult::Success { .. } => {
                self.popover_open = false;
                self.set_hud(notice, false);
                true
            }
            ActionResult::Error { message } => {
                self.set_hud(message, true);
                false
            }
            ActionResult::NeedsConfirmation { message, .. } => {
                self.set_hud(message, true);
                false
            }
        }
    }

    /// Enter on the calculator card: copies the answer and keeps the palette open
    /// (C# `ExecuteSelected` → `CopyToClipboard(c.Answer, "答えをコピーしました")`). An error card's
    /// answer is its message, which C# copies the same way.
    pub fn copy_calc_answer(&mut self) -> bool {
        let Some(card) = self.selected_calc_card().cloned() else {
            return false;
        };
        let answer = if card.is_error {
            card.answer.clone()
        } else {
            Self::calc_answer_value(&card)
        };
        self.copy_and_stay(&answer, "答えをコピーしました".to_owned())
    }

    /// Ctrl+Enter on the calculator card: the answer becomes the next query (`2+3` → `5`).
    pub fn continue_calculation(&mut self) -> bool {
        let Some(next) = self
            .selected_calc_card()
            .filter(|c| !c.is_error)
            .and_then(|c| continuation_query(&c.raw_answer))
        else {
            return false;
        };
        self.popover_open = false;
        self.query.replace_text(next);
        self.query.set_caret(self.query.text.len());
        self.selected = 0;
        self.refresh_results();
        true
    }

    /// Enter on the color card: copies its primary format (`#RRGGBB`, or `#RRGGBBAA` with alpha).
    pub fn copy_color_primary(&mut self) -> bool {
        let Some(value) = self.selected_color_card().map(|c| c.value) else {
            return false;
        };
        let text = value.format(value.primary_format());
        // C# `CopyColor`: hides, then copies with 「色をコピーしました」.
        self.copy_and_hide(&text, "色をコピーしました".to_owned())
    }

    /// Runs a `calc:*` / `color:copy:*` card action. Returns `None` for any other id.
    fn run_card_action(&mut self, action_id: &str) -> Option<bool> {
        if let Some(i) = action_id.strip_prefix(COLOR_COPY_PREFIX) {
            let text = i.parse::<usize>().ok().and_then(|i| {
                self.selected_color_card()
                    .and_then(|c| c.offered_conversions().into_iter().nth(i))
                    .map(|(_, text)| text)
            })?;
            return Some(self.copy_and_hide(&text, "色をコピーしました".to_owned()));
        }
        let card = match action_id {
            CALC_COPY | CALC_CONTINUE | CALC_COPY_UNIT | CALC_COPY_EXPRESSION => {
                self.selected_calc_card().cloned()?
            }
            _ => return None,
        };
        Some(match action_id {
            CALC_COPY => self.copy_calc_answer(),
            CALC_CONTINUE => self.continue_calculation(),
            CALC_COPY_UNIT => {
                if card.is_error {
                    return Some(false);
                }
                let text = card.answer.clone();
                self.copy_and_stay(&text, "単位付きでコピーしました".to_owned())
            }
            _ => {
                // C# `HandleLauncherActionKey` / menu 「式と答えをコピー」 (also on an error card).
                let text = format!("{} = {}", card.expression, card.answer);
                self.copy_and_stay(&text, "コピーしました".to_owned())
            }
        })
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

    /// Enters a folder by its full path from File Search (`Tab` on a folder row or a folder
    /// preview child). The level being left (folder, query, selection) is kept on
    /// `folder_stack` for Esc / Backspace.
    pub fn enter_folder(&mut self, path: &str) {
        self.folder_stack.push(FolderStackEntry {
            folder_path: self.folder_drilldown.take(),
            query: self.query.text.clone(),
            selected: self.selected,
        });
        self.folder_drilldown = Some(path.to_owned());
        self.query.clear();
        self.selected = 0;
        self.refresh_results();
    }

    /// Tab / → at the end of the query on a folder row: drills into its full `target_path`. In
    /// File Search the current level is kept on `folder_stack`; in the Launcher the palette
    /// switches to File Search scoped to that folder (see [`Self::enter_folder_from_launcher`]).
    /// Returns whether the key was claimed (a missing Launcher folder still claims it: the HUD
    /// says why nothing opened).
    pub fn enter_selected_folder(&mut self) -> bool {
        if !matches!(self.mode, PaletteMode::Launcher | PaletteMode::FileSearch) {
            return false;
        }
        let Some(path) = self.selected_folder_path() else {
            return false;
        };
        if self.mode == PaletteMode::Launcher {
            self.enter_folder_from_launcher(&path);
        } else {
            self.enter_folder(&path);
        }
        true
    }

    /// Full path of the selected row when it is a folder (Launcher / File Search).
    pub fn selected_folder_path(&self) -> Option<String> {
        self.selected_search_item()
            .filter(|i| i.kind == ItemKind::Folder)
            .map(folder_path_of)
    }

    /// Launcher → folder (Friday `TryEnterFolder` from the Launcher): saves the Launcher query
    /// and selection, then opens File Search inside `path` with every type shown. A folder that
    /// no longer exists shows a danger HUD and leaves the Launcher as it was.
    pub fn enter_folder_from_launcher(&mut self, path: &str) {
        if !self.backend.folder_exists(path) {
            self.set_hud("フォルダが見つかりません", true);
            return;
        }
        self.launcher_return_state = Some((self.query.text.clone(), self.selected));
        self.close_transients();
        self.focused_arg = None;
        self.mode = PaletteMode::FileSearch;
        self.file_filter = FileTypeFilter::All;
        self.folder_stack.clear();
        self.folder_from_launcher = true;
        self.folder_drilldown = Some(path.to_owned());
        self.query.clear();
        self.selected = 0;
        self.refresh_results();
    }

    /// Clicking a child in the folder preview: a folder drills in, a file opens, both by the
    /// full path under the selected folder.
    pub fn activate_folder_child(&mut self, name: &str, is_dir: bool) {
        let Some(parent) = self.selected_search_item().map(folder_path_of) else {
            return;
        };
        let path = join_path(&parent, name);
        if is_dir {
            self.enter_folder(&path);
        } else if self.run_action("open", &ItemId(path), false) {
            self.hide_requested = true;
        }
    }

    /// Tab on a folder result while the query is a typed path (`C:\…`, `\\server\…`, `~\…`,
    /// `%VAR%\…`): completes the query to that folder plus `\`, so the backend's direct path
    /// browse lists its contents next. Returns whether it completed.
    pub fn complete_path_query(&mut self) -> bool {
        if !is_path_query(&self.query.text) {
            return false;
        }
        let Some(item) = self.selected_search_item() else {
            return false;
        };
        if item.kind != ItemKind::Folder {
            return false;
        }
        let folder = item.target_path.trim_end_matches(['\\', '/']);
        if !is_path_query(folder) {
            return false;
        }
        let next = format!("{folder}\\");
        if next == self.query.text {
            return false;
        }
        self.query.replace_text(next);
        self.query.set_caret(self.query.text.len());
        self.selected = 0;
        self.popover_open = false;
        self.refresh_results();
        true
    }

    /// Climbs one folder level, restoring the folder, query text and selected row that level had
    /// when it was left. Past the outermost folder it returns to the Launcher (with its saved
    /// query and selection) when the drill-in started there, else to top-level File Search.
    pub fn leave_folder(&mut self) {
        let Some(entry) = self.folder_stack.pop() else {
            if self.folder_from_launcher {
                self.return_to_launcher();
                return;
            }
            self.folder_drilldown = None;
            self.selected = 0;
            self.refresh_results();
            return;
        };
        self.folder_drilldown = entry.folder_path;
        self.restore_level(entry.query, entry.selected);
    }

    /// Leaves a Launcher-started drill-in: back to the Launcher with the query and row it had.
    fn return_to_launcher(&mut self) {
        let (query, selected) = self.launcher_return_state.take().unwrap_or_default();
        self.folder_from_launcher = false;
        self.folder_drilldown = None;
        self.folder_stack.clear();
        self.close_transients();
        self.mode = PaletteMode::Launcher;
        self.restore_level(query, selected);
    }

    /// Puts `query` back in the field (caret at its end), re-runs the search and re-selects
    /// `selected` when that row still exists.
    fn restore_level(&mut self, query: String, selected: usize) {
        self.query.replace_text(query);
        self.query.set_caret(self.query.text.len());
        self.selected = 0;
        self.refresh_results();
        if selected < self.selectable_count() {
            self.select(selected);
        }
    }

    /// Breadcrumb click on an ancestor of the current folder: climbs back to the stacked level
    /// for `path` when there is one (restoring its query and row), else drills into it directly.
    pub fn jump_to_folder(&mut self, path: &str) {
        if self.folder_drilldown.as_deref() == Some(path) {
            return;
        }
        if let Some(depth) = self
            .folder_stack
            .iter()
            .rposition(|e| e.folder_path.as_deref() == Some(path))
        {
            self.folder_stack.truncate(depth + 1);
            self.leave_folder();
            return;
        }
        self.enter_folder(path);
    }

    pub fn toggle_task_at(&mut self, idx: usize) {
        if let Some(task) = self.task_items.get(idx) {
            let id = task.id.clone();
            let result = self.backend.toggle_task_completed(&id);
            self.selected = idx;
            self.refresh_results();
            match result {
                Ok(done) => self.set_hud(
                    if done {
                        "済みにしました"
                    } else {
                        "未完了に戻しました"
                    },
                    false,
                ),
                // C# `ToggleTaskDoneAsync` reports the failure instead of a toggle.
                Err(message) => self.set_hud(message, true),
            }
        }
    }

    pub fn toggle_show_completed(&mut self) {
        self.show_completed_tasks = !self.show_completed_tasks;
        self.refresh_results();
        self.set_hud(
            if self.show_completed_tasks {
                "完了したタスクを表示しています"
            } else {
                "完了したタスクを隠しました"
            },
            false,
        );
    }

    pub fn toggle_theme(&mut self) {
        let st = self.backend.settings_mut();
        st.theme = match st.theme {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light | ThemeMode::System => ThemeMode::Dark,
        };
        self.notify_settings_changed();
    }

    pub fn toggle_window_mode(&mut self) {
        use friday_core::settings::WindowMode;
        let st = self.backend.settings_mut();
        st.window_mode = match st.window_mode {
            WindowMode::Expanded => WindowMode::Compact,
            WindowMode::Compact => WindowMode::Expanded,
        };
        self.manually_expanded = false;
        self.notify_settings_changed();
    }

    /// Flips the translucent windows between Windows 11 Acrylic + blur and the opaque matte surface.
    pub fn toggle_surface_material(&mut self) {
        let label = {
            let st = self.backend.settings_mut();
            st.surface_material = match st.surface_material {
                SurfaceMaterial::Acrylic => SurfaceMaterial::Opaque,
                SurfaceMaterial::Opaque => SurfaceMaterial::Acrylic,
            };
            st.surface_material.label()
        };
        if self.notify_settings_changed() {
            self.set_hud(format!("背景: {label}"), false);
        }
    }

    /// Whether the main palette offers Quick AI (the 「AI に聞く [Tab]」 pill and the Tab key).
    /// Settings › AI › `ai_quick_ask_tab` (and `ai_enabled`); off by default.
    pub fn quick_ai_tab_enabled(&self) -> bool {
        let settings = self.backend.settings();
        settings.ai_enabled && settings.ai_quick_ask_tab
    }

    /// Quick AI (Launcher header pill / Tab): opens AI and sends the typed text, if any.
    pub fn ask_ai_from_launcher(&mut self) {
        let carry = self.query.text.trim().to_owned();
        self.push_mode(PaletteMode::Ai);
        if !carry.is_empty() {
            // A new question from the Launcher starts a fresh conversation (C# `AskAi`).
            self.backend.clear_ai_conversation();
            self.ask_ai_text(&carry);
        }
    }

    /// Row index of the `slot`-th pinned clipboard item (`Ctrl+1` → slot 0 … `Ctrl+0` → slot 9),
    /// matching Friday `ClipboardRules` (number keys belong to the pinned shelf only).
    pub fn pinned_clipboard_row(&self, slot: usize) -> Option<usize> {
        if slot >= 10 {
            return None;
        }
        self.clipboard_items
            .iter()
            .enumerate()
            .filter(|(_, c)| c.pinned)
            .nth(slot)
            .map(|(i, _)| i)
    }

    /// Number-key slot shown on clipboard row `idx` (`Some(0)` → `1`, `Some(9)` → `0`).
    pub fn clipboard_slot_of_row(&self, idx: usize) -> Option<usize> {
        if !self.clipboard_items.get(idx)?.pinned {
            return None;
        }
        let slot = self.clipboard_items[..idx]
            .iter()
            .filter(|c| c.pinned)
            .count();
        (slot < 10).then_some(slot)
    }

    /// Ctrl+1…0 in Clipboard: pastes the matching pinned item (nothing when that slot is empty).
    pub fn paste_pinned_slot(&mut self, slot: usize) -> bool {
        let Some(idx) = self.pinned_clipboard_row(slot) else {
            return false;
        };
        self.paste_clipboard_index(idx)
    }

    pub fn paste_clipboard_index(&mut self, idx: usize) -> bool {
        let Some(id) = self.clipboard_items.get(idx).map(|c| c.id.clone()) else {
            return false;
        };
        self.selected = idx;
        let Some(action) = self.clipboard_chord_action(&id, ClipboardChord::Enter) else {
            return false;
        };
        self.run_action(action, &id, false)
    }

    /// Enter: the selected row's primary action.
    pub fn activate_selected(&mut self) {
        self.activate(false);
    }

    /// [`Self::activate_selected`] from a handler that can move focus: an argument flagged as
    /// missing or invalid takes keyboard focus, so typing goes into it, not the search field.
    pub fn activate_selected_tx(&mut self, tx: &mut Tx) {
        self.activate(false);
        self.apply_pending_focus(tx);
    }

    /// [`Self::activate_alternate`] with the same focus hand-off as [`Self::activate_selected_tx`].
    pub fn activate_alternate_tx(&mut self, tx: &mut Tx) {
        self.activate(true);
        self.apply_pending_focus(tx);
    }

    /// Moves keyboard focus to the element a state change asked for (`pending_focus`).
    pub fn apply_pending_focus(&mut self, tx: &mut Tx) {
        if let Some(key) = self.pending_focus.take() {
            if key == "settings-form-field-0"
                && let Some(kind) = self.settings_form
            {
                tx.scroll_into_view(format!("settings-form-{kind:?}"));
            }
            tx.focus(key, false);
        }
    }

    /// Ctrl+Enter: the alternate action — reveal in Explorer (Launcher / File Search), copy only
    /// (Clipboard / Snippets), continue the calculation (calculator card).
    pub fn activate_alternate(&mut self) {
        self.activate(true);
    }

    fn activate(&mut self, alternate: bool) {
        // A focus request is only meaningful for the activation that made it.
        self.pending_focus = None;
        if self.mode == PaletteMode::Ai {
            if alternate {
                self.paste_last_ai_answer();
                return;
            }
            if self.ai_action_pending() {
                self.activate_ai_action();
                return;
            }
            if self.ai_in_flight() {
                return;
            }
            let prompt = self.query.text.trim().to_owned();
            if !prompt.is_empty() {
                self.ask_ai_text(&prompt);
                self.query.clear();
            } else {
                self.copy_last_ai_answer();
            }
            return;
        }
        if self.mode == PaletteMode::Launcher
            && let Some(ask) = self.ai_ask.clone()
        {
            self.submit_ai_ask(&ask);
            return;
        }
        if self.selected_calc_card().is_some() {
            if alternate {
                self.continue_calculation();
            } else {
                self.copy_calc_answer();
            }
            return;
        }
        if self.selected_color_card().is_some() {
            self.copy_color_primary();
            return;
        }
        if self.mode == PaletteMode::Tasks {
            self.toggle_task_at(self.selected);
            return;
        }
        if !self.active_args.is_empty() {
            self.submit_arguments(alternate);
            return;
        }
        if let Some(item) = self.selected_search_item().cloned() {
            let is_fallback = item.id.0.starts_with("fallback:") || item.id.0.starts_with("fb:");
            let query = self.query.text.clone();
            // C# `ExecuteSelected`: a fallback row ignores Ctrl (same destination as Enter); a
            // system action does nothing on Ctrl+Enter (`ExecuteSystemActionAsync`).
            if alternate && item.id.0.starts_with("sys:") {
                return;
            }
            if item.id.0 == friday_core::window_switch::COMMAND_ID
                || item.kind == ItemKind::WindowCommand
            {
                self.run_action("open", &item.id, false);
                return;
            }
            if alternate && !is_fallback {
                if self.run_action("reveal", &item.id, false) {
                    self.backend.record_launch(&item.id, &query);
                    self.hide_requested = true;
                }
                return;
            }
            // C# `RecordUseOf` for Friday's built-in screens / window commands (never fallbacks).
            if (item.opens_mode.is_some() || item.opens_window.is_some()) && !is_fallback {
                self.backend.record_launch(&item.id, &query);
            }
            if let Some(target_mode) = item.opens_mode {
                let carry = self.query.text.clone();
                if target_mode == PaletteMode::Ai
                    && (item.id.0 == "fb:ai" || item.id.0.starts_with("fallback:ai:"))
                {
                    // C# `RunFallbackAsync` → `AskAi(new AiAsk(null, query.Trim()))`: a new
                    // conversation; an empty question does nothing.
                    let prompt = carry.trim();
                    if prompt.is_empty() {
                        return;
                    }
                    let prompt = prompt.to_owned();
                    self.push_mode(target_mode);
                    self.backend.clear_ai_conversation();
                    self.ask_ai_text(&prompt);
                    return;
                }
                self.push_mode(target_mode);
                if target_mode == PaletteMode::FileSearch {
                    // File Search fallback: the typed text stays as the File Search query.
                    let keep = item
                        .id
                        .0
                        .strip_prefix("fallback:files:")
                        .map(str::to_owned)
                        .or_else(|| (item.id.0 == "fb:files").then_some(carry));
                    if let Some(q) = keep.filter(|q| !q.trim().is_empty()) {
                        self.query.replace_text(q);
                        self.query.set_caret(self.query.text.len());
                        self.refresh_results();
                    }
                }
                return;
            }
            if let Some(target_win) = item.opens_window {
                if target_win == FridayWindowKind::Notes {
                    self.note_open_action = match item.id.0.as_str() {
                        "friday:note-create" => Some(NoteOpenAction::Create),
                        "friday:notes-search" => Some(NoteOpenAction::Search),
                        _ => None,
                    };
                }
                self.open_window(target_win);
                return;
            }
            // C# `LaunchAsync`: record only after a successful launch, never for fallbacks.
            // System actions record inside `run_action` once confirmed and run.
            if self.run_action("open", &item.id, false)
                && !is_fallback
                && !item.id.0.starts_with("sys:")
            {
                self.backend.record_launch(&item.id, &query);
            }
            return;
        }
        if let Some(id) = self.selected_item_id() {
            let action = match (self.mode, alternate) {
                (PaletteMode::Clipboard, alternate) => {
                    let chord = if alternate {
                        ClipboardChord::CtrlEnter
                    } else {
                        ClipboardChord::Enter
                    };
                    let Some(action) = self.clipboard_chord_action(&id, chord) else {
                        return;
                    };
                    action
                }
                (PaletteMode::Snippets, true) => "copy-text",
                (PaletteMode::Snippets, false) => "paste_snippet",
                _ => "open",
            };
            self.run_action(action, &id, false);
        }
    }

    /// Sends `text` typed in AI (or carried from the Launcher). A question for a browser provider
    /// (an `@` mention or the default) goes through the confirmed copy-and-open hand-off instead,
    /// never into a URL (C# `AiBrowserHandoff`). Returns `true` when it was sent to the backend.
    fn ask_ai_text(&mut self, text: &str) -> bool {
        let ask = parse_ai_query(text, true)
            .filter(|ask| ask.provider.is_some())
            .unwrap_or_else(|| AiAsk {
                provider: None,
                prompt: text.trim().to_owned(),
            });
        let provider = ask.provider.clone().or_else(|| {
            let default = self
                .backend
                .settings()
                .ai_default_provider
                .trim()
                .to_ascii_lowercase();
            (!default.is_empty()).then_some(default)
        });
        if is_browser_ai_provider(provider.as_deref()) {
            self.submit_ai_ask(&AiAsk {
                provider,
                prompt: ask.prompt,
            });
            return false;
        }
        self.backend.ask_ai(text);
        true
    }

    /// Submits a Launcher AI prefix query (`ai ...`, `@claude ...`, `@gemini ...`, etc.).
    pub fn submit_ai_ask(&mut self, ask: &AiAsk) {
        // C# `MainWindow.AskAi`: an empty question does nothing (no HUD).
        if ask.prompt.is_empty() {
            return;
        }
        if is_browser_ai_provider(ask.provider.as_deref()) {
            // C# `MainWindow.AiBrowser.OpenAiBrowserAsync`: confirm first, then copy the question
            // and open the provider's official page; the default button is 「コピーして開く」.
            let provider = ask.provider.clone().unwrap_or_default();
            self.close_transients();
            self.confirm_dialog = Some(ConfirmDialog {
                title: format!("{} をブラウザで開く", ai_provider_name(Some(&provider))),
                message: "質問をクリップボードへコピーします。開いた公式の画面で貼り付けて送信してください。回答もブラウザで確認します。".to_owned(),
                confirm_label: "コピーして開く".to_owned(),
                cancel_label: "キャンセル".to_owned(),
                destructive: false,
                default_confirm: true,
                pending_action_id: AI_BROWSER_OPEN.to_owned(),
                pending_target_id: ItemId(format!("{provider}\n{}", ask.prompt)),
            });
            return;
        }
        let provider = ask.provider.clone();
        let prompt = ask.prompt.clone();
        self.ai_action = None;
        // A new question from the Launcher starts a fresh conversation (C# `AskAi`).
        self.backend.clear_ai_conversation();
        self.push_mode(PaletteMode::Ai);
        self.backend
            .ask_ai_with_provider(provider.as_deref(), &prompt);
    }

    /// Confirmed browser hand-off: copies the question, opens the provider page, hides on success.
    fn open_ai_browser(&mut self, target: &ItemId) -> bool {
        let Some((provider, prompt)) = target.0.split_once('\n') else {
            return false;
        };
        let url = match provider {
            "gemini" => "https://gemini.google.com/app",
            "copilot" | "copilot-web" => "https://m365.cloud.microsoft/chat",
            _ => "https://chatgpt.com/",
        };
        self.confirm_dialog = None;
        if let ActionResult::Error { message } | ActionResult::NeedsConfirmation { message, .. } =
            self.backend
                .execute("copy-text", &ItemId(prompt.to_owned()), false)
        {
            self.set_hud(message, true);
            return false;
        }
        match self.backend.execute("open", &ItemId(url.to_owned()), false) {
            ActionResult::Success { .. } => {
                self.hide_requested = true;
                true
            }
            _ => {
                self.set_hud("質問はコピーしました。ブラウザを開けませんでした", true);
                false
            }
        }
    }

    /// AI Ctrl+Enter: pastes the latest answer into the previously focused application and hides.
    pub fn paste_last_ai_answer(&mut self) {
        let answer = self
            .backend
            .ai_turns()
            .iter()
            .rev()
            .filter(|t| matches!(t.status, AiTurnStatus::Done | AiTurnStatus::Stopped))
            .map(|t| t.answer_markdown.trim())
            .find(|a| !a.is_empty())
            .map(str::to_owned);
        let Some(answer) = answer else {
            self.set_hud("貼り付ける答えはまだありません", true);
            return;
        };
        if self.replace_ai_selection(answer.clone()) {
            return;
        }
        self.run_action("paste", &ItemId(answer), false);
    }

    /// AI with an empty query: Enter copies the latest answer.
    pub fn copy_last_ai_answer(&mut self) {
        let answer = self
            .backend
            .ai_turns()
            .iter()
            .rev()
            .filter(|t| matches!(t.status, AiTurnStatus::Done | AiTurnStatus::Stopped))
            .map(|t| t.answer_markdown.trim())
            .find(|a| !a.is_empty())
            .map(str::to_owned);
        let Some(answer) = answer else {
            self.set_hud("コピーする答えはまだありません", true);
            return;
        };
        match self.backend.execute("copy-text", &ItemId(answer), false) {
            ActionResult::Success { .. } => self.set_hud("答えをコピーしました", false),
            ActionResult::Error { message } | ActionResult::NeedsConfirmation { message, .. } => {
                self.set_hud(message, true);
            }
        }
    }

    /// Typed argument values keyed by argument name (trimmed).
    pub fn typed_argument_values(&self) -> HashMap<String, String> {
        self.active_args
            .iter()
            .map(|(k, e)| (k.clone(), e.text.trim().to_owned()))
            .collect()
    }

    /// Focuses the first missing argument so the user can continue typing.
    fn flag_missing_arguments(&mut self, missing: &[String]) {
        self.focused_arg = self
            .active_args
            .iter()
            .position(|(k, e)| missing.contains(k) && e.text.trim().is_empty());
        if let Some(i) = self.focused_arg {
            self.pending_focus = Some(format!("arg-input-{i}"));
        }
    }

    /// Whether argument `i` has choices and a typed value that is not exactly one of them.
    /// Whether argument `i` shows its choice list: it has choices and the field does not hold
    /// the choice just picked from the list.
    pub fn arg_choices_open(&self, i: usize) -> bool {
        self.active_arg_choices
            .get(i)
            .is_some_and(|c| !c.is_empty())
            && !self
                .arg_choice_committed
                .as_ref()
                .is_some_and(|(at, value)| {
                    *at == i
                        && self
                            .active_args
                            .get(i)
                            .is_some_and(|(_, e)| e.text == *value)
                })
    }

    /// Picks `value` from the list of argument `i` and closes the list.
    pub fn pick_arg_choice(&mut self, i: usize, value: String) {
        if let Some((_, e)) = self.active_args.get_mut(i) {
            e.replace_text(value.clone());
            self.arg_choice_committed = Some((i, value));
        }
    }

    pub fn arg_choice_invalid(&self, i: usize) -> bool {
        let (Some((_, edit)), Some(choices)) =
            (self.active_args.get(i), self.active_arg_choices.get(i))
        else {
            return false;
        };
        let v = edit.text.trim();
        !choices.is_empty() && !v.is_empty() && !choices.iter().any(|c| c == v)
    }

    /// First argument whose value is not one of its choices: focuses it with an error HUD.
    /// Returns `true` when one was flagged.
    fn flag_invalid_choice(&mut self) -> bool {
        let Some(i) = (0..self.active_args.len()).find(|&i| self.arg_choice_invalid(i)) else {
            return false;
        };
        let name = self.active_args[i].0.clone();
        let choices = self.active_arg_choices[i].join(" / ");
        self.args_attempted = true;
        self.focused_arg = Some(i);
        self.pending_focus = Some(format!("arg-input-{i}"));
        self.set_hud(format!("「{name}」は {choices} から選んでください"), true);
        true
    }

    fn clear_arguments(&mut self) {
        self.inline_argument_item = None;
        self.sync_inline_arguments();
        self.pending_focus = None;
    }

    /// Enter / Ctrl+Enter with inline arguments: expands the snippet (pasting it, or copying with
    /// `copy_only`) or fills the Quicklink template and opens (or copies) the result.
    pub fn submit_arguments(&mut self, copy_only: bool) {
        let values = self.typed_argument_values();
        if self.mode == PaletteMode::Snippets {
            self.submit_snippet_arguments(&values, copy_only);
            return;
        }
        let Some(item) = self.selected_search_item().cloned() else {
            return;
        };
        // A snippet listed in the Launcher fills its arguments like the Snippets screen.
        if let Some(snippet_id) = item.id.0.strip_prefix("snippet:") {
            if let Some(snip) = self
                .backend
                .search_snippets("")
                .into_iter()
                .find(|s| s.id.0 == snippet_id)
            {
                self.submit_snippet_entry(snip, &values, copy_only);
            }
            return;
        }
        let required: Vec<String> = item
            .arguments
            .iter()
            .filter(|a| a.required && values.get(&a.name).is_none_or(|v| v.is_empty()))
            .map(|a| a.name.clone())
            .collect();
        if !required.is_empty() {
            self.flag_missing_arguments(&required);
            return;
        }
        if self.flag_invalid_choice() {
            return;
        }
        if item.id.0 == "friday:note-task-add" {
            match self.backend.add_note_task(&values["内容"]) {
                Ok(title) => {
                    self.backend.record_launch(&item.id, &self.query.text);
                    self.clear_arguments();
                    self.set_hud(format!("「{title}」にタスクを追加しました"), false);
                }
                Err(error) => self.set_hud(error, true),
            }
            return;
        }
        let template_args = quicklink_arguments(&item.target_path);
        let resolved = if template_args.is_empty() {
            fill_legacy_placeholders(&item.target_path, &values)
        } else {
            // Template names first; a field whose name differs is matched by position.
            let mut by_template = values.clone();
            for (i, arg) in template_args.iter().enumerate() {
                if !by_template.contains_key(&arg.name)
                    && let Some((_, edit)) = self.active_args.get(i)
                {
                    by_template.insert(arg.name.clone(), edit.text.trim().to_owned());
                }
            }
            match quicklink_try_fill(&item.target_path, &by_template) {
                Ok(url) => url,
                Err(missing) => {
                    let names: Vec<String> = missing
                        .iter()
                        .filter_map(|m| {
                            template_args
                                .iter()
                                .position(|a| a.name == m.name)
                                .and_then(|i| self.active_args.get(i))
                                .map(|(k, _)| k.clone())
                        })
                        .collect();
                    self.flag_missing_arguments(&names);
                    return;
                }
            }
        };
        let action = if copy_only { "copy-text" } else { "open" };
        let query = self.query.text.clone();
        if self.run_action(action, &ItemId(resolved), false) {
            // C# `LaunchAsync` records only after a successful launch.
            self.backend.record_launch(&item.id, &query);
            self.clear_arguments();
        }
    }

    /// C# `SelectPendingSnippet`: the Snippets palette opened from a typed keyword selects that
    /// snippet and moves to its first argument field.
    pub fn select_keyword_snippet(&mut self, id: &ItemId, tx: &mut Tx) {
        if self.mode != PaletteMode::Snippets {
            return;
        }
        let find = |s: &Self| s.snippet_items.iter().position(|e| &e.id == id);
        let index = match find(self) {
            Some(index) => Some(index),
            None if !self.query.text.is_empty() => {
                self.set_query("");
                self.refresh_results();
                find(self)
            }
            None => None,
        };
        let Some(index) = index else {
            return;
        };
        self.select(index);
        if !self.active_args.is_empty() {
            self.focused_arg = Some(0);
            tx.focus_when_shown("arg-input-0", true);
        }
    }

    fn submit_snippet_arguments(&mut self, values: &HashMap<String, String>, copy_only: bool) {
        let Some(snip) = self.snippet_items.get(self.selected).cloned() else {
            return;
        };
        self.submit_snippet_entry(snip, values, copy_only);
    }

    fn submit_snippet_entry(
        &mut self,
        snip: SnippetEntry,
        values: &HashMap<String, String>,
        copy_only: bool,
    ) {
        let expansion = self.backend.expand_snippet(&snip.id, values);
        let empty = |name: &str| values.get(name).is_none_or(|v| v.is_empty());
        let mut missing: Vec<String> = snip
            .arguments
            .iter()
            .filter(|a| a.required && empty(&a.name))
            .map(|a| a.name.clone())
            .collect();
        if let Some(exp) = &expansion {
            for arg in &exp.missing_arguments {
                if empty(&arg.name) && !missing.contains(&arg.name) {
                    missing.push(arg.name.clone());
                }
            }
        }
        if !missing.is_empty() {
            self.flag_missing_arguments(&missing);
            return;
        }
        if self.flag_invalid_choice() {
            return;
        }
        let text = expansion.map_or_else(|| snip.template.clone(), |e| e.text);
        let text = fill_legacy_placeholders(&text, values);
        // An expanded snippet is copied like it is pasted: kept out of the history.
        let action = if copy_only {
            "copy-snippet"
        } else {
            "paste_snippet"
        };
        if self.run_action_with_snippet(action, &ItemId(text), false, (!copy_only).then_some(&snip))
        {
            self.clear_arguments();
        }
    }

    /// Runs `action_id` on `target`. Returns `true` on success. Launching items, revealing in
    /// Explorer, pasting, and copying in Clipboard / Snippets dismiss the palette on success, as Friday does.
    pub fn run_action(&mut self, action_id: &str, target: &ItemId, confirmed: bool) -> bool {
        self.run_action_with_snippet(action_id, target, confirmed, None)
    }

    fn run_action_with_snippet(
        &mut self,
        action_id: &str,
        target: &ItemId,
        confirmed: bool,
        snippet: Option<&SnippetEntry>,
    ) -> bool {
        // Launcher 「スニペットを作成」 (C# `SnippetScreen.CreateCommandId`).
        let action_id = if action_id == "open" && target.0 == "friday:snippet-create" {
            "snippet-create"
        } else {
            action_id
        };
        let window_command = action_id == "open"
            && (target.0.starts_with("friday:window:") || target.0.starts_with("win:"));
        if action_id == "open" {
            if target.0 == friday_core::window_switch::COMMAND_ID {
                if !self.backend.settings().navigation_enabled {
                    return false;
                }
                self.backend.record_launch(target, &self.query.text);
                self.open_window(FridayWindowKind::WindowSwitcher);
                return true;
            }
            if window_command {
                self.backend.record_launch(target, &self.query.text);
            }
        }
        match action_id {
            "quicklook" => {
                self.popover_open = false;
                self.quick_look_open = true;
                return true;
            }
            "open-fallback-settings" => {
                self.popover_open = false;
                self.open_settings_tab(SettingsCategory::Fallbacks);
                return true;
            }
            "open-ai-settings" => {
                self.popover_open = false;
                self.open_settings_tab(SettingsCategory::Ai);
                return true;
            }
            // Snippet actions (C# `OpenSnippetActions`) and 「スニペットを作成」.
            "snippet-edit" | "snippet-duplicate" => {
                self.popover_open = false;
                let id = ItemId(
                    target
                        .0
                        .strip_prefix("snippet:")
                        .unwrap_or(&target.0)
                        .to_owned(),
                );
                self.open_snippet_editor(Some(&id), action_id == "snippet-duplicate");
                return true;
            }
            "snippet-create" => {
                self.popover_open = false;
                self.open_snippet_editor(None, false);
                return true;
            }
            // Clipboard history 「AI で…」 (C# `ShowClipboardAiActionsAsync`).
            "ai-actions" => {
                self.popover_open = false;
                self.show_clipboard_ai_actions(target);
                return true;
            }
            "edit-launcher-item" => return self.edit_launcher_item(target),
            "enter-folder" => {
                self.popover_open = false;
                return self.enter_selected_folder();
            }
            "open-note" => {
                self.popover_open = false;
                return self.open_task_note(self.selected);
            }
            "toggle-completed-tasks" => {
                self.popover_open = false;
                self.toggle_show_completed();
                return true;
            }
            "ai:stop" => {
                self.popover_open = false;
                self.stop_ai();
                return true;
            }
            "ai:copy" => {
                self.popover_open = false;
                self.copy_last_ai_answer();
                return true;
            }
            "ai:paste" => {
                self.popover_open = false;
                self.paste_last_ai_answer();
                return true;
            }
            "ai:followup" => {
                self.popover_open = false;
                self.pending_focus = Some("search-input".to_owned());
                return true;
            }
            AI_BROWSER_OPEN => return self.open_ai_browser(target),
            "ai:ask-send" => {
                self.popover_open = false;
                if let Some(ask) = self.ai_ask.clone() {
                    self.submit_ai_ask(&ask);
                    return true;
                }
                return false;
            }
            _ => {}
        }
        if action_id == CLIPBOARD_CLEAR_ALL {
            if !confirmed {
                self.request_clear_clipboard_history();
                return false;
            }
            self.confirm_dialog = None;
            return self.clear_clipboard_history();
        }
        if let Some(done) = self.run_card_action(action_id) {
            self.popover_open = false;
            return done;
        }
        let result = match snippet {
            Some(snippet) => self.backend.paste_expanded_snippet(snippet, target),
            None => self.backend.execute(action_id, target, confirmed),
        };
        match result {
            ActionResult::Success { notice } => {
                self.popover_open = false;
                self.confirm_dialog = None;
                let launched = matches!(action_id, "open" | "reveal");
                // C# `ExecuteSystemActionAsync`: the use is recorded once confirmed and run. Other
                // launches are recorded by their callers (they know the item id, not the filled URL).
                if target.0.starts_with("sys:") {
                    self.backend.record_launch(target, &self.query.text);
                }
                // C# `LaunchAsync`: a successful launch hides with no success HUD.
                if launched || target.0.starts_with("sys:") {
                    self.clear_hud();
                } else if !notice.is_empty() {
                    self.set_hud(notice, false);
                }
                let hides = target.0.starts_with("sys:")
                    || matches!(
                        action_id,
                        "open" | "reveal" | "paste" | "paste_plain" | "paste_snippet"
                    )
                    || (matches!(action_id, "copy-text" | "copy-snippet")
                        && matches!(self.mode, PaletteMode::Clipboard | PaletteMode::Snippets));
                if hides && self.active_window == FridayWindowKind::Palette {
                    self.hide_requested = true;
                }
                // C# `PasteInPlaceAsync`: the host keeps the palette shown through the paste and
                // takes the foreground back.
                if action_id == "paste-keep-open" {
                    self.paste_in_place_requested = true;
                }
                self.refresh_results();
                true
            }
            ActionResult::NeedsConfirmation {
                title,
                message,
                confirm_label,
                destructive,
            } => {
                self.popover_open = false;
                // ADR-0071: destructive system power/session actions default Enter to Cancel.
                let default_confirm = !(destructive && target.0.starts_with("sys:"));
                self.confirm_dialog = Some(ConfirmDialog {
                    title,
                    message,
                    confirm_label,
                    cancel_label: "キャンセル".to_owned(),
                    destructive,
                    default_confirm,
                    pending_action_id: action_id.to_owned(),
                    pending_target_id: target.clone(),
                });
                false
            }
            ActionResult::Error { message } => {
                // C# `ExecuteWindowCommand(fromPalette: true)` shows no notice.
                if !window_command {
                    self.set_hud(message, true);
                }
                false
            }
        }
    }

    // ── Settings ───────────────────────────────────────────────────────────────

    pub fn navigate_settings(&mut self, tab: SettingsCategory) {
        self.window_cycle_menu_open = false;
        if tab == SettingsCategory::WindowManagement {
            self.window_gap_input = TextEdit::new(self.backend.settings().window_gap.to_string());
        }
        if tab == SettingsCategory::Ai {
            self.show_ai_settings();
        }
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
            if self.settings_tab == SettingsCategory::Ai {
                self.show_ai_settings();
            }
        }
    }

    pub fn settings_forward(&mut self) {
        if self.settings_history_pos + 1 < self.settings_history.len() {
            self.settings_history_pos += 1;
            self.settings_tab = self.settings_history[self.settings_history_pos];
            self.settings_pulse = None;
            if self.settings_tab == SettingsCategory::Ai {
                self.show_ai_settings();
            }
        }
    }

    /// Settings › AI shown: reload the location fields and re-read the model lists (C#
    /// `AiSettingsPage.Loaded` refreshes the provider status).
    pub fn show_ai_settings(&mut self) {
        self.ai_location_edits.clear();
        for p in self.backend.ai_providers() {
            if let Some(detail) = self.backend.ai_provider_detail(&p.id)
                && detail.location_label.is_some()
            {
                self.ai_location_edits
                    .insert(p.id.clone(), TextEdit::new(detail.location));
            }
        }
        self.backend.refresh_ai_models();
    }

    /// Saves the 「実行ファイル」/「接続先」 field of `id`; a bad endpoint shows an error HUD.
    pub fn save_ai_location(&mut self, id: &str) {
        let Some(value) = self.ai_location_edits.get(id).map(|e| e.text.clone()) else {
            return;
        };
        match self.backend.set_ai_provider_location(id, &value) {
            Ok(()) => {
                if let Some(detail) = self.backend.ai_provider_detail(id)
                    && let Some(edit) = self.ai_location_edits.get_mut(id)
                    && edit.text != detail.location
                {
                    let focused = edit.focused;
                    *edit = TextEdit::new(detail.location);
                    edit.focused = focused;
                }
            }
            Err(error) => self.set_hud(error, true),
        }
    }

    /// 「既定のモデル」 combo: steps through the model choices (C# `AiModelChoices`).
    pub fn cycle_ai_model_choice(&mut self) {
        let choices = self.backend.ai_model_choices();
        if choices.is_empty() {
            return;
        }
        let next = choices
            .iter()
            .position(|c| c.selected)
            .map_or(0, |i| (i + 1) % choices.len());
        let choice = &choices[next];
        self.backend
            .set_ai_model_choice(&choice.provider, &choice.model);
        self.set_hud(format!("既定のモデルを {} にしました", choice.title), false);
    }

    pub fn mock_toggle(&self, id: &'static str, default: bool) -> bool {
        self.mock_toggles.get(id).copied().unwrap_or(default)
    }

    pub fn mock_choice(&self, id: &'static str, default: usize) -> usize {
        self.mock_choices.get(id).copied().unwrap_or(default)
    }

    /// Shows a backend `Ok(notice)` / `Err(message)` in the HUD.
    pub fn show_result(&mut self, result: Result<String, String>) {
        self.hud = Some(match result {
            Ok(message) => HudNotice {
                message,
                is_error: false,
            },
            Err(message) => HudNotice {
                message,
                is_error: true,
            },
        });
    }

    /// Settings › ファイル検索 「今すぐ再走査する」.
    pub fn rescan_index(&mut self) {
        let r = self.backend.trigger_index_rescan();
        self.show_result(r);
    }

    /// Toggles the inline 「フォルダを追加…」 path row.
    pub fn toggle_folder_input(&mut self) {
        self.folder_input_open = !self.folder_input_open;
        self.folder_input.focused = self.folder_input_open;
        if !self.folder_input_open {
            self.folder_input.clear();
        }
    }

    /// Adds the typed path as a search folder; the row clears and closes on success.
    pub fn submit_folder_input(&mut self) {
        let path = self.folder_input.text.trim().to_owned();
        if path.is_empty() {
            self.hud = Some(HudNotice {
                message: "フォルダのパスを入力してください".into(),
                is_error: true,
            });
            return;
        }
        let r = self.backend.add_registered_folder(&path);
        if r.is_ok() {
            self.folder_input.clear();
            self.folder_input_open = false;
        }
        self.show_result(r);
    }

    pub fn remove_registered_folder(&mut self, path: &str) {
        let r = self.backend.remove_registered_folder(path);
        self.show_result(r);
    }

    /// Settings › クリップボード 「履歴をクリア」 / Clipboard Ctrl+Shift+Delete (after the
    /// confirmation): clears every unpinned entry and re-reads the visible list (pinned first).
    pub fn clear_clipboard_history(&mut self) -> bool {
        let r = self.backend.clear_clipboard_history();
        let ok = r.is_ok();
        if ok {
            if self.mode == PaletteMode::Clipboard {
                self.selected = 0;
                self.refresh_results();
            } else {
                self.clipboard_items.clear();
            }
        }
        self.show_result(r);
        ok
    }

    /// Clipboard Ctrl+Shift+Delete: asks before clearing every unpinned history entry.
    pub fn request_clear_clipboard_history(&mut self) {
        self.close_transients();
        self.confirm_dialog = Some(ConfirmDialog {
            title: "すべての項目を削除しますか？".to_owned(),
            message:
                "クリップボードの履歴をすべて削除します。ピン留めした項目は残ります。この操作は取り消せません。"
                    .to_owned(),
            confirm_label: "すべて削除".to_owned(),
            cancel_label: "キャンセル".to_owned(),
            destructive: true,
            default_confirm: true,
            pending_action_id: CLIPBOARD_CLEAR_ALL.to_owned(),
            pending_target_id: ItemId(String::new()),
        });
    }

    // ── Shortcut recorder ─────────────────────────────────────────────────────

    /// Starts (or stops, when already recording it) recording `target`'s shortcut.
    pub fn toggle_hotkey_recording(&mut self, target: HotkeyTarget) {
        if matches!(target, HotkeyTarget::WindowCommand(_))
            && !self.backend.settings().window_management_enabled
        {
            self.cancel_hotkey_recording();
            return;
        }
        self.hotkey_held_mods = rune::Mods::default();
        if self.recording_hotkey && self.hotkey_target == target {
            self.recording_hotkey = false;
        } else {
            self.recording_hotkey = true;
            self.hotkey_target = target;
        }
    }

    /// Stops recording without touching the saved chord (Esc, キャンセル, a click elsewhere).
    pub fn cancel_hotkey_recording(&mut self) {
        self.recording_hotkey = false;
        self.hotkey_held_mods = rune::Mods::default();
    }

    /// ✕ / 解除: unbinds `target` (an empty chord registers nothing).
    pub fn clear_hotkey(&mut self, target: HotkeyTarget) {
        self.cancel_hotkey_recording();
        if target.get(self.backend.settings()).is_empty() {
            return;
        }
        target.get_mut(self.backend.settings_mut()).clear();
        if self.notify_settings_changed() {
            self.set_hud(
                format!("「{}」のショートカットを解除しました", target.label()),
                false,
            );
        }
    }

    /// ↺ 既定に戻す: restores `target`'s shipped default chord (refused like a recorded chord
    /// when another feature took it meanwhile).
    pub fn reset_hotkey(&mut self, target: HotkeyTarget) -> bool {
        let default = target.default_chord();
        if default.is_empty() {
            self.clear_hotkey(target);
            return true;
        }
        self.assign_hotkey(target, &default)
    }

    /// Preset chip in the recorder callout: saves `chord` through the same conflict check.
    pub fn apply_hotkey_preset(&mut self, target: HotkeyTarget, chord: &str) -> bool {
        self.hotkey_held_mods = rune::Mods::default();
        self.assign_hotkey(target, chord)
    }

    /// Settings › 一般 「パレット位置をリセット」: forgets the dragged per-display positions.
    pub fn reset_palette_positions(&mut self) {
        let result = self.backend.reset_palette_positions();
        self.show_result(result);
    }

    /// Feature already bound to `chord` (case / modifier-order insensitive), other than `target`.
    pub fn hotkey_conflict(&self, target: HotkeyTarget, chord: &str) -> Option<HotkeyTarget> {
        let want = normalize_hotkey(chord);
        if want.is_empty() {
            return None;
        }
        let st = self.backend.settings();
        HotkeyTarget::ALL
            .into_iter()
            .chain(
                friday_core::window_layout::ALL_WINDOW_COMMANDS
                    .iter()
                    .map(|cmd| HotkeyTarget::WindowCommand(cmd.id)),
            )
            .filter(|t| *t != target)
            .filter(|t| match t {
                HotkeyTarget::WindowCommand(_) => st.window_management_enabled,
                HotkeyTarget::Switcher | HotkeyTarget::SwitcherApp => st.navigation_enabled,
                _ => true,
            })
            .find(|t| normalize_hotkey(t.get(st)) == want)
    }

    /// Saves `chord` as `target`'s shortcut and stops recording. A chord another feature already
    /// uses is refused with an error HUD naming that feature. Returns whether it was saved.
    pub fn assign_hotkey(&mut self, target: HotkeyTarget, chord: &str) -> bool {
        self.recording_hotkey = false;
        self.hotkey_held_mods = rune::Mods::default();
        if let Some(other) = self.hotkey_conflict(target, chord) {
            self.set_hud(
                format!("{chord} は「{}」で使われています", other.label()),
                true,
            );
            return false;
        }
        *target.get_mut(self.backend.settings_mut()) = chord.to_owned();
        self.notify_settings_changed()
    }

    /// Settings › クリップボード 「追加」: a name ending in `.exe` is an app, anything else a
    /// window title pattern (C# keeps the two lists apart; `*` and `?` are wildcards).
    pub fn add_clip_exclusion(&mut self) -> bool {
        let entry = self
            .clip_exclusion_input
            .text
            .trim()
            .trim_matches('"')
            .to_owned();
        if entry.is_empty() {
            return false;
        }
        let is_app = entry.to_ascii_lowercase().ends_with(".exe");
        let settings = self.backend.settings_mut();
        let list = if is_app {
            &mut settings.clipboard_excluded_apps
        } else {
            &mut settings.clipboard_excluded_titles
        };
        if list.iter().any(|e| e.eq_ignore_ascii_case(&entry)) {
            self.set_hud("すでに除外しています", true);
            return false;
        }
        list.push(entry);
        self.clip_exclusion_input.clear();
        self.notify_settings_changed();
        true
    }

    /// Settings › 共有定義 「追加」: adds `path` (or the field's text when `None`) to
    /// `sharedDefinitionFiles` unless it is already listed.
    pub fn add_shared_file(&mut self, path: Option<&str>) -> bool {
        let entry = path
            .unwrap_or(&self.shared_file_input.text)
            .trim()
            .trim_matches('"')
            .to_owned();
        if entry.is_empty() {
            return false;
        }
        let files = &mut self.backend.settings_mut().shared_definition_files;
        if files.iter().any(|f| f.eq_ignore_ascii_case(&entry)) {
            self.set_hud("すでに追加しています", true);
            return false;
        }
        files.push(entry);
        if path.is_none() {
            self.shared_file_input.clear();
        }
        self.notify_settings_changed();
        true
    }

    /// Removes shared definition file `index`.
    pub fn remove_shared_file(&mut self, index: usize) {
        let files = &mut self.backend.settings_mut().shared_definition_files;
        if index < files.len() {
            files.remove(index);
            self.notify_settings_changed();
        }
    }

    /// Settings › 共有定義 「再読み込み」.
    pub fn reload_shared_definitions(&mut self) {
        self.backend.reload_shared_definitions();
        let (commands, snippets, warnings) = self.backend.shared_definitions_status();
        if self.backend.shared_definitions_loading() {
            self.set_hud("共有定義を読み込んでいます…".to_owned(), false);
        } else if warnings.is_empty() {
            self.set_hud(
                format!("Commands {commands} 件・スニペット {snippets} 件を読み込みました"),
                false,
            );
        } else {
            self.set_hud(format!("{} 件を読めませんでした", warnings.len()), true);
        }
    }

    /// Settings › アプリ: shows or hides app `id` in the launcher (C# `SetHidden`).
    pub fn toggle_app_hidden(&mut self, id: &str) {
        let hidden = &mut self.backend.settings_mut().applications_hidden;
        if let Some(i) = hidden.iter().position(|h| h == id) {
            hidden.remove(i);
        } else {
            hidden.push(id.to_owned());
        }
        self.notify_settings_changed();
    }

    /// Settings › アプリ 「別名」: opens the alias field of app `id` with its current names.
    pub fn begin_app_alias_edit(&mut self, id: &str) {
        let current = self
            .backend
            .settings()
            .applications_aliases
            .get(id)
            .map(|names| names.join(", "))
            .unwrap_or_default();
        self.app_alias_id = Some(id.to_owned());
        self.app_alias_input = TextEdit::new(&current);
        self.app_alias_input.focused = true;
    }

    /// Saves the alias field (C# `ApplicationPreferences.Update`); empty removes the aliases.
    pub fn commit_app_alias_edit(&mut self) {
        let Some(id) = self.app_alias_id.take() else {
            return;
        };
        let names = friday_core::settings::parse_app_aliases(&self.app_alias_input.text);
        self.app_alias_input.clear();
        let aliases = &mut self.backend.settings_mut().applications_aliases;
        let changed = if names.is_empty() {
            aliases.remove(&id).is_some()
        } else {
            aliases.insert(id, names.clone()).as_ref() != Some(&names)
        };
        if changed {
            self.notify_settings_changed();
        }
    }

    /// Settings › アプリ 「再読み込み」.
    pub fn reload_apps(&mut self) {
        self.backend.reload_applications();
        self.set_hud("アプリの一覧を読み込み直しました", false);
    }

    /// Settings › 検索アクション: shows or hides fallback `id` in the launcher.
    pub fn toggle_fallback(&mut self, id: &str) {
        let disabled = &mut self.backend.settings_mut().fallbacks_disabled;
        if let Some(i) = disabled.iter().position(|d| d == id) {
            disabled.remove(i);
        } else {
            disabled.push(id.to_owned());
        }
        self.notify_settings_changed();
    }

    /// Settings › 検索アクション 「上へ」「下へ」: saves the whole shown order (C# `MoveFallback`).
    pub fn move_fallback(&mut self, id: &str, delta: isize) {
        let shown: Vec<String> = self
            .backend
            .fallback_destinations()
            .into_iter()
            .map(|(id, _)| id)
            .collect();
        let order = friday_core::palette::move_fallback(&shown, id, delta);
        if order != shown {
            self.backend.settings_mut().fallbacks_order = order;
            self.notify_settings_changed();
        }
    }

    /// Settings › 検索アクション › ブラウザ: the next of Windows' default and the registered
    /// browsers (a configured browser that is no longer installed stays in the cycle).
    pub fn cycle_browser(&mut self) {
        let keys = browser_choices(
            self.backend.settings().browser.as_deref(),
            self.backend.registered_browsers(),
        );
        let current = self.backend.settings().browser.clone();
        let i = keys
            .iter()
            .position(|(k, _)| {
                k.as_deref().map(str::to_ascii_lowercase)
                    == current.as_deref().map(str::to_ascii_lowercase)
            })
            .map_or(0, |i| (i + 1) % keys.len());
        self.backend.settings_mut().browser = keys[i].0.clone();
        self.notify_settings_changed();
    }

    /// Removes entry `index` of the excluded apps (`app`) or window titles.
    pub fn remove_clip_exclusion(&mut self, app: bool, index: usize) {
        let settings = self.backend.settings_mut();
        let list = if app {
            &mut settings.clipboard_excluded_apps
        } else {
            &mut settings.clipboard_excluded_titles
        };
        if index < list.len() {
            list.remove(index);
            self.notify_settings_changed();
        }
    }

    /// Ticks or clears `category` for 「書き出す…」.
    pub fn toggle_backup_export(&mut self, category: BackupCategory) {
        toggle_category(&mut self.backup_export, category);
    }

    /// 「書き出す…」: asks the app for the save dialog ([`Self::export_backup_to`] follows).
    pub fn request_backup_export(&mut self) {
        if self.backup_export.is_empty() {
            self.set_hud("書き出すものを 1 つ以上選んでください。", true);
        } else {
            self.backup_pick_requested = Some(true);
        }
    }

    /// 「ファイルを選ぶ…」: asks the app for the open dialog ([`Self::open_backup`] follows).
    pub fn request_backup_open(&mut self) {
        self.backup_pick_requested = Some(false);
    }

    /// Writes the ticked categories to `path` (chosen in the save dialog).
    pub fn export_backup_to(&mut self, path: &str) {
        let categories = self.backup_export.clone();
        let r = self.backend.export_backup(path, &categories);
        self.show_result(r);
    }

    /// Opens `path` for import: its categories are ticked as for export and previewed.
    pub fn open_backup(&mut self, path: &str) {
        match self.backend.open_backup(path) {
            Ok(opened) => {
                self.backup_import = opened
                    .categories
                    .iter()
                    .map(|(c, _)| *c)
                    .filter(|c| c.included_by_default())
                    .collect();
                self.backup_opened = Some(opened);
                self.backup_result.clear();
                self.refresh_backup_preview();
            }
            Err(error) => {
                self.close_backup();
                self.set_hud(error, true);
            }
        }
    }

    /// Ticks or clears `category` of the open file and updates the preview.
    pub fn toggle_backup_import(&mut self, category: BackupCategory) {
        toggle_category(&mut self.backup_import, category);
        self.refresh_backup_preview();
    }

    fn refresh_backup_preview(&mut self) {
        let categories = self.backup_import.clone();
        self.backup_preview = self.backend.preview_backup(&categories);
    }

    /// 「読み込む」: imports the ticked categories of the open file. `true` when it ran.
    pub fn import_backup(&mut self) -> bool {
        if self.backup_opened.is_none() {
            return false;
        }
        let categories = self.backup_import.clone();
        match self.backend.import_backup(&categories) {
            Ok(lines) => {
                let failed = lines.iter().any(|l| l.failed);
                self.backup_opened = None;
                self.backup_import.clear();
                self.backup_preview.clear();
                self.backup_result = lines;
                self.refresh_results();
                self.set_hud(
                    if failed {
                        "一部を読み込めませんでした"
                    } else {
                        "読み込みました"
                    },
                    failed,
                );
                true
            }
            Err(error) => {
                self.set_hud(error, true);
                false
            }
        }
    }

    /// 「キャンセル」: forgets the open file.
    pub fn close_backup(&mut self) {
        self.backend.close_backup();
        self.backup_opened = None;
        self.backup_import.clear();
        self.backup_preview.clear();
    }

    // ── Settings › Quicklinks / Commands / スニペット ───────────────────────────

    /// Opens (or closes, when already open) the inline 「〜を追加…」 form of `kind`.
    pub fn toggle_settings_form(&mut self, kind: SettingsFormKind) {
        self.settings_form_edit = None;
        self.snippet_form_show_confirmation = false;
        if self.settings_form == Some(kind) {
            self.settings_form = None;
            return;
        }
        self.settings_form = Some(kind);
        for f in &mut self.settings_form_fields {
            f.clear();
        }
        self.settings_form_fields[0].focused = true;
    }

    /// Saves the open form through the backend (`save_quicklink` / `save_custom_command` /
    /// `save_snippet`); it closes on success, and an error HUD keeps it open.
    pub fn submit_settings_form(&mut self) -> bool {
        let Some(kind) = self.settings_form else {
            return false;
        };
        let v: Vec<String> = self
            .settings_form_fields
            .iter()
            .map(|f| f.text.trim().to_owned())
            .collect();
        let required = kind.fields();
        if let Some(missing) = (0..required.len()).find(|&i| required[i].2 && v[i].is_empty()) {
            self.set_hud(format!("{}を入力してください", required[missing].0), true);
            return false;
        }
        let r = match kind {
            SettingsFormKind::Quicklink => {
                let entries = self.backend.quicklinks();
                let mut entry = if let Some(id) = &self.settings_form_edit {
                    let Some(entry) = entries.into_iter().find(|entry| entry.id == id.0) else {
                        self.set_hud("Quicklink が見つかりません", true);
                        return false;
                    };
                    entry
                } else {
                    let taken: Vec<_> = entries.into_iter().map(|entry| entry.id).collect();
                    friday_core::models::QuicklinkEntry {
                        id: unique_id("ql:user-", &taken),
                        name: String::new(),
                        link: String::new(),
                        enabled: true,
                    }
                };
                entry.name.clone_from(&v[0]);
                entry.link.clone_from(&v[1]);
                self.backend.save_quicklink(entry)
            }
            SettingsFormKind::Command => {
                let entries = self.backend.custom_commands();
                let mut entry = if let Some(id) = &self.settings_form_edit {
                    let Some(entry) = entries.into_iter().find(|entry| entry.id == id.0) else {
                        self.set_hud("Command が見つかりません", true);
                        return false;
                    };
                    entry
                } else {
                    let taken: Vec<_> = entries.into_iter().map(|entry| entry.id).collect();
                    friday_core::models::CustomCommandEntry {
                        id: unique_id("cmd:user-", &taken),
                        name: String::new(),
                        file: String::new(),
                        args: String::new(),
                        working_directory: String::new(),
                        enabled: true,
                    }
                };
                entry.name.clone_from(&v[0]);
                entry.file.clone_from(&v[1]);
                entry.args.clone_from(&v[2]);
                self.backend.save_custom_command(entry)
            }
            SettingsFormKind::Snippet => {
                let snippets = self.backend.search_snippets("");
                let edited = self
                    .settings_form_edit
                    .as_ref()
                    .and_then(|id| snippets.iter().find(|s| &s.id == id && !s.shared));
                let taken: Vec<String> = snippets.iter().map(|s| s.id.0.clone()).collect();
                self.backend.save_snippet(SnippetEntry {
                    id: edited
                        .map_or_else(|| ItemId(unique_id("snip:user-", &taken)), |s| s.id.clone()),
                    name: v[0].clone(),
                    keyword: (!v[1].is_empty()).then(|| v[1].clone()),
                    template: v[2].clone(),
                    shared: false,
                    enabled: edited.is_none_or(|s| s.enabled),
                    show_confirmation: self.snippet_form_show_confirmation,
                    arguments: Vec::new(),
                })
            }
        };
        match r {
            Ok(()) => {
                self.settings_form = None;
                for f in &mut self.settings_form_fields {
                    f.clear();
                }
                let verb = if self.settings_form_edit.take().is_some() {
                    "保存"
                } else {
                    "追加"
                };
                self.set_hud(format!("「{}」を{verb}しました", v[0]), false);
                self.refresh_results();
                true
            }
            Err(e) => {
                self.set_hud(e, true);
                false
            }
        }
    }

    fn edit_launcher_item(&mut self, id: &ItemId) -> bool {
        use friday_core::palette::definition_catalog_id;

        if self.mode == PaletteMode::Snippets {
            return self.open_snippet_editor(Some(id), false);
        }
        if let Some(id) = id.0.strip_prefix("snippet:") {
            return self.open_snippet_editor(Some(&ItemId::from(id)), false);
        }
        let form = match self.selected_search_item().filter(|item| &item.id == id) {
            Some(item) if item.kind == ItemKind::Application => {
                let Some((_, name)) = self
                    .backend
                    .application_rows()
                    .into_iter()
                    .find(|(key, _)| key == &id.0)
                else {
                    return false;
                };
                return self.show_settings_editor(
                    SettingsCategory::Applications,
                    SettingsEditor::Application(name),
                );
            }
            Some(item) if item.kind == ItemKind::Quicklink => {
                let mut matches = self.backend.quicklinks().into_iter().filter(|q| {
                    q.enabled
                        && definition_catalog_id("quicklink", "quicklinks", &q.id, &q.name) == id.0
                });
                let Some(q) = matches.next().filter(|_| matches.next().is_none()) else {
                    return false;
                };
                (
                    SettingsCategory::Quicklinks,
                    SettingsFormKind::Quicklink,
                    q.id,
                    [q.name, q.link, String::new()],
                )
            }
            Some(item) if item.kind == ItemKind::Command => {
                let mut matches = self.backend.custom_commands().into_iter().filter(|c| {
                    c.enabled && definition_catalog_id("cmd", "commands", &c.id, &c.name) == id.0
                });
                let Some(c) = matches.next().filter(|_| matches.next().is_none()) else {
                    return false;
                };
                (
                    SettingsCategory::Commands,
                    SettingsFormKind::Command,
                    c.id,
                    [c.name, c.file, c.args],
                )
            }
            _ => return false,
        };
        let (tab, kind, id, values) = form;
        self.show_settings_editor(
            tab,
            SettingsEditor::Form {
                kind,
                id: Some(ItemId(id)),
                values,
                show_confirmation: false,
            },
        )
    }

    fn show_settings_editor(&mut self, tab: SettingsCategory, editor: SettingsEditor) -> bool {
        if self.active_window == FridayWindowKind::Palette {
            self.hide_requested = true;
            self.pending_settings_editor = Some(editor.clone());
        }
        self.open_settings_tab(tab);
        self.apply_settings_editor(editor);
        true
    }

    pub fn take_settings_editor(&mut self) -> Option<SettingsEditor> {
        self.pending_settings_editor.take()
    }

    pub fn apply_settings_editor(&mut self, editor: SettingsEditor) {
        match editor {
            SettingsEditor::Application(name) => {
                self.app_filter = TextEdit::new(name);
                self.app_alias_id = None;
            }
            SettingsEditor::Form {
                kind,
                id,
                values,
                show_confirmation,
            } => {
                self.settings_form = Some(kind);
                self.settings_form_edit = id;
                self.snippet_form_show_confirmation = show_confirmation;
                for (field, value) in self.settings_form_fields.iter_mut().zip(values) {
                    *field = TextEdit::new(value);
                }
                self.settings_form_fields[0].focused = true;
                self.pending_focus = Some("settings-form-field-0".to_owned());
            }
        }
    }

    /// Opens Settings › スニペット with the form filled from snippet `id` (C# `EditSnippet` /
    /// `DuplicateSnippet`): editing keeps its ID; a duplicate of a shared one becomes a new
    /// personal snippet 「名前（コピー）」; `None` starts an empty one. The palette hides.
    pub fn open_snippet_editor(&mut self, id: Option<&ItemId>, duplicate: bool) -> bool {
        let snippet = id.and_then(|id| {
            self.backend
                .search_snippets("")
                .into_iter()
                .find(|s| &s.id == id)
        });
        match (&snippet, duplicate) {
            (None, _) if id.is_some() => return false,
            (Some(s), false) if s.shared => return false,
            (Some(s), true) if !s.shared => return false,
            _ => {}
        }
        let show_confirmation = snippet.as_ref().is_some_and(|s| s.show_confirmation);
        let values = snippet.as_ref().map_or_else(
            || [String::new(), String::new(), String::new()],
            |s| {
                [
                    if duplicate {
                        format!("{}（コピー）", s.name)
                    } else {
                        s.name.clone()
                    },
                    s.keyword.clone().unwrap_or_default(),
                    s.template.clone(),
                ]
            },
        );
        let id = if duplicate {
            None
        } else {
            snippet.map(|s| s.id)
        };
        self.show_settings_editor(
            SettingsCategory::Snippets,
            SettingsEditor::Form {
                kind: SettingsFormKind::Snippet,
                id,
                values,
                show_confirmation,
            },
        )
    }

    /// Settings › Quicklinks: enables / disables a Quicklink (persisted with `save_quicklink`).
    pub fn toggle_quicklink_enabled(&mut self, id: &str) {
        let Some(mut q) = self.backend.quicklinks().into_iter().find(|q| q.id == id) else {
            return;
        };
        q.enabled = !q.enabled;
        let r = self.backend.save_quicklink(q);
        self.report_unit(r, None);
    }

    pub fn delete_quicklink(&mut self, id: &str) {
        let r = self.backend.delete_quicklink(id);
        self.report_unit(r, Some("Quicklink を削除しました"));
    }

    pub fn delete_custom_command(&mut self, id: &str) {
        let r = self.backend.delete_custom_command(id);
        self.report_unit(r, Some("Command を削除しました"));
    }

    pub fn delete_snippet(&mut self, id: &str) {
        self.snippets_disabled_here.retain(|s| s.id.0 != id);
        let r = self.backend.delete_snippet(id);
        self.report_unit(r, Some("スニペットを削除しました"));
    }

    pub fn set_snippet_enabled(&mut self, id: &str, enabled: bool) {
        // Search skips disabled snippets on the real backend: keep the one switched off here
        // listed (switch off) so it can be turned back on in this session.
        let entry = self.settings_snippets().into_iter().find(|s| s.id.0 == id);
        let r = self.backend.set_snippet_enabled(id, enabled);
        if r.is_ok() {
            self.snippets_disabled_here.retain(|s| s.id.0 != id);
            if !enabled && let Some(mut e) = entry {
                e.enabled = false;
                self.snippets_disabled_here.push(e);
            }
        }
        self.report_unit(r, None);
    }

    /// Snippets listed in Settings: the backend's library plus those switched off in this
    /// session (which a backend search that skips disabled entries no longer returns).
    pub fn settings_snippets(&self) -> Vec<SnippetEntry> {
        let mut out = self.backend.all_snippets();
        for s in &self.snippets_disabled_here {
            match out.iter_mut().find(|o| o.id == s.id) {
                Some(o) => o.enabled = false,
                None => out.push(s.clone()),
            }
        }
        out
    }

    /// HUD for a backend `Result<(), String>` (`ok` notice optional) and a results refresh on success.
    fn report_unit(&mut self, r: Result<(), String>, ok: Option<&str>) {
        match r {
            Ok(()) => {
                if let Some(msg) = ok {
                    self.set_hud(msg, false);
                }
                self.refresh_results();
            }
            Err(e) => self.set_hud(e, true),
        }
    }

    /// 「アンインストール…」: opens or closes the inline confirmation.
    pub fn toggle_uninstall_confirm(&mut self) {
        self.uninstall_open = !self.uninstall_open;
        self.uninstall_remove_data = false;
    }

    /// Confirmed 「アンインストール」: starts it and quits Friday, or shows why it cannot.
    pub fn confirm_uninstall(&mut self) {
        match self.backend.uninstall(self.uninstall_remove_data) {
            Ok(()) => {
                self.uninstall_open = false;
                self.exit_requested = true;
            }
            Err(error) => self.set_hud(error, true),
        }
    }

    pub fn open_data_folder(&mut self) {
        let r = self.backend.open_data_folder();
        self.show_result(r);
    }

    /// Version shown in Settings › 情報 (the backend's running version, else this build's).
    pub fn display_version(&self) -> String {
        let v = self.backend.update_status().current_version;
        if v.trim().is_empty() {
            env!("CARGO_PKG_VERSION").to_owned()
        } else {
            v
        }
    }

    /// Settings › 情報 「更新を確認」 / 「再起動して更新」 (C# `UpdateButton_Click`): restarts into a
    /// staged version when one is ready, else starts a user-initiated check. Does nothing while
    /// updating is unavailable or busy (the button is disabled then). Returns `true` when the
    /// staged version is launching and the app must quit now; a refused restart shows its reason.
    pub fn press_update_button(&mut self) -> bool {
        let st = self.backend.update_status();
        if !st.enabled || st.busy {
            return false;
        }
        if st.ready_version.is_none() {
            self.backend.check_for_updates(true);
            return false;
        }
        match self.backend.restart_into_update() {
            Ok(()) => true,
            Err(err) => {
                self.set_hud(err, true);
                false
            }
        }
    }

    /// Settings › 一般 「更新を自動で確認する」 (C# `UpdateToggle_Toggled` → `MarkDirty`): flips
    /// `update_check_automatically` and saves; ignored while updating is unavailable.
    pub fn toggle_auto_update_check(&mut self) {
        if !self.backend.update_status().enabled {
            return;
        }
        let st = self.backend.settings_mut();
        st.update_check_automatically = !st.update_check_automatically;
        self.notify_settings_changed();
    }

    /// The default AI provider: `settings().ai_default_provider`, else the backend's `is_default`.
    pub fn default_ai_provider(&self) -> Option<AiProviderSummary> {
        self.default_ai_provider_in(&self.backend.ai_providers())
    }

    /// [`Self::default_ai_provider`] over an already fetched list (`ai_providers` probes PATH).
    pub fn default_ai_provider_in(
        &self,
        providers: &[AiProviderSummary],
    ) -> Option<AiProviderSummary> {
        let id = &self.backend.settings().ai_default_provider;
        let by_setting = providers
            .iter()
            .position(|p| !id.is_empty() && p.id.eq_ignore_ascii_case(id));
        by_setting
            .or_else(|| providers.iter().position(|p| p.is_default))
            .map(|i| providers[i].clone())
    }

    pub fn set_ai_default_provider(&mut self, id: &str) {
        self.backend.set_ai_default_provider(id);
        let name = self
            .backend
            .ai_providers()
            .into_iter()
            .find(|p| p.id.eq_ignore_ascii_case(id))
            .map_or_else(|| id.to_owned(), |p| p.name);
        self.hud = Some(HudNotice {
            message: format!("既定の AI を {name} にしました"),
            is_error: false,
        });
    }

    /// 「既定のモデル」 combo: steps through the enabled providers (all of them when none is on).
    pub fn cycle_ai_default_provider(&mut self) {
        let providers = self.backend.ai_providers();
        let enabled: Vec<&AiProviderSummary> = providers.iter().filter(|p| p.enabled).collect();
        let pool = if enabled.is_empty() {
            providers.iter().collect()
        } else {
            enabled
        };
        if pool.is_empty() {
            return;
        }
        let cur = self.default_ai_provider().map(|p| p.id);
        let next = cur
            .and_then(|c| pool.iter().position(|p| p.id == c))
            .map_or(0, |i| (i + 1) % pool.len());
        let id = pool[next].id.clone();
        self.set_ai_default_provider(&id);
    }

    pub fn toggle_ai_provider(&mut self, id: &str) {
        let enabled = self
            .backend
            .ai_providers()
            .iter()
            .any(|p| p.id == id && p.enabled);
        self.backend.set_ai_provider_enabled(id, !enabled);
    }

    /// Whether the latest AI turn is still being sent or streamed.
    pub fn ai_in_flight(&self) -> bool {
        self.backend
            .ai_turns()
            .last()
            .is_some_and(|t| matches!(t.status, AiTurnStatus::Sending | AiTurnStatus::Streaming))
    }

    /// Palette AI 「停止」: stops the in-flight generation.
    pub fn stop_ai(&mut self) {
        self.backend.stop_ai();
        self.hud = Some(HudNotice {
            message: "生成を停止しました".into(),
            is_error: false,
        });
    }

    /// Steps an Acrylic parameter by `delta`, clamped to its range (濃さ 20…90 / 輝度 40…100).
    pub fn step_acrylic(&mut self, which: AcrylicParam, delta: f32) {
        let (lo, hi) = which.range();
        let st = self.backend.settings_mut();
        let v = match which {
            AcrylicParam::Opacity => &mut st.acrylic_opacity,
            AcrylicParam::Luminosity => &mut st.acrylic_luminosity,
        };
        *v = (*v + delta).clamp(lo, hi);
        self.notify_settings_changed();
    }

    /// Current value of an Acrylic parameter (percent).
    pub fn acrylic_value(&self, which: AcrylicParam) -> f32 {
        let st = self.backend.settings();
        match which {
            AcrylicParam::Opacity => st.acrylic_opacity,
            AcrylicParam::Luminosity => st.acrylic_luminosity,
        }
    }

    /// Slider drag / click: sets an Acrylic parameter to `value` (clamped to its range, rounded
    /// to whole percent). `commit` persists it (`notify_settings_changed`); a drag in progress
    /// only updates memory so the live surface follows without writing `settings.json` per
    /// pointer move.
    pub fn set_acrylic(&mut self, which: AcrylicParam, value: f32, commit: bool) {
        let (lo, hi) = which.range();
        let v = if value.is_finite() {
            value.round().clamp(lo, hi)
        } else {
            lo
        };
        let st = self.backend.settings_mut();
        match which {
            AcrylicParam::Opacity => st.acrylic_opacity = v,
            AcrylicParam::Luminosity => st.acrylic_luminosity = v,
        }
        if commit {
            self.notify_settings_changed();
        }
    }

    // ── Notes ─────────────────────────────────────────────────────────────────

    /// Saves the editor buffer only while Notes is the active window: elsewhere the buffer may be
    /// stale (seeded at startup, or the notes reloaded from disk since).
    pub fn commit_note_if_open(&mut self) {
        if self.active_window == FridayWindowKind::Notes {
            self.commit_note();
        }
    }

    /// Notes 「フォルダを開く」.
    pub fn open_notes_folder(&mut self) {
        if let Err(error) = self.backend.open_notes_folder() {
            self.set_hud(error, true);
        }
    }

    /// Tasks Tab: opens the task's source note in the Notes window.
    pub fn open_task_note(&mut self, idx: usize) -> bool {
        let Some(task) = self.task_items.get(idx).cloned() else {
            return false;
        };
        let notes = self.backend.notes();
        let Some(note_idx) = notes
            .iter()
            .position(|n| n.id == task.note_id)
            .or_else(|| notes.iter().position(|n| n.title == task.note_title))
        else {
            self.hud = Some(HudNotice {
                message: format!("ノート「{}」が見つかりません", task.note_title),
                is_error: true,
            });
            return false;
        };
        // Never commit the (possibly stale) editor here: `open_window` loads the target note.
        self.active_note_idx = note_idx;
        let line = task
            .id
            .0
            .rsplit_once(':')
            .and_then(|(_, line)| line.parse().ok());
        self.note_open_action = Some(NoteOpenAction::Task {
            id: notes[note_idx].id.clone(),
            line,
        });
        self.open_window(FridayWindowKind::Notes);
        true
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

    /// Display title of the active note (`NoteTitle.DisplayTitle`), derived from the live editor
    /// buffer so an unnamed note's label follows its first line as it is typed.
    pub fn active_note_display_title(&self) -> String {
        self.backend
            .notes()
            .get(self.active_note_idx)
            .filter(|note| self.note_active_id.as_ref() == Some(&note.id))
            .map(|n| friday_core::note_title::note_display_title(&n.title, &self.note_editor.text))
            .unwrap_or_else(|| "Notes".to_owned())
    }

    /// Applies a Markdown format to the editor selection (toolbar button or shortcut), marking
    /// the note dirty. Inline formats wrap the selection (a placeholder when nothing is
    /// selected) and unwrap it when the markers already surround it; headings toggle the
    /// current line's `#` prefix. Returns `true` (the edit always applies).
    pub fn apply_note_format(&mut self, fmt: NoteFormat) -> bool {
        if !self.has_active_note() || !self.backend.settings().notes_render_markdown {
            return false;
        }
        if let Some(format) = fmt.line_format() {
            return self.apply_note_edit(|text, start, length| {
                friday_core::note_editing::format_line(text, start, length, format)
            });
        }
        self.apply_note_inline(fmt)
    }

    // ── Tiles ─────────────────────────────────────────────────────────────────

    pub fn current_tile_tab(&self) -> Option<&friday_core::models::TileTab> {
        let tabs = self.backend.tile_tabs();
        tabs.get(self.active_tile_tab.min(tabs.len().saturating_sub(1)))
    }

    pub fn set_tile_size(&mut self, size: TileSize) {
        if self.tiles_read_only() {
            return;
        }
        let idx = self.active_tile_tab;
        if let Some(tab) = self.backend.tile_tabs_mut().get_mut(idx) {
            tab.size = size;
            self.commit_tiles();
        }
    }

    /// Adds a tab with a generated 「タブ n」 name at once (programmatic; the UI asks for the name
    /// first through [`Self::begin_tile_tab_add`]).
    pub fn add_tile_tab(&mut self) {
        self.add_tile_tab_named(None);
    }

    /// 「タブを追加…」 / ＋ / Ctrl+T: the name dialog prefilled with 「新しいタブ」, all selected
    /// (C# `TileWindow.PageNameAsync(create: true)`, TileWindow.xaml.cs:1288). The dialog's target
    /// index is the new tab's (`tabs.len()`), so [`Self::commit_tile_tab_rename`] creates it.
    pub fn begin_tile_tab_add(&mut self) {
        if self.tiles_read_only() {
            return;
        }
        let n = self.backend.tile_tabs().len();
        if n >= TILE_MAX_TABS {
            self.tile_menu_open = false;
            self.set_hud(format!("タブは {TILE_MAX_TABS} 個までです"), true);
            return;
        }
        let mut edit = TextEdit::new("新しいタブ");
        edit.focused = true;
        edit.set_selection(0, edit.text.len());
        self.tile_menu_open = false;
        self.tile_context = None;
        self.tile_tab_context = None;
        self.tile_dialog_error = None;
        self.tile_tab_rename = Some((n, edit));
    }

    fn add_tile_tab_named(&mut self, name: Option<String>) {
        if self.tiles_read_only() {
            return;
        }
        if self.backend.tile_tabs().len() >= TILE_MAX_TABS {
            self.set_hud(format!("タブは {TILE_MAX_TABS} 個までです"), true);
            return;
        }
        // Settings › タイルランチャー 「新しいタブのマスの大きさ」 (小 / 標準 / 大).
        let size = [TileSize::Small, TileSize::Standard, TileSize::Large]
            [self.mock_choice("tile.size", 1).min(2)];
        let new_idx = {
            let tabs = self.backend.tile_tabs_mut();
            // Ids and default names stay unique after tabs were deleted.
            let n = (tabs.len() + 1..)
                .find(|n| {
                    let (id, name) = (format!("tab:new-{n}"), format!("タブ {n}"));
                    !tabs.iter().any(|t| t.id == id || t.name == name)
                })
                .unwrap_or(tabs.len() + 1);
            tabs.push(friday_core::models::TileTab {
                id: format!("tab:new-{n}"),
                name: name.unwrap_or_else(|| format!("タブ {n}")),
                columns: 5,
                rows: 3,
                size,
                slots: vec![None; 15],
            });
            tabs.len() - 1
        };
        self.select_tile_tab(new_idx);
        self.commit_tiles();
    }

    /// Saves the edited tabs (C# `ChangeAsync`): a save that works clears the status bar
    /// (`SetStatus("")`); one that fails says so and the board stays as saved on disk.
    pub fn commit_tiles(&mut self) -> bool {
        match self.backend.notify_tiles_changed() {
            Ok(()) => {
                self.hud = None;
                true
            }
            Err(error) => {
                let n = self.backend.tile_tabs().len();
                self.active_tile_tab = self.active_tile_tab.min(n.saturating_sub(1));
                self.set_hud(
                    format!("保存できません。変更は反映していません: {error}"),
                    true,
                );
                false
            }
        }
    }

    // ── Tile Launcher chrome: menu, dialogs, context menu ─────────────────────

    /// Closes every transient Tile Launcher overlay (menu, context menu, dialogs, forms).
    pub fn close_tile_overlays(&mut self) {
        self.tile_menu_open = false;
        self.tile_context = None;
        self.tile_tab_context = None;
        self.tile_dialog = None;
        self.tile_dialog_error = None;
        self.tile_editor = None;
        self.tile_tab_rename = None;
    }

    /// Whether a modal Tile Launcher layer (dialog, form, rename) owns the window.
    pub fn tile_modal_open(&self) -> bool {
        self.tile_dialog.is_some() || self.tile_editor.is_some() || self.tile_tab_rename.is_some()
    }

    /// Mouse wheel over the Tile Launcher (C# `Root_PointerWheelChanged`): Ctrl steps the tile
    /// size, otherwise the wheel switches tabs (up = previous). Menus and dialogs keep the wheel,
    /// as does a grid that scrolls when `over_grid`. The open search bar keeps only the wheel over
    /// itself (it is not inside the content that routes here), like C#'s `SearchPanel` check.
    /// `dy` is positive when the wheel turns up. Returns whether the wheel was consumed.
    pub fn wheel_tiles(&mut self, dy: f32, ctrl: bool, precise: bool, over_grid: bool) -> bool {
        const PRECISE_STEP: f32 = 48.0;
        if dy == 0.0
            || self.tile_modal_open()
            || self.tile_menu_open
            || self.tile_context.is_some()
            || self.tile_tab_context.is_some()
        {
            return false;
        }
        let step: isize = if precise {
            self.tile_wheel_accum += dy;
            if self.tile_wheel_accum.abs() < PRECISE_STEP {
                return ctrl || !(over_grid && self.tile_grid_overflow);
            }
            let up = self.tile_wheel_accum > 0.0;
            self.tile_wheel_accum = 0.0;
            if up { 1 } else { -1 }
        } else if dy > 0.0 {
            1
        } else {
            -1
        };
        if ctrl {
            let sizes = [TileSize::Small, TileSize::Standard, TileSize::Large];
            if let Some(cur) = self.current_tile_tab().map(|t| t.size)
                && let Some(i) = sizes.iter().position(|z| *z == cur)
            {
                let next = i.saturating_add_signed(step).min(sizes.len() - 1);
                if next != i {
                    self.set_tile_size(sizes[next]);
                }
            }
            return true;
        }
        let n = self.backend.tile_tabs().len();
        if n <= 1 || (over_grid && self.tile_grid_overflow) {
            return false;
        }
        let cur = self.active_tile_tab.min(n - 1);
        let next = cur.saturating_add_signed(-step).min(n - 1);
        if next != cur {
            self.select_tile_tab(next);
        }
        true
    }

    pub fn toggle_tile_menu(&mut self) {
        let open = !self.tile_menu_open;
        self.tile_context = None;
        self.tile_menu_open = open;
    }

    /// Runs one ⋯ menu item.
    pub fn run_tile_menu(&mut self, item: TileMenuItem) {
        self.tile_menu_open = false;
        match item {
            TileMenuItem::AddToEmpty => self.register_in_first_empty(),
            TileMenuItem::Search => self.open_tile_search(),
            TileMenuItem::GridSize => self.open_tile_grid_dialog(),
            TileMenuItem::NewTab => self.begin_tile_tab_add(),
            TileMenuItem::RenameTab => self.begin_tile_tab_rename(self.active_tile_tab),
            TileMenuItem::CloseTab => self.request_close_tile_tab_confirmed(self.active_tile_tab),
            TileMenuItem::Settings => self.open_tile_settings(),
        }
    }

    /// Ctrl+F / ⋯ › 登録を探す…: the bottom search bar over the grid, empty and first-hit selected.
    pub fn open_tile_search(&mut self) {
        self.tile_menu_open = false;
        self.tile_context = None;
        self.tile_tab_context = None;
        self.tile_search_open = true;
        self.tile_search.clear();
        self.tile_search_selected = (0, String::new());
    }

    /// Closes the Ctrl+F bar and forgets its query.
    pub fn close_tile_search(&mut self) {
        self.tile_search_open = false;
        self.tile_search.clear();
        self.tile_search_selected = (0, String::new());
    }

    /// Highlighted Ctrl+F result: the stored index while the query is unchanged, else the first.
    pub fn tile_search_selection(&self, hits: usize) -> usize {
        let (idx, query) = &self.tile_search_selected;
        if hits == 0 || *query != self.tile_search.text {
            0
        } else {
            (*idx).min(hits - 1)
        }
    }

    /// Up / Down in the Ctrl+F field (C# `SearchBox_KeyDown`, clamped at both ends).
    pub fn move_tile_search_selection(&mut self, delta: isize, hits: usize) {
        if hits == 0 {
            return;
        }
        let cur = self.tile_search_selection(hits) as isize;
        let next = (cur + delta).clamp(0, hits as isize - 1) as usize;
        self.tile_search_selected = (next, self.tile_search.text.clone());
    }

    /// Ctrl+Enter on a Ctrl+F result (C# `JumpTo`): shows that tab and selects the tile without
    /// opening it.
    pub fn jump_to_tile(&mut self, tab: usize, slot: usize) {
        self.select_tile_tab(tab);
        self.selected_tile_slot = slot;
        self.tile_keyboard_focus = true;
        self.close_tile_search();
    }

    /// Right-click on tab `idx` (ADR-0198): selects it, then offers rename / delete.
    pub fn open_tile_tab_context(&mut self, idx: usize, at: [f32; 2]) {
        if self.tiles_read_only() {
            return;
        }
        self.tile_menu_open = false;
        self.tile_context = None;
        self.select_tile_tab(idx);
        self.tile_tab_context = Some((idx, at));
    }

    /// Ctrl+, / ⋯ › 設定: Settings on the タイルランチャー category.
    pub fn open_tile_settings(&mut self) {
        self.close_tile_overlays();
        self.open_window(FridayWindowKind::Settings);
        self.navigate_settings(crate::state::SettingsCategory::TileLauncher);
    }

    /// ⋯ › 空きマスに登録: the add form on the first empty slot (reading order).
    pub fn register_in_first_empty(&mut self) {
        let Some(tab) = self.current_tile_tab() else {
            return;
        };
        let cells = tab.columns * tab.rows;
        let first = (0..cells).find(|i| tab.slots.get(*i).is_none_or(Option::is_none));
        match first {
            // C# `RegisterButton` submenu: ファイル / フォルダ / URL・パス for the first empty slot.
            Some(idx) => self.open_tile_register_choices(idx, None, true),
            None => self.set_hud("空きマスがありません。マスの数を増やしてください", true),
        }
    }

    /// Register choices for empty slot `idx` (C# `ShowRegisterChoices`): ファイルを選ぶ… /
    /// フォルダを選ぶ… and, with `include_text`, URL・パスを入力…. `at` is the pointer; `None`
    /// anchors the menu under the slot (keyboard / click, like the C# flyout on the button).
    pub fn open_tile_register_choices(
        &mut self,
        idx: usize,
        at: Option<[f32; 2]>,
        include_text: bool,
    ) {
        if self.tiles_read_only() {
            return;
        }
        if self.tile_pick.is_some() {
            return;
        }
        self.tile_menu_open = false;
        self.tile_tab_context = None;
        self.tile_context_sub = false;
        self.selected_tile_slot = idx;
        let at = at.unwrap_or_else(|| self.tile_cell_anchor(idx));
        self.tile_context_text = include_text;
        self.tile_context = Some((idx, at));
    }

    /// Bottom-left corner of slot `idx` in window points (board padding, title bar, tab row).
    fn tile_cell_anchor(&self, idx: usize) -> [f32; 2] {
        use crate::tokens::dim;
        let Some(tab) = self.current_tile_tab() else {
            return [8.0, 8.0];
        };
        let (cw, ch) = tab.size.cell_dims();
        let cols = tab.columns.max(1);
        let (r, c) = ((idx / cols) as f32, (idx % cols) as f32);
        let gap = dim::TILE_BOARD_GAP;
        let top = dim::TILE_TITLEBAR_HEIGHT + dim::TILE_TAB_HEIGHT + gap;
        [
            dim::TILE_BOARD_PADDING + c * (cw + gap),
            top + r * (ch + gap) + ch + 2.0,
        ]
    }

    /// ファイルを選ぶ… / フォルダを選ぶ… on empty slot `slot` (C# `PickAsync`): files allow several
    /// at once (filled into the empty slots from `slot` on), folders one.
    pub fn begin_tile_pick(&mut self, slot: usize, folder: bool) {
        if self.tiles_read_only() {
            return;
        }
        self.tile_context = None;
        self.tile_menu_open = false;
        if self.tile_pick.is_some() || self.tile_modal_open() {
            return;
        }
        self.tile_pick = Some(TilePick {
            folder,
            multiple: !folder,
            target: TilePickTarget::Register {
                tab: self.active_tile_tab,
                slot,
            },
            shown: false,
        });
    }

    /// ファイルを選ぶ… / フォルダを選ぶ… inside the 登録 form (C# `EditAsync.ChooseAsync`): one path.
    pub fn begin_tile_editor_pick(&mut self, folder: bool) {
        if self.tiles_read_only() {
            return;
        }
        if self.tile_pick.is_some() || self.tile_editor.is_none() {
            return;
        }
        self.tile_pick = Some(TilePick {
            folder,
            multiple: false,
            target: TilePickTarget::Editor,
            shown: false,
        });
    }

    /// The host shows the OS picker for a waiting request: `(folder, multiple)`, once.
    pub fn take_tile_pick_request(&mut self) -> Option<(bool, bool)> {
        let pick = self.tile_pick.as_mut().filter(|p| !p.shown)?;
        pick.shown = true;
        Some((pick.folder, pick.multiple))
    }

    /// The OS picker answered (C# `PickAsync` / `PickPathsAsync` / `ChangeAsync`): cancel does
    /// nothing; an error leaves path entry as the way in; picked paths register (or fill the form).
    pub fn finish_tile_pick(&mut self, result: Result<Vec<String>, String>) {
        let Some(pick) = self.tile_pick.take() else {
            return;
        };
        let Ok(paths) = result else {
            self.set_hud(
                "選択画面を開けませんでした。パスを入力して登録できます。",
                true,
            );
            return;
        };
        if paths.is_empty() {
            return;
        }
        match pick.target {
            TilePickTarget::Editor => {
                let Some(ed) = self.tile_editor.as_mut() else {
                    return;
                };
                let picked = paths[0].clone();
                ed.path.replace_text(picked.clone());
                ed.known_path = Some(picked.clone());
                ed.known_folder = Some(pick.folder);
                if ed.name.text.trim().is_empty() {
                    ed.name
                        .replace_text(friday_core::tile_sizing::default_tile_name(
                            &picked,
                            pick.folder,
                        ));
                }
            }
            TilePickTarget::Register { tab, slot } => {
                if !paths.iter().all(|p| is_supported_tile_path(p)) {
                    self.set_hud(
                        "実際のファイル・フォルダ・ショートカットを選んでください。",
                        true,
                    );
                    return;
                }
                let entries: Vec<_> = paths
                    .iter()
                    .map(|path| {
                        let name = friday_core::tile_sizing::default_tile_name(path, pick.folder);
                        friday_core::models::TileSlot {
                            icon: tile_icon_hint(&name, path, pick.folder),
                            name,
                            path: path.clone(),
                            folder: Some(pick.folder),
                        }
                    })
                    .collect();
                let Some(t) = self.backend.tile_tabs_mut().get_mut(tab) else {
                    return;
                };
                if friday_core::tile_sizing::add_tile_slots(&mut t.slots, slot, entries) {
                    self.commit_tiles();
                } else {
                    self.set_hud("空きマスが足りません。別のタブへ登録してください。", true);
                }
            }
        }
    }

    /// Pin button: keeps the window from auto-hiding while the pointer is away.
    pub fn toggle_tile_pin(&mut self) {
        self.tile_pinned = !self.tile_pinned;
        self.tile_pin_anim = self.tile_pin_anim.wrapping_add(1).max(1);
    }

    /// Right-click on slot `idx`: selects it and opens its context menu at `at`.
    pub fn open_tile_context(&mut self, idx: usize, at: [f32; 2]) {
        // C# `ContextRequested`: an empty cell offers only registering, so read-only shows nothing.
        let occupied = self
            .current_tile_tab()
            .and_then(|t| t.slots.get(idx))
            .is_some_and(Option::is_some);
        if !occupied && self.tiles_read_only() {
            return;
        }
        self.tile_menu_open = false;
        self.tile_context_sub = false;
        self.selected_tile_slot = idx;
        self.tile_context_text = true;
        self.tile_context = Some((idx, at));
    }

    /// Delete / 登録を解除: asks first (the default button is Cancel). Empty slots do nothing.
    pub fn request_delete_tile(&mut self, idx: usize) {
        if self.tiles_read_only() {
            return;
        }
        let occupied = self
            .current_tile_tab()
            .and_then(|t| t.slots.get(idx))
            .is_some_and(Option::is_some);
        self.tile_context = None;
        if occupied {
            self.selected_tile_slot = idx;
            self.tile_dialog_error = None;
            self.tile_dialog = Some(TileDialog::ConfirmDeleteTile { slot: idx });
        }
    }

    /// Tab ✕ / タブを削除: a tab with registered tiles asks first; an empty tab just closes.
    pub fn request_close_tile_tab(&mut self, idx: usize) {
        if self.tiles_read_only() {
            return;
        }
        let Some(tab) = self.backend.tile_tabs().get(idx) else {
            return;
        };
        if self.backend.tile_tabs().len() <= 1 {
            self.set_hud("最後のタブは削除できません", true);
            return;
        }
        let occupied = tab.slots.iter().any(Option::is_some);
        // C# ✕: the tab is selected first, so its confirmation shows over its own tiles and the
        // tab after it (or the last one) is selected once it is gone.
        if self.active_tile_tab != idx {
            self.select_tile_tab(idx);
        }
        if occupied {
            self.tile_menu_open = false;
            self.tile_dialog_error = None;
            self.tile_dialog = Some(TileDialog::ConfirmCloseTab { tab: idx });
        } else {
            self.close_tile_tab(idx);
        }
    }

    /// 「タブを削除…」 from the ⋯ menu or a tab's right-click menu: always asks first, even for an
    /// empty tab (C# `RemovePageAsync(confirmEmpty: true)`; only the ✕ skips it for empty tabs).
    pub fn request_close_tile_tab_confirmed(&mut self, idx: usize) {
        if self.tiles_read_only() {
            return;
        }
        if self.backend.tile_tabs().get(idx).is_none() {
            return;
        }
        if self.backend.tile_tabs().len() <= 1 {
            self.set_hud("最後のタブは削除できません", true);
            return;
        }
        self.tile_menu_open = false;
        self.tile_tab_context = None;
        self.tile_dialog_error = None;
        self.tile_dialog = Some(TileDialog::ConfirmCloseTab { tab: idx });
    }

    /// The destructive button of a confirmation dialog (登録を解除 / 削除).
    pub fn confirm_tile_dialog(&mut self) {
        match self.tile_dialog.take() {
            Some(TileDialog::ConfirmDeleteTile { slot }) => {
                self.delete_tile(slot);
            }
            Some(TileDialog::ConfirmCloseTab { tab }) => self.close_tile_tab(tab),
            other => self.tile_dialog = other,
        }
        self.tile_dialog_error = None;
    }

    /// Esc on a modal tile layer (rune's modal dismissal): closes the top form or dialog.
    pub fn dismiss_tile_modal(&mut self) {
        if self.tile_editor.take().is_some() || self.tile_tab_rename.take().is_some() {
            return;
        }
        self.cancel_tile_dialog();
    }

    /// キャンセル / Esc on any tile dialog.
    pub fn cancel_tile_dialog(&mut self) {
        self.tile_dialog = None;
        self.tile_dialog_error = None;
    }

    /// 「マスの数と大きさ…」 (C# `Layout_Click`): the dialog edits a draft that 適用 commits.
    pub fn open_tile_grid_dialog(&mut self) {
        if self.tiles_read_only() {
            return;
        }
        self.close_tile_overlays();
        self.tile_grid_draft = self.current_tile_tab().map(|t| (t.columns, t.rows, t.size));
        self.tile_dialog = Some(TileDialog::GridSize);
    }

    /// 小 / 標準 / 大 in the dialog (draft only).
    pub fn set_tile_grid_draft_size(&mut self, size: TileSize) {
        if let Some(draft) = self.tile_grid_draft.as_mut() {
            draft.2 = size;
            self.tile_dialog_error = None;
        }
    }

    /// 適用 (C# `Layout_Click` `Validate` + `Resize`): a shrink that would push a registered tile
    /// out of range is refused in the dialog; otherwise the tab is resized in place (positions
    /// kept) and the dialog closes.
    pub fn apply_tile_grid(&mut self) -> bool {
        let Some((cols, rows, size)) = self.tile_grid_draft else {
            return false;
        };
        let idx = self.active_tile_tab;
        let Some(tab) = self.backend.tile_tabs().get(idx) else {
            return false;
        };
        let Some(slots) = relayout_tile_slots(&tab.slots, tab.columns, cols, rows) else {
            self.tile_dialog_error = Some(
                "登録済みのマスが範囲外になります。先に別のマスへ移動してください。".to_owned(),
            );
            return false;
        };
        let (old_cols, old_sel) = (tab.columns.max(1), self.selected_tile_slot);
        if let Some(tab) = self.backend.tile_tabs_mut().get_mut(idx) {
            tab.columns = cols;
            tab.rows = rows;
            tab.size = size;
            tab.slots = slots;
        }
        self.selected_tile_slot =
            (old_sel / old_cols).min(rows - 1) * cols + (old_sel % old_cols).min(cols - 1);
        self.tile_grid_draft = None;
        self.cancel_tile_dialog();
        self.commit_tiles()
    }

    /// Resizes the active tab to `cols` × `rows` (each 1…20), keeping every tile's row and
    /// column. A shrink that would drop a registered tile is refused with an inline message.
    pub fn set_tile_grid(&mut self, cols: usize, rows: usize) -> bool {
        let (cols, rows) = (cols.clamp(1, TILE_GRID_MAX), rows.clamp(1, TILE_GRID_MAX));
        let idx = self.active_tile_tab;
        let Some(tab) = self.backend.tile_tabs().get(idx) else {
            return false;
        };
        if (tab.columns, tab.rows) == (cols, rows) {
            return false;
        }
        let Some(slots) = relayout_tile_slots(&tab.slots, tab.columns, cols, rows) else {
            self.tile_dialog_error =
                Some("登録済みのマスがはみ出すため、これ以上小さくできません".to_owned());
            return false;
        };
        // The selection keeps its row and column too (clamped into the new grid).
        let (sel_r, sel_c) = (
            self.selected_tile_slot / tab.columns.max(1),
            self.selected_tile_slot % tab.columns.max(1),
        );
        if let Some(tab) = self.backend.tile_tabs_mut().get_mut(idx) {
            tab.columns = cols;
            tab.rows = rows;
            tab.slots = slots;
        }
        self.selected_tile_slot = sel_r.min(rows - 1) * cols + sel_c.min(cols - 1);
        self.tile_dialog_error = None;
        self.commit_tiles()
    }

    /// Grid dialog steppers: adds `dc` columns and `dr` rows to the draft (1…20 each).
    pub fn step_tile_grid(&mut self, dc: isize, dr: isize) -> bool {
        let Some((c, r, size)) = self.tile_grid_draft else {
            return false;
        };
        let cols = c.saturating_add_signed(dc).clamp(1, TILE_GRID_MAX);
        let rows = r.saturating_add_signed(dr).clamp(1, TILE_GRID_MAX);
        self.tile_grid_draft = Some((cols, rows, size));
        self.tile_dialog_error = None;
        (cols, rows) != (c, r)
    }

    /// 「別のマスへ移動…」 (C# `MoveAsync`): the destination list preset to the tile's own slot.
    pub fn open_tile_move_dialog(&mut self, idx: usize) {
        if self.tiles_read_only() {
            return;
        }
        let occupied = self
            .current_tile_tab()
            .and_then(|t| t.slots.get(idx))
            .is_some_and(Option::is_some);
        self.tile_context = None;
        self.tile_context_sub = false;
        if !occupied {
            return;
        }
        self.selected_tile_slot = idx;
        self.tile_dialog_error = None;
        self.tile_dialog = Some(TileDialog::MoveTile {
            slot: idx,
            target: idx,
            open: false,
        });
    }

    /// First empty slot of tab `tab` in reading order.
    pub fn first_empty_slot(&self, tab: usize) -> Option<usize> {
        let t = self.backend.tile_tabs().get(tab)?;
        (0..t.columns * t.rows).find(|i| t.slots.get(*i).is_none_or(Option::is_none))
    }

    /// The move dialog's 移動 (C# `MoveAsync`): the two slots of the tab swap (an empty target
    /// just receives the tile); the position of the other tiles never changes.
    pub fn apply_tile_move(&mut self) -> bool {
        let Some(TileDialog::MoveTile { slot, target, .. }) = self.tile_dialog else {
            return false;
        };
        self.cancel_tile_dialog();
        let tab = self.active_tile_tab;
        self.swap_tiles((tab, slot), (tab, target))
    }

    /// 「別のタブへ移動」 (C# `TileMenu`): the tile goes to the first empty slot of tab `dest`;
    /// without one the status bar says so and nothing changes.
    pub fn move_tile_to_tab(&mut self, slot: usize, dest: usize) -> bool {
        if self.tiles_read_only() {
            return false;
        }
        self.tile_context = None;
        self.tile_context_sub = false;
        let from = self.active_tile_tab;
        let Some(empty) = self.first_empty_slot(dest) else {
            self.set_hud("空きマスが足りません。別のタブへ登録してください。", true);
            return false;
        };
        self.swap_tiles((from, slot), (dest, empty))
    }

    /// C# `TileBoard.Swap`: exchanges two slots, possibly of different tabs (grows a short slot
    /// list to its grid first). Never compacts; the selected tab does not change.
    pub fn swap_tiles(&mut self, from: (usize, usize), to: (usize, usize)) -> bool {
        if self.tiles_read_only() {
            return false;
        }
        if from == to {
            return false;
        }
        let tabs = self.backend.tile_tabs_mut();
        for (tab, slot) in [from, to] {
            let Some(t) = tabs.get_mut(tab) else {
                return false;
            };
            let cells = (t.columns * t.rows).max(t.slots.len());
            if slot >= cells {
                return false;
            }
            if t.slots.len() < cells {
                t.slots.resize(cells, None);
            }
        }
        let moved = tabs[from.0].slots[from.1].take();
        let displaced = std::mem::replace(&mut tabs[to.0].slots[to.1], moved);
        tabs[from.0].slots[from.1] = displaced;
        self.commit_tiles()
    }

    /// The tab list's scroll as `(offset, max, viewport)` in points (C# `HorizontalOffset`,
    /// `ScrollableWidth`, `ViewportWidth`).
    #[must_use]
    pub fn tile_tab_scroll(&self) -> (f32, f32, f32) {
        let offset = (self.tile_tab_view[0] - self.tile_tab_content[0]).max(0.0);
        let max = (self.tile_tab_content[2] - self.tile_tab_view[2]).max(0.0);
        (offset, max, self.tile_tab_view[2])
    }

    /// C# `UpdateTabScroll`: `(overflow, can_scroll_left, can_scroll_right)`. While the tabs
    /// overflow, `<` takes its place (shown only when it can scroll) and `＋` becomes `>` until the
    /// right end is reached.
    #[must_use]
    pub fn tile_tab_overflow(&self) -> (bool, bool, bool) {
        let (offset, max, viewport) = self.tile_tab_scroll();
        let overflow = viewport > 0.0 && max > 0.5;
        (
            overflow,
            overflow && offset > 0.5,
            overflow && offset < max - 0.5,
        )
    }

    /// Run by the window's poll: brings the chosen tab into view once the strip has been laid out
    /// (C# `SettleTabScroll` -> `ScrollIntoView`).
    pub fn tile_tab_tick(&mut self, tx: &mut Tx) -> bool {
        if !self.tile_tab_reveal || self.tile_tab_view[2] <= 0.0 {
            return false;
        }
        self.tile_tab_reveal = false;
        tx.scroll_into_view_in(
            "tiles-tab-scroll",
            format!("tile-tab-{}", self.active_tile_tab),
        );
        true
    }

    pub fn close_tile_tab(&mut self, idx: usize) {
        let len = self.backend.tile_tabs().len();
        if len <= 1 || idx >= len {
            self.hud = Some(HudNotice {
                message: "最後のタブは閉じられません".into(),
                is_error: true,
            });
            return;
        }
        self.backend.tile_tabs_mut().remove(idx);
        let new_len = self.backend.tile_tabs().len();
        if self.active_tile_tab >= new_len || self.active_tile_tab > idx {
            self.active_tile_tab = self.active_tile_tab.saturating_sub(1);
        }
        self.tile_hovered_tab = None;
        self.selected_tile_slot = 0;
        self.commit_tiles();
    }

    pub fn select_tile_tab(&mut self, idx: usize) {
        self.active_tile_tab = idx;
        // C# reuses the tile buttons across tabs, so the focused cell keeps its index (clamped to
        // the new tab's grid).
        let cells = self
            .current_tile_tab()
            .map_or(1, |t| (t.columns * t.rows).max(1));
        self.selected_tile_slot = self.selected_tile_slot.min(cells - 1);
        self.tile_hovered_slot = None;
        self.tile_editor = None;
        self.tile_context = None;
        self.tile_tab_context = None;
        // Keep the chosen tab inside the visible part of the strip.
        self.tile_tab_reveal = true;
    }

    /// Slot `idx` of the active tab, growing the tab's slot list to its grid first (a saved
    /// tab may list fewer slots than `columns * rows`).
    fn tile_slot_mut(&mut self, idx: usize) -> Option<&mut Option<friday_core::models::TileSlot>> {
        let tab_idx = self.active_tile_tab;
        let tab = self.backend.tile_tabs_mut().get_mut(tab_idx)?;
        let cells = (tab.columns * tab.rows).max(tab.slots.len());
        if idx >= cells {
            return None;
        }
        if tab.slots.len() < cells {
            tab.slots.resize(cells, None);
        }
        tab.slots.get_mut(idx)
    }

    /// Opens the add / edit form for slot `idx` of the active tab (prefilled when occupied).
    pub fn open_tile_editor(&mut self, idx: usize) {
        if self.tiles_read_only() {
            return;
        }
        let existing = self
            .current_tile_tab()
            .and_then(|t| t.slots.get(idx).cloned().flatten());
        self.selected_tile_slot = idx;
        self.tile_menu_open = false;
        self.tile_context = None;
        let mut name = TextEdit::new(existing.as_ref().map_or("", |s| s.name.as_str()));
        name.focused = true;
        self.tile_editor = Some(TileEditor {
            tab: self.active_tile_tab,
            slot: idx,
            name,
            path: TextEdit::new(existing.as_ref().map_or("", |s| s.path.as_str())),
            known_path: existing.as_ref().map(|s| s.path.clone()),
            known_folder: existing.as_ref().and_then(|s| s.folder),
            is_new: existing.is_none(),
        });
    }

    /// 保存 in the 登録 form (C# `EditAsync`): the target must be a supported path or web URL
    /// (the message stays in the dialog), the name falls back to `TileTarget.DefaultName`, and the
    /// kind is kept only for a path the picker / the old entry vouched for.
    pub fn save_tile_editor(&mut self) -> bool {
        let Some(ed) = self.tile_editor.as_ref() else {
            return false;
        };
        let path = ed.path.text.trim().trim_matches('"').to_owned();
        if !friday_core::tile_sizing::is_supported_tile_target(&path) {
            self.tile_dialog_error = Some(
                "絶対パス、または http / https の URL を入力してください。共有フォルダのパスも使えます。"
                    .to_owned(),
            );
            return false;
        }
        let web = friday_core::tile_sizing::is_web_target(&path);
        let folder = if web || ed.known_path.as_deref() != Some(path.as_str()) {
            None
        } else {
            ed.known_folder
        };
        let name = match ed.name.text.trim() {
            "" => friday_core::tile_sizing::default_tile_name(&path, folder == Some(true)),
            n => n.to_owned(),
        };
        let (tab, slot_idx) = (ed.tab, ed.slot);
        let slot = friday_core::models::TileSlot {
            icon: tile_icon_hint(&name, &path, folder == Some(true)),
            name,
            path,
            folder,
        };
        self.active_tile_tab = tab;
        let Some(cell) = self.tile_slot_mut(slot_idx) else {
            self.tile_editor = None;
            return false;
        };
        *cell = Some(slot);
        self.tile_editor = None;
        self.tile_dialog_error = None;
        self.selected_tile_slot = slot_idx;
        self.commit_tiles()
    }

    /// Removes the tile in slot `idx` of the active tab (empty slots are left alone). Like every
    /// saved change it clears the status bar (C# `RemoveAsync` -> `ChangeAsync`; no notice).
    pub fn delete_tile(&mut self, idx: usize) -> bool {
        let Some(cell) = self.tile_slot_mut(idx) else {
            return false;
        };
        if cell.take().is_none() {
            return false;
        }
        self.tile_editor = None;
        self.commit_tiles()
    }

    /// Starts renaming tab `idx` in place.
    pub fn begin_tile_tab_rename(&mut self, idx: usize) {
        if self.tiles_read_only() {
            return;
        }
        let Some(name) = self.backend.tile_tabs().get(idx).map(|t| t.name.clone()) else {
            return;
        };
        let mut edit = TextEdit::new(name);
        edit.focused = true;
        edit.set_selection(0, edit.text.len());
        self.tile_menu_open = false;
        self.tile_context = None;
        self.tile_tab_context = None;
        self.tile_dialog_error = None;
        self.tile_tab_rename = Some((idx, edit));
    }

    /// Saves the tab-name dialog (C# `PageNameAsync`): an empty name shows
    /// 「タブ名を入力してください。」 and keeps the dialog open; names are capped at 30 characters
    /// (`MaxLength = 30`). A target past the last tab creates a new tab and selects it.
    pub fn commit_tile_tab_rename(&mut self) -> bool {
        let Some((idx, edit)) = self.tile_tab_rename.take() else {
            return false;
        };
        let name: String = edit.text.trim().chars().take(TILE_TAB_NAME_MAX).collect();
        if name.is_empty() {
            self.tile_dialog_error = Some("タブ名を入力してください。".to_owned());
            self.tile_tab_rename = Some((idx, edit));
            return false;
        }
        self.tile_dialog_error = None;
        if idx >= self.backend.tile_tabs().len() {
            self.add_tile_tab_named(Some(name));
            return true;
        }
        let Some(tab) = self.backend.tile_tabs_mut().get_mut(idx) else {
            return false;
        };
        tab.name = name;
        self.commit_tiles()
    }

    /// Closes the tab-name dialog without saving.
    pub fn cancel_tile_tab_rename(&mut self) {
        self.tile_tab_rename = None;
        self.tile_dialog_error = None;
    }

    /// A click / Enter on slot `idx` (C# `TileButton.Click`): opens a registered tile, or offers
    /// the ファイル / フォルダ choices on an empty one. Returns whether a tile was launched.
    pub fn activate_tile(&mut self, idx: usize) -> bool {
        self.selected_tile_slot = idx;
        let occupied = self
            .current_tile_tab()
            .and_then(|t| t.slots.get(idx))
            .is_some_and(Option::is_some);
        if occupied {
            self.open_tile_entry_at(self.active_tile_tab, idx)
        } else {
            self.open_tile_register_choices(idx, None, false);
            false
        }
    }

    /// Opens the entry in slot `idx` of tab `tab` (C# `OpenAsync`); the tab need not be the
    /// shown one (a Ctrl+F result opens without switching). A launch that works shows nothing; a
    /// failure puts the reason on the status bar. Returns whether it launched.
    pub fn open_tile_entry_at(&mut self, tab: usize, idx: usize) -> bool {
        let slot = self
            .backend
            .tile_tabs()
            .get(tab)
            .and_then(|t| t.slots.get(idx).cloned().flatten());
        let Some(s) = slot else {
            return false;
        };
        match self.backend.execute("open", &ItemId(s.path), false) {
            ActionResult::Success { .. } => true,
            ActionResult::Error { message } | ActionResult::NeedsConfirmation { message, .. } => {
                self.set_hud(message, true);
                false
            }
        }
    }

    // ── Window switcher ──────────────────────────────────────────────────────

    /// Brings switcher card `idx`'s window to the front (`focus`), then dismisses Friday.
    pub fn activate_switcher_window(&mut self, idx: usize) -> bool {
        let windows = self.switcher_matches();
        let Some(win) = windows.get(idx) else {
            self.dismiss_switcher();
            return false;
        };
        let id = ItemId(win.id.clone());
        self.switcher_selected = idx;
        match self.backend.execute("focus", &id, true) {
            ActionResult::Success { .. } => {
                self.dismiss_switcher();
                true
            }
            // C# `Commit`: the window closed between selecting and committing. Re-read the list
            // and stay open, without a notice.
            ActionResult::Error { .. } | ActionResult::NeedsConfirmation { .. } => {
                self.backend.refresh_switcher_windows();
                self.switcher.holding = false;
                self.switcher_selected = self
                    .switcher_selected
                    .min(self.switcher_matches().len().saturating_sub(1));
                false
            }
        }
    }

    pub fn dismiss_switcher(&mut self) {
        self.open_window(FridayWindowKind::Palette);
        self.hide_requested = true;
    }

    /// Delegates to the keyboard router (kept here so `friday-app` keeps calling the same method).
    pub fn handle_key(&mut self, ev: &KeyEvent, tx: &mut Tx) -> bool {
        crate::keys::handle_key(self, ev, tx)
    }
}

impl friday_ui_glass::GlassStateProvider for FridayUiState {
    fn ui_glass_dark(&self, system_dark: bool) -> bool {
        self.backend.settings().is_dark(system_dark)
    }
}

/// Markdown formats the Notes formatting bar and shortcuts apply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteFormat {
    /// `**…**` (Ctrl+B).
    Bold,
    /// `*…*` (Ctrl+I).
    Italic,
    /// `~~…~~` (Ctrl+Shift+X).
    Strike,
    /// `` `…` `` (Ctrl+E).
    Code,
    /// `[…](url)` (Ctrl+K).
    Link,
    /// `#`…`###` heading, `Heading(0)` the plain paragraph (Ctrl+Alt+1…3 / 0).
    Heading(u8),
    Prefix(&'static str),
    CodeBlock,
}

impl NoteFormat {
    /// The line-level formats, which the ported WinUI `NoteEditing.Format` applies.
    pub fn line_format(self) -> Option<friday_core::note_editing::LineFormat> {
        use friday_core::note_editing::LineFormat;
        Some(match self {
            NoteFormat::Heading(level) => LineFormat::Heading(level.min(3)),
            NoteFormat::CodeBlock => LineFormat::CodeBlock,
            NoteFormat::Prefix("> ") => LineFormat::Quote,
            NoteFormat::Prefix("1. ") => LineFormat::OrderedList,
            NoteFormat::Prefix("- ") => LineFormat::BulletList,
            NoteFormat::Prefix(_) => LineFormat::TaskList,
            _ => return None,
        })
    }
}

#[derive(Clone, Debug)]
pub enum NoteOpenAction {
    Create,
    Search,
    Task { id: String, line: Option<usize> },
}

/// Tile Launcher inline add / edit form state.
#[derive(Clone, Debug)]
pub struct TileEditor {
    /// Tab and slot the form writes.
    pub tab: usize,
    pub slot: usize,
    pub name: TextEdit,
    pub path: TextEdit,
    /// The path the kind below was learned for (C# `knownPath`): from the picker, or the entry's
    /// own path when the form opened. Typing a different path forgets the kind.
    pub known_path: Option<String>,
    /// Folder (`Some(true)`) / file (`Some(false)`) as far as known (C# `knownFolder`).
    pub known_folder: Option<bool>,
    /// The slot was empty (「追加」) rather than occupied (「編集」).
    pub is_new: bool,
}

/// A tile being dragged with the mouse (C# `_dragSource` + `DragWatchTick`).
#[derive(Clone, Copy, Debug)]
pub struct TileDrag {
    /// Tab and slot the drag started on.
    pub tab: usize,
    pub slot: usize,
    /// Pointer in window points and where inside the tile it grabbed (for the drag image).
    pub pointer: [f32; 2],
    pub grab: [f32; 2],
    /// Moved past `TileDragThreshold` (6 DIP): before that it is still a plain press.
    pub started: bool,
    /// Slot of the active tab under the pointer (the drop target).
    pub over_slot: Option<usize>,
    /// Tab under the pointer and since when (500 ms there switches to it).
    pub over_tab: Option<(usize, std::time::Instant)>,
}

/// What an OS picker answer fills (C# `PickAsync` vs `EditAsync.ChooseAsync`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TilePickTarget {
    /// Register into the empty slots of `tab` starting at `slot`.
    Register { tab: usize, slot: usize },
    /// The open 登録 form's path (and empty name).
    Editor,
}

/// An OS file / folder picker request for the Tile Launcher.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TilePick {
    pub folder: bool,
    pub multiple: bool,
    pub target: TilePickTarget,
    /// The host has shown the dialog (it is waiting for the answer).
    pub shown: bool,
}

use friday_core::tile_sizing::is_supported_tile_path;

/// In-window Tile Launcher dialogs (ADR-0175): drawn over a dark scrim inside the tile window.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileDialog {
    /// マスの数と大きさ: columns / rows steppers and the 小・標準・大 density, applied live.
    GridSize,
    /// 別のマスへ移動: the destination slot list (C# `ComboBox`, `open` = list expanded) for the
    /// tile in `slot` of the active tab.
    MoveTile {
        slot: usize,
        target: usize,
        open: bool,
    },
    /// 登録を解除 confirmation (Cancel is the default; Esc cancels).
    ConfirmDeleteTile { slot: usize },
    /// タブを削除 confirmation for a tab that still has registered tiles.
    ConfirmCloseTab { tab: usize },
}

/// Status line of the read-only Tile Launcher (C# `TileWindow.ReadOnlyMessage`).
pub const TILE_READ_ONLY_MESSAGE: &str =
    "tiles.json を読めません。既存のファイルを保護するため編集を止めています。";

/// Items of the Tile Launcher ⋯ overflow menu, in menu order.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TileMenuItem {
    AddToEmpty,
    Search,
    GridSize,
    NewTab,
    RenameTab,
    CloseTab,
    Settings,
}

impl TileMenuItem {
    pub const ALL: [Self; 7] = [
        Self::AddToEmpty,
        Self::Search,
        Self::GridSize,
        Self::NewTab,
        Self::RenameTab,
        Self::CloseTab,
        Self::Settings,
    ];

    pub fn label(self) -> &'static str {
        match self {
            // C# TileWindow.xaml MenuFlyout (:78 「タブを追加…」 opens the name dialog).
            Self::AddToEmpty => "空きマスに登録",
            Self::Search => "登録を探す…",
            Self::GridSize => "マスの数と大きさ…",
            Self::NewTab => "タブを追加…",
            Self::RenameTab => "タブ名を変更…",
            Self::CloseTab => "タブを削除…",
            Self::Settings => "設定",
        }
    }

    /// Stable element-key suffix (`tile-menu-<id>`).
    pub fn id(self) -> &'static str {
        match self {
            Self::AddToEmpty => "add-empty",
            Self::Search => "search",
            Self::GridSize => "grid",
            Self::NewTab => "new-tab",
            Self::RenameTab => "rename-tab",
            Self::CloseTab => "close-tab",
            Self::Settings => "settings",
        }
    }
}

/// Longest tab name (C# `PageNameAsync` `TextField.MaxLength = 30`).
pub const TILE_TAB_NAME_MAX: usize = 30;
/// Most tabs a Tile Launcher keeps (DESIGN §10).
pub const TILE_MAX_TABS: usize = 64;
/// Columns / rows a tab allows on each side (DESIGN §10: 1〜20).
pub const TILE_GRID_MAX: usize = 20;

/// Re-lays `slots` (row-major, `old_cols` wide) onto a `cols` × `rows` grid keeping every
/// tile's (row, column). `None` when a registered tile would fall outside the new grid.
pub fn relayout_tile_slots(
    slots: &[Option<friday_core::models::TileSlot>],
    old_cols: usize,
    cols: usize,
    rows: usize,
) -> Option<Vec<Option<friday_core::models::TileSlot>>> {
    let mut out = vec![None; cols * rows];
    for (i, slot) in slots.iter().enumerate() {
        let Some(slot) = slot else { continue };
        let (r, c) = (i / old_cols.max(1), i % old_cols.max(1));
        if r >= rows || c >= cols {
            return None;
        }
        out[r * cols + c] = Some(slot.clone());
    }
    Some(out)
}

/// Icon for a tile from its path: folders, web links, apps (`.exe` / `.lnk`) and files.
pub fn tile_icon_hint(name: &str, path: &str, folder: bool) -> IconHint {
    let lower = path.trim().to_ascii_lowercase();
    if folder {
        return IconHint::Folder;
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return IconHint::Browser;
    }
    let ext = lower.rsplit_once('.').map(|(_, e)| e).unwrap_or("");
    if matches!(ext, "exe" | "lnk" | "appref-ms") {
        let monogram: String = name.chars().take(1).collect::<String>().to_uppercase();
        return IconHint::AppBadge {
            monogram,
            tone: friday_core::models::TileTone::Blue,
        };
    }
    if ext.is_empty() || ext.contains(['\\', '/']) {
        IconHint::Folder
    } else {
        IconHint::FileExt(ext.to_owned())
    }
}

/// Settings inline 「〜を追加…」 forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SettingsFormKind {
    Quicklink,
    Command,
    Snippet,
}

/// A palette edit request carried to the independent Settings window.
#[derive(Clone)]
pub enum SettingsEditor {
    Application(String),
    Form {
        kind: SettingsFormKind,
        id: Option<ItemId>,
        values: [String; 3],
        show_confirmation: bool,
    },
}

impl SettingsFormKind {
    /// Field (label, placeholder, required) triples in `settings_form_fields` order.
    pub fn fields(self) -> &'static [(&'static str, &'static str, bool)] {
        match self {
            Self::Quicklink => &[
                ("名前", "社内ポータルで検索", true),
                ("リンク", "https://example.com/search?q={引数}", true),
            ],
            Self::Command => &[
                ("名前", "ログを開く", true),
                ("実行ファイル", "notepad.exe", true),
                ("引数", "%LOCALAPPDATA%\\Friday\\logs", false),
            ],
            Self::Snippet => &[
                ("名前", "署名", true),
                ("キーワード", ";sig", false),
                ("定型文", "よろしくお願いいたします。", true),
            ],
        }
    }
}

/// `prefix{n}` with the smallest `n ≥ 1` not in `taken`.
fn unique_id(prefix: &str, taken: &[String]) -> String {
    (1..)
        .map(|n| format!("{prefix}{n}"))
        .find(|id| !taken.contains(id))
        .unwrap_or_else(|| prefix.to_owned())
}

/// Global shortcuts the Settings recorder can write (`FridaySettings::*_hotkey`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum HotkeyTarget {
    #[default]
    Palette,
    FileSearch,
    Clipboard,
    Snippets,
    Notes,
    NoteCreate,
    NoteSearch,
    Switcher,
    SwitcherApp,
    WindowCommand(&'static str),
    Tiles,
    Tasks,
    Ai,
}

impl HotkeyTarget {
    pub const ALL: [Self; 12] = [
        Self::Palette,
        Self::FileSearch,
        Self::Clipboard,
        Self::Snippets,
        Self::Notes,
        Self::NoteCreate,
        Self::NoteSearch,
        Self::Switcher,
        Self::SwitcherApp,
        Self::Tiles,
        Self::Tasks,
        Self::Ai,
    ];

    /// Feature name used in the recorder label and the conflict HUD.
    pub fn label(self) -> &'static str {
        match self {
            Self::Palette => "ランチャーを開く",
            Self::FileSearch => "ファイル検索",
            Self::Clipboard => "クリップボード履歴",
            Self::Snippets => "スニペット",
            Self::Notes => "ノートを開く",
            Self::NoteCreate => "新しいノート",
            Self::NoteSearch => "ノートを検索",
            Self::Switcher => "ウィンドウ切り替え",
            Self::SwitcherApp => "同じアプリのウィンドウを切り替える",
            Self::WindowCommand(id) => {
                friday_core::window_layout::find_window_command(id).map_or(id, |cmd| cmd.title)
            }
            Self::Tiles => "タイルランチャー",
            Self::Tasks => "タスク",
            Self::Ai => "AI に聞く",
        }
    }

    /// The chord Friday ships with for this feature (`""` = unbound by default).
    pub fn default_chord(self) -> String {
        self.get(&friday_core::settings::FridaySettings::default())
            .to_owned()
    }

    /// One-click chords offered while recording (Friday's common picks per feature).
    pub fn presets(self) -> &'static [&'static str] {
        match self {
            Self::Palette => &["Alt+Space", "Ctrl+Space", "Alt+Q"],
            Self::FileSearch => &["Alt+F", "Ctrl+Shift+F"],
            Self::Clipboard => &["Alt+C", "Ctrl+Shift+V"],
            Self::Snippets => &["Alt+S"],
            Self::Notes => &["Alt+N"],
            Self::NoteCreate | Self::NoteSearch => &[],
            Self::Switcher => &["Alt+W"],
            Self::SwitcherApp | Self::WindowCommand(_) => &[],
            Self::Tiles => &["Alt+T"],
            Self::Tasks => &["Alt+D"],
            Self::Ai => &["Alt+A"],
        }
    }

    pub fn get(self, st: &friday_core::settings::FridaySettings) -> &str {
        match self {
            Self::Palette => &st.palette_hotkey,
            Self::FileSearch => &st.file_search_hotkey,
            Self::Clipboard => &st.clipboard_hotkey,
            Self::Snippets => &st.snippet_hotkey,
            Self::Notes => &st.notes_hotkey,
            Self::NoteCreate => &st.notes_create_hotkey,
            Self::NoteSearch => &st.notes_search_hotkey,
            Self::Switcher => &st.switcher_hotkey,
            Self::SwitcherApp => &st.switcher_app_hotkey,
            Self::WindowCommand(id) => st
                .window_management_hotkeys
                .get(id.strip_prefix("friday:window:").unwrap_or(id))
                .map_or("", String::as_str),
            Self::Tiles => &st.tile_hotkey,
            Self::Tasks => &st.tasks_hotkey,
            Self::Ai => &st.ai_hotkey,
        }
    }

    pub fn get_mut(self, st: &mut friday_core::settings::FridaySettings) -> &mut String {
        match self {
            Self::Palette => &mut st.palette_hotkey,
            Self::FileSearch => &mut st.file_search_hotkey,
            Self::Clipboard => &mut st.clipboard_hotkey,
            Self::Snippets => &mut st.snippet_hotkey,
            Self::Notes => &mut st.notes_hotkey,
            Self::NoteCreate => &mut st.notes_create_hotkey,
            Self::NoteSearch => &mut st.notes_search_hotkey,
            Self::Switcher => &mut st.switcher_hotkey,
            Self::SwitcherApp => &mut st.switcher_app_hotkey,
            Self::WindowCommand(id) => st
                .window_management_hotkeys
                .entry(id.strip_prefix("friday:window:").unwrap_or(id).to_owned())
                .or_default(),
            Self::Tiles => &mut st.tile_hotkey,
            Self::Tasks => &mut st.tasks_hotkey,
            Self::Ai => &mut st.ai_hotkey,
        }
    }
}

/// Canonical chord for duplicate checks: lowercase, `Control` → `ctrl`, `Windows` → `win`,
/// modifiers in a fixed order before the key (`Shift+Ctrl+K` == `ctrl+shift+k`).
pub fn normalize_hotkey(chord: &str) -> String {
    const MODS: [&str; 4] = ["ctrl", "alt", "shift", "win"];
    let mut mods = [false; 4];
    let mut keys = Vec::new();
    for part in chord.split('+').map(|p| p.trim().to_lowercase()) {
        let part = match part.as_str() {
            "" => continue,
            "control" => "ctrl".to_owned(),
            "windows" | "super" | "meta" | "logo" => "win".to_owned(),
            "esc" => "escape".to_owned(),
            key if key.starts_with("f0") && key.len() == 3 => format!("f{}", &key[2..]),
            _ => part,
        };
        match MODS.iter().position(|m| *m == part) {
            Some(i) => mods[i] = true,
            None => keys.push(part),
        }
    }
    let mut out: Vec<String> = MODS
        .iter()
        .zip(mods)
        .filter(|(_, on)| *on)
        .map(|(m, _)| (*m).to_owned())
        .collect();
    out.extend(keys);
    out.join("+")
}

/// Accepts Friday's existing Rune shortcuts and older C# modifier order and spelling.
pub fn window_shortcut(chord: &str) -> Result<rune::Shortcut, rune::ShortcutError> {
    let key = chord
        .parse::<rune::Shortcut>()
        .or_else(|_| normalize_hotkey(chord).parse())?;
    // C# also accepts Shift by itself as the modifier.
    if !key.modifiers().shift {
        key.require_modifier()?;
    }
    Ok(key)
}

/// One File Search level left behind by a folder drill-in (`FridayUiState::folder_stack`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderStackEntry {
    /// Folder that level was scoped to (`None` = the top level).
    pub folder_path: Option<String>,
    /// Query text typed at that level.
    pub query: String,
    /// Selected row at that level.
    pub selected: usize,
}

/// Acrylic stepper parameters in Settings › 一般 › 背景マテリアル.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AcrylicParam {
    /// `acrylic_opacity` — scrim / tint strength (アクリルの濃さ).
    Opacity,
    /// `acrylic_luminosity` — Windows 11 Acrylic luminosity blend (輝度バランス).
    Luminosity,
}

impl AcrylicParam {
    /// Inclusive range the stepper clamps to.
    pub const fn range(self) -> (f32, f32) {
        match self {
            Self::Opacity => (20.0, 90.0),
            Self::Luminosity => (40.0, 100.0),
        }
    }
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
            ClipboardTypeFilter::Email => IconHint::Glyph {
                codepoint: '\u{F507}',
                tone: None,
            },
            _ => IconHint::Glyph {
                codepoint: '\u{F7E5}',
                tone: None,
            },
        },
    }
}

/// Whether `q` reads as a typed filesystem path: a drive (`C:\`, `C:/`), a UNC share (`\\…`),
/// the home folder (`~\`, `~/`) or a leading environment variable (`%USERPROFILE%\…`).
pub fn is_path_query(q: &str) -> bool {
    let q = q.trim().trim_start_matches('"');
    let b = q.as_bytes();
    let drive =
        b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/');
    drive
        || q.starts_with("\\\\")
        || q.starts_with("~\\")
        || q.starts_with("~/")
        || (q.starts_with('%') && q[1..].contains('%'))
}

/// Full path a folder result drills into: its `target_path` (the title only when a row has none).
pub fn folder_path_of(item: &SearchItem) -> String {
    if item.target_path.trim().is_empty() {
        item.title.clone()
    } else {
        item.target_path.clone()
    }
}

/// `parent\name` without doubling the separator.
pub fn join_path(parent: &str, name: &str) -> String {
    let parent = parent.trim_end_matches(['\\', '/']);
    if parent.is_empty() {
        name.to_owned()
    } else {
        format!("{parent}\\{name}")
    }
}

/// Breadcrumb segments of a folder path, outermost first: `(label, full path of that level)`.
/// Drive roots keep their separator (`C:\`), UNC paths start at `\\server\share`, and empty
/// parts from doubled or trailing separators are skipped (`W:\営業部\見積\` →
/// `W:` · `営業部` · `見積`).
pub fn folder_breadcrumb(path: &str) -> Vec<(String, String)> {
    let unc = path.starts_with("\\\\") || path.starts_with("//");
    let parts: Vec<&str> = path.split(['\\', '/']).filter(|p| !p.is_empty()).collect();
    let mut out = Vec::with_capacity(parts.len());
    let mut acc = String::new();
    let mut parts = parts.into_iter();
    if unc {
        let server = parts.next().unwrap_or_default();
        acc = format!("\\\\{server}");
        if let Some(share) = parts.next() {
            acc = format!("{acc}\\{share}");
        }
        out.push((acc.trim_start_matches('\\').to_owned(), acc.clone()));
    }
    for part in parts {
        if acc.is_empty() {
            acc = if part.ends_with(':') {
                format!("{part}\\")
            } else {
                part.to_owned()
            };
        } else {
            acc = join_path(&acc, part);
        }
        out.push((part.to_owned(), acc.clone()));
    }
    out
}

/// Last component of a folder path for headers & placeholders (`W:\営業部\見積` → `見積`),
/// delegating to the `rust-anything`-verified `friday_core::file_search::folder_name`.
pub fn folder_display_name(path: &str) -> &str {
    friday_core::file_search::folder_name(path)
}

/// Substitutes legacy `{name}` placeholders (the mock catalog's argument form) left in `text`.
fn fill_legacy_placeholders(text: &str, values: &HashMap<String, String>) -> String {
    values.iter().fold(text.to_owned(), |acc, (k, v)| {
        if k.is_empty() {
            acc
        } else {
            acc.replace(&format!("{{{k}}}"), v)
        }
    })
}

fn is_subsequence(needle: &str, hay: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}

/// Adds `category` when absent, removes it when present; keeps on-screen order.
fn toggle_category(list: &mut Vec<BackupCategory>, category: BackupCategory) {
    if let Some(i) = list.iter().position(|c| *c == category) {
        list.remove(i);
    } else {
        list.push(category);
        list.sort();
    }
}

/// C# `FillBrowsers`: 「Windows の既定」, the registered browsers, then the configured key marked
/// missing when it is not installed any more. `None` is Windows' default.
pub fn browser_choices(
    current: Option<&str>,
    registered: Vec<(String, String)>,
) -> Vec<(Option<String>, String)> {
    let mut out = vec![(None, "Windows の既定".to_owned())];
    out.extend(registered.into_iter().map(|(k, n)| (Some(k), n)));
    if let Some(cur) = current
        && !out
            .iter()
            .any(|(k, _)| k.as_deref().is_some_and(|k| k.eq_ignore_ascii_case(cur)))
    {
        out.push((Some(cur.to_owned()), format!("{cur}（見つかりません）")));
    }
    out
}
