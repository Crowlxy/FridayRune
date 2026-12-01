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

use friday_backend::RealBackend;
use friday_core::models::{FridayWindowKind, PaletteMode};
use friday_core::settings::{DarkPalette, LightPalette, SurfaceMaterial, ThemeMode, WindowMode};
use friday_ui::state::SettingsCategory;
use friday_ui::tokens::dim;
use friday_ui::{FridayUiState, root_view};
use friday_ui_glass::UiGlassCompositor;
use rune::{
    App, AppHandle, AppSpec, FontSmoothing, GpuMemoryPolicy, KeyEvent, Mods, Shortcut, Tray,
    TrayEvent, TrayIcon, TrayItem, TraySpec, Tx, WindowHandle, WindowOptions, WindowsWindowOptions,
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
/// Lightweight background poll interval for clipboard sequence check & async index ready signal.
const BG_POLL_INTERVAL: Duration = Duration::from_millis(450);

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
    ever_focused: AtomicBool,
    focused_now: AtomicBool,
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

fn hide_live_window() {
    if let Some(bridge) = WINDOW_BRIDGE.get()
        && !bridge.headless
        && let Ok(win) = bridge.window.lock()
        && let Some(handle) = win.as_ref()
    {
        handle.hide();
    }
    maybe_trim_working_set(false);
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
    let mut dirty = s.step_animations(now, tx);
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
        if !dirty && bridge.started_at.elapsed() >= STARTUP_TRIM_DELAY {
            *done = true;
            drop(done);
            maybe_trim_working_set(true);
        } else if !dirty {
            let remaining = STARTUP_TRIM_DELAY.saturating_sub(bridge.started_at.elapsed());
            tx.wake_after(remaining.max(Duration::from_millis(25)));
        }
    }

    // Clipboard history also needs to observe changes while the palette is hidden.
    if s.window_visible
        || s.backend.settings().clipboard_enabled
        || s.backend.index_status_hint().is_some()
    {
        tx.wake_after(BG_POLL_INTERVAL);
    }

    dirty
}

fn on_visibility(s: &mut FridayUiState, visible: bool, _tx: &mut Tx) {
    s.window_visible = visible;
    if !visible {
        maybe_trim_working_set(false);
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
        bridge.ever_focused.store(true, Ordering::Relaxed);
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
    } else {
        maybe_trim_working_set(false);
    }
}

fn on_modifiers(s: &mut FridayUiState, mods: Mods, _tx: &mut Tx) {
    s.ctrl_held = mods.ctrl;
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

fn spawn_tray(handle: AppHandle<FridayUiState>) -> Option<Tray> {
    let menu = vec![
        TrayItem::action("open-palette", "Friday パレットを開く"),
        TrayItem::action("open-files", "ファイル検索"),
        TrayItem::action("open-clipboard", "クリップボード履歴"),
        TrayItem::action("open-tiles", "タイルランチャー"),
        TrayItem::action("open-notes", "Notes"),
        TrayItem::action("open-switcher", "ウィンドウ切り替え"),
        TrayItem::Separator,
        TrayItem::action("open-settings", "設定…"),
        TrayItem::Separator,
        TrayItem::action("quit", "Friday を終了"),
    ];
    let spec = TraySpec::new("jp.friday.launcher", "Friday", build_friday_tray_icon())
        .tooltip("Friday")
        .menu(menu);

    Tray::new(spec, move |event| match event {
        TrayEvent::Activate { .. } => {
            let h = handle.clone();
            handle.update_urgent(move |s, tx| {
                toggle_palette_from_hotkey(s, tx, &h);
            });
        }
        TrayEvent::Menu(id) => match id.as_str() {
            "quit" => handle.quit(),
            "open-palette" => {
                let h = handle.clone();
                handle.update_urgent(move |s, tx| {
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
                    s.window_visible = true;
                    h.open();
                    h.focus();
                });
            }
            "open-notes" => {
                let h = handle.clone();
                handle.update_urgent(move |s, _tx| {
                    s.open_window(FridayWindowKind::Notes);
                    s.window_visible = true;
                    h.open();
                    h.focus();
                });
            }
            "open-switcher" => {
                let h = handle.clone();
                handle.update_urgent(move |s, _tx| {
                    s.open_window(FridayWindowKind::WindowSwitcher);
                    s.window_visible = true;
                    h.open();
                    h.focus();
                });
            }
            "open-settings" => {
                let h = handle.clone();
                handle.update_urgent(move |s, _tx| {
                    s.open_window(FridayWindowKind::Settings);
                    s.window_visible = true;
                    h.open();
                    h.focus();
                });
            }
            _ => {}
        },
        _ => {}
    })
    .ok()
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
        handle.hide();
        maybe_trim_working_set(false);
    } else {
        s.open_window(FridayWindowKind::Palette);
        s.window_visible = true;
        handle.open();
        handle.focus();
        tx.focus("search-input", true);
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
    s.window_visible = true;
    handle.open();
    handle.focus();
    tx.focus("search-input", true);
}

fn register_configured_shortcuts(handle: &AppHandle<FridayUiState>, tray: Option<&Tray>) {
    let paths = friday_backend::paths::FridayPaths::resolve();
    let loaded = friday_backend::storage::LoadedSettings::load(&paths);
    let st = &loaded.settings;

    let palette = if st.palette_hotkey.trim().is_empty() {
        "Alt+Space"
    } else {
        st.palette_hotkey.trim()
    };
    let mut failed = Vec::new();
    for (chord, mode) in [
        (palette, PaletteMode::Launcher),
        (st.file_search_hotkey.trim(), PaletteMode::FileSearch),
        (st.clipboard_hotkey.trim(), PaletteMode::Clipboard),
        (st.snippet_hotkey.trim(), PaletteMode::Snippets),
    ] {
        if chord.is_empty() {
            continue;
        }
        let h = handle.clone();
        let result = chord.parse::<Shortcut>().and_then(|shortcut| {
            handle.register_shortcut(shortcut, move |s, tx| {
                if mode == PaletteMode::Launcher {
                    toggle_palette_from_hotkey(s, tx, &h);
                } else {
                    open_palette_mode(s, tx, &h, mode);
                }
            })
        });
        if let Err(err) = result {
            eprintln!("Friday shortcut {chord}: {err}");
            failed.push(chord);
        }
    }
    if let Some(tray) = tray {
        tray.set_tooltip(if failed.is_empty() {
            format!("Friday — {palette} で開く")
        } else {
            format!("Friday — 利用できないショートカット {}", failed.join(", "))
        });
    }
}

fn main() {
    let headless = rune::is_headless();
    if !headless && !rune::single_instance("jp.friday.launcher") {
        return;
    }

    let _ = WINDOW_BRIDGE.set(LiveWindowBridge {
        headless,
        started_at: Instant::now(),
        window: Mutex::new(None),
        last_window_size: Mutex::new((dim::PANEL_WIDTH, dim::PANEL_HEIGHT)),
        startup_trim_done: Mutex::new(false),
        last_trim_at: Mutex::new(None),
        ever_focused: AtomicBool::new(false),
        focused_now: AtomicBool::new(false),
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

    if !headless {
        app = app.keep_running();
        let handle = app.handle();
        let tray = spawn_tray(handle.clone());
        // Like the original resident launcher, start hidden when the tray is available.
        options.visible = tray.is_none();
        let visible = options.visible;
        let mut handle = Some(handle);
        app = app
            .init(move || {
                let mut state = FridayUiState::with_backend(Box::new(RealBackend::start()));
                state.window_visible = visible;
                state
            })
            .on_ready(move |_| {
                if let Some(handle) = handle.take() {
                    register_configured_shortcuts(&handle, tray.as_ref());
                    handle.update_urgent(|_, tx| tx.request_poll());
                }
            });
    }

    app.window_options(options).run();
}
