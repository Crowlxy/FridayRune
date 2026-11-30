//! Friday Native Rust + Rune application entry point.
//!
//! Supports both real Windows desktop launch (frameless transparent Liquid Glass window with
//! `WDA_EXCLUDEFROMCAPTURE` + Desktop-aware backdrop refraction) and deterministic headless
//! verification (`--snap`, `--tree`, `--script`, `--scene`, `--theme`, `--scale`).

#![forbid(unsafe_code)]

use friday_core::models::{FridayWindowKind, PaletteMode};
use friday_core::settings::{DarkPalette, LightPalette, ThemeMode, WindowMode};
use friday_glass::{DesktopBackdropManager, LiquidGlassCompositor, ScreenRect};
use friday_ui::tokens::dim;
use friday_ui::{FridayUiState, root_view};
use rune::{App, AppSpec, FontSmoothing, KeyEvent, Mods, Tx, WindowOptions, WindowPlacement};

const FONT_UI_REGULAR: &[u8] = include_bytes!("../../../assets/fonts/FridaySansUI/FridaySansUI-Regular.ttf");
const FONT_UI_MEDIUM: &[u8] = include_bytes!("../../../assets/fonts/FridaySansUI/FridaySansUI-Medium.ttf");
const FONT_UI_SEMIBOLD: &[u8] = include_bytes!("../../../assets/fonts/FridaySansUI/FridaySansUI-SemiBold.ttf");
const FONT_UI_BOLD: &[u8] = include_bytes!("../../../assets/fonts/FridaySansUI/FridaySansUI-Bold.ttf");
const FONT_MONO: &[u8] = include_bytes!("../../../assets/fonts/FridayMono/FridayMono-Regular.ttf");
const FONT_CUT: &[u8] = include_bytes!("../../../assets/fonts/FridayCut.ttf");
const FONT_SYM_12: &[u8] = include_bytes!("../../../assets/fonts/FridaySymbols/FridaySymbols-12.ttf");
const FONT_SYM_16: &[u8] = include_bytes!("../../../assets/fonts/FridaySymbols/FridaySymbols-16.ttf");
const FONT_SYM_20: &[u8] = include_bytes!("../../../assets/fonts/FridaySymbols/FridaySymbols-20.ttf");
const FONT_SYM_24: &[u8] = include_bytes!("../../../assets/fonts/FridaySymbols/FridaySymbols-24.ttf");
const FONT_SYM_32: &[u8] = include_bytes!("../../../assets/fonts/FridaySymbols/FridaySymbols-32.ttf");

fn placement_to_rect(p: &WindowPlacement) -> ScreenRect {
    ScreenRect {
        x: p.content_position.0,
        y: p.content_position.1,
        width: p.content_size.0.max(1),
        height: p.content_size.1.max(1),
    }
}

fn on_key(s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx) -> bool {
    s.handle_key(ev, tx)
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
        families: ("Friday Sans UI", "Friday Mono"),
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
        ..AppSpec::new("Friday", (dim::PANEL_WIDTH, dim::PANEL_HEIGHT), FridayUiState::new, root_view)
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
        })
        .on_placement(on_placement)
        .on_visibility(on_visibility)
        .on_modifiers(on_modifiers);

    app.run();
}
