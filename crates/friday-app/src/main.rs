//! Friday Native Rust + Rune application entry point.
//!
//! Lean Windows-native multi-window desktop architecture:
//! - Pure native Rust `friday-search` (in-process rlib) + single shared `RealBackend` hub
//! - True zero-cost resident standby: starts `windowless()` when tray is available (0 DX12
//!   swapchain / 0 GPU VRAM until first invocation) and spawns independent secondary native
//!   windows lazily via `rune::open_window(...)` ONLY when requested:
//!   - Main Palette: borderless, transparent, Windows 11 Acrylic, `always_on_top`, `tool_window`
//!   - Settings & Notes: independent non-topmost normal windows (visible in Taskbar & Alt+Tab,
//!     `CpuFirst::Only` + `release_gpu_when_closed` = 0 GPU VRAM; Notes stays open beside
//!     Palette and accepts direct paste from Palette!)
//!   - Tile Launcher: independent floating translucent window, releasing GPU state on close
//!   - Window Switcher: retained floating translucent window for fast hotkey reopen
//! - Windows native system fonts (`Segoe UI Variable Text`, `Yu Gothic UI`) with Rune's
//!   `WindfoilChromium` TrueType-hinted rasterizer
//! - Configurable global hotkeys, Raw Input double-Ctrl tile trigger & global
//!   snippet expansion, 4 MiB D3D12 suballocation blocks, idle cache release + `K32EmptyWorkingSet`

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(unsafe_code)]

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use friday_backend::{RealBackend, paths::FridayPaths, win32};
#[cfg(feature = "bench")]
use friday_core::bench::{self as trace, Detail};
#[cfg(feature = "bench")]
mod bench;
use friday_core::models::{AiTurnStatus, FridayWindowKind, PaletteMode, TileSize, TileSlot};
use friday_core::placement::{
    MINIMUM_VISIBLE_DIP, PALETTE_TOP_MARGIN_FRACTION, PaletteHeightSnap, PalettePosition,
    PaletteSnap, SNAP_DISTANCE_DIP, ScreenPoint, anchor_in_work_area, center_y, is_restorable,
    offset_in_work_area, palette_home, snap_palette,
};
use friday_core::services::FridayBackend;
use friday_core::settings::{
    DarkPalette, FridaySettings, LightPalette, SurfaceMaterial, ThemeMode, WindowMode,
};
use friday_core::tile_sizing::{
    PointerLeaveTracker, TileWindowLayout, add_tile_slots, compute_tile_window_layout,
    default_tile_name, is_supported_tile_path, is_web_target, tile_window_dip_size,
};
#[cfg(windows)]
use friday_core::tile_sizing::{compact_tile_slots, tile_grid_for_extent};
use friday_ui::state::{SettingsCategory, SettingsEditor, window_shortcut};
use friday_ui::tokens::dim;
use friday_ui::{FridayUiState, notes_view, palette_view, root_view, settings_view, tiles_view};
use friday_ui_glass::UiGlassCompositor;
use rune::{
    App, AppHandle, AppSpec, FontSmoothing, GpuMemoryPolicy, Key, KeyEvent, Mods, Shortcut,
    ShortcutId, Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx, WindowHandle, WindowOptions,
    WindowSpec, WindowsWindowOptions,
};
use window_switcher::{hide_switcher_on_ui, open_switcher};

#[cfg(windows)]
mod activation;
mod deadline_timer;
mod idle_close;
mod notes_window;
mod notice;
mod shared_backend;
mod snippet_toast;
mod window_switcher;

use shared_backend::SharedBackendHub;

// Lightweight custom fonts only (~0.49 MB total); CJK UI text uses Windows system fonts.
const FONT_MONO: &[u8] = include_bytes!("../../../assets/fonts/FridayMono/FridayMono-Regular.ttf");
const FONT_CUT: &[u8] = include_bytes!("../../../assets/fonts/FridayCut.ttf");
const FONT_SYM_12: &[u8] =
    include_bytes!("../../../assets/fonts/FridaySymbols/FridaySymbols-12.ttf");
const FONT_SYM_16: &[u8] =
    include_bytes!("../../../assets/fonts/FridaySymbols/FridaySymbols-16.ttf");
const FONT_SYM_20: &[u8] =
    include_bytes!("../../../assets/fonts/FridaySymbols/FridaySymbols-20.ttf");
const FONT_SYM_24: &[u8] =
    include_bytes!("../../../assets/fonts/FridaySymbols/FridaySymbols-24.ttf");
const FONT_SYM_32: &[u8] =
    include_bytes!("../../../assets/fonts/FridaySymbols/FridaySymbols-32.ttf");

const FRIDAY_FONTS: &[&[u8]] = &[
    FONT_MONO,
    FONT_CUT,
    FONT_SYM_12,
    FONT_SYM_16,
    FONT_SYM_20,
    FONT_SYM_24,
    FONT_SYM_32,
];

const FRIDAY_FAMILIES: (&str, &str) = (
    "Segoe UI Variable Text, Segoe UI Variable, Yu Gothic UI, Meiryo UI, Segoe UI",
    "Friday Mono, Yu Gothic UI, Meiryo UI",
);

/// Minimum interval between `K32EmptyWorkingSet` trims so rapid focus switches never thrash pages.
const TRIM_COOLDOWN: Duration = Duration::from_secs(15);
/// Give startup index load a chance to finish before trimming scratch pages.
const STARTUP_TRIM_DELAY: Duration = Duration::from_millis(2500);
/// Ignore transient Win32 focus-loss events right after an explicit hotkey / tray show.
const SHOW_FOCUS_GRACE: Duration = Duration::from_millis(200);

#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn trim_working_set_now() -> i32 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32EmptyWorkingSet(h_process: isize) -> i32;
        fn GetProcessHeap() -> isize;
        fn HeapCompact(heap: isize, flags: u32) -> usize;
    }
    // SAFETY: GetProcessHeap returns our process's heap or null. Flags of zero preserve heap
    // serialization, and -1 is the current-process pseudo-handle for K32EmptyWorkingSet.
    unsafe {
        let heap = GetProcessHeap();
        if heap != 0 {
            HeapCompact(heap, 0);
        }
        K32EmptyWorkingSet(-1)
    }
}

#[cfg(not(target_os = "windows"))]
fn trim_working_set_now() -> i32 {
    0
}

#[derive(Default)]
struct OpenSecondaryWindows {
    hub: Option<Rc<SharedBackendHub>>,
    settings: Option<(AppHandle<FridayUiState>, WindowHandle)>,
    notes: Option<(AppHandle<FridayUiState>, WindowHandle)>,
    notes_visible: bool,
    tiles: Option<(AppHandle<FridayUiState>, WindowHandle)>,
    switcher: Option<(AppHandle<FridayUiState>, WindowHandle)>,
    switcher_visible: bool,
    release_palette_glass: Option<Box<dyn Fn()>>,
    release_switcher_glass: Option<Box<dyn Fn()>>,
    /// Answer channel of the Tile Launcher's OS picker while it is showing.
    tile_pick_answer: Option<TilePickAnswer>,
    /// Last instance sequence handed out (M3): monotonic across every secondary kind.
    last_seq: u64,
    /// Instance sequence of the window in each slot (0 = none).
    settings_seq: u64,
    notes_seq: u64,
    tiles_seq: u64,
    switcher_seq: u64,
}

impl OpenSecondaryWindows {
    fn next_seq(&mut self) -> u64 {
        self.last_seq += 1;
        self.last_seq
    }

    fn seq_mut(&mut self, kind: FridayWindowKind) -> Option<&mut u64> {
        match kind {
            FridayWindowKind::Settings => Some(&mut self.settings_seq),
            FridayWindowKind::Notes => Some(&mut self.notes_seq),
            FridayWindowKind::TileLauncher => Some(&mut self.tiles_seq),
            FridayWindowKind::WindowSwitcher => Some(&mut self.switcher_seq),
            FridayWindowKind::Palette => None,
        }
    }

    fn seq(&self, kind: FridayWindowKind) -> u64 {
        match kind {
            FridayWindowKind::Settings => self.settings_seq,
            FridayWindowKind::Notes => self.notes_seq,
            FridayWindowKind::TileLauncher => self.tiles_seq,
            FridayWindowKind::WindowSwitcher => self.switcher_seq,
            FridayWindowKind::Palette => 0,
        }
    }
}

thread_local! {
    /// UI-thread registry of lazily spawned secondary native windows.
    /// Zero secondary `FridayUiState` / `Runtime` / GPU objects exist at startup!
    static UI_WINDOWS: RefCell<OpenSecondaryWindows> = RefCell::new(OpenSecondaryWindows::default());
    /// Instance sequence of each secondary window's state, keyed by the address of its backend
    /// proxy (stable and unique while the state lives). Rune's close hooks are plain `fn`s, so
    /// this is how a closing window tells which registry entry is its own (M3).
    static INSTANCE_SEQS: RefCell<HashMap<usize, u64>> = RefCell::new(HashMap::new());
}

fn backend_key(backend: &dyn FridayBackend) -> usize {
    std::ptr::from_ref(backend).cast::<()>() as usize
}

/// A backend proxy for a new secondary window instance numbered `seq`.
fn instance_backend(hub: &Rc<SharedBackendHub>, seq: u64) -> Box<dyn FridayBackend> {
    let backend: Box<dyn FridayBackend> = Box::new(hub.proxy());
    INSTANCE_SEQS.with(|seqs| seqs.borrow_mut().insert(backend_key(&*backend), seq));
    backend
}

fn instance_seq(s: &FridayUiState) -> Option<u64> {
    INSTANCE_SEQS.with(|seqs| seqs.borrow().get(&backend_key(&*s.backend)).copied())
}

/// Whether a window whose state carries `instance` still owns the registry slot numbered
/// `registered`. A state without a number (built outside the registry) keeps the old behaviour.
fn owns_secondary_slot(registered: u64, instance: Option<u64>) -> bool {
    instance.is_none_or(|instance| instance == registered)
}

/// Whether a live window numbered `instance` is the one the registry holds in a slot numbered
/// `registered`. Unlike [`owns_secondary_slot`], a state without a number is not the owner:
/// after `on_close` dropped its number, a late hook must not act for a newer window.
fn is_live_registered(registered: u64, instance: Option<u64>) -> bool {
    instance.is_some_and(|instance| instance == registered)
}

/// Whether `s` is the window the registry currently holds for `kind`.
fn is_registered_instance(kind: FridayWindowKind, s: &FridayUiState) -> bool {
    let instance = instance_seq(s);
    UI_WINDOWS.with(|cell| {
        cell.try_borrow()
            .is_ok_and(|reg| is_live_registered(reg.seq(kind), instance))
    })
}

/// Whether a newer window of `kind` took the registry slot since `s` began closing.
fn replaced_by_newer_instance(kind: FridayWindowKind, s: &FridayUiState) -> bool {
    let instance = instance_seq(s);
    UI_WINDOWS.with(|cell| {
        cell.try_borrow().is_ok_and(|reg| {
            let registered = reg.seq(kind);
            registered != 0 && !owns_secondary_slot(registered, instance)
        })
    })
}

struct LiveWindowBridge {
    headless: bool,
    #[cfg(feature = "bench")]
    disable_ws_trim: bool,
    started_at: Instant,
    settings_rev: Mutex<Option<Arc<AtomicU64>>>,
    position_reset_rev: Mutex<Option<Arc<AtomicU64>>>,
    last_position_reset_rev: AtomicU64,
    /// Palette interface size (`f32` bits), read by placement that has no UI state at hand.
    palette_zoom: AtomicU32,
    /// Height (DIP, zoomed, `f32` bits) of the palette shape being shown: 64 or 475 × zoom.
    palette_shape_height: AtomicU32,
    palette_positions: Mutex<BTreeMap<String, PalettePosition>>,
    palette_drag: Mutex<PaletteDrag>,
    app_handle: Mutex<Option<AppHandle<FridayUiState>>>,
    window: Mutex<Option<WindowHandle>>,
    tray: Mutex<Option<Arc<Tray>>>,
    registered_shortcuts: Mutex<Vec<(ShortcutId, Option<bool>)>>,
    last_hotkey_revision: AtomicU64,
    last_hotkey_signature: Mutex<String>,
    had_shortcut_conflict: AtomicBool,
    last_window_size: Mutex<(f32, f32)>,
    startup_trim_done: Mutex<bool>,
    /// When the deferred post-hide trim is due. Polls before then leave it pending.
    pending_hide_trim: Mutex<Option<Instant>>,
    last_trim_at: Mutex<Option<Instant>>,
    last_shown_at: Mutex<Option<Instant>>,
    last_hidden_at: Mutex<Option<Instant>>,
    /// C# `_poppedToRoot`: the palette was reset to the Launcher root and not shown since.
    popped_to_root: AtomicBool,
    /// Finished AI turns when the palette was last hidden (C# `_aiUnseen` when more arrive).
    ai_done_at_hide: AtomicUsize,
    /// Alt+Enter paste-in-place: ignore focus loss until then (C# `_pastingInPlace`).
    paste_in_place_until: Mutex<Option<Instant>>,
    /// Alt+Enter paste-in-place: bring the palette back to the front at this time.
    paste_in_place_reactivate_at: Mutex<Option<Instant>>,
    /// Alt+Enter paste-in-place: hide if the palette did not get the foreground back by then.
    paste_in_place_verify_at: Mutex<Option<Instant>>,
    ever_focused: AtomicBool,
    focused_now: AtomicBool,
    activate_on_show: AtomicBool,
    secondary_open_count: AtomicU64,
    tiles_window_seq: AtomicU64,
    tiles_active_seq: AtomicU64,
    tiles_focused: AtomicBool,
    tiles_last_tab: AtomicUsize,
    tiles_pinned: AtomicBool,
    tiles_window: Mutex<Option<WindowHandle>>,
    tiles_last_grid: Mutex<Option<(usize, usize, TileSize)>>,
    tiles_pointer_leave: Mutex<PointerLeaveTracker>,
    switcher_shown_at: Mutex<Option<Instant>>,
    /// Global shortcuts are unregistered while Settings records a chord (M4).
    hotkeys_suspended: AtomicBool,
    /// Settings lost the focus since it last had it (recording then gives the chords back).
    settings_focus_lost: AtomicBool,
}

static WINDOW_BRIDGE: OnceLock<LiveWindowBridge> = OnceLock::new();

fn any_secondary_visible() -> bool {
    WINDOW_BRIDGE
        .get()
        .is_some_and(|b| b.secondary_open_count.load(Ordering::Relaxed) > 0)
}

/// Schedules (or with `None` cancels) the deferred post-hide trim. A pending trim keeps the
/// later due time, so a Palette hide (+60 ms) cannot pull forward the wait for a closing
/// secondary window to release its resources (+1.5 s).
fn set_pending_hide_trim(bridge: &LiveWindowBridge, due: Option<Instant>) {
    if let Ok(mut slot) = bridge.pending_hide_trim.lock() {
        *slot = match (*slot, due) {
            (Some(pending), Some(due)) => Some(pending.max(due)),
            (_, due) => due,
        };
    }
}

fn maybe_trim_working_set(force_startup: bool, _reason: &'static str) {
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return;
    };
    if bridge.headless || native_window_visible(bridge) || any_secondary_visible() {
        return;
    }
    UI_WINDOWS.with(|cell| {
        if let Some(hub) = &cell.borrow().hub {
            hub.release_idle_caches();
        }
    });
    #[cfg(feature = "bench")]
    if bridge.disable_ws_trim {
        return;
    }
    let now = Instant::now();
    if let Ok(mut last) = bridge.last_trim_at.lock() {
        if !force_startup
            && let Some(wait) = last.and_then(|t| TRIM_COOLDOWN.checked_sub(now.duration_since(t)))
            && !wait.is_zero()
        {
            // Too soon after the last trim: trim once the cooldown ends instead of never, so a
            // secondary window closed right after a palette hide still gives its pages back.
            set_pending_hide_trim(bridge, Some(now + wait));
            if let Some(handle) = bridge.app_handle.lock().ok().and_then(|h| h.clone()) {
                handle.update_if(move |_, tx| {
                    tx.wake_after(wait);
                    false
                });
            }
            return;
        }
        *last = Some(now);
    }
    #[cfg(feature = "bench")]
    trace::record(
        "trim_begin",
        Detail::Trim {
            reason: _reason,
            return_code: None,
        },
    );
    let _return_code = trim_working_set_now();
    #[cfg(feature = "bench")]
    trace::record(
        "trim_end",
        Detail::Trim {
            reason: _reason,
            return_code: Some(_return_code),
        },
    );
}

/// Finished (not in-flight) AI turns, used for C# `KeepAiScreen` (`_aiUnseen`).
fn ai_done_count(s: &FridayUiState) -> usize {
    s.backend
        .ai_turns()
        .iter()
        .filter(|t| !matches!(t.status, AiTurnStatus::Sending | AiTurnStatus::Streaming))
        .count()
}

/// C# `MainWindow.HidePalette`: the single hide path for Esc, the hotkey, focus loss and
/// launches. Closes menus / Quick Look and cancels an open confirmation (so Enter after
/// reopening never runs a stale confirmation), then starts the pop-to-root grace period.
fn hide_palette_now(s: &mut FridayUiState) {
    mark_palette_hidden(s);
    hide_live_window();
}

/// Palette state and bookkeeping for a hide, without hiding the native window.
fn mark_palette_hidden(s: &mut FridayUiState) {
    s.close_transients_and_dialog();
    s.commit_note_if_open();
    s.release_idle_caches();
    s.window_visible = false;
    if let Some(bridge) = WINDOW_BRIDGE.get() {
        if let Ok(mut hidden) = bridge.last_hidden_at.lock() {
            *hidden = Some(Instant::now());
        }
        bridge
            .ai_done_at_hide
            .store(ai_done_count(s), Ordering::Relaxed);
    }
}

/// Delay before the palette takes the foreground back after a paste in place (C#
/// `PasteInPlaceAsync`: `await SendPasteAsync`, then `Task.Delay(150)`).
const PASTE_IN_PLACE_RETURN: Duration = Duration::from_millis(150);
/// How often to look again while the paste worker is still waiting or sending keys.
const PASTE_IN_PLACE_POLL: Duration = Duration::from_millis(15);

/// When the palette may take the foreground back once its first deadline came: `None` now,
/// `Some(at)` later. Never while the paste worker still waits for Alt to be let go or sends
/// Ctrl+V (taking the foreground then would paste into the palette or not at all), and not until
/// [`PASTE_IN_PLACE_RETURN`] after it finished.
fn paste_in_place_return_at(
    now: Instant,
    paste_in_flight: bool,
    paste_finished_at: Option<Instant>,
) -> Option<Instant> {
    if paste_in_flight {
        return Some(now + PASTE_IN_PLACE_POLL);
    }
    paste_finished_at
        .map(|done| done + PASTE_IN_PLACE_RETURN)
        .filter(|&at| at > now)
}

/// Alt+Enter 「開いたまま貼り付け」 hand-off (C# `PasteInPlaceAsync`): the paste moved the
/// foreground to the target app; keep the palette shown and take the foreground back 150 ms
/// after the paste worker is done (see [`paste_in_place_return_at`]).
fn begin_paste_in_place(tx: &mut Tx) {
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return;
    };
    let now = Instant::now();
    if let Ok(mut until) = bridge.paste_in_place_until.lock() {
        *until = Some(now + Duration::from_millis(1_000));
    }
    if let Ok(mut at) = bridge.paste_in_place_reactivate_at.lock() {
        *at = Some(now + PASTE_IN_PLACE_RETURN);
    }
    // A verify left over from an earlier Alt+Enter must not hide the palette mid-paste.
    if let Ok(mut at) = bridge.paste_in_place_verify_at.lock() {
        *at = None;
    }
    tx.wake_after(PASTE_IN_PLACE_RETURN);
}

fn pasting_in_place(s: &FridayUiState) -> bool {
    s.paste_in_place_requested
        || WINDOW_BRIDGE.get().is_some_and(|b| {
            b.paste_in_place_until
                .lock()
                .ok()
                .and_then(|t| *t)
                .is_some_and(|until| Instant::now() < until)
        })
}

/// Takes a due deadline out of `slot` (`true`), or asks for a wake at it.
fn take_due(slot: &Mutex<Option<Instant>>, now: Instant, tx: &mut Tx) -> bool {
    let Ok(mut t) = slot.lock() else {
        return false;
    };
    match *t {
        Some(at) if now >= at => {
            *t = None;
            true
        }
        Some(at) => {
            tx.wake_after(at - now);
            false
        }
        None => false,
    }
}

/// Steps the paste-in-place hand-off: reactivate, then hide if the palette did not get the
/// foreground back (a palette that is not in front cannot take keys).
fn step_paste_in_place(s: &mut FridayUiState, bridge: &LiveWindowBridge, tx: &mut Tx) {
    let now = Instant::now();
    if take_due(&bridge.paste_in_place_reactivate_at, now, tx) {
        match paste_in_place_return_at(
            now,
            friday_backend::paste::in_flight(),
            friday_backend::paste::last_finished_at(),
        ) {
            Some(at) => {
                // Still pasting: look again later, and keep ignoring the focus loss until then.
                if let Ok(mut until) = bridge.paste_in_place_until.lock() {
                    *until = Some(at + Duration::from_millis(1_000));
                }
                if let Ok(mut slot) = bridge.paste_in_place_reactivate_at.lock() {
                    *slot = Some(at);
                }
                tx.wake_after(at - now);
            }
            None => {
                if s.window_visible {
                    activate_live_window(bridge);
                }
                if let Ok(mut at) = bridge.paste_in_place_verify_at.lock() {
                    *at = Some(now + Duration::from_millis(300));
                }
                tx.wake_after(Duration::from_millis(300));
            }
        }
    }
    if take_due(&bridge.paste_in_place_verify_at, now, tx) {
        if let Ok(mut until) = bridge.paste_in_place_until.lock() {
            *until = None;
        }
        if s.window_visible && !bridge.focused_now.load(Ordering::Relaxed) {
            hide_palette_now(s);
        }
    }
}

/// 「Friday を終了」 in the palette's app menu (C# `ExitRequested`).
fn quit_if_requested(s: &mut FridayUiState) {
    if s.take_exit_request()
        && let Some(handle) = WINDOW_BRIDGE
            .get()
            .and_then(|b| b.app_handle.lock().ok().and_then(|h| h.clone()))
    {
        handle.quit();
    }
}

fn hide_live_window() {
    if let Some(bridge) = WINDOW_BRIDGE.get()
        && !bridge.headless
        && let Ok(win) = bridge.window.lock()
        && let Some(handle) = win.as_ref()
    {
        handle.hide();
    }
}

fn dismiss_palette_if_requested(s: &mut FridayUiState) -> bool {
    if !s.take_hide_request() {
        return false;
    }
    if let Some(hwnd) = s.backend.take_window_activation() {
        mark_palette_hidden(s);
        let window = WINDOW_BRIDGE
            .get()
            .and_then(|bridge| bridge.window.lock().ok()?.clone());
        if let Some(window) = window {
            window.hide_now();
        }
        let _ = win32::set_foreground(hwnd);
    } else {
        hide_palette_now(s);
    }
    true
}

/// Places the primary Palette window on the active cursor monitor: restores a valid saved
/// per-display dragged position from `palette-positions.json`, or falls back to the default
/// centered-top Home anchor (horizontally centered, 18% down from the work area top).
fn place_palette_window(window: &WindowHandle) {
    #[cfg(windows)]
    {
        let Some(bridge) = WINDOW_BRIDGE.get() else {
            return;
        };
        if bridge.headless {
            return;
        }
        let Some(mon) = activation::monitor_at_cursor() else {
            return;
        };
        // C# `InterfaceSize`: the zoomed width, height and header place the palette.
        let zoom = palette_zoom(bridge);
        let width_px = f64::from(dim::PANEL_WIDTH) * zoom * mon.scale;
        let expanded_h_px = f64::from(dim::PANEL_HEIGHT) * zoom * mon.scale;
        let header_h_px = f64::from(dim::HEADER_HEIGHT) * zoom * mon.scale;
        let home = palette_home(
            mon.work_area,
            width_px,
            PALETTE_TOP_MARGIN_FRACTION,
            expanded_h_px,
        );
        let key = mon.device_name.to_ascii_uppercase();
        let stored = bridge
            .palette_positions
            .lock()
            .ok()
            .and_then(|map| map.get(&key).copied());
        let anchor = stored
            .map(|pos| {
                if pos.centered {
                    // C# `StoredAnchor`: the centre of the work area for the current shape.
                    let shape_h_px = f64::from(f32::from_bits(
                        bridge.palette_shape_height.load(Ordering::Relaxed),
                    )) * mon.scale;
                    ScreenPoint::new(home.x, center_y(mon.work_area, shape_h_px))
                } else {
                    anchor_in_work_area(
                        ScreenPoint::new(pos.x * mon.scale, pos.y * mon.scale),
                        mon.work_area,
                    )
                }
            })
            .filter(|&pt| {
                is_restorable(
                    pt,
                    width_px,
                    header_h_px,
                    mon.work_area,
                    MINIMUM_VISIBLE_DIP * mon.scale,
                )
            })
            .unwrap_or(home);
        let x = anchor.x.round() as i32;
        let y = anchor.y.round() as i32;
        activation::set_window_origin(window, x, y);
    }
    #[cfg(not(windows))]
    {
        let _ = window;
    }
}

/// Publishes the palette interface size and shape height for [`place_palette_window`].
fn store_palette_zoom(s: &FridayUiState) {
    if let Some(bridge) = WINDOW_BRIDGE.get() {
        let zoom = s.interface_scale();
        bridge.palette_zoom.store(zoom.to_bits(), Ordering::Relaxed);
        bridge.palette_shape_height.store(
            (s.target_palette_height() * zoom).to_bits(),
            Ordering::Relaxed,
        );
    }
}

#[cfg(windows)]
fn palette_zoom(bridge: &LiveWindowBridge) -> f64 {
    let zoom = f64::from(f32::from_bits(bridge.palette_zoom.load(Ordering::Relaxed)));
    if zoom.is_finite() && zoom > 0.0 {
        zoom
    } else {
        1.0
    }
}

/// One palette drag (C# `DragSession`): the snap of the last `WM_MOVING`, the proposed rect
/// and time of the last step (for the speed gate), and the display it is on.
#[derive(Default)]
struct PaletteDrag {
    snap: Option<PaletteSnap>,
    last: Option<(Instant, i32, i32)>,
    display: Option<String>,
}

/// C# `OnDragFrame` / `EndDrag` on the OS move loop of the palette (only reachable when
/// `palette_draggable` is on: otherwise nothing is a `.window_drag()` region). While moving, the
/// left edge snaps to the vertical centre line, and on it the top to the default height or the
/// display's vertical centre ([`snap_palette`]). The drop is saved per display at once.
#[cfg(windows)]
fn palette_drag_step(ev: activation::WindowMove) -> Option<(i32, i32)> {
    let bridge = WINDOW_BRIDGE.get()?;
    let mut drag = bridge.palette_drag.lock().ok()?;
    match ev {
        activation::WindowMove::Begin => {
            *drag = PaletteDrag::default();
            None
        }
        activation::WindowMove::Moving { left, top, height } => {
            let cursor = activation::cursor_pos()?;
            let mon = activation::monitor_at_point(cursor.x as i32, cursor.y as i32)?;
            if drag.display.as_deref() != Some(mon.device_name.as_str()) {
                // Crossing displays: the centre line and stops come from the new display.
                drag.snap = None;
                drag.display = Some(mon.device_name.clone());
            }
            let now = Instant::now();
            // The first step has no speed yet: C# measures it over ~1 ms, so it never snaps.
            let speed = drag.last.map_or(f64::INFINITY, |(at, x, y)| {
                let step = f64::from(left - x).hypot(f64::from(top - y));
                step / mon.scale / now.duration_since(at).as_secs_f64().max(0.001)
            });
            drag.last = Some((now, left, top));
            let zoom = palette_zoom(bridge);
            let home = palette_home(
                mon.work_area,
                f64::from(dim::PANEL_WIDTH) * zoom * mon.scale,
                PALETTE_TOP_MARGIN_FRACTION,
                f64::from(dim::PANEL_HEIGHT) * zoom * mon.scale,
            );
            let snap = snap_palette(
                ScreenPoint::new(f64::from(left), f64::from(top)),
                home,
                mon.work_area,
                f64::from(height),
                SNAP_DISTANCE_DIP * mon.scale,
                drag.snap,
                speed,
            );
            drag.snap = Some(snap);
            Some((snap.anchor.x.round() as i32, snap.anchor.y.round() as i32))
        }
        activation::WindowMove::End => {
            let snap = drag.snap.take()?;
            drop(drag);
            save_dropped_palette_position(bridge, snap);
            None
        }
    }
}

/// C# `EndDrag`: dropped on the default spot forgets the display's position; dropped on the
/// vertical centre keeps it centred (re-derived from the work area later); anywhere else is
/// kept as a DIP offset from the work area.
#[cfg(windows)]
fn save_dropped_palette_position(bridge: &LiveWindowBridge, snap: PaletteSnap) {
    let Some(window) = bridge.window.lock().ok().and_then(|w| w.clone()) else {
        return;
    };
    let Some(mon) = activation::monitor_for_window(&window) else {
        return;
    };
    let key = mon.device_name.to_ascii_uppercase();
    let offset = offset_in_work_area(snap.anchor, mon.work_area);
    let position = PalettePosition {
        x: offset.x / mon.scale,
        y: offset.y / mon.scale,
        centered: snap.height == Some(PaletteHeightSnap::Center),
    };
    let snapshot = bridge.palette_positions.lock().ok().map(|mut map| {
        if snap.height == Some(PaletteHeightSnap::Home) {
            map.remove(&key);
        } else {
            map.insert(key, position);
        }
        map.clone()
    });
    if let Some(map) = snapshot {
        UI_WINDOWS.with(|cell| {
            if let Some(hub) = cell.borrow().hub.as_ref() {
                hub.save_palette_positions(&map);
            }
        });
    }
}

/// Computes exact grid-fitted Tile Launcher dimensions (DIP) and physical placement for the
/// target monitor work area & DPI (matching C# `TileWindow.Sizing` / `TileGridSizing`).
fn compute_tiles_open_layout(
    cols: usize,
    rows: usize,
    size: TileSize,
    cursor_hint: Option<(i32, i32)>,
    at_cursor: bool,
) -> (f32, f32, Option<TileWindowLayout>) {
    #[cfg(windows)]
    {
        let mon = cursor_hint
            .and_then(|(x, y)| activation::monitor_at_point(x, y))
            .or_else(activation::monitor_at_cursor);
        if let Some(mon) = mon {
            let cursor = if at_cursor {
                cursor_hint
                    .map(|(x, y)| ScreenPoint::new(f64::from(x), f64::from(y)))
                    .or_else(activation::cursor_pos)
            } else {
                None
            };
            let layout = compute_tile_window_layout(
                cols,
                rows,
                size,
                mon.work_area,
                mon.scale,
                at_cursor,
                cursor,
            );
            return (layout.width_dip, layout.height_dip, Some(layout));
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (cursor_hint, at_cursor);
    }
    let (w, h) = tile_window_dip_size(cols, rows, size);
    (w, h, None)
}

/// Applies the exact grid-fitted origin (per-monitor DPI, clamped inside work area) to the
/// Tile Launcher native window.
fn apply_tiles_window_origin(
    window: &WindowHandle,
    cols: usize,
    rows: usize,
    size: TileSize,
    cursor_hint: Option<(i32, i32)>,
    at_cursor: bool,
) {
    #[cfg(windows)]
    {
        let (_, _, layout) = compute_tiles_open_layout(cols, rows, size, cursor_hint, at_cursor);
        if let Some(layout) = layout {
            activation::set_window_origin(window, layout.left_px, layout.top_px);
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (window, cols, rows, size, cursor_hint, at_cursor);
    }
}

/// Resizes the open Tile Launcher window when switching tabs or editing grid dimensions/density,
/// preserving its center on the current monitor clamped inside the work area.
fn resize_and_recenter_tiles_window(
    window: &WindowHandle,
    cols: usize,
    rows: usize,
    size: TileSize,
) {
    #[cfg(windows)]
    {
        let mon = activation::monitor_for_window(window).or_else(activation::monitor_at_cursor);
        if let Some(mon) = mon {
            let prev_center = activation::window_rect(window)
                .map(|r| ScreenPoint::new(r.x + r.width / 2.0, r.y + r.height / 2.0));
            let layout = compute_tile_window_layout(
                cols,
                rows,
                size,
                mon.work_area,
                mon.scale,
                prev_center.is_some(),
                prev_center,
            );
            activation::set_window_bounds(
                window,
                layout.left_px,
                layout.top_px,
                layout.width_px,
                layout.height_px,
            );
            return;
        }
    }
    let (w, h) = tile_window_dip_size(cols, rows, size);
    window.resize((w, h));
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum TileToggleAction {
    IgnoreDisabled,
    Close,
    BringToFront,
    Open,
}

/// Pure toggle decision matching C# `TileWindow.Toggle`:
/// - disabled -> do nothing
/// - visible & foreground -> close
/// - visible & buried behind another window -> bring to front without moving
/// - closed -> open
fn decide_tile_toggle(enabled: bool, is_open: bool, is_focused: bool) -> TileToggleAction {
    if !enabled {
        return TileToggleAction::IgnoreDisabled;
    }
    if !is_open {
        return TileToggleAction::Open;
    }
    if is_focused {
        TileToggleAction::Close
    } else {
        TileToggleAction::BringToFront
    }
}

fn reset_tiles_pointer_leave() {
    if let Some(bridge) = WINDOW_BRIDGE.get()
        && let Ok(mut tracker) = bridge.tiles_pointer_leave.lock()
    {
        tracker.reset();
    }
}

fn clear_tiles_bridge_state() {
    if let Some(bridge) = WINDOW_BRIDGE.get() {
        bridge.tiles_focused.store(false, Ordering::Relaxed);
        if let Ok(mut w) = bridge.tiles_window.lock() {
            *w = None;
        }
        if let Ok(mut g) = bridge.tiles_last_grid.lock() {
            *g = None;
        }
        if let Ok(mut tracker) = bridge.tiles_pointer_leave.lock() {
            tracker.reset();
        }
    }
}

fn sync_secondary_count(reg: &OpenSecondaryWindows) {
    let count = u64::from(reg.settings.is_some())
        + u64::from(reg.notes_visible)
        + u64::from(reg.tiles.is_some())
        + u64::from(reg.switcher_visible);
    if let Some(b) = WINDOW_BRIDGE.get() {
        b.secondary_open_count.store(count, Ordering::Relaxed);
    }
}

/// Lazily spawns or focuses an independent native secondary window on the UI thread.
fn open_independent_window_on_ui(
    kind: FridayWindowKind,
    settings_tab: Option<SettingsCategory>,
    editor: Option<SettingsEditor>,
) {
    if kind == FridayWindowKind::Notes {
        notes_window::open(None, false);
        return;
    }
    if kind == FridayWindowKind::TileLauncher {
        open_tiles_window_on_ui(None, false);
        return;
    }
    UI_WINDOWS.with(|cell| {
        let mut reg = cell.borrow_mut();
        let Some(hub) = reg.hub.as_ref().map(Rc::clone) else {
            return;
        };
        match kind {
            FridayWindowKind::Settings => {
                if let Some((app_h, win_h)) = reg.settings.as_ref()
                    && app_h.is_visible()
                {
                    if settings_tab.is_some() || editor.is_some() {
                        app_h.update(move |s, _| {
                            if let Some(tab) = settings_tab {
                                s.navigate_settings(tab);
                            }
                            if let Some(editor) = editor {
                                s.apply_settings_editor(editor);
                            }
                        });
                    }
                    win_h.focus();
                    return;
                }
                let seq = reg.next_seq();
                let (spec, app_h) = make_settings_window(&hub, seq, settings_tab, editor);
                reg.settings_seq = seq;
                let win_h = rune::open_window(spec);
                if let Some(bridge) = WINDOW_BRIDGE.get() {
                    bridge.settings_focus_lost.store(false, Ordering::Relaxed);
                }
                let w = app_h.clone();
                hub.set_waker(FridayWindowKind::Settings, move || {
                    if w.is_visible() {
                        w.wake();
                    }
                });
                reg.settings = Some((app_h, win_h));
                sync_secondary_count(&reg);
            }
            FridayWindowKind::Notes => {}
            FridayWindowKind::TileLauncher => {}
            FridayWindowKind::WindowSwitcher => open_switcher(&mut reg, &hub, None, false),
            FridayWindowKind::Palette => {}
        }
    });
}

fn close_secondary_on_ui(kind: FridayWindowKind) {
    if kind == FridayWindowKind::WindowSwitcher {
        hide_switcher_on_ui();
        return;
    }
    if kind == FridayWindowKind::TileLauncher {
        clear_tiles_bridge_state();
    }
    UI_WINDOWS.with(|cell| {
        let mut reg = cell.borrow_mut();
        let slot = match kind {
            FridayWindowKind::Settings => reg.settings.take(),
            FridayWindowKind::Notes => {
                reg.notes_visible = false;
                reg.notes.take()
            }
            FridayWindowKind::TileLauncher => reg.tiles.take(),
            FridayWindowKind::WindowSwitcher => None,
            FridayWindowKind::Palette => None,
        };
        // The closing instance no longer owns the slot: its late `on_close` leaves a window
        // opened in the meantime alone (M3).
        if let Some(seq) = reg.seq_mut(kind) {
            *seq = 0;
        }
        if let Some(hub) = reg.hub.as_ref() {
            hub.remove_waker(kind);
        }
        sync_secondary_count(&reg);
        if let Some((app_h, _)) = slot {
            app_h.close();
        }
    });
    if kind == FridayWindowKind::Settings {
        resume_shortcuts_after_recording();
    }
}

fn open_tiles_window_on_ui(cursor_hint: Option<(i32, i32)>, at_cursor: bool) {
    UI_WINDOWS.with(|cell| {
        let mut reg = cell.borrow_mut();
        let Some(hub) = reg.hub.as_ref().map(Rc::clone) else {
            return;
        };
        if !hub.tile_launcher_enabled() {
            return;
        }
        if let Some((app_h, win_h)) = reg.tiles.as_ref()
            && app_h.is_visible()
        {
            #[cfg(windows)]
            activation::bring_to_front(win_h);
            #[cfg(not(windows))]
            win_h.focus();
            return;
        }
        reset_tiles_pointer_leave();
        let seq = reg.next_seq();
        let (spec, app_h) = make_tiles_window(&hub, seq, cursor_hint, at_cursor);
        reg.tiles_seq = seq;
        let win_h = rune::open_window(spec);
        app_h.update(|_, tx| tx.request_poll());
        let w = app_h.clone();
        hub.set_waker(FridayWindowKind::TileLauncher, move || {
            if w.is_visible() {
                w.wake();
            }
        });
        reg.tiles = Some((app_h, win_h));
        sync_secondary_count(&reg);
    });
}

fn toggle_independent_tiles_on_ui(at_cursor: bool) {
    let (enabled, is_open) = UI_WINDOWS.with(|cell| {
        let reg = cell.borrow();
        let enabled = reg
            .hub
            .as_ref()
            .is_some_and(|hub| hub.tile_launcher_enabled());
        let is_open = reg.tiles.as_ref().is_some_and(|(h, _)| h.is_visible());
        (enabled, is_open)
    });
    #[cfg(windows)]
    let is_focused = UI_WINDOWS.with(|cell| {
        cell.borrow()
            .tiles
            .as_ref()
            .is_some_and(|(_, win)| activation::is_foreground(win))
    });
    #[cfg(not(windows))]
    let is_focused = WINDOW_BRIDGE
        .get()
        .is_some_and(|b| b.tiles_focused.load(Ordering::Relaxed));
    match decide_tile_toggle(enabled, is_open, is_focused) {
        TileToggleAction::IgnoreDisabled => {}
        TileToggleAction::Close => close_secondary_on_ui(FridayWindowKind::TileLauncher),
        TileToggleAction::BringToFront => {
            UI_WINDOWS.with(|cell| {
                if let Some((_, win_h)) = cell.borrow().tiles.as_ref() {
                    #[cfg(windows)]
                    activation::bring_to_front(win_h);
                    #[cfg(not(windows))]
                    win_h.focus();
                }
            });
        }
        TileToggleAction::Open => open_tiles_window_on_ui(None, at_cursor),
    }
}

fn toggle_independent_notes_on_ui() {
    notes_window::open(None, true);
}

fn open_independent_window_from_any_thread(
    handle: &AppHandle<FridayUiState>,
    kind: FridayWindowKind,
) {
    handle.update_urgent(move |_, _| {
        open_independent_window_on_ui(kind, None, None);
    });
}

/// If a palette action asked to open Settings/Notes/Tiles/Switcher, route it to a lazily spawned
/// independent native window and keep the primary window strictly on Palette.
fn route_palette_window_switch(s: &mut FridayUiState) -> bool {
    if WINDOW_BRIDGE.get().is_none_or(|b| b.headless) {
        return false;
    }
    if s.active_window == FridayWindowKind::Palette {
        return false;
    }
    let target = s.active_window;
    let tab = (target == FridayWindowKind::Settings).then_some(s.settings_tab);
    let editor = s.take_settings_editor();
    if editor.is_some() {
        s.take_hide_request();
    }
    s.active_window = FridayWindowKind::Palette;
    s.close_transients();
    s.window_visible = false;
    s.release_idle_caches();
    hide_live_window();
    if target == FridayWindowKind::WindowSwitcher
        && let Some(handle) = WINDOW_BRIDGE
            .get()
            .and_then(|bridge| bridge.app_handle.lock().ok()?.clone())
    {
        // Let Windows restore the previous foreground window before measuring the switcher monitor.
        std::thread::spawn(move || {
            std::thread::sleep(std::time::Duration::from_millis(80));
            open_independent_window_from_any_thread(&handle, target);
        });
    } else if target == FridayWindowKind::Notes {
        let action = s.note_open_action.take();
        notes_window::open(action, true);
    } else {
        open_independent_window_on_ui(target, tab, editor);
    }
    true
}

fn on_key(s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let handled = s.handle_key(ev, tx);
    quit_if_requested(s);
    if route_palette_window_switch(s) {
        return true;
    }
    if s.take_paste_in_place_request() {
        begin_paste_in_place(tx);
    }
    dismiss_palette_if_requested(s);
    handled
}

/// Quit (tray 「終了」, logoff, shutdown): keep what was typed in Notes.
fn on_quit(s: &mut FridayUiState, _tx: &mut Tx) {
    s.commit_note_if_open();
}

fn on_poll(s: &mut FridayUiState, now: f64, tx: &mut Tx) -> bool {
    #[cfg(feature = "bench")]
    if !s.window_visible {
        trace::record("hidden_poll", Detail::None);
    }
    let mut dirty = s.window_visible && (s.step_animations(now, tx) | s.poll_notes(now, tx));
    dirty |= s.poll_backend();
    if s.take_backend_update() {
        notify_update_staged(s);
    }
    quit_if_requested(s);
    if route_palette_window_switch(s) {
        dirty = true;
    }
    if s.take_paste_in_place_request() {
        begin_paste_in_place(tx);
    }
    dirty |= dismiss_palette_if_requested(s);
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return dirty;
    };
    if bridge.headless {
        return dirty;
    }
    step_paste_in_place(s, bridge, tx);

    // Raw Input global double-Ctrl trigger -> lazily toggle the independent Tile Launcher window.
    if s.backend.poll_raw_input_tile_trigger() {
        let st = s.backend.settings();
        if st.tile_launcher_enabled && st.tile_double_ctrl {
            toggle_independent_tiles_on_ui(st.tile_open_at_cursor);
        }
    }

    // Raw Input empty-desktop double-click (ADR-0170) -> open Tile Launcher right around the click.
    if let Some((cx, cy)) = s.backend.poll_desktop_double_click() {
        let st = s.backend.settings();
        if st.tile_launcher_enabled && st.tile_desktop_double_click {
            open_tiles_window_on_ui(Some((cx, cy)), true);
        }
    }

    if let Some(name) = s.backend.take_keyword_confirmation() {
        snippet_toast::show(&name, s.backend.settings());
    }

    // A typed keyword whose snippet asks for arguments (C# `PromptKeywordArguments`): ask in the
    // Snippets palette; the paste then replaces the keyword.
    if let Some(id) = s.backend.poll_keyword_prompt()
        && let Some(handle) = bridge.app_handle.lock().ok().and_then(|h| h.clone())
    {
        show_palette(s, tx, &handle, PaletteMode::Snippets, false);
        s.select_keyword_snippet(&id, tx);
        // C# `ShowPromptPalette`: a palette that did not get the foreground closes (and forgets
        // the keyword), or the argument typed next would go to the app and the paste would delete
        // the wrong characters. Same check as after a paste in place.
        if let Ok(mut at) = bridge.paste_in_place_verify_at.lock() {
            *at = Some(Instant::now() + Duration::from_millis(300));
        }
        tx.wake_after(Duration::from_millis(300));
        dirty = true;
    }

    // Settings › 一般 「パレット位置をリセット」: clear in-memory cache and snap back to Home.
    let reset_rev = bridge
        .position_reset_rev
        .lock()
        .ok()
        .and_then(|h| h.as_ref().map(|rev| rev.load(Ordering::Acquire)))
        .unwrap_or(0);
    if reset_rev != bridge.last_position_reset_rev.load(Ordering::Acquire) {
        bridge
            .last_position_reset_rev
            .store(reset_rev, Ordering::Release);
        if let Ok(mut map) = bridge.palette_positions.lock() {
            map.clear();
        }
        store_palette_zoom(s);
        if let Ok(win) = bridge.window.lock()
            && let Some(handle) = win.as_ref()
        {
            place_palette_window(handle);
        }
    }

    // Zero-allocation hotkey change detection via shared settings revision counter.
    let current_rev = bridge
        .settings_rev
        .lock()
        .ok()
        .and_then(|h| h.as_ref().map(|rev| rev.load(Ordering::Acquire)))
        .unwrap_or(0);
    let prev_rev = bridge.last_hotkey_revision.load(Ordering::Acquire);
    if current_rev != 0 && current_rev != prev_rev {
        bridge
            .last_hotkey_revision
            .store(current_rev, Ordering::Release);
        let sig = hotkey_signature(s.backend.settings());
        let changed = bridge
            .last_hotkey_signature
            .lock()
            .ok()
            .is_some_and(|last| !last.is_empty() && *last != sig);
        if changed && let Some(app_handle) = bridge.app_handle.lock().ok().and_then(|h| h.clone()) {
            let tray = bridge.tray.lock().ok().and_then(|t| t.clone());
            register_configured_shortcuts(&app_handle, tray.as_deref(), s.backend.settings());
        }
    }

    // Resize native Palette window for Compact 64px rest height and temporary +24px spring
    // overshoot headroom (resized once on flight start and once on settle — zero per-frame jank).
    let target_size = s.desired_window_size();
    if let Ok(mut last_size) = bridge.last_window_size.lock()
        && (*last_size != target_size)
    {
        *last_size = target_size;
        if let Ok(win) = bridge.window.lock()
            && let Some(handle) = win.as_ref()
        {
            handle.resize(target_size);
        }
    }

    // One-shot startup or post-hide working-set trim once the native HWND is confirmed hidden.
    if !s.window_visible && !native_window_visible(bridge) {
        if let Ok(mut done) = bridge.startup_trim_done.lock()
            && !*done
        {
            let elapsed = bridge.started_at.elapsed();
            if elapsed < STARTUP_TRIM_DELAY {
                tx.wake_after((STARTUP_TRIM_DELAY - elapsed).max(Duration::from_millis(25)));
            } else if !s.backend.index_status().scanning {
                *done = true;
                drop(done);
                set_pending_hide_trim(bridge, None);
                maybe_trim_working_set(true, "startup");
            }
        } else if take_due(&bridge.pending_hide_trim, Instant::now(), tx) {
            maybe_trim_working_set(false, "hide");
        }
    }

    dirty
}

fn ensure_raw_input_registered() {
    UI_WINDOWS.with(|cell| {
        if let Ok(registry) = cell.try_borrow()
            && let Some(hub) = registry.hub.as_ref()
        {
            hub.ensure_raw_input_registered();
        }
    });
}

fn on_visibility(s: &mut FridayUiState, visible: bool, tx: &mut Tx) {
    s.window_visible = visible;
    #[cfg(feature = "bench")]
    bench::visibility(visible, "rune_visibility");
    if visible {
        s.restore_visible_caches();
        if let Some(bridge) = WINDOW_BRIDGE.get() {
            set_pending_hide_trim(bridge, None);
            if bridge.activate_on_show.swap(false, Ordering::Relaxed) {
                activate_live_window(bridge);
            }
        }
    } else {
        UI_WINDOWS.with(|cell| {
            if let Some(release) = &cell.borrow().release_palette_glass {
                release();
            }
        });
        s.commit_note_if_open();
        s.release_idle_caches();
        if let Some(bridge) = WINDOW_BRIDGE.get()
            && let Ok(mut hidden) = bridge.last_hidden_at.lock()
        {
            *hidden = Some(Instant::now());
        }
        if let Some(bridge) = WINDOW_BRIDGE.get() {
            if bridge.startup_trim_done.lock().is_ok_and(|done| *done) {
                // Defer 60 ms so Win32 `ShowWindow(SW_HIDE)` clears `WS_VISIBLE` before trimming.
                let delay = Duration::from_millis(60);
                set_pending_hide_trim(bridge, Some(Instant::now() + delay));
                tx.wake_after(delay);
            } else {
                tx.request_poll();
            }
        }
    }
}

fn on_focus(s: &mut FridayUiState, focused: bool, _tx: &mut Tx) {
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return;
    };
    if bridge.headless {
        return;
    }
    bridge.focused_now.store(focused, Ordering::Relaxed);
    if focused {
        #[cfg(feature = "bench")]
        if s.window_visible {
            bench::visibility(true, "native_focus");
        }
        bridge.ever_focused.store(true, Ordering::Relaxed);
        return;
    }
    if bridge
        .last_shown_at
        .lock()
        .ok()
        .and_then(|t| *t)
        .is_some_and(|shown_at| shown_at.elapsed() < SHOW_FOCUS_GRACE)
    {
        return;
    }
    // C# `Activated` -> Deactivated: hide (and cancel any open confirmation), except while an
    // Alt+Enter paste briefly hands the foreground to the paste target.
    if bridge.ever_focused.load(Ordering::Relaxed)
        && !s.recording_hotkey
        && !pasting_in_place(s)
        && s.active_window == FridayWindowKind::Palette
    {
        hide_palette_now(s);
    }
}

fn activate_live_window(bridge: &LiveWindowBridge) {
    let window = bridge.window.lock().ok().and_then(|window| window.clone());
    if let Some(window) = window {
        #[cfg(windows)]
        activation::bring_to_front(&window);
        #[cfg(not(windows))]
        window.focus();
    }
}

fn native_window_visible(bridge: &LiveWindowBridge) -> bool {
    #[cfg(windows)]
    return bridge
        .window
        .lock()
        .ok()
        .is_some_and(|window| window.as_ref().is_some_and(activation::is_visible));
    #[cfg(not(windows))]
    {
        let _ = bridge;
        false
    }
}

/// Shows the Palette from a hotkey, the tray, or a reopen. Every show path comes through here.
fn show_from_shortcut(s: &mut FridayUiState, handle: &AppHandle<FridayUiState>) {
    store_palette_zoom(s);
    s.backend.remember_foreground_window();
    let was_visible = s.window_visible;
    if !was_visible {
        s.backend.capture_selection_for_snippets();
    }
    s.window_visible = true;
    s.restore_visible_caches();
    #[cfg(feature = "bench")]
    trace::record("window_open_called", Detail::None);
    if let Some(bridge) = WINDOW_BRIDGE.get() {
        if let Ok(mut shown) = bridge.last_shown_at.lock() {
            *shown = Some(Instant::now());
        }
        if was_visible {
            activate_live_window(bridge);
        } else {
            if let Ok(win) = bridge.window.lock()
                && let Some(win_h) = win.as_ref()
            {
                place_palette_window(win_h);
            }
            bridge.activate_on_show.store(true, Ordering::Relaxed);
        }
    }
    handle.open();
}

fn on_modifiers(s: &mut FridayUiState, mods: Mods, _tx: &mut Tx) {
    s.ctrl_held = mods.ctrl;
}

fn on_reopen(s: &mut FridayUiState, _has_visible: bool, tx: &mut Tx) -> bool {
    let Some(handle) = WINDOW_BRIDGE
        .get()
        .and_then(|b| b.app_handle.lock().ok().and_then(|h| h.clone()))
    else {
        return false;
    };
    maybe_retry_conflicted_shortcuts(&handle, s.backend.settings());
    show_launcher(s, tx, &handle);
    true
}

// ---------------------------------------------------------------------------
// Lazily spawned independent secondary native windows
// ---------------------------------------------------------------------------

/// A secondary window closed. Only the instance that still owns its registry slot clears it,
/// drops the waker and lowers the open count (M3): the late close of a window that was already
/// replaced by a newer one only releases its own caches. Returns `false` for such a replaced
/// window (a window whose slot was already emptied by `close_secondary_on_ui` returns `true`).
fn on_secondary_closed(kind: FridayWindowKind, s: &mut FridayUiState) -> bool {
    s.window_visible = false;
    s.release_idle_caches();
    let replaced = replaced_by_newer_instance(kind, s);
    let instance = INSTANCE_SEQS.with(|seqs| seqs.borrow_mut().remove(&backend_key(&*s.backend)));
    UI_WINDOWS.with(|cell| {
        let mut reg = cell.borrow_mut();
        if !owns_secondary_slot(reg.seq(kind), instance) {
            return;
        }
        if let Some(seq) = reg.seq_mut(kind) {
            *seq = 0;
        }
        match kind {
            FridayWindowKind::Settings => reg.settings = None,
            FridayWindowKind::Notes => {
                reg.notes = None;
                reg.notes_visible = false;
            }
            FridayWindowKind::TileLauncher => reg.tiles = None,
            FridayWindowKind::WindowSwitcher => {
                reg.switcher = None;
                reg.release_switcher_glass = None;
                reg.switcher_visible = false;
            }
            FridayWindowKind::Palette => {}
        }
        if let Some(hub) = reg.hub.as_ref() {
            hub.remove_waker(kind);
        }
        sync_secondary_count(&reg);
    });
    if kind == FridayWindowKind::Settings && !replaced {
        resume_shortcuts_after_recording();
    }
    // Every close may have left nothing on screen: release caches and trim (item 8).
    trim_after_secondary_hide();
    !replaced
}

/// Rune releases a secondary window's native window, GPU resources and host after its
/// visibility / close hook, on a later event-loop turn. Compacting the heap and trimming the
/// working set before that would measure the window as still alive, so the trim waits for it.
const SECONDARY_TRIM_SETTLE: Duration = Duration::from_millis(1500);

fn trim_after_secondary_hide() {
    if let Some(bridge) = WINDOW_BRIDGE.get()
        && let Some(handle) = bridge.app_handle.lock().ok().and_then(|h| h.clone())
    {
        handle.update_if(|_, tx| {
            if let Some(bridge) = WINDOW_BRIDGE.get() {
                // The palette's poll runs the trim (and the idle-cache release) once it is due.
                set_pending_hide_trim(bridge, Some(Instant::now() + SECONDARY_TRIM_SETTLE));
            }
            tx.wake_after(SECONDARY_TRIM_SETTLE);
            false
        });
    }
}

/// Shows the backup save / open dialog Settings asked for (`backup_pick_requested`) on a
/// worker thread (the dialog blocks its thread), then hands the chosen path back to Settings.
fn poll_backup_pick(s: &mut FridayUiState) -> bool {
    let Some(save) = s.backup_pick_requested.take() else {
        return false;
    };
    let handles = UI_WINDOWS.with(|cell| {
        let reg = cell.borrow();
        let (settings, window) = reg.settings.as_ref()?;
        #[cfg(windows)]
        let owner = activation::raw_hwnd(window).unwrap_or(0);
        #[cfg(not(windows))]
        let owner = {
            let _ = window;
            0
        };
        Some((settings.clone(), owner))
    });
    let Some((settings, owner)) = handles else {
        return false;
    };
    let suggested = if save {
        s.backend.backup_suggested_name()
    } else {
        String::new()
    };
    if let Err(error) = std::thread::Builder::new()
        .name("friday-backup-picker".into())
        .spawn(move || {
            match friday_backend::file_picker::pick_backup_file(owner, save, &suggested) {
                Ok(Some(path)) => settings.update(move |s, _| {
                    if save {
                        s.export_backup_to(&path);
                    } else {
                        s.open_backup(&path);
                    }
                }),
                Ok(None) => {}
                Err(error) => settings.update(move |s, _| s.set_hud(error, true)),
            }
        })
    {
        s.set_hud(error.to_string(), true);
    }
    true
}

/// Settings › 共有定義 「参照…」: the `.json` picker on a worker thread, owned by the settings
/// window; the picked path is added to the list.
fn poll_shared_file_pick(s: &mut FridayUiState) -> bool {
    if !std::mem::take(&mut s.shared_file_pick_requested) {
        return false;
    }
    let handles = UI_WINDOWS.with(|cell| {
        let reg = cell.borrow();
        let (settings, window) = reg.settings.as_ref()?;
        #[cfg(windows)]
        let owner = activation::raw_hwnd(window).unwrap_or(0);
        #[cfg(not(windows))]
        let owner = {
            let _ = window;
            0
        };
        Some((settings.clone(), owner))
    });
    let Some((settings, owner)) = handles else {
        return false;
    };
    if let Err(error) = std::thread::Builder::new()
        .name("friday-shared-picker".into())
        .spawn(
            move || match friday_backend::file_picker::pick_shared_definition_file(owner) {
                Ok(Some(path)) => settings.update(move |s, _| {
                    s.add_shared_file(Some(&path));
                }),
                Ok(None) => {}
                Err(error) => settings.update(move |s, _| s.set_hud(error, true)),
            },
        )
    {
        s.set_hud(error.to_string(), true);
    }
    true
}

fn make_settings_window(
    hub: &Rc<SharedBackendHub>,
    seq: u64,
    initial_tab: Option<SettingsCategory>,
    editor: Option<SettingsEditor>,
) -> (WindowSpec<FridayUiState>, AppHandle<FridayUiState>) {
    let backend = instance_backend(hub, seq);
    let spec = AppSpec::<FridayUiState> {
        fonts: FRIDAY_FONTS,
        families: FRIDAY_FAMILIES,
        poll: Some(|s, _now, tx| {
            s.apply_pending_focus(tx);
            let dirty = s.poll_backend()
                | notes_window::poll_folder_settings(s)
                | poll_backup_pick(s)
                | poll_shared_file_pick(s);
            sync_hotkey_recording(s);
            // 「アンインストール」 began from Settings › 情報: quit like 「Friday を終了」.
            quit_if_requested(s);
            if s.active_window != FridayWindowKind::Settings || s.take_hide_request() {
                s.active_window = FridayWindowKind::Settings;
                close_secondary_on_ui(FridayWindowKind::Settings);
            }
            dirty
        }),
        on_key: Some(|s, ev, tx| {
            let handled = s.handle_key(ev, tx);
            sync_hotkey_recording(s);
            if s.active_window != FridayWindowKind::Settings || s.take_hide_request() {
                // Ctrl+, / Alt+1..5 go on to the window they name; Esc and 「パレットへ戻る」
                // only close Settings, as before (M2).
                let target = window_switch_target(ev, s.active_window, FridayWindowKind::Settings);
                s.active_window = FridayWindowKind::Settings;
                close_secondary_on_ui(FridayWindowKind::Settings);
                if let Some(target) = target {
                    open_window_target_on_ui(target);
                }
            }
            handled
        }),
        ..AppSpec::new(
            "Friday 設定",
            (dim::SETTINGS_WIDTH, dim::SETTINGS_HEIGHT),
            FridayUiState::new,
            settings_view,
        )
    };
    let app = App::new(spec)
        .release_gpu_when_closed()
        .gpu_memory_policy(GpuMemoryPolicy::Manual {
            block_size: (2 * 1024 * 1024)..(4 * 1024 * 1024),
        })
        .font_smoothing(FontSmoothing::WindfoilChromium)
        .compositor(UiGlassCompositor::new())
        .windows_window(WindowsWindowOptions::default().tool_window(false))
        .window_options(WindowOptions {
            borderless: true,
            transparent: true,
            resizable: true,
            always_on_top: false,
            min_size: Some((680.0, 480.0)),
            ..Default::default()
        })
        // Borderless + resizable: drop the OS caption again on every native (re)creation.
        .on_window(|_window| {
            ensure_raw_input_registered();
            #[cfg(windows)]
            activation::refresh_frame(_window);
        })
        .init(move || {
            let mut state = FridayUiState::for_window(backend, FridayWindowKind::Settings);
            if let Some(tab) = initial_tab {
                state.navigate_settings(tab);
            }
            if let Some(editor) = editor {
                state.apply_settings_editor(editor);
            }
            state.window_visible = true;
            state
        })
        .on_focus(|s, focused, _| {
            if is_registered_instance(FridayWindowKind::Settings, s)
                && let Some(bridge) = WINDOW_BRIDGE.get()
            {
                bridge
                    .settings_focus_lost
                    .store(!focused, Ordering::Relaxed);
                sync_hotkey_recording(s);
            }
        })
        .on_close(|s, _| {
            on_secondary_closed(FridayWindowKind::Settings, s);
        });
    let app_h = app.handle();
    (WindowSpec::from_app("settings", app), app_h)
}

fn tiles_overlay_open(s: &FridayUiState) -> bool {
    // An OS picker owned by the window counts too (C# `_picking`): it keeps the window up.
    s.tile_pick.is_some()
        || s.tile_modal_open()
        || s.tile_menu_open
        || s.tile_context.is_some()
        || s.tile_tab_context.is_some()
}

fn tiles_on_key(s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let handled = s.handle_key(ev, tx);
    if s.active_window == FridayWindowKind::Settings {
        let tab = s.settings_tab;
        s.active_window = FridayWindowKind::TileLauncher;
        s.window_visible = false;
        close_secondary_on_ui(FridayWindowKind::TileLauncher);
        open_independent_window_on_ui(FridayWindowKind::Settings, Some(tab), None);
    } else if s.active_window != FridayWindowKind::TileLauncher || s.take_hide_request() {
        let target = window_switch_target(ev, s.active_window, FridayWindowKind::TileLauncher);
        s.active_window = FridayWindowKind::TileLauncher;
        s.window_visible = false;
        close_secondary_on_ui(FridayWindowKind::TileLauncher);
        if let Some(target) = target {
            open_window_target_on_ui(target);
        }
    }
    handled
}

/// Ctrl+, or Alt+1..5: the in-window chords that switch to another Friday window.
fn is_window_switch_chord(ev: &KeyEvent) -> bool {
    if friday_ui::keys::command_char(ev) == Some(',') {
        return true;
    }
    ev.mods.alt
        && !ev.mods.ctrl
        && matches!(&ev.key, Key::Text(t) if matches!(t.as_str(), "1" | "2" | "3" | "4" | "5"))
}

/// The window a switch chord asked for from `own` (M2), or `None` when `ev` was another key
/// (Esc, a close button) that only closes `own`, or the chord named `own` itself.
fn window_switch_target(
    ev: &KeyEvent,
    requested: FridayWindowKind,
    own: FridayWindowKind,
) -> Option<FridayWindowKind> {
    (is_window_switch_chord(ev) && requested != own).then_some(requested)
}

/// Opens the window a switch chord named after a secondary window closed for it, as the
/// Palette's own `route_palette_window_switch` does (M2). Call with `UI_WINDOWS` unborrowed.
fn open_window_target_on_ui(target: FridayWindowKind) {
    let handle = WINDOW_BRIDGE
        .get()
        .and_then(|bridge| bridge.app_handle.lock().ok()?.clone());
    match target {
        FridayWindowKind::Palette => {
            if let Some(handle) = handle {
                let palette = handle.clone();
                handle.update(move |s, tx| show_launcher(s, tx, &palette));
            }
        }
        FridayWindowKind::WindowSwitcher => {
            if let Some(handle) = handle {
                // Let Windows restore the previous foreground window before measuring the
                // switcher monitor, as from the Palette.
                std::thread::spawn(move || {
                    std::thread::sleep(Duration::from_millis(80));
                    open_independent_window_from_any_thread(&handle, target);
                });
            }
        }
        other => open_independent_window_on_ui(other, None, None),
    }
}

/// Keeps global shortcuts off while Settings records a chord (M4), so a chord that is already
/// bound (Alt+Space) reaches the recorder instead of opening the Palette. They come back as soon
/// as recording ends or is cancelled, Settings loses the focus, or Settings closes.
fn sync_hotkey_recording(s: &FridayUiState) {
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return;
    };
    if bridge.headless || !is_registered_instance(FridayWindowKind::Settings, s) {
        return;
    }
    let suspend = s.recording_hotkey
        && s.window_visible
        && !bridge.settings_focus_lost.load(Ordering::Relaxed);
    if suspend == bridge.hotkeys_suspended.load(Ordering::Relaxed) {
        return;
    }
    if suspend {
        suspend_shortcuts_for_recording(bridge);
    } else {
        resume_shortcuts_after_recording();
    }
}

fn suspend_shortcuts_for_recording(bridge: &LiveWindowBridge) {
    let Some(handle) = bridge.app_handle.lock().ok().and_then(|h| h.clone()) else {
        return;
    };
    bridge.hotkeys_suspended.store(true, Ordering::Relaxed);
    if let Ok(mut registered) = bridge.registered_shortcuts.lock() {
        for (id, _) in registered.drain(..) {
            let _ = handle.unregister_shortcut(id);
        }
    }
}

fn resume_shortcuts_after_recording() {
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return;
    };
    if !bridge.hotkeys_suspended.swap(false, Ordering::Relaxed) {
        return;
    }
    let Some(handle) = bridge.app_handle.lock().ok().and_then(|h| h.clone()) else {
        return;
    };
    let hub = UI_WINDOWS.with(|cell| cell.try_borrow().ok().and_then(|reg| reg.hub.clone()));
    if let Some(hub) = hub {
        let tray = bridge.tray.lock().ok().and_then(|t| t.clone());
        // What is on disk now, including a chord the recording just saved.
        let settings = hub.settings().clone();
        register_configured_shortcuts(&handle, tray.as_deref(), &settings);
    }
}

/// Answer of the Tile Launcher's OS picker (`friday_backend::file_picker::pick_paths`).
type TilePickAnswer = std::sync::mpsc::Receiver<Result<Vec<String>, String>>;

/// Shows a requested OS file / folder picker on a worker thread (the dialogs block their thread)
/// owned by the tile window, and hands its answer back to the state (C# `PickPathsAsync`).
fn drive_tile_pick(s: &mut FridayUiState, tx: &mut Tx) -> bool {
    if let Some((folder, multiple)) = s.take_tile_pick_request() {
        let owner = WINDOW_BRIDGE
            .get()
            .and_then(|b| b.tiles_window.lock().ok().and_then(|w| w.clone()));
        #[cfg(windows)]
        let owner = owner.as_ref().and_then(activation::raw_hwnd).unwrap_or(0);
        #[cfg(not(windows))]
        let owner = {
            let _ = owner;
            0
        };
        let (send, answer) = std::sync::mpsc::channel();
        let spawned = std::thread::Builder::new()
            .name("friday-tile-picker".to_owned())
            .spawn(move || {
                let _ = send.send(friday_backend::file_picker::pick_paths(
                    owner, folder, multiple,
                ));
            });
        match spawned {
            Ok(_) => UI_WINDOWS.with(|cell| cell.borrow_mut().tile_pick_answer = Some(answer)),
            Err(e) => {
                s.finish_tile_pick(Err(e.to_string()));
                return true;
            }
        }
    }
    if s.tile_pick.is_none() {
        return false;
    }
    let answer = UI_WINDOWS.with(|cell| {
        let slot = &mut cell.borrow_mut().tile_pick_answer;
        match slot.as_ref().map(std::sync::mpsc::Receiver::try_recv) {
            Some(Ok(result)) => {
                *slot = None;
                Some(result)
            }
            Some(Err(std::sync::mpsc::TryRecvError::Disconnected)) | None => {
                *slot = None;
                Some(Err("選択画面が応答しません".to_owned()))
            }
            Some(Err(std::sync::mpsc::TryRecvError::Empty)) => None,
        }
    });
    match answer {
        Some(result) => {
            s.finish_tile_pick(result);
            true
        }
        None => {
            // The dialog is open: check again shortly (no busy loop, no idle cost once closed).
            tx.wake_after(Duration::from_millis(100));
            false
        }
    }
}

fn tiles_poll(s: &mut FridayUiState, _now: f64, tx: &mut Tx) -> bool {
    let dirty =
        s.poll_backend() | drive_tile_pick(s, tx) | s.tile_drag_tick(tx) | s.tile_tab_tick(tx);
    if s.active_window == FridayWindowKind::Settings {
        let tab = s.settings_tab;
        s.active_window = FridayWindowKind::TileLauncher;
        s.window_visible = false;
        close_secondary_on_ui(FridayWindowKind::TileLauncher);
        open_independent_window_on_ui(FridayWindowKind::Settings, Some(tab), None);
        return dirty;
    }
    if !s.backend.settings().tile_launcher_enabled
        || s.active_window != FridayWindowKind::TileLauncher
        || s.take_hide_request()
    {
        s.active_window = FridayWindowKind::TileLauncher;
        s.window_visible = false;
        close_secondary_on_ui(FridayWindowKind::TileLauncher);
        return dirty;
    }
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return dirty;
    };
    bridge
        .tiles_last_tab
        .store(s.active_tile_tab, Ordering::Relaxed);
    bridge.tiles_pinned.store(s.tile_pinned, Ordering::Relaxed);

    // Resize & re-center whenever the active tab's grid dimensions or density change.
    if let Some(tab) = s.current_tile_tab() {
        let grid = (tab.columns, tab.rows, tab.size);
        let changed = bridge.tiles_last_grid.lock().ok().is_some_and(|mut prev| {
            if *prev != Some(grid) {
                *prev = Some(grid);
                true
            } else {
                false
            }
        });
        if changed && let Some(win_h) = bridge.tiles_window.lock().ok().and_then(|w| w.clone()) {
            resize_and_recenter_tiles_window(&win_h, grid.0, grid.1, grid.2);
        }
    }

    // ADR-0161 / ADR-0171: hide-on-mouse-leave uses pointer-leave grace (150ms after cursor
    // enters then exits the window), NEVER focus-loss.
    if s.backend.settings().tile_auto_hide {
        let blocked = s.tile_pinned || tiles_overlay_open(s) || s.tile_drag.is_some();
        #[cfg(windows)]
        let blocked = blocked || activation::mouse_button_down();
        let inside = {
            #[cfg(windows)]
            {
                let win_h = bridge.tiles_window.lock().ok().and_then(|w| w.clone());
                match (
                    win_h.as_ref().and_then(activation::window_rect),
                    activation::cursor_pos(),
                ) {
                    (Some(r), Some(pt)) => {
                        pt.x >= r.x && pt.x < r.x + r.width && pt.y >= r.y && pt.y < r.y + r.height
                    }
                    _ => true,
                }
            }
            #[cfg(not(windows))]
            {
                true
            }
        };
        let now_ms = bridge.started_at.elapsed().as_millis() as i64;
        let should_hide = bridge
            .tiles_pointer_leave
            .lock()
            .ok()
            .is_some_and(|mut tracker| tracker.update(now_ms, inside, blocked));
        if should_hide {
            s.window_visible = false;
            close_secondary_on_ui(FridayWindowKind::TileLauncher);
            return dirty;
        }
        tx.wake_after(Duration::from_millis(150));
    } else {
        reset_tiles_pointer_leave();
    }
    dirty
}

fn live_tiles_view(s: &FridayUiState, cx: &mut rune::Cx<FridayUiState>) -> rune::El {
    let board = tiles_view(s, cx)
        .on_drop_files(|s: &mut FridayUiState, paths, tx| {
            let paths = paths.to_vec();
            with_tile_drop_slot(s, tx, move |s, slot| {
                register_dropped_tile_paths(s, slot, &paths);
            });
        })
        .on_drop_url(|s: &mut FridayUiState, url, tx| {
            let url = url.to_owned();
            with_tile_drop_slot(s, tx, move |s, slot| {
                // C# `DropAsync`: `IsSupportedTarget` + `IsWeb`, else the status line says why.
                if !is_web_target(&url) || url.chars().any(|c| c.is_whitespace() || c.is_control())
                {
                    s.set_hud("http / https の Web リンクだけ登録できます。", true);
                    return;
                }
                let name = default_tile_name(&url, false);
                let icon = friday_ui::state::tile_icon_hint(&name, &url, false);
                register_dropped_tiles(
                    s,
                    slot,
                    vec![TileSlot {
                        name,
                        path: url,
                        folder: None,
                        icon,
                    }],
                );
            });
        });
    #[cfg(windows)]
    let board = add_tile_resize_grips(board, s);
    board
}

fn with_tile_drop_slot(
    s: &FridayUiState,
    tx: &mut Tx,
    register: impl FnOnce(&mut FridayUiState, usize) + 'static,
) {
    // C# `AcceptsDrop`: nothing is accepted while read-only.
    if s.tile_modal_open()
        || s.tile_menu_open
        || s.tile_context.is_some()
        || s.tile_search_open
        || s.tiles_read_only()
    {
        return;
    }
    let Some(p) = tx.drop_point() else { return };
    tx.element_at_in_with(
        "tile-grid",
        p.window_x,
        p.window_y,
        rune::Pick::default().interactive(true),
        move |s: &mut FridayUiState, picked, _| {
            if let Some(slot) = picked.and_then(|p| p.key()?.strip_prefix("tile-")?.parse().ok()) {
                register(s, slot);
            }
        },
    );
}

fn register_dropped_tile_paths(s: &mut FridayUiState, slot: usize, paths: &[std::path::PathBuf]) {
    let Some(entries) = paths
        .iter()
        .map(|path| {
            let target = path.to_str()?;
            if !is_supported_tile_path(target) {
                return None;
            }
            let folder = path.is_dir();
            let name = default_tile_name(target, folder);
            Some(TileSlot {
                icon: friday_ui::state::tile_icon_hint(&name, target, folder),
                name,
                path: target.to_owned(),
                folder: Some(folder),
            })
        })
        .collect::<Option<Vec<_>>>()
    else {
        s.set_hud(
            "実際のファイル・フォルダ・ショートカットを登録してください。",
            true,
        );
        return;
    };
    register_dropped_tiles(s, slot, entries);
}

fn register_dropped_tiles(s: &mut FridayUiState, slot: usize, entries: Vec<TileSlot>) {
    let Some(tab) = s.backend.tile_tabs_mut().get_mut(s.active_tile_tab) else {
        return;
    };
    if add_tile_slots(&mut tab.slots, slot, entries) {
        s.commit_tiles();
    } else {
        // C# `ChangeAsync` when the change does not fit.
        s.set_hud("空きマスが足りません。別のタブへ登録してください。", true);
    }
}

#[cfg(windows)]
fn snap_tiles_grid(
    width: i32,
    height: i32,
    mon: activation::MonitorContext,
) -> Option<(i32, i32, (usize, usize, TileSize))> {
    let bridge = WINDOW_BRIDGE.get()?;
    let (cols, rows, size) = (*bridge.tiles_last_grid.lock().ok()?)?;
    let bounds =
        compute_tile_window_layout(cols, rows, size, mon.work_area, mon.scale, false, None);
    let (cols, rows) = tile_grid_for_extent(width, height, size, bounds, mon.scale);
    let snapped =
        compute_tile_window_layout(cols, rows, size, mon.work_area, mon.scale, false, None);
    Some((snapped.width_px, snapped.height_px, (cols, rows, size)))
}

#[cfg(windows)]
fn resize_tile_grid(s: &mut FridayUiState, cols: usize, rows: usize, size: TileSize) {
    if s.tiles_read_only() {
        // C# `CompleteGridResizeAsync`: the change is refused, so the window is fitted back to
        // the tab's grid (the next poll sees a changed grid and refits).
        if let Some(bridge) = WINDOW_BRIDGE.get()
            && let Ok(mut last) = bridge.tiles_last_grid.lock()
        {
            *last = None;
        }
        return;
    }
    let Some(tab) = s.backend.tile_tabs_mut().get_mut(s.active_tile_tab) else {
        return;
    };
    if tab.size != size || (tab.columns, tab.rows) == (cols, rows) {
        return;
    }
    let (columns, rows_after, slots) = compact_tile_slots(&tab.slots, tab.columns, cols, rows);
    tab.columns = columns;
    tab.rows = rows_after;
    tab.slots = slots;
    s.selected_tile_slot = s.selected_tile_slot.min(columns * rows_after - 1);
    s.commit_tiles();

    // A compacted board that needed more room is refit by tiles_poll.
    if (columns, rows_after) == (cols, rows)
        && let Some(bridge) = WINDOW_BRIDGE.get()
        && let Ok(mut last) = bridge.tiles_last_grid.lock()
    {
        *last = Some((columns, rows_after, size));
    }
}

#[cfg(windows)]
fn add_tile_resize_grips(board: rune::El, s: &FridayUiState) -> rune::El {
    if tiles_overlay_open(s) {
        return board;
    }
    use rune::ResizeEdge::{East, North, NorthEast, NorthWest, South, SouthEast, SouthWest, West};
    // C# `TileResizeGrip` (6 DIP) along every edge; a press within twice that of a corner
    // (`NoteSizingStart`, 12 DIP) sizes from the corner.
    const GRIP: f32 = 6.0;
    const CORNER: f32 = GRIP * 2.0;
    let edge = Some(0.0);
    let inset = Some(CORNER);
    board.children([
        rune::el()
            .pin(inset, edge, inset, None)
            .h(GRIP)
            .window_resize(North),
        rune::el()
            .pin(inset, None, inset, edge)
            .h(GRIP)
            .window_resize(South),
        rune::el()
            .pin(edge, inset, None, inset)
            .w(GRIP)
            .window_resize(West),
        rune::el()
            .pin(None, inset, edge, inset)
            .w(GRIP)
            .window_resize(East),
        rune::el()
            .pin(edge, edge, None, None)
            .size(CORNER, CORNER)
            .window_resize(NorthWest),
        rune::el()
            .pin(None, edge, edge, None)
            .size(CORNER, CORNER)
            .window_resize(NorthEast),
        rune::el()
            .pin(edge, None, None, edge)
            .size(CORNER, CORNER)
            .window_resize(SouthWest),
        rune::el()
            .pin(None, None, edge, edge)
            .size(CORNER, CORNER)
            .window_resize(SouthEast),
    ])
}

fn make_tiles_window(
    hub: &Rc<SharedBackendHub>,
    instance: u64,
    cursor_hint: Option<(i32, i32)>,
    at_cursor: bool,
) -> (WindowSpec<FridayUiState>, AppHandle<FridayUiState>) {
    let seq = WINDOW_BRIDGE.get().map_or(1, |bridge| {
        let next = bridge.tiles_window_seq.fetch_add(1, Ordering::AcqRel) + 1;
        bridge.tiles_active_seq.store(next, Ordering::Release);
        next
    });
    let restored_tab = WINDOW_BRIDGE
        .get()
        .map_or(0, |b| b.tiles_last_tab.load(Ordering::Relaxed));
    let (init_cols, init_rows, init_size) = hub.tile_tab_grid(restored_tab);
    let (init_w, init_h, _) =
        compute_tiles_open_layout(init_cols, init_rows, init_size, cursor_hint, at_cursor);
    if let Some(bridge) = WINDOW_BRIDGE.get()
        && let Ok(mut g) = bridge.tiles_last_grid.lock()
    {
        *g = Some((init_cols, init_rows, init_size));
    }

    let backend = instance_backend(hub, instance);
    let spec = AppSpec::<FridayUiState> {
        fonts: FRIDAY_FONTS,
        families: FRIDAY_FAMILIES,
        poll: Some(tiles_poll),
        on_key: Some(tiles_on_key),
        ..AppSpec::new(
            "Friday Tiles",
            (init_w, init_h),
            FridayUiState::new,
            live_tiles_view,
        )
    };
    let app = App::new(spec)
        .release_gpu_when_closed()
        .gpu_memory_policy(GpuMemoryPolicy::Manual {
            block_size: (2 * 1024 * 1024)..(4 * 1024 * 1024),
        })
        .font_smoothing(FontSmoothing::WindfoilChromium)
        .compositor(UiGlassCompositor::new())
        .windows_window(WindowsWindowOptions::default().tool_window(true))
        .window_options(WindowOptions {
            borderless: true,
            transparent: true,
            resizable: true,
            always_on_top: true,
            // Override Rune's `DEFAULT_MIN_SIZE` (420×400) so grid-fitted tile windows (e.g.
            // 5×3 Standard = 432×298, 4×2 Small = 284×198) render at their exact DIP size.
            min_size: Some((120.0, 120.0)),
            ..Default::default()
        })
        .on_modifiers(on_modifiers);
    #[cfg(windows)]
    let resize_handle = app.handle();
    let app = app
        .on_window(move |win_h| {
            ensure_raw_input_registered();
            if let Some(bridge) = WINDOW_BRIDGE.get()
                && bridge.tiles_active_seq.load(Ordering::Acquire) == seq
                && let Ok(mut slot) = bridge.tiles_window.lock()
            {
                *slot = Some(win_h.clone());
            }
            apply_tiles_window_origin(
                win_h,
                init_cols,
                init_rows,
                init_size,
                cursor_hint,
                at_cursor,
            );
            #[cfg(windows)]
            {
                let handle = resize_handle.clone();
                let win = win_h.clone();
                activation::on_grid_resize(win_h, snap_tiles_grid, move |grid| {
                    let win = win.clone();
                    handle.update(move |s, tx| {
                        if let Some((cols, rows, size)) = grid {
                            resize_tile_grid(s, cols, rows, size);
                        } else if let Some(tab) = s.current_tile_tab() {
                            resize_and_recenter_tiles_window(&win, tab.columns, tab.rows, tab.size);
                        }
                        tx.request_poll();
                    });
                });
            }
            #[cfg(windows)]
            activation::bring_to_front(win_h);
            #[cfg(not(windows))]
            win_h.focus();
        })
        .on_visibility(|s, visible, tx| {
            s.window_visible = visible;
            if !visible {
                return;
            }
            if let Some(bridge) = WINDOW_BRIDGE.get()
                && let Some(win_h) = bridge.tiles_window.lock().ok().and_then(|w| w.clone())
            {
                #[cfg(windows)]
                activation::bring_to_front(&win_h);
                #[cfg(not(windows))]
                win_h.focus();
            }
            tx.request_poll();
        })
        .init(move || {
            let mut state = FridayUiState::for_window(backend, FridayWindowKind::TileLauncher);
            if let Some(bridge) = WINDOW_BRIDGE.get() {
                let tab_count = state.backend.tile_tabs().len();
                if tab_count > 0 {
                    let tab = bridge
                        .tiles_last_tab
                        .load(Ordering::Relaxed)
                        .min(tab_count - 1);
                    state.select_tile_tab(tab);
                }
                state.tile_pinned = bridge.tiles_pinned.load(Ordering::Relaxed);
                reset_tiles_pointer_leave();
            }
            if let Some(first_occupied) = state
                .current_tile_tab()
                .and_then(|t| t.slots.iter().position(Option::is_some))
            {
                state.selected_tile_slot = first_occupied;
            }
            state.window_visible = true;
            state
        })
        .on_focus(|s, focused, _| {
            if s.window_visible
                && let Some(bridge) = WINDOW_BRIDGE.get()
            {
                bridge.tiles_focused.store(focused, Ordering::Relaxed);
            }
        })
        .on_close(|s, _| {
            // A newer Tile Launcher opened since this one began closing keeps its own state.
            if !replaced_by_newer_instance(FridayWindowKind::TileLauncher, s) {
                if let Some(bridge) = WINDOW_BRIDGE.get() {
                    bridge.tiles_pinned.store(s.tile_pinned, Ordering::Relaxed);
                }
                clear_tiles_bridge_state();
            }
            on_secondary_closed(FridayWindowKind::TileLauncher, s);
        });
    let app_h = app.handle();
    (WindowSpec::from_app(format!("tiles-{seq}"), app), app_h)
}

/// Generates a crisp 32×32 RGBA Friday `:(` squircle icon for the Windows notification tray.
fn build_friday_tray_icon() -> TrayIcon {
    if let Some((width, height, rgba)) = embedded_tray_icon() {
        return TrayIcon::rgba(width, height, rgba);
    }

    // Fallback if a future update replaces the embedded 32px PNG with an invalid frame.
    const W: usize = 32;
    const H: usize = 32;
    let mut px = vec![0u8; W * H * 4];
    let set = |buf: &mut [u8], x: usize, y: usize, rgba: [u8; 4]| {
        if x < W && y < H {
            let i = (y * W + x) * 4;
            buf[i..i + 4].copy_from_slice(&rgba);
        }
    };

    let cx = 15.5_f32;
    let cy = 15.5_f32;
    let r = 13.0_f32;
    for y in 0..H {
        for x in 0..W {
            let dx = (x as f32 - cx).abs();
            let dy = (y as f32 - cy).abs();
            let q = ((dx / r).powf(4.0) + (dy / r).powf(4.0)).powf(0.25);
            if q <= 1.0 {
                let edge = ((1.0 - q) * 14.0).clamp(0.0, 1.0);
                let a = (edge * 255.0).round() as u8;
                let border = q > 0.90;
                let col = if border {
                    [210, 214, 224, a]
                } else {
                    [28, 30, 36, a]
                };
                set(&mut px, x, y, col);
            }
        }
    }

    let white = [248, 249, 252, 255];
    for &(dx, dy) in &[(10usize, 11usize), (10, 19)] {
        for oy in 0..3 {
            for ox in 0..3 {
                set(&mut px, dx + ox, dy + oy, white);
            }
        }
    }
    for y in 9..=22 {
        let t = (y as f32 - 15.5) / 6.5;
        let x = (17.2 + t * t * 3.8).round() as usize;
        set(&mut px, x, y, white);
        set(&mut px, x + 1, y, white);
    }

    TrayIcon::rgba(W as u32, H as u32, px)
}

fn embedded_tray_icon() -> Option<(u32, u32, Vec<u8>)> {
    const ICO: &[u8] = include_bytes!("../../../assets/brand/app.ico");
    let count = u16::from_le_bytes(ICO.get(4..6)?.try_into().ok()?) as usize;
    let entry = ICO
        .get(6..6 + count * 16)?
        .as_chunks::<16>()
        .0
        .iter()
        .find(|entry| entry[..2] == [32, 32])?;
    let length = u32::from_le_bytes(entry[8..12].try_into().ok()?) as usize;
    let offset = u32::from_le_bytes(entry[12..16].try_into().ok()?) as usize;
    let rgba = rune::image::png_rgba8(ICO.get(offset..offset.checked_add(length)?)?).ok()?;
    (rgba.dimensions() == (32, 32)).then(|| (32, 32, rgba.into_raw()))
}

#[cfg(test)]
#[test]
fn tray_uses_the_embedded_32px_brand_frame() {
    let (width, height, rgba) = embedded_tray_icon().unwrap();
    assert_eq!((width, height, rgba.len()), (32, 32, 32 * 32 * 4));
    assert!(rgba.iter().skip(3).step_by(4).any(|&alpha| alpha != 255));
}

/// What the tray menu shows (C# `ShowTrayMenu`, audit L-03). Kept so a settings change and a
/// staged update can each rebuild the menu with the other's last values.
#[derive(Clone, PartialEq, Eq)]
struct TrayMenu {
    palette_label: String,
    clipboard: bool,
    tiles: bool,
    notes: bool,
    switcher: bool,
    updates_enabled: bool,
    ready_version: Option<String>,
}

impl Default for TrayMenu {
    fn default() -> Self {
        Self {
            palette_label: "表示".to_owned(),
            clipboard: true,
            tiles: true,
            notes: true,
            switcher: true,
            updates_enabled: false,
            ready_version: None,
        }
    }
}

static TRAY_MENU: Mutex<Option<TrayMenu>> = Mutex::new(None);
/// 「更新を確認」 from the tray: the result is reported with a notice once the check ends.
static TRAY_UPDATE_CHECK: AtomicBool = AtomicBool::new(false);

fn build_tray_menu(menu: &TrayMenu) -> Vec<TrayItem> {
    let mut items = Vec::new();
    if let Some(version) = &menu.ready_version {
        items.push(TrayItem::action(
            "restart-update",
            format!("再起動して {version} に更新"),
        ));
        items.push(TrayItem::Separator);
    }
    items.push(TrayItem::action("open-palette", &menu.palette_label));
    items.push(TrayItem::action("open-files", "ファイル検索"));
    // Disabled features are left out, as C# does for the tile launcher.
    for (on, id, label) in [
        (menu.clipboard, "open-clipboard", "クリップボード履歴"),
        (menu.tiles, "open-tiles", "タイルランチャー"),
        (menu.notes, "open-notes", "Notes"),
        (menu.switcher, "open-switcher", "ウィンドウ切り替え"),
    ] {
        if on {
            items.push(TrayItem::action(id, label));
        }
    }
    items.push(TrayItem::Separator);
    items.push(TrayItem::action("rebind-hotkeys", "ホットキーを再登録"));
    items.push(TrayItem::action("open-settings", "設定…"));
    items.push(TrayItem::action("open-settings-file", "設定ファイルを開く"));
    if menu.updates_enabled && menu.ready_version.is_none() {
        items.push(TrayItem::action("check-updates", "更新を確認"));
    }
    items.push(TrayItem::Separator);
    items.push(TrayItem::action("quit", "終了"));
    items
}

/// Applies `change` to the remembered menu and sets it on the tray when it differs.
fn update_tray_menu(change: impl FnOnce(&mut TrayMenu)) {
    let Ok(mut slot) = TRAY_MENU.lock() else {
        return;
    };
    let before = slot.clone();
    let menu = slot.get_or_insert_with(TrayMenu::default);
    change(menu);
    if before.as_ref() == Some(menu) {
        return;
    }
    let tray = WINDOW_BRIDGE
        .get()
        .and_then(|b| b.tray.lock().ok().and_then(|t| t.clone()));
    if let Some(tray) = tray {
        tray.set_menu(build_tray_menu(menu));
    }
}

/// Tray 「設定ファイルを開く」 (C# `OpenSettingsFile`).
fn open_settings_file() {
    let path = FridayPaths::resolve().settings_json();
    if let Err(error) = friday_backend::win32::shell_open(&path.to_string_lossy()) {
        notice::show("Friday", &error, notice::NoticeKind::Error, None);
    }
}

/// Tray 「更新を確認」 finished: say what was found unless a staged update already announced
/// itself (C# `CheckForUpdatesFromTray`).
fn report_tray_update_check(s: &FridayUiState) {
    if !TRAY_UPDATE_CHECK.load(Ordering::Acquire) {
        return;
    }
    let status = s.backend.update_status();
    if status.busy {
        return;
    }
    TRAY_UPDATE_CHECK.store(false, Ordering::Release);
    if status.ready_version.is_none() {
        notice::show(
            "Friday の更新",
            &status.status_text,
            notice::NoticeKind::Info,
            None,
        );
    }
}

fn maybe_retry_conflicted_shortcuts(handle: &AppHandle<FridayUiState>, st: &FridaySettings) {
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return;
    };
    if !bridge.had_shortcut_conflict.load(Ordering::Relaxed) {
        return;
    }
    let tray = bridge.tray.lock().ok().and_then(|t| t.clone());
    register_configured_shortcuts(handle, tray.as_deref(), st);
}

fn instance_id() -> String {
    match std::env::var("FRIDAY_DATA_DIR") {
        Ok(dir) if !dir.trim().is_empty() => {
            let mut h: u64 = 0xcbf2_9ce4_8422_2325;
            for b in dir.as_bytes() {
                h ^= u64::from(*b);
                h = h.wrapping_mul(0x0100_0000_01b3);
            }
            format!("jp.friday.launcher.isolated.{h:016x}")
        }
        _ => "jp.friday.launcher".to_owned(),
    }
}

fn spawn_tray(handle: AppHandle<FridayUiState>) -> Option<Tray> {
    let spec = TraySpec::new(instance_id(), "Friday", build_friday_tray_icon())
        .tooltip("Friday")
        // C# App.xaml.cs:549 「表示」 (shortcut shown beside it), :558 「終了」.
        .menu(build_tray_menu(&TrayMenu::default()));

    Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => {
            let h = handle.clone();
            handle.update_urgent(move |s, tx| {
                maybe_retry_conflicted_shortcuts(&h, s.backend.settings());
                show_launcher(s, tx, &h);
            });
        }
        TrayEvent::Menu(id) => match id.as_str() {
            "quit" => handle.quit(),
            "restart-update" => restart_to_update_from_notice(),
            "open-settings-file" => open_settings_file(),
            "check-updates" => {
                handle.update_if(|s, _tx| {
                    TRAY_UPDATE_CHECK.store(true, Ordering::Release);
                    s.backend.check_for_updates(true);
                    false
                });
            }
            "rebind-hotkeys" => {
                let h = handle.clone();
                handle.update_if(move |s, _tx| {
                    let tray = WINDOW_BRIDGE
                        .get()
                        .and_then(|b| b.tray.lock().ok().and_then(|t| t.clone()));
                    register_configured_shortcuts(&h, tray.as_deref(), s.backend.settings());
                    false
                });
            }
            "open-palette" => {
                let h = handle.clone();
                handle.update_urgent(move |s, tx| {
                    maybe_retry_conflicted_shortcuts(&h, s.backend.settings());
                    show_launcher(s, tx, &h);
                });
            }
            "open-files" => {
                let h = handle.clone();
                handle.update_urgent(move |s, tx| {
                    open_palette_mode(s, tx, &h, PaletteMode::FileSearch);
                });
            }
            "open-clipboard" => {
                let h = handle.clone();
                handle.update_urgent(move |s, tx| {
                    open_palette_mode(s, tx, &h, PaletteMode::Clipboard);
                });
            }
            "open-tiles" => {
                open_independent_window_from_any_thread(&handle, FridayWindowKind::TileLauncher);
            }
            "open-notes" => {
                open_independent_window_from_any_thread(&handle, FridayWindowKind::Notes);
            }
            "open-switcher" => {
                open_independent_window_from_any_thread(&handle, FridayWindowKind::WindowSwitcher);
            }
            "open-settings" => {
                open_independent_window_from_any_thread(&handle, FridayWindowKind::Settings);
            }
            _ => {}
        },
        _ => {}
    })
    .ok()
}

/// When the palette was hidden longer than `popToRootSeconds`, resets it to the Launcher root
/// (C# `SchedulePopToRoot` -> `PopToRoot`, evaluated lazily on the next show). The AI screen is
/// kept while an answer is generating or one arrived unseen while hidden (C# `KeepAiScreen`).
/// Returns `true` when the closed state is preserved (C# `ConsumePreservedState`).
fn apply_pop_to_root_on_show(s: &mut FridayUiState) -> bool {
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return false;
    };
    let hidden_at = bridge
        .last_hidden_at
        .lock()
        .ok()
        .and_then(|mut slot| slot.take());
    let Some(hidden_at) = hidden_at else {
        return false;
    };
    let keep_ai = s.mode == PaletteMode::Ai
        && (s.ai_in_flight() || ai_done_count(s) > bridge.ai_done_at_hide.load(Ordering::Relaxed));
    let timeout = Duration::from_secs(u64::from(s.backend.settings().pop_to_root_seconds));
    if hidden_at.elapsed() >= timeout && !keep_ai {
        s.pop_to_root();
        bridge.popped_to_root.store(true, Ordering::Relaxed);
        return false;
    }
    true
}

/// C# `MainWindow.ShowPalette`: every show path (hotkeys, tray, second instance) comes here.
/// - Hidden within the grace period: restore the closed state when it was on `mode`, or for
///   the Launcher hotkey (`restore_any_mode`) whatever screen it was on.
/// - Just popped to root and `mode` is that root: keep it.
/// - Otherwise `NavigateTo(mode)`: pushed above the current screen while shown, root when hidden.
fn show_palette(
    s: &mut FridayUiState,
    tx: &mut Tx,
    handle: &AppHandle<FridayUiState>,
    mode: PaletteMode,
    restore_any_mode: bool,
) {
    let visible = s.window_visible && s.active_window == FridayWindowKind::Palette;
    s.open_window(FridayWindowKind::Palette);
    let preserved = !visible && apply_pop_to_root_on_show(s);
    let restoring = preserved && (restore_any_mode || s.mode == mode);
    let popped = WINDOW_BRIDGE
        .get()
        .is_some_and(|b| b.popped_to_root.swap(false, Ordering::Relaxed));
    let already_fresh = popped && s.mode == mode;
    if !(restoring || already_fresh) {
        s.navigate_to(mode, visible);
    } else {
        s.requery_on_show();
    }
    if !visible {
        // C# `ShowPalette`: `UpdateShape()` before `AppWindow.Show()` — no spring on a hidden window.
        s.land_palette_shape();
    }
    show_from_shortcut(s, handle);
    tx.focus_when_shown("search-input", true);
}

/// C# `ToggleLauncher`: the Launcher hotkey hides the palette only while it shows the Launcher;
/// on any other screen it reopens the Launcher from the root.
fn toggle_palette_from_hotkey(
    s: &mut FridayUiState,
    tx: &mut Tx,
    handle: &AppHandle<FridayUiState>,
) {
    let visible = s.window_visible && s.active_window == FridayWindowKind::Palette;
    match decide_screen_hotkey(visible, s.mode, PaletteMode::Launcher, None) {
        ScreenHotkeyAction::Hide => hide_palette_now(s),
        _ => show_palette(s, tx, handle, PaletteMode::Launcher, true),
    }
}

/// What a screen hotkey does (C# `ToggleLauncher` / `ToggleFileSearch` / `ToggleClipboard` /
/// `ToggleSnippets` / `ToggleTasks`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ScreenHotkeyAction {
    /// The palette shows that screen: hide it. Focus does not matter (`AppWindow.IsVisible`).
    Hide,
    /// The feature is off and the palette is hidden: open the Launcher, then the error HUD.
    LauncherWithHud(&'static str),
    /// The feature is off and the palette is shown: only the error HUD.
    HudOnly(&'static str),
    /// `ShowPalette(mode)`.
    Show,
}

/// Pure decision for a screen hotkey. `unavailable` is the C# HUD text when the screen cannot
/// open (feature off / no registered folder).
fn decide_screen_hotkey(
    visible: bool,
    current: PaletteMode,
    target: PaletteMode,
    unavailable: Option<&'static str>,
) -> ScreenHotkeyAction {
    if visible && current == target {
        return ScreenHotkeyAction::Hide;
    }
    match unavailable {
        Some(message) if visible => ScreenHotkeyAction::HudOnly(message),
        Some(message) => ScreenHotkeyAction::LauncherWithHud(message),
        None => ScreenHotkeyAction::Show,
    }
}

/// A dedicated screen (tray menu): always shows `mode`.
fn open_palette_mode(
    s: &mut FridayUiState,
    tx: &mut Tx,
    handle: &AppHandle<FridayUiState>,
    mode: PaletteMode,
) {
    show_palette(s, tx, handle, mode, false);
}

/// Why a screen hotkey cannot open its screen (C# `ToggleFileSearch` / `ToggleClipboard` /
/// `ToggleSnippets` / `ToggleTasks` HUD texts), or `None` when it can.
fn screen_unavailable_message(s: &FridayUiState, mode: PaletteMode) -> Option<&'static str> {
    let st = s.backend.settings();
    match mode {
        PaletteMode::FileSearch if s.backend.index_status().registered_folders.is_empty() => {
            Some("登録フォルダがありません。設定の「ファイル検索」で追加してください")
        }
        PaletteMode::Clipboard if !st.clipboard_enabled => {
            Some("クリップボード履歴は無効です。設定の「クリップボード履歴」で有効にしてください")
        }
        PaletteMode::Snippets if !st.snippets_enabled => {
            Some("スニペットは無効です。設定の「スニペット」で有効にしてください")
        }
        PaletteMode::Tasks if !st.notes_enabled => {
            Some("Notes は無効です。設定の「Notes」で有効にしてください")
        }
        _ => None,
    }
}

/// A dedicated screen hotkey (File Search / Clipboard / Snippets / Tasks / AI), C# `Toggle*`:
/// hides the palette while it shows that screen; when the feature is off, opens the Launcher
/// (if hidden) and explains why in a HUD; otherwise `ShowPalette(mode)`.
///
/// AI Actions hotkey (C# `ShowSelectedAiActionsAsync`, audit H10): reads the foreground
/// selection first (Friday must not take the focus before), off the UI thread, then shows the
/// AI screen with the action list. A press while a read is pending does nothing.
fn start_ai_actions(s: &mut FridayUiState, handle: &AppHandle<FridayUiState>) {
    if !s.backend.settings().ai_enabled || s.ai_action_reading {
        return;
    }
    let target = win32::foreground_window()
        .map(|(hwnd, _)| hwnd)
        .and_then(|hwnd| Some((hwnd, win32::window_process_id(hwnd)?)));
    s.ai_action_reading = true;
    let handle = handle.clone();
    let spawned = std::thread::Builder::new()
        .name("friday-ai-selection".into())
        .spawn(move || {
            // Friday's own windows (Notes) are not read through UI Automation: their provider
            // would answer on the UI thread this read waits for.
            let text = target
                .filter(|(_, pid)| *pid != std::process::id())
                .and_then(|(hwnd, _)| {
                    friday_backend::selection::read_isolated(
                        hwnd,
                        friday_backend::selection::AI_ACTIONS_TIMEOUT,
                    )
                });
            // The read counts only if the same window is still in front (C# `unchanged`).
            let unchanged = target.is_some_and(|(hwnd, _)| {
                win32::foreground_window().is_some_and(|(fg, _)| fg == hwnd)
            });
            let show = handle.clone();
            handle.update(move |s, tx| {
                s.ai_action_reading = false;
                if !s.backend.settings().ai_enabled {
                    return;
                }
                show_palette(s, tx, &show, PaletteMode::Ai, false);
                s.show_selected_ai_actions(text.filter(|_| unchanged), target);
            });
        });
    if spawned.is_err() {
        s.ai_action_reading = false;
    }
}

fn toggle_palette_mode_from_hotkey(
    s: &mut FridayUiState,
    tx: &mut Tx,
    handle: &AppHandle<FridayUiState>,
    mode: PaletteMode,
) {
    let visible = s.window_visible && s.active_window == FridayWindowKind::Palette;
    // The AI Actions hotkey is not a toggle in C# (`ShowSelectedAiActionsAsync`).
    if mode == PaletteMode::Ai {
        start_ai_actions(s, handle);
        return;
    }
    match decide_screen_hotkey(visible, s.mode, mode, screen_unavailable_message(s, mode)) {
        ScreenHotkeyAction::Hide => hide_palette_now(s),
        ScreenHotkeyAction::LauncherWithHud(message) => {
            show_palette(s, tx, handle, PaletteMode::Launcher, true);
            s.set_hud(message, true);
        }
        ScreenHotkeyAction::HudOnly(message) => s.set_hud(message, true),
        ScreenHotkeyAction::Show => show_palette(s, tx, handle, mode, false),
    }
}

/// C# `ShowLauncher` (tray, second instance): bring an open Launcher to the front, never
/// close it.
fn show_launcher(s: &mut FridayUiState, tx: &mut Tx, handle: &AppHandle<FridayUiState>) {
    if s.window_visible
        && s.active_window == FridayWindowKind::Palette
        && s.mode == PaletteMode::Launcher
    {
        show_from_shortcut(s, handle);
        tx.focus_when_shown("search-input", true);
        return;
    }
    show_palette(s, tx, handle, PaletteMode::Launcher, true);
}

const DEFAULT_PALETTE_HOTKEY: &str = "Alt+Space";
const FALLBACK_PALETTE_HOTKEY: &str = "Ctrl+Alt+Space";

fn palette_hotkey(value: &str) -> &str {
    let chord = value.trim();
    if chord.is_empty() {
        DEFAULT_PALETTE_HOTKEY
    } else {
        chord
    }
}

fn hotkey_signature(st: &FridaySettings) -> String {
    format!(
        "{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{}|{:?}",
        st.palette_hotkey.trim(),
        st.file_search_hotkey.trim(),
        st.clipboard_hotkey.trim(),
        st.snippet_hotkey.trim(),
        st.tasks_hotkey.trim(),
        st.ai_hotkey.trim(),
        st.notes_hotkey.trim(),
        st.notes_create_hotkey.trim(),
        st.notes_search_hotkey.trim(),
        st.switcher_hotkey.trim(),
        st.switcher_app_hotkey.trim(),
        st.tile_hotkey.trim(),
        st.notes_enabled,
        st.navigation_enabled,
        st.tile_launcher_enabled,
        st.clipboard_enabled,
        st.snippets_enabled,
        st.ai_enabled,
        st.window_management_enabled,
        st.window_management_hotkeys,
    )
}

fn register_configured_shortcuts(
    handle: &AppHandle<FridayUiState>,
    tray: Option<&Tray>,
    st: &FridaySettings,
) {
    register_shortcuts(handle, tray, st, false);
}

fn register_shortcuts(
    handle: &AppHandle<FridayUiState>,
    tray: Option<&Tray>,
    st: &FridaySettings,
    preserve_switcher: bool,
) {
    // Settings is recording a chord: every path that would register again (a settings change,
    // the switcher, a conflict retry) waits until recording ends (M4).
    if WINDOW_BRIDGE
        .get()
        .is_some_and(|bridge| bridge.hotkeys_suspended.load(Ordering::Relaxed))
    {
        return;
    }
    let switcher_only = WINDOW_BRIDGE
        .get()
        .and_then(|bridge| bridge.switcher_shown_at.lock().ok())
        .is_some_and(|shown| shown.is_some());
    let mut retained_switchers = [false; 2];
    if let Some(bridge) = WINDOW_BRIDGE.get() {
        if let Ok(mut prev) = bridge.registered_shortcuts.lock() {
            prev.retain(|&(id, switcher_scope)| {
                if preserve_switcher && let Some(same_app) = switcher_scope {
                    retained_switchers[usize::from(same_app)] = true;
                    true
                } else {
                    let _ = handle.unregister_shortcut(id);
                    false
                }
            });
        }
        if let Ok(mut sig) = bridge.last_hotkey_signature.lock() {
            *sig = hotkey_signature(st);
        }
    }

    let palette = palette_hotkey(&st.palette_hotkey);
    let default: Shortcut = DEFAULT_PALETTE_HOTKEY
        .parse()
        .expect("valid default hotkey");
    let fallback: Shortcut = FALLBACK_PALETTE_HOTKEY
        .parse()
        .expect("valid fallback hotkey");
    let mut active_palette = None;
    let mut failed = Vec::new();
    let mut registered_ids = Vec::new();
    let mut log_lines = vec![format!(
        "pid={} palette={:?} file={:?} clip={:?} snip={:?} tasks={:?} ai={:?} notes={:?} switcher={:?} tiles={:?}",
        std::process::id(),
        st.palette_hotkey,
        st.file_search_hotkey,
        st.clipboard_hotkey,
        st.snippet_hotkey,
        st.tasks_hotkey,
        st.ai_hotkey,
        st.notes_hotkey,
        st.switcher_hotkey,
        st.tile_hotkey,
    )];

    // C# `RegisterClipboardHotkey` / `RegisterSnippetHotkey` / `RegisterNotesHotkeys` /
    // `RegisterAiActionsHotkey`: a feature that is off has its hotkey unregistered.
    for (chord, mode, enabled) in [
        (palette, PaletteMode::Launcher, true),
        (st.file_search_hotkey.trim(), PaletteMode::FileSearch, true),
        (
            st.clipboard_hotkey.trim(),
            PaletteMode::Clipboard,
            st.clipboard_enabled,
        ),
        (
            st.snippet_hotkey.trim(),
            PaletteMode::Snippets,
            st.snippets_enabled,
        ),
        (st.tasks_hotkey.trim(), PaletteMode::Tasks, st.notes_enabled),
        (st.ai_hotkey.trim(), PaletteMode::Ai, st.ai_enabled),
    ] {
        if switcher_only || chord.is_empty() || !enabled {
            continue;
        }
        let register = |shortcut: Shortcut| {
            shortcut.require_modifier()?;
            let h = handle.clone();
            handle.register_shortcut(shortcut, move |s, tx| {
                #[cfg(feature = "bench")]
                trace::record("hotkey_received", Detail::None);
                if mode == PaletteMode::Launcher {
                    toggle_palette_from_hotkey(s, tx, &h);
                } else {
                    toggle_palette_mode_from_hotkey(s, tx, &h, mode);
                }
            })
        };
        let shortcut = chord.parse::<Shortcut>();
        match shortcut.clone().and_then(register) {
            Ok(id) => {
                registered_ids.push((id, None));
                log_lines.push(format!("{mode:?} {chord} -> OK"));
                if mode == PaletteMode::Launcher {
                    active_palette = Some(palette);
                }
            }
            Err(err) => {
                friday_backend::log_warn!("Friday shortcut {chord}: {err}");
                log_lines.push(format!("{mode:?} {chord} -> ERR: {err}"));
                // C# `RegisterHotkey`: any failure (conflict or an unreadable chord) falls back
                // to Alt+Space, then Ctrl+Alt+Space (the Launcher registers first, as in C#).
                if mode == PaletteMode::Launcher {
                    for (name, sc) in [
                        (DEFAULT_PALETTE_HOTKEY, &default),
                        (FALLBACK_PALETTE_HOTKEY, &fallback),
                    ] {
                        if shortcut.as_ref().ok() == Some(sc) {
                            continue;
                        }
                        match register(sc.clone()) {
                            Ok(id) => {
                                registered_ids.push((id, None));
                                active_palette = Some(name);
                                log_lines.push(format!("{mode:?} fallback {name} -> OK"));
                                break;
                            }
                            Err(err) => {
                                friday_backend::log_warn!("Friday shortcut {name}: {err}");
                                log_lines.push(format!("{mode:?} fallback {name} -> ERR: {err}"));
                            }
                        }
                    }
                }
                failed.push(chord);
            }
        }
    }

    for (chord, window_kind, enabled) in [
        (
            st.notes_hotkey.trim(),
            FridayWindowKind::Notes,
            st.notes_enabled,
        ),
        (
            st.tile_hotkey.trim(),
            FridayWindowKind::TileLauncher,
            st.tile_launcher_enabled,
        ),
    ] {
        if switcher_only || !enabled || chord.is_empty() {
            continue;
        }
        match chord.parse::<Shortcut>().and_then(|sc| {
            sc.require_modifier()?;
            handle.register_shortcut(sc, move |s, _tx| match window_kind {
                FridayWindowKind::TileLauncher => {
                    toggle_independent_tiles_on_ui(s.backend.settings().tile_open_at_cursor)
                }
                FridayWindowKind::Notes => toggle_independent_notes_on_ui(),
                other => open_independent_window_on_ui(other, None, None),
            })
        }) {
            Ok(id) => {
                registered_ids.push((id, None));
                log_lines.push(format!("{window_kind:?} {chord} -> OK"));
            }
            Err(err) => {
                friday_backend::log_warn!("Friday shortcut {chord}: {err}");
                log_lines.push(format!("{window_kind:?} {chord} -> ERR: {err}"));
                failed.push(chord);
            }
        }
    }

    for (chord, same_app) in [
        (&st.switcher_hotkey, false),
        (&st.switcher_app_hotkey, true),
    ] {
        if !st.navigation_enabled || chord.trim().is_empty() {
            continue;
        }
        if retained_switchers[usize::from(same_app)] {
            log_lines.push(format!("WindowSwitcher {chord} -> OK"));
            continue;
        }
        match window_shortcut(chord).and_then(|key| {
            handle.register_shortcut(key.clone(), move |_, _| {
                UI_WINDOWS.with(|cell| {
                    let mut reg = cell.borrow_mut();
                    if let Some(hub) = reg.hub.clone() {
                        open_switcher(&mut reg, &hub, Some(key.clone()), same_app);
                    }
                });
            })
        }) {
            Ok(id) => {
                registered_ids.push((id, Some(same_app)));
                log_lines.push(format!("WindowSwitcher {chord} -> OK"));
            }
            Err(err) => {
                log_lines.push(format!("WindowSwitcher {chord} -> ERR: {err}"));
                failed.push(chord);
            }
        }
    }
    for (chord, action) in [
        (
            st.notes_create_hotkey.trim(),
            friday_ui::state::NoteOpenAction::Create,
        ),
        (
            st.notes_search_hotkey.trim(),
            friday_ui::state::NoteOpenAction::Search,
        ),
    ] {
        if switcher_only || !st.notes_enabled || chord.is_empty() {
            continue;
        }
        match chord.parse::<Shortcut>().and_then(|shortcut| {
            handle.register_shortcut(shortcut, move |_, _| {
                notes_window::open(Some(action.clone()), false)
            })
        }) {
            Ok(id) => {
                registered_ids.push((id, None));
                log_lines.push(format!("Notes {chord} -> OK"));
            }
            Err(error) => {
                log_lines.push(format!("Notes {chord} -> ERR: {error}"));
                failed.push(chord);
            }
        }
    }
    if !switcher_only && st.window_management_enabled {
        use friday_core::window_layout::ALL_WINDOW_COMMANDS;
        for cmd in ALL_WINDOW_COMMANDS {
            let Some(chord) = st
                .window_management_hotkeys
                .get(cmd.id)
                .or_else(|| st.window_management_hotkeys.get(cmd.short_id))
                .filter(|chord| !chord.trim().is_empty())
            else {
                continue;
            };
            match window_shortcut(chord).and_then(|key| {
                handle.register_shortcut(key, move |s, _| {
                    let _ = s.backend.execute(
                        "window-hotkey",
                        &friday_core::models::ItemId::from(cmd.id),
                        true,
                    );
                })
            }) {
                Ok(id) => {
                    registered_ids.push((id, None));
                    log_lines.push(format!("{} {chord} -> OK", cmd.short_id));
                }
                Err(err) => {
                    log_lines.push(format!("{} {chord} -> ERR: {err}", cmd.short_id));
                    failed.push(chord);
                }
            }
        }
    }

    if let Some(bridge) = WINDOW_BRIDGE.get() {
        bridge
            .had_shortcut_conflict
            .store(!failed.is_empty(), Ordering::Relaxed);
        if let Ok(mut slots) = bridge.registered_shortcuts.lock() {
            slots.extend(registered_ids);
        }
    }

    write_hotkey_diag_log(&log_lines);
    notify_shortcut_failures(&failed.join("、"));

    #[cfg(feature = "bench")]
    trace::record(
        "shortcuts_ready",
        Detail::Success {
            ok: failed.is_empty(),
        },
    );
    if let Some(tray) = tray {
        let opening = active_palette.map_or_else(
            || "トレイから開く".to_owned(),
            |chord| format!("{chord} で開く"),
        );
        let mut tooltip = format!("Friday — {opening}");
        if !failed.is_empty() {
            tooltip.push_str(&format!("（利用不可: {}）", failed.join(", ")));
        }
        tray.set_tooltip(tooltip);
        let menu_label = match (active_palette, failed.is_empty()) {
            (Some(chord), true) => format!("表示 ({chord})"),
            (Some(chord), false) => {
                format!("表示 ({chord} / 競合: {})", failed.join(", "))
            }
            (None, _) => format!("表示（競合: {}）", failed.join(", ")),
        };
        update_tray_menu(|menu| {
            menu.palette_label = menu_label;
            menu.clipboard = st.clipboard_enabled;
            menu.tiles = st.tile_launcher_enabled;
            menu.notes = st.notes_enabled;
            menu.switcher = st.window_management_enabled;
        });
    }
}

/// C# startup notices, in its order: an unreadable `settings.json`, then setup (`--installed`)
/// or an update, then a newly created `settings.json`.
fn startup_notice() {
    let Some(handle) = WINDOW_BRIDGE
        .get()
        .and_then(|b| b.app_handle.lock().ok().and_then(|h| h.clone()))
    else {
        return;
    };
    handle.update(|s, _| {
        let settings = s.backend.take_settings_notice();
        if let Some((warning, true)) = &settings {
            notice::show("Friday 設定", warning, notice::NoticeKind::Warning, None);
            return;
        }
        let args: Vec<_> = std::env::args_os().collect();
        let version = env!("CARGO_PKG_VERSION");
        if args.iter().any(|a| a == friday_backend::INSTALLED_ARG) {
            // C# opens the first-run guide here; it is held (DEC-0026), so say where Friday is.
            notice::show(
                "インストールしました",
                &format!(
                    "Friday {version} をインストールしました。スタートメニューから起動できます。"
                ),
                notice::NoticeKind::Done,
                None,
            );
        } else if args.iter().any(|a| a == friday_backend::AFTER_UPDATE_ARG) {
            notice::show(
                "更新しました",
                &format!("Friday を {version} にしました。"),
                notice::NoticeKind::Done,
                None,
            );
        } else if let Some((created, false)) = settings {
            notice::show("Friday", &created, notice::NoticeKind::Info, None);
        }
    });
}

/// C# startup notice 「Friday 設定」 when a shortcut could not be registered: once per distinct
/// set of failures (re-registering after a settings change repeats nothing).
fn notify_shortcut_failures(failed: &str) {
    static LAST: Mutex<String> = Mutex::new(String::new());
    let Ok(mut last) = LAST.lock() else {
        return;
    };
    if *last == failed {
        return;
    }
    *last = failed.to_owned();
    if !failed.is_empty() {
        notice::show(
            "Friday 設定",
            &format!(
                "ショートカット {failed} を登録できません。ほかのアプリが使っている可能性があります。設定で変更できます。"
            ),
            notice::NoticeKind::Warning,
            None,
        );
    }
}

/// The notice's 「再起動して更新」 (C# `RestartToUpdate`): launches the staged version and quits.
fn restart_to_update_from_notice() {
    let Some(handle) = WINDOW_BRIDGE
        .get()
        .and_then(|b| b.app_handle.lock().ok().and_then(|h| h.clone()))
    else {
        return;
    };
    handle.update(|s, tx| match s.backend.restart_into_update() {
        Ok(()) => tx.quit(),
        Err(error) => notice::show("Friday", &error, notice::NoticeKind::Error, None),
    });
}

/// C# `UpdateService.Staged`: a newly staged version shows 「再起動して更新」 once.
fn notify_update_staged(s: &FridayUiState) {
    static LAST: Mutex<Option<String>> = Mutex::new(None);
    let status = s.backend.update_status();
    update_tray_menu(|menu| {
        menu.updates_enabled = status.enabled;
        menu.ready_version.clone_from(&status.ready_version);
    });
    report_tray_update_check(s);
    let ready = status.ready_version;
    let Ok(mut last) = LAST.lock() else {
        return;
    };
    if *last == ready {
        return;
    }
    last.clone_from(&ready);
    if let Some(version) = ready {
        notice::show(
            "新しいバージョンを用意しました",
            &format!(
                "{version} に切り替えるには再起動します。いま再起動しなくても、次に Friday を起動したときに切り替わります。"
            ),
            notice::NoticeKind::Update,
            Some(("再起動して更新", notice::NoticeAction::RestartToUpdate)),
        );
    }
}

fn write_hotkey_diag_log(lines: &[String]) {
    let paths = FridayPaths::resolve();
    let _ = std::fs::create_dir_all(&paths.local);
    let _ = std::fs::write(paths.local.join("friday-hotkeys.log"), lines.join("\n"));
}

/// First empty slot of the active tile tab, for headless scenes.
fn scene_first_filled_tile(s: &FridayUiState) -> usize {
    s.current_tile_tab()
        .and_then(|t| t.slots.iter().position(Option::is_some))
        .unwrap_or(0)
}

fn scene_first_empty_tile(s: &FridayUiState) -> usize {
    s.current_tile_tab().map_or(0, |t| {
        t.slots
            .iter()
            .position(Option::is_none)
            .unwrap_or(t.slots.len())
    })
}

/// C# `App` unhandled-exception handlers: a panic on any thread is written to `friday.log`
/// (message and location only), then the default hook runs.
fn install_panic_log() {
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let message = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "（内容不明）".to_owned());
        let at = info
            .location()
            .map(|l| format!(" ({}:{})", l.file(), l.line()))
            .unwrap_or_default();
        let thread = std::thread::current();
        friday_backend::app_log::error(&format!(
            "異常終了 [{}]: {message}{at}",
            thread.name().unwrap_or("?")
        ));
        previous(info);
    }));
}

fn main() {
    // Child started by the Store app scan: print the list and exit (no window, no lock).
    if friday_backend::store_apps::run_child_if_requested()
        || friday_backend::selection::run_child_if_requested()
    {
        return;
    }
    #[cfg(feature = "bench")]
    bench::start();
    let headless = rune::is_headless();
    // Wait for the pre-update process / hand off to a newer staged version (ADR-0031)
    // before taking the single-instance lock.
    if !headless && !cfg!(debug_assertions) && activation::handle_update_startup() {
        return;
    }
    // A distribution folder asks to install before anything stays resident (C# Program.Main:
    // setup skips the single-instance check, the installed version waits for this process).
    if !headless && !cfg!(debug_assertions) && activation::handle_setup() {
        return;
    }
    if !headless && !rune::single_instance(&instance_id()) {
        return;
    }
    if !headless {
        friday_backend::app_log::enable();
        install_panic_log();
        friday_backend::app_log::info(&format!("起動 {}", env!("CARGO_PKG_VERSION")));
    }

    let _ = WINDOW_BRIDGE.set(LiveWindowBridge {
        headless,
        #[cfg(feature = "bench")]
        disable_ws_trim: std::env::var("FRIDAY_DISABLE_WS_TRIM").as_deref() == Ok("1"),
        started_at: Instant::now(),
        settings_rev: Mutex::new(None),
        position_reset_rev: Mutex::new(None),
        last_position_reset_rev: AtomicU64::new(0),
        palette_zoom: AtomicU32::new(1.0f32.to_bits()),
        palette_shape_height: AtomicU32::new(dim::PANEL_HEIGHT.to_bits()),
        palette_positions: Mutex::new(BTreeMap::new()),
        palette_drag: Mutex::new(PaletteDrag::default()),
        app_handle: Mutex::new(None),
        window: Mutex::new(None),
        tray: Mutex::new(None),
        registered_shortcuts: Mutex::new(Vec::new()),
        last_hotkey_revision: AtomicU64::new(0),
        last_hotkey_signature: Mutex::new(String::new()),
        had_shortcut_conflict: AtomicBool::new(false),
        last_window_size: Mutex::new((dim::PANEL_WIDTH, dim::PANEL_HEIGHT)),
        startup_trim_done: Mutex::new(false),
        pending_hide_trim: Mutex::new(None),
        last_trim_at: Mutex::new(None),
        last_shown_at: Mutex::new(None),
        last_hidden_at: Mutex::new(None),
        popped_to_root: AtomicBool::new(true),
        ai_done_at_hide: AtomicUsize::new(0),
        paste_in_place_until: Mutex::new(None),
        paste_in_place_reactivate_at: Mutex::new(None),
        paste_in_place_verify_at: Mutex::new(None),
        ever_focused: AtomicBool::new(false),
        focused_now: AtomicBool::new(false),
        activate_on_show: AtomicBool::new(false),
        secondary_open_count: AtomicU64::new(0),
        tiles_window_seq: AtomicU64::new(0),
        tiles_active_seq: AtomicU64::new(0),
        hotkeys_suspended: AtomicBool::new(false),
        settings_focus_lost: AtomicBool::new(false),
        tiles_focused: AtomicBool::new(false),
        tiles_last_tab: AtomicUsize::new(0),
        tiles_pinned: AtomicBool::new(false),
        tiles_window: Mutex::new(None),
        tiles_last_grid: Mutex::new(None),
        tiles_pointer_leave: Mutex::new(PointerLeaveTracker::default()),
        switcher_shown_at: Mutex::new(None),
    });

    let primary_view = if headless { root_view } else { palette_view };

    let spec = AppSpec::<FridayUiState> {
        fonts: FRIDAY_FONTS,
        families: FRIDAY_FAMILIES,
        poll: Some(on_poll),
        on_key: Some(on_key),
        scenes: &[
            ("launcher-query", |s| {
                s.set_query("見積");
                s.selected = 1;
                s.refresh_results();
            }),
            ("launcher-opaque", |s| {
                s.backend.settings_mut().surface_material = SurfaceMaterial::Opaque;
                s.set_query("見積");
                s.selected = 1;
                s.refresh_results();
            }),
            ("launcher-actions", |s| {
                s.set_query("見積");
                s.selected = 2;
                s.refresh_results();
                s.open_popover();
            }),
            ("launcher-calc", |s| {
                s.set_query("1980*1.1");
                s.refresh_results();
            }),
            ("launcher-color", |s| {
                s.set_query("#1F4E79");
                s.refresh_results();
            }),
            ("launcher-empty", |s| {
                s.simulate_empty_getting_started = true;
                s.query.clear();
                s.refresh_results();
            }),
            ("launcher-no-results", |s| {
                s.set_query("存在しないキーワードxyz");
                s.refresh_results();
            }),
            ("launcher-compact", |s| {
                s.backend.settings_mut().window_mode = WindowMode::Compact;
                s.query.clear();
                s.manually_expanded = false;
                s.refresh_results();
            }),
            ("launcher-light", |s| {
                s.backend.settings_mut().theme = ThemeMode::Light;
                s.set_query("見積");
                s.selected = 1;
                s.refresh_results();
            }),
            ("launcher-actions-light", |s| {
                s.backend.settings_mut().theme = ThemeMode::Light;
                s.set_query("見積");
                s.selected = 2;
                s.refresh_results();
                s.open_popover();
            }),
            ("launcher-midnight", |s| {
                s.backend.settings_mut().theme = ThemeMode::Dark;
                s.backend.settings_mut().dark_palette = DarkPalette::Midnight;
                s.set_query("見積");
                s.selected = 1;
                s.refresh_results();
            }),
            ("launcher-mist", |s| {
                s.backend.settings_mut().theme = ThemeMode::Light;
                s.backend.settings_mut().light_palette = LightPalette::Mist;
                s.set_query("見積");
                s.selected = 1;
                s.refresh_results();
            }),
            ("files", |s| {
                s.push_mode(PaletteMode::FileSearch);
                s.selected = 3;
                s.refresh_preview();
            }),
            ("files-quicklook", |s| {
                s.push_mode(PaletteMode::FileSearch);
                s.selected = 3;
                s.refresh_preview();
                s.quick_look_open = true;
            }),
            ("files-skeleton", |s| {
                s.push_mode(PaletteMode::FileSearch);
                s.backend.set_simulate_content_loading(true);
                s.set_query("content:見積");
                s.refresh_results();
            }),
            ("clipboard", |s| {
                s.push_mode(PaletteMode::Clipboard);
                s.selected = 4;
                s.refresh_preview();
            }),
            ("snippets", |s| {
                s.push_mode(PaletteMode::Snippets);
                s.selected = 0;
                s.refresh_preview();
            }),
            ("tasks", |s| {
                s.push_mode(PaletteMode::Tasks);
            }),
            ("ai", |s| {
                s.push_mode(PaletteMode::Ai);
            }),
            ("settings", |s| {
                s.open_window(FridayWindowKind::Settings);
            }),
            ("settings-winmgmt", |s| {
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::WindowManagement;
            }),
            ("settings-winmgmt-enabled", |s| {
                s.backend.settings_mut().window_management_enabled = true;
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::WindowManagement;
            }),
            ("settings-navigation", |s| {
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::Navigation;
            }),
            ("settings-ai", |s| {
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::Ai;
            }),
            ("settings-light", |s| {
                s.backend.settings_mut().theme = ThemeMode::Light;
                s.open_window(FridayWindowKind::Settings);
            }),
            ("settings-about", |s| {
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::About;
            }),
            ("settings-clipboard", |s| {
                let st = s.backend.settings_mut();
                st.clipboard_excluded_apps = vec!["KeePass.exe".into()];
                st.clipboard_excluded_titles = vec!["*パスワード*".into()];
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::Clipboard;
            }),
            ("ai-actions", |s| {
                s.show_selected_ai_actions(
                    Some("来週の定例は 10 時から A 会議室で行います。資料は前日までに共有してください。".into()),
                    Some((1, 1)),
                );
                if let Some(action) = s.ai_action.as_mut() {
                    action.index = 1;
                }
            }),
            ("ai-actions-confirm", |s| {
                let text =
                    "来週の定例は 10 時から A 会議室で行います。資料は前日までに共有してください。"
                        .repeat(30);
                s.show_selected_ai_actions(Some(text.clone()), Some((1, 1)));
                if let Some(action) = s.ai_action.as_mut() {
                    let kind = friday_core::ai_actions::AiActionKind::Polite;
                    action.kind = Some(kind);
                    action.index = 2;
                    action.prompt = Some((
                        friday_core::ai_actions::build_prompt(kind, &text, ""),
                        "claude".into(),
                    ));
                }
            }),
            ("settings-shared", |s| {
                s.backend.settings_mut().shared_definition_files =
                    vec![r"W:\共有\friday\definitions.json".into()];
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::SharedDefinitions;
            }),
            ("settings-apps", |s| {
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::Applications;
            }),
            ("settings-fallbacks", |s| {
                s.backend.settings_mut().fallbacks_disabled = vec!["ai".into()];
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::Fallbacks;
            }),
            ("settings-backup", |s| {
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::Backup;
            }),
            ("settings-backup-open", |s| {
                use friday_core::models::{BackupCategory, BackupOpened, BackupPreviewSection};
                s.open_window(FridayWindowKind::Settings);
                s.settings_tab = SettingsCategory::Backup;
                s.backup_opened = Some(BackupOpened {
                    path: "D:\\Friday-バックアップ-20261201.fridaybackup".into(),
                    file_name: "Friday-バックアップ-20261201.fridaybackup".into(),
                    created_at: Some("2026-12-01T10:30:00+09:00".into()),
                    app_version: Some("0.4.2".into()),
                    categories: vec![
                        (BackupCategory::Settings, 0),
                        (BackupCategory::Quicklinks, 3),
                        (BackupCategory::Notes, 12),
                    ],
                });
                s.backup_import = vec![BackupCategory::Settings, BackupCategory::Quicklinks];
                s.backup_preview = vec![
                    BackupPreviewSection {
                        title: "設定: 次の 2 項目が置き換わります".into(),
                        items: vec!["テーマ".into(), "ランチャーを開くショートカット".into()],
                    },
                    BackupPreviewSection {
                        title: "Quicklinks: 1 件を足します（同じものがある 2 件は足しません）"
                            .into(),
                        items: vec!["Docs — https://docs.example.com/a/very/long/path/that/wraps/onto/the/next/line".into()],
                    },
                ];
            }),
            ("notes", |s| {
                s.open_window(FridayWindowKind::Notes);
            }),
            ("notes-empty", |s| {
                s.backend.notes_mut().clear();
                s.open_window(FridayWindowKind::Notes);
            }),
            ("notes-browse", |s| {
                s.open_window(FridayWindowKind::Notes);
                s.note_switcher_open = true;
            }),
            ("notes-find", |s| {
                s.open_window(FridayWindowKind::Notes);
                s.note_find_open = true;
                let query = "営業";
                s.note_find_query.replace_text(query.to_owned());
                if let Some(at) = s.note_editor.text.find(query) {
                    s.note_editor.set_selection(at, at + query.len());
                }
            }),
            ("notes-toolbar", |s| {
                s.open_window(FridayWindowKind::Notes);
                s.note_toolbar_open = true;
            }),
            ("notes-light", |s| {
                s.backend.settings_mut().theme = ThemeMode::Light;
                s.open_window(FridayWindowKind::Notes);
                s.note_toolbar_open = true;
            }),
            ("notes-trash", |s| {
                s.open_window(FridayWindowKind::Notes);
                s.note_trash = s.backend.notes().first().map(|note| note.id.clone());
            }),
            ("tiles", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
            }),
            ("tiles-light", |s| {
                s.backend.settings_mut().theme = ThemeMode::Light;
                s.open_window(FridayWindowKind::TileLauncher);
            }),
            ("tiles-search", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                // Typed query so the scene shows hits (経理 / 経費精算 / 経費精算システム).
                s.open_tile_search();
                s.tile_search.replace_text("経".to_owned());
            }),
            ("tiles-tab-add", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                s.begin_tile_tab_add();
            }),
            ("tiles-register", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                let empty = scene_first_empty_tile(s);
                s.selected_tile_slot = empty;
                s.open_tile_register_choices(empty, None, true);
            }),
            ("tiles-editor", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                let empty = scene_first_empty_tile(s);
                s.open_tile_editor(empty);
            }),
            ("tiles-keyboard", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                s.selected_tile_slot = 1;
                s.tile_keyboard_focus = true;
            }),
            ("tiles-empty-small", |s| {
                // A narrow empty tab (4×2 Small): the empty-tab hint must wrap inside it.
                s.open_window(FridayWindowKind::TileLauncher);
                s.add_tile_tab();
                s.select_tile_tab(s.backend.tile_tabs().len() - 1);
                s.set_tile_size(TileSize::Small);
                s.set_tile_grid(4, 2);
            }),
            ("tiles-pinned", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                s.tile_pinned = true;
            }),
            ("tiles-menu", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                s.toggle_tile_menu();
                s.tile_context_sub = true;
            }),
            ("tiles-context", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                s.add_tile_tab();
                s.select_tile_tab(0);
                let filled = scene_first_filled_tile(s);
                s.open_tile_context(filled, [24.0, 90.0]);
                s.tile_context_sub = true;
            }),
            ("tiles-grid", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                s.open_tile_grid_dialog();
            }),
            ("tiles-move", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                let filled = scene_first_filled_tile(s);
                s.open_tile_move_dialog(filled);
                if let Some(friday_ui::state::TileDialog::MoveTile { slot, target, .. }) =
                    s.tile_dialog
                {
                    s.tile_dialog = Some(friday_ui::state::TileDialog::MoveTile {
                        slot,
                        target,
                        open: true,
                    });
                }
            }),
            ("tiles-overflow", |s| {
                // Tabs wider than the strip: `<` / `>` page them (C# `UpdateTabScroll`).
                s.open_window(FridayWindowKind::TileLauncher);
                for _ in 0..8 {
                    s.add_tile_tab();
                }
                s.select_tile_tab(0);
            }),
            ("tiles-drag", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
                let filled = scene_first_filled_tile(s);
                let empty = scene_first_empty_tile(s);
                s.tile_drag = Some(friday_ui::state::TileDrag {
                    tab: s.active_tile_tab,
                    slot: filled,
                    pointer: [150.0, 170.0],
                    grab: [30.0, 30.0],
                    started: true,
                    over_slot: Some(empty),
                    over_tab: None,
                });
            }),
            ("settings-hotkey-record", |s| {
                s.open_window(FridayWindowKind::Settings);
                s.toggle_hotkey_recording(friday_ui::state::HotkeyTarget::Palette);
            }),
            ("switcher", |s| {
                s.open_window(FridayWindowKind::WindowSwitcher);
            }),
            ("switcher-holding", |s| {
                s.open_window(FridayWindowKind::WindowSwitcher);
                s.switcher.holding = true;
            }),
            ("switcher-chips", |s| {
                s.open_window(FridayWindowKind::WindowSwitcher);
                s.switcher.monitor = s.switcher_matches().first().map_or(0, |w| w.monitor);
                s.switcher_toggle_filter(false);
                s.switcher_toggle_filter(true);
            }),
            ("switcher-filter", |s| {
                s.open_window(FridayWindowKind::WindowSwitcher);
                s.switcher_set_query("社内".into());
            }),
        ],
        ..AppSpec::new(
            "Friday",
            (dim::PANEL_WIDTH, dim::PANEL_HEIGHT),
            FridayUiState::new,
            primary_view,
        )
    };

    let mut options = WindowOptions {
        borderless: true,
        transparent: true,
        resizable: true,
        always_on_top: !headless,
        min_size: Some((440.0, 64.0)),
        ..Default::default()
    };

    let glass = UiGlassCompositor::new();
    UI_WINDOWS.with(|cell| {
        cell.borrow_mut().release_palette_glass = Some(glass.transient_release());
    });
    let mut app = App::new(spec)
        // Window management and switcher shortcuts accept Shift as the sole modifier.
        .allow_unmodified_shortcuts()
        .windows_window(WindowsWindowOptions::default().tool_window(!headless))
        .gpu_memory_policy(GpuMemoryPolicy::Manual {
            block_size: (2 * 1024 * 1024)..(4 * 1024 * 1024),
        })
        .font_smoothing(FontSmoothing::WindfoilChromium)
        .on_window(move |handle| {
            ensure_raw_input_registered();
            if let Some(bridge) = WINDOW_BRIDGE.get()
                && let Ok(mut win) = bridge.window.lock()
            {
                *win = Some(handle.clone());
            }
            #[cfg(windows)]
            if let Some(hwnd) = activation::raw_hwnd(handle) {
                friday_backend::win32::set_palette_window(hwnd);
            }
            #[cfg(windows)]
            activation::on_window_move(handle, palette_drag_step);
            place_palette_window(handle);
        })
        .on_visibility(on_visibility)
        .on_focus(on_focus)
        .on_modifiers(on_modifiers)
        .on_quit(on_quit)
        .compositor(glass);

    #[cfg(feature = "bench")]
    if trace::timestamp_us().is_some() {
        app = bench::with_frame_hooks(app).on_quit(|s, tx| {
            on_quit(s, tx);
            bench::flush();
        });
    }

    let tray = if !headless {
        app = app.keep_running();
        let handle = app.handle();
        let tray = spawn_tray(handle.clone());
        #[cfg(feature = "bench")]
        trace::record("tray_ready", Detail::Success { ok: tray.is_some() });
        #[cfg(feature = "bench")]
        bench::configure_exit(&handle);
        #[cfg(feature = "bench")]
        let start_hidden = tray.is_some() || bench::force_start_hidden();
        #[cfg(not(feature = "bench"))]
        let start_hidden = tray.is_some();
        let visible = !start_hidden;
        options.visible = visible;
        if start_hidden {
            // Resident standby: zero native HWND, zero DX12 swapchain, zero GPU VRAM until invoked!
            app = app.windowless();
        }
        let tray = tray.map(Arc::new);

        let wake_palette = handle.clone();
        let backend = RealBackend::start_with_wake(move || wake_palette.wake());
        #[cfg(feature = "bench")]
        trace::record("backend_start_done", Detail::None);
        let hub = SharedBackendHub::new(backend);
        let palette_waker = handle.clone();
        hub.set_waker(FridayWindowKind::Palette, move || palette_waker.wake());
        let palette_probe = handle.clone();
        hub.set_palette_visibility_probe(move || palette_probe.is_visible());

        // Store the hub on the UI thread for lazy `rune::open_window(...)` creation of
        // Settings, Notes, Tile Launcher, and Window Switcher.
        UI_WINDOWS.with(|cell| {
            cell.borrow_mut().hub = Some(Rc::clone(&hub));
        });

        let settings_rev_handle = hub.settings_revision_handle();
        let initial_rev = settings_rev_handle.load(Ordering::Acquire);
        let position_reset_handle = hub.position_reset_revision_handle();
        let initial_positions = hub.load_palette_positions();
        if let Some(bridge) = WINDOW_BRIDGE.get() {
            if let Ok(mut slot) = bridge.settings_rev.lock() {
                *slot = Some(settings_rev_handle);
            }
            if let Ok(mut slot) = bridge.position_reset_rev.lock() {
                *slot = Some(position_reset_handle);
            }
            if let Ok(mut map) = bridge.palette_positions.lock() {
                *map = initial_positions;
            }
            if let Ok(mut slot) = bridge.app_handle.lock() {
                *slot = Some(handle.clone());
            }
            if let Ok(mut slot) = bridge.tray.lock() {
                *slot = tray.clone();
            }
            bridge
                .last_hotkey_revision
                .store(initial_rev, Ordering::Release);
        }

        app = app.on_reopen(on_reopen);
        let ready_handle = handle.clone();
        let shortcuts_tray = tray.clone();
        handle.update_if(move |s, tx| {
            ensure_raw_input_registered();
            register_configured_shortcuts(
                &ready_handle,
                shortcuts_tray.as_deref(),
                s.backend.settings(),
            );
            tx.request_poll();
            false
        });
        let palette_hub = Rc::clone(&hub);
        app = app.init(move || {
            let mut state = FridayUiState::with_backend(Box::new(palette_hub.proxy()));
            state.window_visible = visible;
            state
        });
        tray
    } else {
        None
    };

    #[cfg(target_os = "windows")]
    rune::set_app_icon_resource(1);

    if !headless {
        notice::register(&mut app);
        snippet_toast::register(&mut app);
        startup_notice();
    }
    app.window_options(options).run();
    // 「アンインストール」 chose to delete the data: do it now that the stores are closed (C#
    // `AppUninstaller.Finish` after `Application.Start`).
    #[cfg(windows)]
    friday_backend::setup::finish_uninstall();
    drop(tray);
    #[cfg(feature = "bench")]
    if headless {
        bench::flush();
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;
    use rune::Key;

    #[test]
    fn paste_in_place_returns_only_after_the_paste_worker() {
        let now = Instant::now();
        // The worker still waits for Alt / sends Ctrl+V: look again shortly, never now.
        assert_eq!(
            paste_in_place_return_at(now, true, None),
            Some(now + PASTE_IN_PLACE_POLL)
        );
        assert_eq!(
            paste_in_place_return_at(now, true, Some(now)),
            Some(now + PASTE_IN_PLACE_POLL)
        );
        // Just finished: 150 ms after it finished (C# `Task.Delay(150)` after the paste).
        let done = now - Duration::from_millis(40);
        assert_eq!(
            paste_in_place_return_at(now, false, Some(done)),
            Some(done + PASTE_IN_PLACE_RETURN)
        );
        // Finished long enough ago, or no paste at all (activation failed): now.
        let old = now - Duration::from_millis(400);
        assert_eq!(paste_in_place_return_at(now, false, Some(old)), None);
        assert_eq!(paste_in_place_return_at(now, false, None), None);
    }

    #[test]
    fn screen_hotkeys_toggle_like_csharp() {
        use ScreenHotkeyAction::*;
        use friday_core::models::PaletteMode::*;
        // H1: the Launcher hotkey hides a shown Launcher (focused or not) and reopens otherwise.
        assert_eq!(decide_screen_hotkey(true, Launcher, Launcher, None), Hide);
        assert_eq!(decide_screen_hotkey(true, FileSearch, Launcher, None), Show);
        assert_eq!(decide_screen_hotkey(false, Launcher, Launcher, None), Show);
        // H2: a screen hotkey hides its own screen, and explains a disabled feature.
        assert_eq!(decide_screen_hotkey(true, Clipboard, Clipboard, None), Hide);
        assert_eq!(decide_screen_hotkey(true, Launcher, Clipboard, None), Show);
        assert_eq!(
            decide_screen_hotkey(false, Launcher, Snippets, Some("off")),
            LauncherWithHud("off")
        );
        assert_eq!(
            decide_screen_hotkey(true, Launcher, Snippets, Some("off")),
            HudOnly("off")
        );
        // Shown on that screen still hides even if the feature was turned off meanwhile.
        assert_eq!(decide_screen_hotkey(true, Tasks, Tasks, Some("off")), Hide);
    }

    #[test]
    fn parses_default_and_legacy_palette_chords() {
        let default: Shortcut = DEFAULT_PALETTE_HOTKEY.parse().unwrap();
        for value in ["Alt+Space", "Alt + Space", "  ALT + Spacebar  ", "", " \t"] {
            assert_eq!(palette_hotkey(value).parse::<Shortcut>().unwrap(), default);
        }
        assert_eq!(
            palette_hotkey(" Ctrl + Alt + Shift + F9 ")
                .parse::<Shortcut>()
                .unwrap()
                .to_string(),
            "ctrl+alt+shift+f9"
        );
        assert!(palette_hotkey("Alt++Space").parse::<Shortcut>().is_err());
    }

    #[test]
    fn tile_toggle_decision_matches_old_friday_foreground_rules() {
        // Disabled never opens or toggles.
        assert_eq!(
            decide_tile_toggle(false, false, false),
            TileToggleAction::IgnoreDisabled
        );
        assert_eq!(
            decide_tile_toggle(false, true, true),
            TileToggleAction::IgnoreDisabled
        );
        // Closed -> open.
        assert_eq!(
            decide_tile_toggle(true, false, false),
            TileToggleAction::Open
        );
        // Open but unfocused (buried or focus-lost) -> bring to front, NEVER close!
        assert_eq!(
            decide_tile_toggle(true, true, false),
            TileToggleAction::BringToFront
        );
        // Open and foreground -> close.
        assert_eq!(
            decide_tile_toggle(true, true, true),
            TileToggleAction::Close
        );
    }

    #[test]
    fn tile_window_dip_dimensions_match_csharp_grid_sizing() {
        assert_eq!(
            tile_window_dip_size(5, 3, TileSize::Standard),
            (432.0, 298.0)
        );
        assert_eq!(tile_window_dip_size(6, 4, TileSize::Small), (420.0, 326.0));
        assert_eq!(tile_window_dip_size(2, 1, TileSize::Small), (284.0, 198.0));
    }

    #[test]
    fn rune_file_drop_registers_files_from_the_hit_cell() {
        let s = FridayUiState::for_window(
            Box::new(friday_core::mock::MockBackend::new()),
            FridayWindowKind::TileLauncher,
        );
        let mut rt = rune::Runtime::new(
            s,
            live_tiles_view,
            (500.0, 400.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let at = rt.find("tile-1").unwrap();
        let paths =
            [r"C:\Incoming\Launch.exe", r"C:\Incoming\契約書.txt"].map(std::path::PathBuf::from);
        rt.drop_files(paths.to_vec(), Some(at));
        rt.frame(0.0);
        let tab = rt.state.current_tile_tab().unwrap();
        assert!(
            tab.slots
                .iter()
                .flatten()
                .any(|slot| slot.name == "Launch" && slot.path == paths[0].to_str().unwrap())
        );
        assert!(
            tab.slots
                .iter()
                .flatten()
                .any(|slot| slot.name == "契約書.txt" && slot.path == paths[1].to_str().unwrap())
        );
    }

    #[test]
    fn rune_url_drop_registers_one_web_tile_without_replacing_an_occupied_cell() {
        let mut s = FridayUiState::for_window(
            Box::new(friday_core::mock::MockBackend::new()),
            FridayWindowKind::TileLauncher,
        );
        let slots = &mut s.backend.tile_tabs_mut()[s.active_tile_tab].slots;
        let occupied = slots.iter().flatten().next().unwrap().clone();
        slots.fill(Some(occupied.clone()));
        slots[0] = None;
        let last = slots.len() - 1;
        let mut rt = rune::Runtime::new(
            s,
            live_tiles_view,
            (500.0, 400.0),
            rune::Env::new(true, 1.0),
        );
        rt.frame(0.0);
        let at = rt.find(&format!("tile-{last}")).unwrap();
        let dropped = "https://www.example.org/path?x=1#section";
        rt.drop_url(dropped.to_owned(), Some(at));
        rt.frame(0.0);
        let slots = &rt.state.current_tile_tab().unwrap().slots;
        let web = slots[0].as_ref().unwrap();
        assert_eq!(web.path, dropped);
        assert_eq!(web.name, "example.org");
        assert_eq!(web.folder, None);
        assert!(
            slots[1..]
                .iter()
                .all(|slot| slot.as_ref().unwrap().path == occupied.path)
        );

        rt.drop_url("http://example.net/".to_owned(), Some(at));
        rt.frame(0.0);
        let slots = &rt.state.current_tile_tab().unwrap().slots;
        assert_eq!(slots[0].as_ref().unwrap().path, dropped);
        assert!(
            slots[1..]
                .iter()
                .all(|slot| slot.as_ref().unwrap().path == occupied.path)
        );
    }

    #[test]
    fn tile_keyboard_stops_at_edges_and_respects_ctrl_enter() {
        let mut s = FridayUiState::new();
        s.open_window(FridayWindowKind::TileLauncher);
        let tab = s.current_tile_tab().expect("tile tab").clone();
        assert!(tab.columns >= 2 && tab.rows >= 2);
        s.selected_tile_slot = 0;

        let mut tx = Tx::default();
        // Left / Up at (0, 0) stay at 0 (no wrap-around).
        tiles_on_key(
            &mut s,
            &KeyEvent {
                key: Key::Left,
                mods: Mods::default(),
            },
            &mut tx,
        );
        assert_eq!(s.selected_tile_slot, 0);
        tiles_on_key(
            &mut s,
            &KeyEvent {
                key: Key::Up,
                mods: Mods::default(),
            },
            &mut tx,
        );
        assert_eq!(s.selected_tile_slot, 0);

        // Right moves to 1; Down moves to 1 + cols.
        tiles_on_key(
            &mut s,
            &KeyEvent {
                key: Key::Right,
                mods: Mods::default(),
            },
            &mut tx,
        );
        assert_eq!(s.selected_tile_slot, 1);
        tiles_on_key(
            &mut s,
            &KeyEvent {
                key: Key::Down,
                mods: Mods::default(),
            },
            &mut tx,
        );
        assert_eq!(s.selected_tile_slot, 1 + tab.columns);

        // Search Ctrl+Enter jumps without launching or requesting hide.
        let filled = tab
            .slots
            .iter()
            .position(Option::is_some)
            .expect("occupied tile");
        let name = tab.slots[filled].as_ref().unwrap().name.clone();
        s.tile_search_open = true;
        s.tile_search.replace_text(name);
        tiles_on_key(
            &mut s,
            &KeyEvent {
                key: Key::Enter,
                mods: Mods {
                    ctrl: true,
                    ..Mods::default()
                },
            },
            &mut tx,
        );
        assert!(!s.tile_search_open);
        assert_eq!(s.selected_tile_slot, filled);
        assert!(!s.hide_requested);

        // Ctrl+Enter on occupied tile launches but keeps the window open.
        tiles_on_key(
            &mut s,
            &KeyEvent {
                key: Key::Enter,
                mods: Mods {
                    ctrl: true,
                    ..Mods::default()
                },
            },
            &mut tx,
        );
        assert!(!s.hide_requested);

        // Plain Enter on occupied tile launches and closes the tile window.
        tiles_on_key(
            &mut s,
            &KeyEvent {
                key: Key::Enter,
                mods: Mods::default(),
            },
            &mut tx,
        );
        assert_eq!(s.active_window, FridayWindowKind::TileLauncher);
    }

    fn key(text: &str, alt: bool, ctrl: bool) -> KeyEvent {
        KeyEvent {
            key: Key::Text(text.to_owned()),
            mods: Mods {
                alt,
                ctrl,
                ..Mods::default()
            },
        }
    }

    #[test]
    fn only_switch_chords_route_to_another_window() {
        use FridayWindowKind::{Notes, Palette, Settings, TileLauncher, WindowSwitcher};
        // Ctrl+, from Settings goes back to the Palette; from Notes it opens Settings.
        assert_eq!(
            window_switch_target(&key(",", false, true), Palette, Settings),
            Some(Palette)
        );
        assert_eq!(
            window_switch_target(&key(",", false, true), Settings, Notes),
            Some(Settings)
        );
        for (digit, target) in [
            ("1", Palette),
            ("3", Notes),
            ("4", TileLauncher),
            ("5", WindowSwitcher),
        ] {
            assert_eq!(
                window_switch_target(&key(digit, true, false), target, Settings),
                Some(target),
                "Alt+{digit}"
            );
        }
        // The chord for the window itself, Esc / a close button, plain digits and AltGr
        // (Ctrl+Alt) only close or do nothing.
        assert_eq!(
            window_switch_target(&key("2", true, false), Settings, Settings),
            None
        );
        let escape = KeyEvent {
            key: Key::Escape,
            mods: Mods::default(),
        };
        assert_eq!(window_switch_target(&escape, Palette, Settings), None);
        assert_eq!(
            window_switch_target(&key("1", false, false), Palette, Notes),
            None
        );
        assert_eq!(
            window_switch_target(&key("1", true, true), Palette, Notes),
            None
        );
        assert_eq!(
            window_switch_target(&key("6", true, false), Palette, Notes),
            None
        );
    }

    #[test]
    fn a_late_close_never_clears_a_newer_window() {
        // The registered window closing clears its slot.
        assert!(owns_secondary_slot(7, Some(7)));
        // A window replaced by a newer instance (or whose slot was emptied) leaves it alone.
        assert!(!owns_secondary_slot(9, Some(7)));
        assert!(!owns_secondary_slot(0, Some(7)));
        // State built outside the registry keeps the old behaviour.
        assert!(owns_secondary_slot(3, None));
        // Live hooks: only the numbered instance holding the slot acts; a closed (unnumbered)
        // state never does, so a late focus/visibility hook cannot touch a newer window.
        assert!(is_live_registered(7, Some(7)));
        assert!(!is_live_registered(9, Some(7)));
        assert!(!is_live_registered(3, None));
        assert!(!is_live_registered(0, None));
        let mut reg = OpenSecondaryWindows::default();
        let first = reg.next_seq();
        let second = reg.next_seq();
        assert!(second > first);
        *reg.seq_mut(FridayWindowKind::Settings)
            .expect("settings slot") = second;
        assert_eq!(reg.seq(FridayWindowKind::Settings), second);
        assert_eq!(reg.seq(FridayWindowKind::Notes), 0);
        assert!(reg.seq_mut(FridayWindowKind::Palette).is_none());
    }
}
