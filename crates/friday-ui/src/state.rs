//! Complete interactive UI state for Friday (`FridayUiState`), connecting Rune's view/input
//! pipeline to `friday-core` services.
//!
//! Keyboard routing lives in `crate::keys`; this file owns data and the operations views call.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;

use friday_core::calculator::{CalcCard, ColorCard, try_evaluate_calc, try_parse_color};
use friday_core::mock::MockBackend;
use friday_core::models::{
    ActionEntry, AiProviderSummary, AiTurnStatus, ClipboardEntry, ClipboardTypeFilter,
    ConfirmDialog, FileTypeFilter, FridayWindowKind, HudNotice, IconBitmap, IconHint, ItemId,
    ItemKind, PaletteMode, PreviewContent, PreviewData, SearchItem, SearchPage, SearchStatus,
    SnippetEntry, TaskEntry, TileSize,
};
use friday_core::navigation::is_compact_collapsed;
use friday_core::services::{ActionResult, FridayBackend};
use friday_core::settings::{SurfaceMaterial, ThemeMode};
use rune::{KeyEvent, TextEdit, Tx};

use crate::motion::DampedSpring;
use crate::tokens::dim;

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

/// Most unique OS icons kept as live `rune::Pixels` handles (each one owns an atlas slot).
pub const ICON_CACHE_CAPACITY: usize = 512;

/// Bounded LRU map from `IconBitmap::id` to the `rune::Pixels` handle that shows it.
///
/// Every row sharing an icon (all `.rs` files, all folders) gets the same `Pixels`, so Rune
/// uploads each unique icon once and reuses its atlas slot across rows and frames. A hit never
/// calls `Pixels::set` again: that would bump the image generation, re-upload, and wake the
/// window every frame.
#[derive(Default)]
pub struct IconTextureCache {
    entries: HashMap<u64, (rune::Pixels, u64)>,
    tick: u64,
}

impl IconTextureCache {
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
        if self.entries.len() >= ICON_CACHE_CAPACITY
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
    /// Settings › ファイル検索: inline 「フォルダを追加…」 path row and its text.
    pub folder_input_open: bool,
    pub folder_input: TextEdit,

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

    // Native window state reported by `friday-app`
    pub window_visible: bool,
    pub ctrl_held: bool,
    /// Set when the user requests dismissing the launcher (Esc at root or after launch).
    pub hide_requested: bool,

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
        Self::with_backend(Box::new(MockBackend::new()))
    }

    /// Creates UI state backed by any `FridayBackend` (e.g. `RealBackend` in live desktop mode).
    pub fn with_backend(backend: Box<dyn FridayBackend>) -> Self {
        let mut query = TextEdit::new("");
        query.focused = true;
        let initial_note_body = backend
            .notes()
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
            folder_input_open: false,
            folder_input: TextEdit::new(""),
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
            window_visible: true,
            ctrl_held: false,
            hide_requested: false,
            expansion_spring: DampedSpring::palette_expansion(dim::PANEL_HEIGHT),
            last_frame_time: None,
            has_animated_frame: false,
            last_drawn_height: Cell::new(None),
            spring_window: FridayWindowKind::Palette,
            icon_cache: RefCell::new(IconTextureCache::default()),
            icon_scale: Cell::new(None),
            icon_epoch: 0,
        };
        s.refresh_results();
        s
    }

    /// Polls background backend updates (index load completion, clipboard changes) and refreshes UI.
    pub fn poll_backend(&mut self) -> bool {
        let mut dirty = false;
        if self.backend.poll_background() {
            self.refresh_results();
            dirty = true;
        }
        // Newly extracted icons only need a repaint: never re-run the search for them.
        if self.backend.poll_icons_ready() {
            self.icon_epoch = self.icon_epoch.wrapping_add(1);
            dirty = true;
        }
        dirty
    }

    /// Device pixels per point used to size OS icon requests (clamped to 1–3×).
    pub fn icon_scale(&self) -> f32 {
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
        std::mem::take(&mut self.hide_requested)
    }

    /// Persists settings changes through the active backend.
    pub fn notify_settings_changed(&mut self) {
        self.backend.notify_settings_changed();
    }

    pub fn set_query(&mut self, value: &str) {
        let focused = self.query.focused;
        self.query = TextEdit::new(value);
        self.query.focused = focused;
    }

    pub fn is_compact(&self) -> bool {
        self.active_window == FridayWindowKind::Palette
            && is_compact_collapsed(
                self.backend.settings().window_mode,
                self.mode,
                self.query.text.is_empty(),
                self.query.is_composing(),
                self.manually_expanded,
            )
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

    /// Advances the expansion spring to frame time `now` (seconds). Returns `true` while it moves.
    ///
    /// The first call seeds the spring from what the view last drew (or the target). A change of
    /// target after a quiet period restarts the frame clock so idle time is never integrated.
    /// Reduce Motion lands the height at once.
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
        if self.backend.settings().reduced_motion
            || switched
            || self.active_window != FridayWindowKind::Palette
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
    /// while the palette spring moves, then stops (no idle wakes).
    pub fn step_animations(&mut self, now: f64, tx: &mut Tx) -> bool {
        let at_rest = self.has_animated_frame
            && self.expansion_spring.is_settled()
            && self.expansion_spring.target == self.target_palette_height();
        if at_rest {
            return false;
        }
        let changed = self.step_expansion(now);
        if !self.expansion_spring.is_settled() {
            tx.wake_after(std::time::Duration::ZERO);
        }
        changed
    }

    /// Native OS window size for the active window & palette spring state.
    ///
    /// While the palette spring is in flight, the native window temporarily adds
    /// `SPRING_OVERSHOOT_HEADROOM` (24px transparent canvas below the panel) so the spring can
    /// overshoot past 475px at 120fps with zero Win32 per-frame resize jank, then trims back to
    /// exact 750×475 (or 750×64 in Compact mode) the instant it settles.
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
                (dim::PANEL_WIDTH, h)
            }
            FridayWindowKind::Settings => (dim::SETTINGS_WIDTH, dim::SETTINGS_HEIGHT),
            FridayWindowKind::Notes => (dim::NOTES_WIDTH, dim::NOTES_HEIGHT),
            FridayWindowKind::TileLauncher => (dim::TILE_WINDOW_WIDTH, dim::TILE_WINDOW_HEIGHT),
            FridayWindowKind::WindowSwitcher => (750.0, 440.0),
        }
    }

    /// Interface size multiplier (`InterfaceSize::scale`) applied to the palette only (DESIGN §6).
    pub fn interface_scale(&self) -> f32 {
        self.backend.settings().interface_size.scale()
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

    /// Key of the scroll viewport holding the active palette list (see `palette::rows` /
    /// `palette::split` / `palette::modes`), or `None` when the mode has no selectable list.
    pub fn list_viewport_key(&self) -> Option<&'static str> {
        if self.active_window != FridayWindowKind::Palette {
            return None;
        }
        match self.mode {
            PaletteMode::Launcher => Some("launcher-list"),
            PaletteMode::FileSearch | PaletteMode::Clipboard | PaletteMode::Snippets => {
                Some("split-left")
            }
            PaletteMode::Tasks => Some("tasks-list"),
            PaletteMode::Ai => None,
        }
    }

    /// Viewport key and row key of the selected row, as the views key them, so keyboard
    /// navigation can scroll it into view. File Search rows are `virtual_rows` keyed `row-{i}`.
    pub fn selected_row_key(&self) -> Option<(&'static str, String)> {
        let list = self.list_viewport_key()?;
        if self.selected >= self.selectable_count() {
            return None;
        }
        let i = self.selected;
        let row = match self.mode {
            PaletteMode::Launcher => {
                if self.search_page.status == SearchStatus::EmptyGettingStarted {
                    return None;
                }
                if self.calc_card.is_some() && i == 0 {
                    "calc-card".to_owned()
                } else if self.color_card.is_some() && i == usize::from(self.calc_card.is_some()) {
                    "color-card".to_owned()
                } else {
                    format!("item-{i}-{}", self.selected_search_item()?.id.0)
                }
            }
            PaletteMode::FileSearch => format!("row-{i}"),
            PaletteMode::Clipboard | PaletteMode::Snippets => format!("split-row-{i}"),
            PaletteMode::Tasks => format!("task-row-{i}"),
            PaletteMode::Ai => return None,
        };
        Some((list, row))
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
            PaletteMode::Launcher => {
                self.calc_card = try_evaluate_calc(
                    &q,
                    self.backend.settings().calculator_grouping,
                    self.backend.settings().calculator_units,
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
            && let Some(doc) = self.backend.notes().get(self.active_note_idx)
        {
            self.note_editor = TextEdit::new(doc.body.clone());
            self.note_dirty = false;
        }
        if window == FridayWindowKind::WindowSwitcher {
            self.backend.refresh_switcher_windows();
            self.switcher_selected = 0;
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
        let st = self.backend.settings_mut();
        st.theme = match st.theme {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light | ThemeMode::System => ThemeMode::Dark,
        };
        self.backend.notify_settings_changed();
    }

    pub fn toggle_window_mode(&mut self) {
        use friday_core::settings::WindowMode;
        let st = self.backend.settings_mut();
        st.window_mode = match st.window_mode {
            WindowMode::Expanded => WindowMode::Compact,
            WindowMode::Compact => WindowMode::Expanded,
        };
        self.manually_expanded = false;
        self.backend.notify_settings_changed();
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
        self.backend.notify_settings_changed();
        self.hud = Some(HudNotice {
            message: format!("背景: {label}"),
            is_error: false,
        });
    }

    /// Quick AI (Launcher header pill / Tab): opens AI and sends the typed text, if any.
    pub fn ask_ai_from_launcher(&mut self) {
        let carry = self.query.text.trim().to_owned();
        self.push_mode(PaletteMode::Ai);
        if !carry.is_empty() {
            self.backend.ask_ai(&carry);
        }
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
            if let Some(answer) = self.calc_card.as_ref().map(|c| c.answer.clone()) {
                let _ = self
                    .backend
                    .execute("copy-text", &ItemId(answer.clone()), false);
                self.hud = Some(HudNotice {
                    message: format!("答え {answer} をコピーしました"),
                    is_error: false,
                });
            }
            return;
        }
        if self.mode == PaletteMode::Launcher
            && self.color_card.is_some()
            && self.selected == usize::from(self.calc_card.is_some())
        {
            if let Some(hex) = self.color_card.as_ref().map(|c| c.hex.clone()) {
                let _ = self
                    .backend
                    .execute("copy-text", &ItemId(hex.clone()), false);
                self.hud = Some(HudNotice {
                    message: format!("{hex} をコピーしました"),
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
            let pairs: Vec<(String, String)> = self
                .active_args
                .iter()
                .map(|(k, e)| (k.clone(), e.text.trim().to_owned()))
                .collect();
            let values: Vec<String> = pairs.iter().map(|(_, v)| v.clone()).collect();
            let title = self.selected_title().map(|(t, _)| t).unwrap_or_default();
            if let Some(item) = self.selected_search_item().cloned() {
                let mut resolved = item.target_path.clone();
                for (k, v) in &pairs {
                    resolved = resolved.replace(&format!("{{{k}}}"), v);
                }
                if resolved.starts_with("http://")
                    || resolved.starts_with("https://")
                    || std::path::Path::new(&resolved).is_absolute()
                {
                    self.backend.record_launch(&item.id, &self.query.text);
                    self.run_action("open", &ItemId(resolved), false);
                } else {
                    self.hud = Some(HudNotice {
                        message: format!("{title}: {}", values.join(" / ")),
                        is_error: false,
                    });
                }
            } else {
                self.hud = Some(HudNotice {
                    message: format!("{title}: {}", values.join(" / ")),
                    is_error: false,
                });
            }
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
                if target_mode == PaletteMode::Ai
                    && (item.id.0 == "fb:ai" || item.id.0.starts_with("fallback:ai:"))
                {
                    self.backend.ask_ai(&carry);
                }
                return;
            }
            if let Some(target_win) = item.opens_window {
                self.open_window(target_win);
                return;
            }
            self.backend.record_launch(&item.id, &self.query.text);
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

    /// Settings › ウィンドウ管理 command card: runs the `win:*` snap through `ActionService`.
    pub fn run_window_layout(&mut self, id: &str) {
        let message = match self.backend.execute("open", &ItemId::from(id), true) {
            ActionResult::Success { notice } => Ok(notice),
            ActionResult::NeedsConfirmation { message, .. } => Ok(message),
            ActionResult::Error { message } => Err(message),
        };
        self.show_result(message);
    }

    /// Settings › クリップボード 「履歴をクリア」: clears history and re-reads visible items.
    pub fn clear_clipboard_history(&mut self) {
        let r = self.backend.clear_clipboard_history();
        if r.is_ok() {
            let q = self.query.text.trim().to_owned();
            self.clipboard_items = self.backend.search_clipboard(&q, self.clipboard_filter);
            self.selected = 0;
        }
        self.show_result(r);
    }

    pub fn export_backup(&mut self) {
        let r = self.backend.export_backup();
        self.show_result(r);
    }

    pub fn open_data_folder(&mut self) {
        let r = self.backend.open_data_folder();
        self.show_result(r);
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
        self.backend.notify_settings_changed();
    }

    // ── Notes ─────────────────────────────────────────────────────────────────

    pub fn switch_note(&mut self, idx: usize) {
        self.commit_note();
        if let Some(doc) = self.backend.notes().get(idx) {
            self.active_note_idx = idx;
            self.note_editor = TextEdit::new(doc.body.clone());
            self.note_dirty = false;
        }
        self.note_switcher_open = false;
    }

    pub fn commit_note(&mut self) {
        let mut changed = false;
        if let Some(doc) = self.backend.notes_mut().get_mut(self.active_note_idx)
            && doc.body != self.note_editor.text
        {
            doc.body = self.note_editor.text.clone();
            doc.updated_label = "たった今".into();
            changed = true;
        }
        if changed {
            self.backend.notify_note_saved(self.active_note_idx);
        }
        self.note_dirty = false;
    }

    pub fn new_note(&mut self) {
        self.commit_note();
        let new_idx = {
            let notes = self.backend.notes_mut();
            let n = notes.len() + 1;
            notes.push(friday_core::models::NoteDocument {
                id: format!("note:new-{n}"),
                title: format!("新しいメモ {n}"),
                body: String::new(),
                updated_label: "たった今".into(),
            });
            notes.len() - 1
        };
        self.backend.notify_note_saved(new_idx);
        self.switch_note(new_idx);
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
        let tabs = self.backend.tile_tabs();
        tabs.get(self.active_tile_tab.min(tabs.len().saturating_sub(1)))
    }

    pub fn set_tile_size(&mut self, size: TileSize) {
        let idx = self.active_tile_tab;
        if let Some(tab) = self.backend.tile_tabs_mut().get_mut(idx) {
            tab.size = size;
            self.backend.notify_tiles_changed();
        }
    }

    pub fn add_tile_tab(&mut self) {
        let new_idx = {
            let tabs = self.backend.tile_tabs_mut();
            let n = tabs.len() + 1;
            tabs.push(friday_core::models::TileTab {
                id: format!("tab:new-{n}"),
                name: format!("タブ {n}"),
                columns: 5,
                rows: 3,
                size: TileSize::Standard,
                slots: vec![None; 15],
            });
            tabs.len() - 1
        };
        self.active_tile_tab = new_idx;
        self.selected_tile_slot = 0;
        self.backend.notify_tiles_changed();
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
        self.selected_tile_slot = 0;
        self.backend.notify_tiles_changed();
    }

    pub fn select_tile_tab(&mut self, idx: usize) {
        self.active_tile_tab = idx;
        self.selected_tile_slot = 0;
        self.tile_hovered_slot = None;
    }

    pub fn activate_tile(&mut self, idx: usize) {
        self.selected_tile_slot = idx;
        let slot = self
            .current_tile_tab()
            .and_then(|t| t.slots.get(idx).cloned().flatten());
        match slot {
            Some(s) => {
                if std::path::Path::new(&s.path).is_absolute()
                    || s.path.starts_with("http://")
                    || s.path.starts_with("https://")
                {
                    self.run_action("open", &ItemId(s.path.clone()), false);
                } else {
                    self.hud = Some(HudNotice {
                        message: format!("{} を開きました", s.name),
                        is_error: false,
                    });
                }
            }
            None => {
                self.hud = Some(HudNotice {
                    message: "空きマス: ファイル・フォルダを登録".into(),
                    is_error: false,
                });
            }
        }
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

fn is_subsequence(needle: &str, hay: &str) -> bool {
    let mut it = hay.chars();
    needle.chars().all(|c| it.any(|h| h == c))
}
