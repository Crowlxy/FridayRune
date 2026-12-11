//! Retained native window and Win32 input for the switcher.

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use friday_backend::{switcher_thumbnails, win32};
use friday_core::{models::FridayWindowKind, settings::FridaySettings};
use friday_ui::{FridayUiState, switcher_view};
use friday_ui_glass::UiGlassCompositor;
use rune::{
    App, AppHandle, AppSpec, FontSmoothing, GpuMemoryPolicy, Shortcut, WindowOptions, WindowSpec,
    WindowsWindowOptions,
};

#[cfg(windows)]
use crate::activation;
use crate::{
    FRIDAY_FAMILIES, FRIDAY_FONTS, OpenSecondaryWindows, SharedBackendHub, UI_WINDOWS,
    WINDOW_BRIDGE, idle_close, instance_backend, is_registered_instance, on_secondary_closed,
    register_shortcuts, sync_secondary_count,
};

fn switcher_modifiers_down(key: &Shortcut) -> bool {
    let mods = key.modifiers();
    (!mods.alt || win32::switcher_key_down(0x12))
        && (!mods.ctrl || win32::switcher_key_down(0x11))
        && (!mods.shift || win32::switcher_key_down(0x10))
        && (!mods.logo || win32::switcher_key_down(0x5b) || win32::switcher_key_down(0x5c))
}

pub(super) fn open_switcher(
    reg: &mut OpenSecondaryWindows,
    hub: &Rc<SharedBackendHub>,
    shortcut: Option<Shortcut>,
    same_app: bool,
) {
    if !hub.settings().navigation_enabled {
        return;
    }
    let poll_interval = Duration::from_millis(20);
    if let Some((app, window)) = reg.switcher.as_ref()
        && reg.switcher_visible
    {
        if shortcut.is_some() {
            app.update(move |s, tx| {
                s.switcher_move(1);
                if let Some(key) = &s.switcher.shortcut
                    && switcher_modifiers_down(key)
                {
                    s.switcher.holding = true;
                    tx.wake_after(poll_interval);
                }
            });
        } else {
            window.focus();
        }
        return;
    }
    if let Some(bridge) = WINDOW_BRIDGE.get()
        && let Ok(mut shown) = bridge.switcher_shown_at.lock()
    {
        *shown = Some(Instant::now());
    }
    let foreground = win32::raw_foreground_window();
    let (monitor, work_area) = win32::switcher_monitor(foreground);
    let holding = shortcut.as_ref().is_some_and(|key| {
        let mods = key.modifiers();
        mods.alt || mods.ctrl || mods.logo || mods.shift
    });
    let setup = move |state: &mut FridayUiState| {
        state.switcher.monitor = monitor;
        state.switcher.work_area = work_area;
        state.switcher.holding = holding;
        state.switcher.shortcut = shortcut;
        #[cfg(windows)]
        {
            state.switcher.native_previews = Some(Vec::new());
        }
        state.switcher_land(same_app, foreground);
        state.window_visible = true;
    };
    reg.switcher_visible = true;
    idle_close::disarm();
    if let Some((app, window)) = reg.switcher.as_ref() {
        app.update_urgent(move |s, tx| {
            s.open_window(FridayWindowKind::WindowSwitcher);
            setup(s);
            tx.focus_when_shown("switcher-query", false);
            tx.wake_after(poll_interval);
        });
        window.show();
        #[cfg(windows)]
        activation::bring_to_front(window);
        window.focus();
        sync_secondary_count(reg);
        refresh_switcher_shortcut_registration(&hub.settings());
        return;
    }
    let seq = reg.next_seq();
    let mut state =
        FridayUiState::for_window(instance_backend(hub, seq), FridayWindowKind::WindowSwitcher);
    setup(&mut state);
    let glass = UiGlassCompositor::new();
    reg.release_switcher_glass = Some(glass.transient_release());
    let (spec, app) = make_switcher_window(state, glass);
    reg.switcher_seq = seq;
    let window = rune::open_window(spec);
    let waker = app.clone();
    hub.set_waker(FridayWindowKind::WindowSwitcher, move || {
        if waker.is_visible() {
            waker.wake();
        }
    });
    app.update(move |_, tx| tx.wake_after(poll_interval));
    reg.switcher = Some((app, window));
    sync_secondary_count(reg);
    refresh_switcher_shortcut_registration(&hub.settings());
}

fn refresh_switcher_shortcut_registration(settings: &FridaySettings) {
    if let Some(bridge) = WINDOW_BRIDGE.get()
        && let Some(app) = bridge.app_handle.lock().ok().and_then(|h| h.clone())
    {
        let tray = bridge.tray.lock().ok().and_then(|t| t.clone());
        // Leave the two switcher hotkeys registered while suspending or restoring the rest.
        register_shortcuts(&app, tray.as_deref(), settings, true);
    }
}

pub(super) fn hide_switcher_on_ui() {
    finish_switcher_hide(true);
}

/// The one cleanup for every way the switcher goes away (M6): our own hide, and Windows or
/// Rune hiding it (`on_visibility(false)`). It clears `switcher_visible`, releases the DWM
/// thumbnails and glass, and gives the normal global shortcuts back, so an outside hide never
/// leaves Alt+Tab and the other hotkeys locked out. Safe to run twice: shortcuts are registered
/// again only when the switcher was still marked shown.
fn finish_switcher_hide(hide_window: bool) {
    switcher_thumbnails::clear();
    // Cleared before registering again: while it is set, `register_shortcuts` keeps only the
    // switcher's own hotkeys.
    let was_shown = WINDOW_BRIDGE
        .get()
        .and_then(|bridge| bridge.switcher_shown_at.lock().ok())
        .is_some_and(|mut shown| shown.take().is_some());
    let (window, hub, was_visible) = UI_WINDOWS.with(|cell| {
        let Ok(mut reg) = cell.try_borrow_mut() else {
            return (None, None, false);
        };
        let was_visible = std::mem::replace(&mut reg.switcher_visible, false);
        if let Some(release) = &reg.release_switcher_glass {
            release();
        }
        sync_secondary_count(&reg);
        (
            reg.switcher.as_ref().map(|(_, window)| window.clone()),
            reg.hub.clone(),
            was_visible,
        )
    });
    // Outside the registry borrow: hiding can run this window's visibility hook right away.
    if hide_window && let Some(window) = window {
        window.hide_now();
    }
    if was_visible || was_shown {
        // Kept for the next Alt+Tab, but not for the rest of the session.
        idle_close::arm();
    }
    if (was_visible || was_shown)
        && let Some(hub) = hub
    {
        let settings = hub.settings().clone();
        refresh_switcher_shortcut_registration(&settings);
    }
}

fn make_switcher_window(
    mut state: FridayUiState,
    glass: UiGlassCompositor,
) -> (WindowSpec<FridayUiState>, AppHandle<FridayUiState>) {
    let initial_size = state.switcher_size();
    let position = state.switcher_position(initial_size);
    let physical_size = state.switcher.work_area.map(|area| {
        let scale = area.dpi as f64 / 96.0;
        (
            (initial_size.0 as f64 * scale).round_ties_even() as u32,
            (initial_size.1 as f64 * scale).round_ties_even() as u32,
        )
    });
    state.switcher.last_window_size = Some(initial_size);
    let spec = AppSpec::<FridayUiState> {
        fonts: FRIDAY_FONTS,
        families: FRIDAY_FAMILIES,
        poll: Some(|s, _now, tx| {
            if !s.window_visible {
                return false;
            }
            let mut dirty = s.poll_backend();
            if !s.backend.settings().navigation_enabled {
                s.dismiss_switcher();
            }
            if s.switcher.holding
                && let Some(key) = &s.switcher.shortcut
            {
                if switcher_modifiers_down(key) {
                    tx.wake_after(Duration::from_millis(20));
                } else {
                    s.switcher_release();
                    dirty = true;
                }
            }
            if let Some(delay) = s.switcher_reload_delay(Instant::now()) {
                if delay.is_zero() {
                    dirty = true;
                } else {
                    tx.wake_after(delay);
                }
            }
            let hide = s.take_hide_request();
            if s.active_window != FridayWindowKind::WindowSwitcher || hide {
                s.window_visible = false;
                s.switcher = Default::default();
                s.backend.clear_switcher_windows();
                s.release_idle_caches();
                hide_switcher_on_ui();
                if let Some(hwnd) = s.backend.take_window_activation() {
                    let _ = win32::set_foreground(hwnd);
                    win32::redraw_activated_window(hwnd);
                }
                return true;
            }
            let size = s.switcher_size();
            if s.switcher.last_window_size != Some(size) {
                s.switcher.last_window_size = Some(size);
                let positioned = UI_WINDOWS.with(|cell| {
                    let registry = cell.borrow();
                    let Some((_, window)) = &registry.switcher else {
                        return false;
                    };
                    #[cfg(windows)]
                    if let (Some((x, y)), Some(area)) =
                        (s.switcher_position(size), s.switcher.work_area)
                    {
                        let scale = f64::from(area.dpi) / 96.0;
                        activation::set_window_bounds(
                            window,
                            x,
                            y,
                            (f64::from(size.0) * scale).round_ties_even() as i32,
                            (f64::from(size.1) * scale).round_ties_even() as i32,
                        );
                        return true;
                    }
                    let _ = window;
                    false
                });
                if !positioned {
                    tx.resize_window_instant(size);
                }
                dirty = true;
            }
            #[cfg(windows)]
            {
                let window =
                    UI_WINDOWS.with(|cell| cell.borrow().switcher.as_ref().map(|(_, w)| w.clone()));
                if let Some(hwnd) = window.as_ref().and_then(activation::raw_hwnd) {
                    let active = switcher_thumbnails::show(hwnd, s.switcher_thumbnail_slots());
                    if s.switcher.native_previews.as_ref() != Some(&active) {
                        s.switcher.native_previews = Some(active);
                        dirty = true;
                    }
                }
            }
            dirty
        }),
        on_key: Some(|s, ev, tx| {
            let handled = s.handle_key(ev, tx);
            if handled {
                tx.wake_after(Duration::ZERO);
            }
            handled
        }),
        ..AppSpec::new(
            "Friday — ウィンドウ切り替え",
            initial_size,
            FridayUiState::new,
            switcher_view,
        )
    };
    // Rune's release_gpu_when_closed also destroys the HWND, which delays the next Alt+key.
    // Keep the window as WinUI does. DWM thumbnails, item data, and image caches clear on hide.
    let app = App::new(spec)
        .gpu_memory_policy(GpuMemoryPolicy::Manual {
            block_size: (2 * 1024 * 1024)..(4 * 1024 * 1024),
        })
        .font_smoothing(FontSmoothing::WindfoilChromium)
        .compositor(glass)
        .windows_window(WindowsWindowOptions::default().tool_window(true))
        .window_options(WindowOptions {
            borderless: true,
            transparent: true,
            resizable: false,
            always_on_top: true,
            position,
            physical_size,
            min_size: Some((0.0, 0.0)),
            ..Default::default()
        })
        .init(move || state)
        .on_window(|_| crate::ensure_raw_input_registered())
        .on_visibility(|s, visible, _| {
            if visible {
                return;
            }
            // A hide event that arrives after the switcher was shown again is stale: cleaning up
            // now would release a showing switcher and give Alt+Tab back mid-cycle.
            #[cfg(windows)]
            if UI_WINDOWS.with(|cell| {
                cell.try_borrow().is_ok_and(|reg| {
                    reg.switcher
                        .as_ref()
                        .is_some_and(|(_, window)| activation::is_visible(window))
                })
            }) {
                return;
            }
            if s.window_visible {
                s.window_visible = false;
                s.switcher = Default::default();
                s.backend.clear_switcher_windows();
                s.release_idle_caches();
            }
            // Hidden from outside (or by us): same cleanup as `hide_switcher_on_ui`, so the
            // open count drops and the trim below can run.
            finish_switcher_hide(false);
            crate::trim_after_secondary_hide();
        })
        .on_ready(|window| {
            #[cfg(windows)]
            {
                activation::bring_to_front(window);
                if activation::is_foreground(window) {
                    return;
                }
            }
            window.focus();
        })
        .on_focus(|s, focused, tx| {
            if focused || !s.window_visible {
                return;
            }
            if let Some(bridge) = WINDOW_BRIDGE.get()
                && bridge
                    .switcher_shown_at
                    .lock()
                    .ok()
                    .and_then(|t| *t)
                    .is_some_and(|t| t.elapsed() < Duration::from_millis(400))
            {
                return;
            }
            s.dismiss_switcher();
            tx.wake_after(Duration::ZERO);
        })
        .on_close_request(|s, tx| {
            s.dismiss_switcher();
            tx.wake_after(Duration::ZERO);
            rune::CloseResponse::Defer
        })
        .on_close(|s, _| {
            // A window closed for being idle (or replaced) must not hide the one that took its slot.
            if is_registered_instance(FridayWindowKind::WindowSwitcher, s) {
                hide_switcher_on_ui();
            }
            on_secondary_closed(FridayWindowKind::WindowSwitcher, s);
        });
    let app_h = app.handle();
    (WindowSpec::from_app("switcher", app), app_h)
}
