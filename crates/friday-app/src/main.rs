//! Friday Native Rust + Rune application entry point.
//!
//! Lean Windows-native architecture:
//! - Uses Windows 11 native Acrylic + HostBackdrop blur (`windows-system-material`) and clean Opaque mode
//! - Uses Windows native DirectWrite system fonts (`Segoe UI Variable`, `Yu Gothic UI`) so the binary
//!   embeds only lightweight icon/mono/brand fonts (< 0.5 MB instead of 43 MB of CJK TTFs)
//! - Zero custom GPU compositor, zero DXGI capture thread, zero idle polling (0.0% idle CPU)

#![forbid(unsafe_code)]

use std::sync::{Mutex, OnceLock};

use friday_core::models::{FridayWindowKind, PaletteMode};
use friday_core::settings::{DarkPalette, LightPalette, SurfaceMaterial, ThemeMode, WindowMode};
use friday_ui::state::SettingsCategory;
use friday_ui::tokens::dim;
use friday_ui::{FridayUiState, root_view};
use friday_ui_glass::UiGlassCompositor;
use rune::{App, AppSpec, FontSmoothing, KeyEvent, Mods, Tx, WindowHandle, WindowOptions};

// Lightweight custom fonts only (~0.49 MB total); CJK UI text uses Windows DirectWrite system fonts.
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

struct LiveWindowBridge {
    headless: bool,
    window: Mutex<Option<WindowHandle>>,
    last_window_kind: Mutex<Option<FridayWindowKind>>,
}

static WINDOW_BRIDGE: OnceLock<LiveWindowBridge> = OnceLock::new();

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

fn on_poll(s: &mut FridayUiState, now: f64, tx: &mut Tx) -> bool {
    let animated = s.step_animations(now, tx);
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return animated;
    };
    if bridge.headless {
        return animated;
    }
    // Resize native window automatically when switching between Palette / Settings / Notes / Tiles / Switcher.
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
    animated
}

fn on_visibility(s: &mut FridayUiState, visible: bool, _tx: &mut Tx) {
    s.window_visible = visible;
}

fn on_modifiers(s: &mut FridayUiState, mods: Mods, _tx: &mut Tx) {
    s.ctrl_held = mods.ctrl;
}

fn main() {
    let headless = rune::is_headless();
    let _ = WINDOW_BRIDGE.set(LiveWindowBridge {
        headless,
        window: Mutex::new(None),
        last_window_kind: Mutex::new(Some(FridayWindowKind::Palette)),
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
                s.backend.settings.surface_material = SurfaceMaterial::Opaque;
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
            ("launcher-actions-light", |s| {
                s.backend.settings.theme = ThemeMode::Light;
                s.set_query("見積");
                s.selected = 2;
                s.refresh_results();
                s.open_popover();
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
        .font_smoothing(FontSmoothing::DirectWrite)
        .compositor(UiGlassCompositor::new())
        .on_window(move |handle| {
            if let Some(bridge) = WINDOW_BRIDGE.get()
                && let Ok(mut win) = bridge.window.lock()
            {
                *win = Some(handle.clone());
            }
        })
        .on_visibility(on_visibility)
        .on_modifiers(on_modifiers);

    app.run();
}
