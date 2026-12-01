//! Friday Native Rust + Rune application entry point.
//!
//! Lean Windows-native architecture:
//! - Uses Windows 11 native Acrylic (`windows-system-material`) and clean Opaque mode
//! - Uses Windows native system fonts (`Segoe UI Variable Text`, `Yu Gothic UI`) with Rune's
//!   `WindfoilChromium` TrueType-hinted rasterizer so CJK text stays crisp at 100%–125% DPI
//! - 4 MiB D3D12 GPU suballocation blocks + ADR-0130 idle `K32EmptyWorkingSet` trimming

#![deny(unsafe_code)]

use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use friday_core::models::{FridayWindowKind, PaletteMode};
use friday_core::settings::{DarkPalette, LightPalette, SurfaceMaterial, ThemeMode, WindowMode};
use friday_ui::state::SettingsCategory;
use friday_ui::tokens::dim;
use friday_ui::{FridayUiState, root_view};
use friday_ui_glass::UiGlassCompositor;
use rune::{
    App, AppSpec, FontSmoothing, GpuMemoryPolicy, KeyEvent, Mods, Tx, WindowHandle, WindowOptions,
};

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
/// One-shot delay after startup (after Rune's 2s `video_layers` settle) to release one-time
/// shader-compiler & GPU init scratch pages.
const STARTUP_TRIM_DELAY: Duration = Duration::from_millis(2500);

/// Returns unused physical pages (startup shader compiler & init scratch buffers) to Windows
/// without freeing committed allocations (parity with Friday ADR-0130 `Win32.TrimWorkingSet`).
#[cfg(target_os = "windows")]
#[allow(unsafe_code)]
fn trim_working_set_now() {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn K32EmptyWorkingSet(h_process: isize) -> i32;
    }
    // SAFETY: `-1isize` is the documented Win32 pseudo-handle returned by `GetCurrentProcess()`
    // with `PROCESS_ALL_ACCESS`; `K32EmptyWorkingSet` trims only our own process's working set.
    unsafe {
        let _ = K32EmptyWorkingSet(-1);
    }
}

#[cfg(not(target_os = "windows"))]
fn trim_working_set_now() {}

struct LiveWindowBridge {
    headless: bool,
    started_at: Instant,
    window: Mutex<Option<WindowHandle>>,
    last_window_size: Mutex<(f32, f32)>,
    startup_trim_done: Mutex<bool>,
    last_trim_at: Mutex<Option<Instant>>,
}

static WINDOW_BRIDGE: OnceLock<LiveWindowBridge> = OnceLock::new();

fn maybe_trim_working_set(force_startup: bool) {
    let Some(bridge) = WINDOW_BRIDGE.get() else {
        return;
    };
    if bridge.headless {
        return;
    }
    let now = Instant::now();
    if let Ok(mut last) = bridge.last_trim_at.lock() {
        if !force_startup && last.is_some_and(|t| now.duration_since(t) < TRIM_COOLDOWN) {
            return;
        }
        *last = Some(now);
    }
    trim_working_set_now();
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
    if let Ok(mut done) = bridge.startup_trim_done.lock()
        && !*done
    {
        if !animated && bridge.started_at.elapsed() >= STARTUP_TRIM_DELAY {
            *done = true;
            drop(done);
            maybe_trim_working_set(true);
        } else if !animated {
            let remaining = STARTUP_TRIM_DELAY.saturating_sub(bridge.started_at.elapsed());
            tx.wake_after(remaining.max(Duration::from_millis(25)));
        }
    }

    animated
}

fn on_visibility(s: &mut FridayUiState, visible: bool, _tx: &mut Tx) {
    s.window_visible = visible;
    if !visible {
        maybe_trim_working_set(false);
    }
}

fn on_focus(_s: &mut FridayUiState, focused: bool, _tx: &mut Tx) {
    if !focused {
        maybe_trim_working_set(false);
    }
}

fn on_modifiers(s: &mut FridayUiState, mods: Mods, _tx: &mut Tx) {
    s.ctrl_held = mods.ctrl;
}

fn main() {
    let headless = rune::is_headless();
    let _ = WINDOW_BRIDGE.set(LiveWindowBridge {
        headless,
        started_at: Instant::now(),
        window: Mutex::new(None),
        last_window_size: Mutex::new((dim::PANEL_WIDTH, dim::PANEL_HEIGHT)),
        startup_trim_done: Mutex::new(false),
        last_trim_at: Mutex::new(None),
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
            ("settings-light", |s| {
                s.backend.settings.theme = ThemeMode::Light;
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
                s.backend.settings.theme = ThemeMode::Light;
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

    let options = WindowOptions {
        borderless: true,
        transparent: true,
        resizable: true,
        min_size: Some((440.0, 64.0)),
        ..Default::default()
    };

    let app = App::new(spec)
        .window_options(options)
        // Request 4 MiB D3D12 suballocation blocks instead of wgpu's 32 MiB default slabs so the
        // launcher keeps a minimal GPU/commit footprint without sacrificing allocation headroom.
        .gpu_memory_policy(GpuMemoryPolicy::Manual {
            block_size: (4 * 1024 * 1024)..(4 * 1024 * 1024),
        })
        // Rune's WindfoilChromium rasterizer snaps TrueType-hinted CJK outlines to whole pixels
        // with exact box coverage instead of ClearType-to-grayscale averaging, keeping 100%/125%
        // Windows UI text crisp while also avoiding DirectWrite COM face-cache overhead.
        .font_smoothing(FontSmoothing::WindfoilChromium)
        .compositor(UiGlassCompositor::new())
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

    app.run();
}
