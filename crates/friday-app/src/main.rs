//! Friday Native Rust + Rune application entry point.
//!
//! Supports both real Windows desktop launch (frameless transparent Liquid Glass window with
//! `WDA_EXCLUDEFROMCAPTURE` + Desktop-aware backdrop refraction) and deterministic headless
//! verification (`--snap`, `--tree`, `--script`, `--scene`, `--theme`, `--scale`).

#![forbid(unsafe_code)]

use std::sync::{Mutex, OnceLock};
use std::time::Duration;

use friday_core::models::{FridayWindowKind, PaletteMode};
use friday_core::settings::{DarkPalette, LightPalette, ThemeMode, WindowMode};
use friday_glass::{DesktopBackdropManager, LiquidGlassCompositor, ScreenRect};
use friday_ui::state::SettingsCategory;
use friday_ui::tokens::dim;
use friday_ui::{FridayUiState, root_view};
use rune::{
    App, AppSpec, FontSmoothing, KeyEvent, Mods, Tx, WindowHandle, WindowOptions, WindowPlacement,
};

const FONT_UI_REGULAR: &[u8] =
    include_bytes!("../../../assets/fonts/FridaySansUI/FridaySansUI-Regular.ttf");
const FONT_UI_MEDIUM: &[u8] =
    include_bytes!("../../../assets/fonts/FridaySansUI/FridaySansUI-Medium.ttf");
const FONT_UI_SEMIBOLD: &[u8] =
    include_bytes!("../../../assets/fonts/FridaySansUI/FridaySansUI-SemiBold.ttf");
const FONT_UI_BOLD: &[u8] =
    include_bytes!("../../../assets/fonts/FridaySansUI/FridaySansUI-Bold.ttf");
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

struct LiveHostBridge {
    headless: bool,
    backdrop: DesktopBackdropManager,
    window: Mutex<Option<WindowHandle>>,
    last_window_kind: Mutex<Option<FridayWindowKind>>,
    last_backdrop_rev: Mutex<u64>,
    logged_diag: Mutex<bool>,
}

static LIVE_BRIDGE: OnceLock<LiveHostBridge> = OnceLock::new();

fn placement_to_rect(p: &WindowPlacement) -> ScreenRect {
    ScreenRect {
        x: p.content_position.0,
        y: p.content_position.1,
        width: p.content_size.0.max(1),
        height: p.content_size.1.max(1),
    }
}

fn desired_window_size(kind: FridayWindowKind) -> (f32, f32) {
    match kind {
        FridayWindowKind::Palette => (dim::PANEL_WIDTH, dim::PANEL_HEIGHT),
        FridayWindowKind::Settings => (900.0, 700.0),
        FridayWindowKind::Notes => (560.0, 400.0),
        FridayWindowKind::TileLauncher => (720.0, 560.0),
        FridayWindowKind::WindowSwitcher => (750.0, 440.0),
    }
}

fn on_key(s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    s.handle_key(ev, tx)
}

fn on_poll(s: &mut FridayUiState, _now: f64, tx: &mut Tx) -> bool {
    let Some(bridge) = LIVE_BRIDGE.get() else {
        return false;
    };
    if bridge.headless {
        return false;
    }

    // 1. Resize native window automatically when switching between Palette / Settings / Notes / Tiles / Switcher
    if let Ok(mut last_kind) = bridge.last_window_kind.lock()
        && *last_kind != Some(s.active_window)
    {
        *last_kind = Some(s.active_window);
        if let Ok(win) = bridge.window.lock()
            && let Some(handle) = win.as_ref()
        {
            handle.resize(desired_window_size(s.active_window));
        }
    }

    // 2. Emit one concise live diagnostic line when FRIDAY_LIVE_DIAGNOSTICS=1 is set
    if std::env::var_os("FRIDAY_LIVE_DIAGNOSTICS").is_some()
        && let Ok(mut logged) = bridge.logged_diag.lock()
        && !*logged
        && !matches!(s.backdrop_status, friday_glass::BackdropStatus::Paused)
    {
        *logged = true;
        eprintln!(
            "[friday-live] status={:?} rect={:?}",
            s.backdrop_status, s.window_rect
        );
    }

    // 3. Gentle 30 Hz live desktop damage check ONLY while visible with Desktop Refraction enabled.
    //    Returns `false` when the desktop behind Friday is static so Rune renders 0 frames at rest!
    let live_refraction = s.window_visible
        && s.active_window != FridayWindowKind::Settings
        && s.backend.settings.liquid_glass_enabled
        && s.backend.settings.desktop_refraction_enabled;
    if live_refraction {
        tx.wake_after(Duration::from_millis(33));
        if let Ok(mut rev) = bridge.last_backdrop_rev.lock() {
            return bridge.backdrop.poll_if_changed(&mut rev);
        }
    }
    false
}

fn on_placement(s: &mut FridayUiState, p: WindowPlacement, _tx: &mut Tx) -> bool {
    let next = placement_to_rect(&p);
    let changed = s.window_rect != Some(next);
    s.window_rect = Some(next);
    changed
}

fn on_visibility(s: &mut FridayUiState, visible: bool, _tx: &mut Tx) {
    s.window_visible = visible;
}

fn on_modifiers(s: &mut FridayUiState, mods: Mods, _tx: &mut Tx) {
    s.ctrl_held = mods.ctrl;
}

fn main() {
    let headless = rune::is_headless();
    let backdrop = DesktopBackdropManager::new(headless);
    let backdrop_for_win = backdrop.clone_handle();
    let _ = LIVE_BRIDGE.set(LiveHostBridge {
        headless,
        backdrop: backdrop.clone_handle(),
        window: Mutex::new(None),
        last_window_kind: Mutex::new(Some(FridayWindowKind::Palette)),
        last_backdrop_rev: Mutex::new(0),
        logged_diag: Mutex::new(false),
    });

    let spec = AppSpec::<FridayUiState> {
        fonts: &[
            FONT_UI_REGULAR,
            FONT_UI_MEDIUM,
            FONT_UI_SEMIBOLD,
            FONT_UI_BOLD,
            FONT_MONO,
            FONT_CUT,
            FONT_SYM_12,
            FONT_SYM_16,
            FONT_SYM_20,
            FONT_SYM_24,
            FONT_SYM_32,
        ],
        families: ("Friday Sans UI", "Friday Mono, Friday Sans UI"),
        poll: Some(on_poll),
        on_key: Some(on_key),
        scenes: &[
            ("launcher-query", |s| {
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
                s.backend.settings.window_mode = WindowMode::Compact;
                s.query.clear();
                s.manually_expanded = false;
                s.refresh_results();
            }),
            ("launcher-light", |s| {
                s.backend.settings.theme = ThemeMode::Light;
                s.set_query("見積");
                s.selected = 1;
                s.refresh_results();
            }),
            ("launcher-midnight", |s| {
                s.backend.settings.theme = ThemeMode::Dark;
                s.backend.settings.dark_palette = DarkPalette::Midnight;
                s.set_query("見積");
                s.selected = 1;
                s.refresh_results();
            }),
            ("launcher-mist", |s| {
                s.backend.settings.theme = ThemeMode::Light;
                s.backend.settings.light_palette = LightPalette::Mist;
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
                s.backend.simulate_content_loading = true;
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
            ("notes", |s| {
                s.open_window(FridayWindowKind::Notes);
            }),
            ("tiles", |s| {
                s.open_window(FridayWindowKind::TileLauncher);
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

    let options = WindowOptions {
        borderless: true,
        transparent: true,
        resizable: true,
        min_size: Some((440.0, 64.0)),
        ..Default::default()
    };

    let app = App::new(spec)
        .window_options(options)
        // Crucial for Desktop-aware Liquid Glass: exclude Friday's own HWND from screen capture
        // via SetWindowDisplayAffinity(WDA_EXCLUDEFROMCAPTURE) so it never recursively mirrors itself.
        .exclude_from_capture(true)
        .font_smoothing(FontSmoothing::DirectWrite)
        .compositor(LiquidGlassCompositor::new(backdrop))
        .on_window(move |handle| {
            if let Some(p) = handle.placement() {
                backdrop_for_win.sync_window(placement_to_rect(&p), true, true);
            }
            if let Some(bridge) = LIVE_BRIDGE.get()
                && let Ok(mut win) = bridge.window.lock()
            {
                *win = Some(handle.clone());
            }
        })
        .on_placement(on_placement)
        .on_visibility(on_visibility)
        .on_modifiers(on_modifiers);

    app.run();
}
