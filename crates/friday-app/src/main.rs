//! Friday Native Rust + Rune application entry point.
//!
//! Lean Windows-native desktop architecture:
//! - Pure native Rust `friday-search` (in-process rlib, zero FFI/JSON overhead) + `friday-backend`
//! - Windows 11 native Acrylic (`windows-system-material`) and clean Opaque mode
//! - Windows native system fonts (`Segoe UI Variable Text`, `Yu Gothic UI`) with Rune's
//!   `WindfoilChromium` TrueType-hinted rasterizer so CJK text stays crisp at 100%–125% DPI
//! - Rune native `single_instance`, `Tray` icon & menu, global hotkeys (`Alt+Space` etc.),
//!   `App::keep_running()`, 4 MiB D3D12 suballocation blocks + ADR-0130 `K32EmptyWorkingSet`

#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![deny(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use friday_backend::{RealBackend, paths::FridayPaths};
#[cfg(feature = "bench")]
use friday_core::bench::{self as trace, Detail};
#[cfg(feature = "bench")]
mod bench;
use friday_core::models::{FridayWindowKind, PaletteMode};
use friday_core::settings::{
    DarkPalette, FridaySettings, LightPalette, SurfaceMaterial, ThemeMode, WindowMode,
};
use friday_ui::state::SettingsCategory;
use friday_ui::tokens::dim;
use friday_ui::{FridayUiState, root_view};
use friday_ui_glass::UiGlassCompositor;
use rune::{
    App, AppHandle, AppSpec, FontSmoothing, GpuMemoryPolicy, KeyEvent, Mods, Shortcut, ShortcutId,
    Tray, TrayEvent, TrayIcon, TrayItem, TraySpec, Tx, WindowHandle, WindowOptions,
    WindowsWindowOptions,
};

#[cfg(windows)]
mod activation;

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

/// Minimum interval between `K32EmptyWorkingSet` trims so rapid focus switches never thrash pages.
const TRIM_COOLDOWN: Duration = Duration::from_secs(15);
/// Give startup GPU and index work a chance to finish before trimming scratch pages.
const STARTUP_TRIM_DELAY: Duration = Duration::from_millis(2500);
/// Ignore transient Win32 focus-loss events right after an explicit hotkey / tray show (e.g.
/// releasing the `Alt` key of `Alt+Space` or DWM uncloak) so the freshly opened palette never
/// hides itself before the user sees it.
const SHOW_FOCUS_GRACE: Duration = Duration::from_millis(200);
/// Returns unused physical pages (startup shader compiler & init scratch buffers) to Windows
/// without freeing committed allocations (parity with Friday ADR-0130 `Win32.TrimWorkingSet`).
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn trim_working_set_now() -> i32 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32EmptyWorkingSet(h_process: isize) -> i32;
    }
    // SAFETY: `-1isize` is the documented Win32 pseudo-handle returned by `GetCurrentProcess()`
    // with `PROCESS_ALL_ACCESS`; `K32EmptyWorkingSet` trims only our own process's working set.
    unsafe { K32EmptyWorkingSet(-1) }
}

#[cfg(not(target_os = "windows"))]
fn trim_working_set_now() -> i32 {
    0
}

struct LiveWindowBridge {
    headless: bool,
    #[cfg(feature = "bench")]
    disable_ws_trim: bool,
    started_at: Instant,
    app_handle: Mutex<Option<AppHandle<FridayUiState>>>,
    window: Mutex<Option<WindowHandle>>,
    tray: Mutex<Option<std::sync::Arc<Tray>>>,
    registered_shortcuts: Mutex<Vec<ShortcutId>>,
    last_hotkey_signature: Mutex<String>,
    had_shortcut_conflict: AtomicBool,
    last_window_size: Mutex<(f32, f32)>,
    startup_trim_done: Mutex<bool>,
    last_trim_at: Mutex<Option<Instant>>,
    last_shown_at: Mutex<Option<Instant>>,
    last_hidden_at: Mutex<Option<Instant>>,
    ever_focused: AtomicBool,
    focused_now: AtomicBool,
    activate_on_show: AtomicBool,
}

static WINDOW_BRIDGE: OnceLock<LiveWindowBridge> = OnceLock::new();

fn maybe_trim_working_set(force_startup: bool, _reason: &'static str) {
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return;
    };
    if bridge.headless || native_window_visible(bridge) {
        return;
    }
    #[cfg(feature = "bench")]
    if bridge.disable_ws_trim {
        return;
    }
    let now = Instant::now();
    if let Ok(mut last) = bridge.last_trim_at.lock() {
        if !force_startup && last.is_some_and(|t| now.duration_since(t) < TRIM_COOLDOWN) {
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

fn hide_live_window() {
    if let Some(bridge) = WINDOW_BRIDGE.get()
        && !bridge.headless
        && let Ok(win) = bridge.window.lock()
        && let Some(handle) = win.as_ref()
    {
        handle.hide();
    }
}

fn on_key(s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    let handled = s.handle_key(ev, tx);
    if s.take_hide_request() {
        s.window_visible = false;
        hide_live_window();
    }
    handled
}

fn on_poll(s: &mut FridayUiState, now: f64, tx: &mut Tx) -> bool {
    #[cfg(feature = "bench")]
    if !s.window_visible {
        trace::record("hidden_poll", Detail::None);
    }
    let mut dirty = s.window_visible && s.step_animations(now, tx);
    if s.poll_backend() {
        dirty = true;
    }
    if s.take_hide_request() {
        s.window_visible = false;
        hide_live_window();
    }
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return dirty;
    };
    if bridge.headless {
        return dirty;
    }
    // Re-register global hotkeys immediately when the user edits a shortcut in Settings.
    let sig = hotkey_signature(s.backend.settings());
    let should_rebind = bridge
        .last_hotkey_signature
        .lock()
        .ok()
        .is_some_and(|last| !last.is_empty() && *last != sig);
    if should_rebind && let Some(app_handle) = bridge.app_handle.lock().ok().and_then(|h| h.clone())
    {
        let tray = bridge.tray.lock().ok().and_then(|t| t.clone());
        register_configured_shortcuts(&app_handle, tray.as_deref(), s.backend.settings());
    }
    // Resize native window for window-kind switches, Compact 64px rest height, and temporary
    // +24px spring overshoot headroom (resized once on flight start and once on settle — zero
    // per-frame Win32 resize jank).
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

    // One-shot startup working-set trim once the initial frame settles (releases shader-compiler
    // and GPU init scratch pages back to the OS).
    if !s.window_visible
        && s.backend.index_status_hint().is_none()
        && !native_window_visible(bridge)
        && let Ok(mut done) = bridge.startup_trim_done.lock()
        && !*done
    {
        if bridge.started_at.elapsed() >= STARTUP_TRIM_DELAY {
            *done = true;
            drop(done);
            maybe_trim_working_set(true, "startup");
        } else {
            let remaining = STARTUP_TRIM_DELAY.saturating_sub(bridge.started_at.elapsed());
            tx.wake_after(remaining.max(Duration::from_millis(25)));
        }
    }

    dirty
}

fn on_visibility(s: &mut FridayUiState, visible: bool, tx: &mut Tx) {
    s.window_visible = visible;
    #[cfg(feature = "bench")]
    bench::visibility(visible, "rune_visibility");
    if visible {
        if let Some(bridge) = WINDOW_BRIDGE.get()
            && bridge.activate_on_show.swap(false, Ordering::Relaxed)
        {
            activate_live_window(bridge);
        }
    } else {
        if let Some(bridge) = WINDOW_BRIDGE.get()
            && let Ok(mut hidden) = bridge.last_hidden_at.lock()
        {
            *hidden = Some(Instant::now());
        }
        if s.backend.index_status_hint().is_none() {
            if WINDOW_BRIDGE
                .get()
                .is_some_and(|b| b.startup_trim_done.lock().is_ok_and(|done| *done))
            {
                maybe_trim_working_set(false, "visibility");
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
    // Ignore transient focus-loss immediately after an explicit show (Alt release / DWM uncloak).
    if bridge
        .last_shown_at
        .lock()
        .ok()
        .and_then(|t| *t)
        .is_some_and(|shown_at| shown_at.elapsed() < SHOW_FOCUS_GRACE)
    {
        return;
    }
    // Dismiss transient Palette / TileLauncher / WindowSwitcher on focus loss (once focused at
    // least once), while keeping Settings and Notes open when switching to other apps.
    if bridge.ever_focused.load(Ordering::Relaxed)
        && s.confirm_dialog.is_none()
        && !s.recording_hotkey
        && matches!(
            s.active_window,
            FridayWindowKind::Palette
                | FridayWindowKind::TileLauncher
                | FridayWindowKind::WindowSwitcher
        )
        && !(s.active_window == FridayWindowKind::TileLauncher && s.tile_pinned)
    {
        s.close_transients();
        s.window_visible = false;
        hide_live_window();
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

fn show_from_shortcut(s: &mut FridayUiState, handle: &AppHandle<FridayUiState>) {
    let was_visible = s.window_visible;
    s.window_visible = true;
    #[cfg(feature = "bench")]
    trace::record("window_open_called", Detail::None);
    if let Some(bridge) = WINDOW_BRIDGE.get() {
        if let Ok(mut shown) = bridge.last_shown_at.lock() {
            *shown = Some(Instant::now());
        }
        if was_visible {
            activate_live_window(bridge);
        } else {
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
    open_palette_mode(s, tx, &handle, PaletteMode::Launcher);
    true
}

/// Generates a crisp 32×32 RGBA Friday `:(` squircle icon for the Windows notification tray.
fn build_friday_tray_icon() -> TrayIcon {
    const W: usize = 32;
    const H: usize = 32;
    let mut px = vec![0u8; W * H * 4];
    let set = |buf: &mut [u8], x: usize, y: usize, rgba: [u8; 4]| {
        if x < W && y < H {
            let i = (y * W + x) * 4;
            buf[i..i + 4].copy_from_slice(&rgba);
        }
    };

    // Rounded dark charcoal badge with subtle silver rim.
    let cx = 15.5_f32;
    let cy = 15.5_f32;
    let r = 13.0_f32;
    for y in 0..H {
        for x in 0..W {
            let dx = (x as f32 - cx).abs();
            let dy = (y as f32 - cy).abs();
            // Superellipse (squircle) distance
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

    // Crisp `:(` glyph in pure white inside the badge.
    let white = [248, 249, 252, 255];
    // Top and bottom dots of `:`
    for &(dx, dy) in &[(10usize, 11usize), (10, 19)] {
        for oy in 0..3 {
            for ox in 0..3 {
                set(&mut px, dx + ox, dy + oy, white);
            }
        }
    }
    // Left parenthesis `(` arc
    for y in 9..=22 {
        let t = (y as f32 - 15.5) / 6.5;
        let x = (17.2 + t * t * 3.8).round() as usize;
        set(&mut px, x, y, white);
        set(&mut px, x + 1, y, white);
    }

    TrayIcon::rgba(W as u32, H as u32, px)
}

fn build_tray_menu(palette_label: &str) -> Vec<TrayItem> {
    vec![
        TrayItem::action("open-palette", palette_label),
        TrayItem::action("open-files", "ファイル検索"),
        TrayItem::action("open-clipboard", "クリップボード履歴"),
        TrayItem::action("open-tiles", "タイルランチャー"),
        TrayItem::action("open-notes", "Notes"),
        TrayItem::action("open-switcher", "ウィンドウ切り替え"),
        TrayItem::Separator,
        TrayItem::action("rebind-hotkeys", "ホットキーを再登録"),
        TrayItem::action("open-settings", "設定…"),
        TrayItem::Separator,
        TrayItem::action("quit", "Friday を終了"),
    ]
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

fn spawn_tray(handle: AppHandle<FridayUiState>) -> Option<Tray> {
    let spec = TraySpec::new("jp.friday.launcher", "Friday", build_friday_tray_icon())
        .tooltip("Friday")
        .menu(build_tray_menu("Friday パレットを開く"));

    Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => {
            let h = handle.clone();
            handle.update_urgent(move |s, tx| {
                maybe_retry_conflicted_shortcuts(&h, s.backend.settings());
                toggle_palette_from_hotkey(s, tx, &h);
            });
        }
        TrayEvent::Menu(id) => match id.as_str() {
            "quit" => handle.quit(),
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
                    open_palette_mode(s, tx, &h, PaletteMode::Launcher);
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
                let h = handle.clone();
                handle.update_urgent(move |s, _tx| {
                    s.open_window(FridayWindowKind::TileLauncher);
                    show_from_shortcut(s, &h);
                });
            }
            "open-notes" => {
                let h = handle.clone();
                handle.update_urgent(move |s, _tx| {
                    s.open_window(FridayWindowKind::Notes);
                    show_from_shortcut(s, &h);
                });
            }
            "open-switcher" => {
                let h = handle.clone();
                handle.update_urgent(move |s, _tx| {
                    s.open_window(FridayWindowKind::WindowSwitcher);
                    show_from_shortcut(s, &h);
                });
            }
            "open-settings" => {
                let h = handle.clone();
                handle.update_urgent(move |s, _tx| {
                    s.open_window(FridayWindowKind::Settings);
                    show_from_shortcut(s, &h);
                });
            }
            _ => {}
        },
        _ => {}
    })
    .ok()
}

fn maybe_apply_pop_to_root(s: &mut FridayUiState) {
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return;
    };
    let hidden_at = bridge
        .last_hidden_at
        .lock()
        .ok()
        .and_then(|mut slot| slot.take());
    let Some(hidden_at) = hidden_at else {
        return;
    };
    let timeout = Duration::from_secs(u64::from(s.backend.settings().pop_to_root_seconds));
    if hidden_at.elapsed() >= timeout {
        s.manually_expanded = false;
        s.push_mode(PaletteMode::Launcher);
    }
}

fn toggle_palette_from_hotkey(
    s: &mut FridayUiState,
    tx: &mut Tx,
    handle: &AppHandle<FridayUiState>,
) {
    let focused = WINDOW_BRIDGE
        .get()
        .is_some_and(|b| b.focused_now.load(Ordering::Relaxed));
    if s.window_visible && focused && s.active_window == FridayWindowKind::Palette {
        s.close_transients();
        s.window_visible = false;
        if let Some(bridge) = WINDOW_BRIDGE.get()
            && let Ok(mut hidden) = bridge.last_hidden_at.lock()
        {
            *hidden = Some(Instant::now());
        }
        handle.hide();
    } else {
        if !s.window_visible {
            maybe_apply_pop_to_root(s);
        }
        s.open_window(FridayWindowKind::Palette);
        show_from_shortcut(s, handle);
        tx.focus_when_shown("search-input", true);
    }
}

fn open_palette_mode(
    s: &mut FridayUiState,
    tx: &mut Tx,
    handle: &AppHandle<FridayUiState>,
    mode: PaletteMode,
) {
    s.open_window(FridayWindowKind::Palette);
    s.push_mode(mode);
    show_from_shortcut(s, handle);
    tx.focus_when_shown("search-input", true);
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
        "{}|{}|{}|{}|{}|{}|{}",
        st.palette_hotkey.trim(),
        st.file_search_hotkey.trim(),
        st.clipboard_hotkey.trim(),
        st.snippet_hotkey.trim(),
        st.notes_hotkey.trim(),
        st.switcher_hotkey.trim(),
        st.tile_hotkey.trim(),
    )
}

fn register_configured_shortcuts(
    handle: &AppHandle<FridayUiState>,
    tray: Option<&Tray>,
    st: &FridaySettings,
) {
    // Release any previously registered shortcuts first so re-registration never self-conflicts.
    if let Some(bridge) = WINDOW_BRIDGE.get() {
        if let Ok(mut prev) = bridge.registered_shortcuts.lock() {
            for id in prev.drain(..) {
                let _ = handle.unregister_shortcut(id);
            }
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
        "pid={} palette={:?} file={:?} clip={:?} snip={:?} notes={:?} switcher={:?} tiles={:?}",
        std::process::id(),
        st.palette_hotkey,
        st.file_search_hotkey,
        st.clipboard_hotkey,
        st.snippet_hotkey,
        st.notes_hotkey,
        st.switcher_hotkey,
        st.tile_hotkey,
    )];

    for (chord, mode) in [
        (palette, PaletteMode::Launcher),
        (st.file_search_hotkey.trim(), PaletteMode::FileSearch),
        (st.clipboard_hotkey.trim(), PaletteMode::Clipboard),
        (st.snippet_hotkey.trim(), PaletteMode::Snippets),
    ] {
        if chord.is_empty() {
            continue;
        }
        let register = |shortcut: Shortcut| {
            let h = handle.clone();
            handle.register_shortcut(shortcut, move |s, tx| {
                #[cfg(feature = "bench")]
                trace::record("hotkey_received", Detail::None);
                if mode == PaletteMode::Launcher {
                    toggle_palette_from_hotkey(s, tx, &h);
                } else {
                    open_palette_mode(s, tx, &h, mode);
                }
            })
        };
        let shortcut = chord.parse::<Shortcut>();
        let default_palette =
            mode == PaletteMode::Launcher && shortcut.as_ref().ok() == Some(&default);
        match shortcut.and_then(register) {
            Ok(id) => {
                registered_ids.push(id);
                log_lines.push(format!("{mode:?} {chord} -> OK"));
                if mode == PaletteMode::Launcher {
                    active_palette = Some(palette);
                }
            }
            Err(err) => {
                eprintln!("Friday shortcut {chord}: {err}");
                log_lines.push(format!("{mode:?} {chord} -> ERR: {err}"));
                if default_palette
                    && matches!(err, rune::ShortcutError::Conflict)
                    && ![
                        &st.file_search_hotkey,
                        &st.clipboard_hotkey,
                        &st.snippet_hotkey,
                        &st.notes_hotkey,
                        &st.switcher_hotkey,
                        &st.tile_hotkey,
                    ]
                    .iter()
                    .any(|chord| chord.parse::<Shortcut>().as_ref().ok() == Some(&fallback))
                {
                    match register(fallback.clone()) {
                        Ok(id) => {
                            registered_ids.push(id);
                            active_palette = Some(FALLBACK_PALETTE_HOTKEY);
                            log_lines
                                .push(format!("{mode:?} fallback {FALLBACK_PALETTE_HOTKEY} -> OK"));
                        }
                        Err(err) => {
                            eprintln!("Friday shortcut {FALLBACK_PALETTE_HOTKEY}: {err}");
                            log_lines.push(format!(
                                "{mode:?} fallback {FALLBACK_PALETTE_HOTKEY} -> ERR: {err}"
                            ));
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
            st.switcher_hotkey.trim(),
            FridayWindowKind::WindowSwitcher,
            st.navigation_enabled,
        ),
        (
            st.tile_hotkey.trim(),
            FridayWindowKind::TileLauncher,
            st.tile_launcher_enabled,
        ),
    ] {
        if !enabled || chord.is_empty() {
            continue;
        }
        let h = handle.clone();
        match chord.parse::<Shortcut>().and_then(|sc| {
            handle.register_shortcut(sc, move |s, _tx| {
                s.open_window(window_kind);
                show_from_shortcut(s, &h);
            })
        }) {
            Ok(id) => {
                registered_ids.push(id);
                log_lines.push(format!("{window_kind:?} {chord} -> OK"));
            }
            Err(err) => {
                eprintln!("Friday shortcut {chord}: {err}");
                log_lines.push(format!("{window_kind:?} {chord} -> ERR: {err}"));
                failed.push(chord);
            }
        }
    }

    if let Some(bridge) = WINDOW_BRIDGE.get() {
        bridge
            .had_shortcut_conflict
            .store(!failed.is_empty(), Ordering::Relaxed);
        if let Ok(mut slots) = bridge.registered_shortcuts.lock() {
            *slots = registered_ids;
        }
    }

    write_hotkey_diag_log(&log_lines);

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
            (Some(chord), true) => format!("Friday パレットを開く ({chord})"),
            (Some(chord), false) => {
                format!(
                    "Friday パレットを開く ({chord} / 競合: {})",
                    failed.join(", ")
                )
            }
            (None, _) => format!("Friday パレットを開く（競合: {}）", failed.join(", ")),
        };
        tray.set_menu(build_tray_menu(&menu_label));
    }
}

fn write_hotkey_diag_log(lines: &[String]) {
    let paths = FridayPaths::resolve();
    let _ = std::fs::create_dir_all(&paths.local);
    let _ = std::fs::write(paths.local.join("friday-hotkeys.log"), lines.join("\n"));
}

fn main() {
    #[cfg(feature = "bench")]
    bench::start();
    let headless = rune::is_headless();
    if !headless && !rune::single_instance("jp.friday.launcher") {
        return;
    }

    let _ = WINDOW_BRIDGE.set(LiveWindowBridge {
        headless,
        #[cfg(feature = "bench")]
        disable_ws_trim: std::env::var("FRIDAY_DISABLE_WS_TRIM").as_deref() == Ok("1"),
        started_at: Instant::now(),
        app_handle: Mutex::new(None),
        window: Mutex::new(None),
        tray: Mutex::new(None),
        registered_shortcuts: Mutex::new(Vec::new()),
        last_hotkey_signature: Mutex::new(String::new()),
        had_shortcut_conflict: AtomicBool::new(false),
        last_window_size: Mutex::new((dim::PANEL_WIDTH, dim::PANEL_HEIGHT)),
        startup_trim_done: Mutex::new(false),
        last_trim_at: Mutex::new(None),
        last_shown_at: Mutex::new(None),
        last_hidden_at: Mutex::new(None),
        ever_focused: AtomicBool::new(false),
        focused_now: AtomicBool::new(false),
        activate_on_show: AtomicBool::new(false),
    });

    let spec = AppSpec::<FridayUiState> {
        fonts: &[
            FONT_MONO,
            FONT_CUT,
            FONT_SYM_12,
            FONT_SYM_16,
            FONT_SYM_20,
            FONT_SYM_24,
            FONT_SYM_32,
        ],
        families: (
            "Segoe UI Variable Text, Segoe UI Variable, Yu Gothic UI, Meiryo UI, Segoe UI",
            "Friday Mono, Yu Gothic UI, Meiryo UI",
        ),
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
            ("notes", |s| {
                s.open_window(FridayWindowKind::Notes);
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
                s.tile_search_open = true;
            }),
            ("switcher", |s| {
                s.open_window(FridayWindowKind::WindowSwitcher);
            }),
        ],
        ..AppSpec::new(
            "Friday",
            (dim::PANEL_WIDTH, dim::PANEL_HEIGHT),
            FridayUiState::new,
            root_view,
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

    let mut app = App::new(spec)
        .windows_window(WindowsWindowOptions::default().tool_window(!headless))
        // Request 4 MiB D3D12 suballocation blocks instead of wgpu's 32 MiB default slabs so the
        // launcher keeps a minimal GPU/commit footprint without sacrificing allocation headroom.
        .gpu_memory_policy(GpuMemoryPolicy::Manual {
            block_size: (4 * 1024 * 1024)..(4 * 1024 * 1024),
        })
        // Rune's WindfoilChromium rasterizer snaps TrueType-hinted CJK outlines to whole pixels
        // with exact box coverage instead of ClearType-to-grayscale averaging, keeping 100%/125%
        // Windows UI text crisp while also avoiding DirectWrite COM face-cache overhead.
        .font_smoothing(FontSmoothing::WindfoilChromium)
        .on_window(move |handle| {
            if let Some(bridge) = WINDOW_BRIDGE.get()
                && let Ok(mut win) = bridge.window.lock()
            {
                *win = Some(handle.clone());
            }
        })
        .on_visibility(on_visibility)
        .on_focus(on_focus)
        .on_modifiers(on_modifiers);

    let compositor = UiGlassCompositor::new();
    #[cfg(windows)]
    let compositor = {
        let mut compositor = compositor;
        #[cfg(feature = "bench")]
        let skip = std::env::var("FRIDAY_DISABLE_GLASS_PREWARM").as_deref() == Ok("1");
        #[cfg(not(feature = "bench"))]
        let skip = false;
        if !headless && !skip {
            compositor.prewarm(&app.handle());
        }
        compositor
    };
    app = app.compositor(compositor);

    #[cfg(feature = "bench")]
    if trace::timestamp_us().is_some() {
        app = bench::with_frame_hooks(app).on_quit(|_, _| bench::flush());
    }

    let tray = if !headless {
        app = app.keep_running();
        let handle = app.handle();
        let tray = spawn_tray(handle.clone());
        #[cfg(feature = "bench")]
        trace::record("tray_ready", Detail::Success { ok: tray.is_some() });
        #[cfg(feature = "bench")]
        bench::configure_exit(&handle);
        // Like the original resident launcher, start hidden when the tray is available.
        options.visible = tray.is_none();
        let visible = options.visible;
        let tray = tray.map(std::sync::Arc::new);
        if let Some(bridge) = WINDOW_BRIDGE.get() {
            if let Ok(mut slot) = bridge.app_handle.lock() {
                *slot = Some(handle.clone());
            }
            if let Ok(mut slot) = bridge.tray.lock() {
                *slot = tray.clone();
            }
        }
        app = app.on_reopen(on_reopen);
        // The first startup update runs after Rune attaches its shortcut service, before
        // it opens or waits for the initial transparent window and its GPU.
        let ready_handle = handle.clone();
        // Tray callbacks are pinned to the desktop loop. Keep its owner around app.run().
        let shortcuts_tray = tray.clone();
        handle.update_if(move |s, tx| {
            register_configured_shortcuts(
                &ready_handle,
                shortcuts_tray.as_deref(),
                s.backend.settings(),
            );
            tx.request_poll();
            false
        });
        app = app.init(move || {
            let backend = RealBackend::start_with_wake(move || handle.wake());
            #[cfg(feature = "bench")]
            trace::record("backend_start_done", Detail::None);
            let mut state = FridayUiState::with_backend(Box::new(backend));
            state.window_visible = visible;
            state
        });
        tray
    } else {
        None
    };

    #[cfg(target_os = "windows")]
    rune::set_app_icon_resource(1);

    app.window_options(options).run();
    drop(tray);
    #[cfg(feature = "bench")]
    if headless {
        bench::flush();
    }
}

#[cfg(test)]
mod shortcut_tests {
    use super::*;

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
}
