//! Native lifetime and machine-local placement for the Notes window.

use std::cell::RefCell;

use friday_backend::paths::FridayPaths;
use friday_core::notes::NotesWindowState;
use friday_ui::state::NoteOpenAction;

use super::*;

#[derive(Default)]
struct NotesLifetime {
    saved: NotesWindowState,
    title: String,
    /// Window a switch chord (Ctrl+, / Alt+1..5) asked for: opened once Notes has saved and
    /// hidden (M2).
    switch_to: Option<FridayWindowKind>,
    #[cfg(windows)]
    previous: isize,
}

thread_local! {
    static LIFETIME: RefCell<NotesLifetime> = RefCell::new(NotesLifetime::default());
}

pub(super) fn open(action: Option<NoteOpenAction>, toggle: bool) {
    UI_WINDOWS.with(|cell| {
        let mut reg = cell.borrow_mut();
        let Some(hub) = reg.hub.as_ref().map(Rc::clone) else {
            return;
        };
        if !hub.notes_enabled() {
            return;
        }
        if let Some((app, window)) = reg.notes.as_ref() {
            let visible = app.is_visible();
            #[cfg(windows)]
            let foreground = activation::is_foreground(window);
            #[cfg(not(windows))]
            let foreground = visible;
            if toggle && action.is_none() && visible && foreground {
                app.update(|state, tx| {
                    state.close_notes();
                    tx.request_poll();
                });
                return;
            }
            if !visible {
                remember_foreground();
                restore_bounds(window, false);
                app.show();
            }
            #[cfg(windows)]
            activation::bring_to_front(window);
            window.focus();
            app.update(move |state, tx| {
                state.window_visible = true;
                if !visible {
                    state.refresh_notes_list();
                }
                if let Some(action) = action {
                    state.run_note_action(action, tx);
                } else {
                    state.focus_note_editor(tx);
                }
            });
            return;
        }
        remember_foreground();
        let saved = FridayPaths::resolve().load_notes_window_state();
        LIFETIME.with(|l| l.borrow_mut().saved = saved.clone());
        let seq = reg.next_seq();
        let (spec, app) = build(&hub, seq, saved.formatting_bar_expanded);
        reg.notes_seq = seq;
        let window = rune::open_window(spec);
        let wake = app.clone();
        hub.set_waker(FridayWindowKind::Notes, move || {
            if wake.is_visible() {
                wake.wake();
            }
        });
        reg.notes = Some((app.clone(), window));
        reg.notes_visible = true;
        sync_secondary_count(&reg);
        app.update(move |s, tx| {
            s.restore_notes(saved.active_note.as_deref(), tx);
            if let Some(action) = action {
                s.run_note_action(action, tx);
            }
        });
    });
}

pub(super) fn poll_folder_settings(s: &mut FridayUiState) -> bool {
    let folder = s.notes_folder_pending.take();
    let pick = std::mem::take(&mut s.notes_folder_pick_requested);
    if folder.is_none() && !pick {
        return false;
    }
    let handles = UI_WINDOWS.with(|cell| {
        let reg = cell.borrow();
        let (settings, window) = reg.settings.as_ref()?;
        let notes = reg
            .notes
            .as_ref()
            .filter(|(app, _)| app.is_visible())
            .map(|(app, _)| app.clone());
        #[cfg(windows)]
        let owner = activation::raw_hwnd(window).unwrap_or(0);
        #[cfg(not(windows))]
        let owner = {
            let _ = window;
            0
        };
        Some((settings.clone(), notes, owner))
    });
    let Some((settings, notes, owner)) = handles else {
        return false;
    };
    if let Some(folder) = folder {
        change_folder(settings, notes, folder);
    } else {
        let reply = settings.clone();
        if let Err(error) = std::thread::Builder::new()
            .name("friday-notes-picker".into())
            .spawn(
                move || match friday_backend::file_picker::pick_paths(owner, true, false) {
                    Ok(paths) => {
                        if let Some(folder) = paths.into_iter().next() {
                            reply.update(move |s, tx| {
                                s.notes_folder_pending = Some(folder);
                                tx.request_poll();
                            });
                        }
                    }
                    Err(error) => reply.update(move |s, _| s.set_hud(error, true)),
                },
            )
        {
            s.set_hud(error.to_string(), true);
        }
    }
    true
}

fn change_folder(
    settings: AppHandle<FridayUiState>,
    notes: Option<AppHandle<FridayUiState>>,
    folder: String,
) {
    let apply = move |saved: bool| {
        settings.update(move |s, _| {
            if saved {
                s.set_notes_folder(folder);
            } else {
                s.set_hud(
                    "保存できていないため、ノートの置き場所をまだ切り替えていません。",
                    true,
                );
            }
        });
    };
    if let Some(notes) = notes {
        notes.update(move |s, _| apply(s.commit_note()));
    } else {
        apply(true);
    }
}

fn remember_foreground() {
    #[cfg(windows)]
    LIFETIME.with(|l| l.borrow_mut().previous = activation::foreground_hwnd());
}

fn save(s: &FridayUiState, capture_bounds: bool) {
    UI_WINDOWS.with(|cell| {
        let reg = cell.borrow();
        LIFETIME.with(|l| {
            let mut life = l.borrow_mut();
            #[cfg(windows)]
            if capture_bounds
                && let Some((_, window)) = reg.notes.as_ref()
                && let Some(rect) = activation::window_rect(window)
            {
                life.saved.x = Some(rect.x as i32);
                life.saved.y = Some(rect.y as i32);
                life.saved.width = Some(rect.width as i32);
                life.saved.height = Some(rect.height as i32);
            }
            #[cfg(not(windows))]
            let _ = (reg, capture_bounds);
            life.saved.active_note = s.active_note_filename();
            life.saved.formatting_bar_expanded = s.note_toolbar_open;
            if let Err(error) = FridayPaths::resolve().save_notes_window_state(&life.saved) {
                friday_backend::log_warn!("ノートの窓の状態を保存できません: {error}");
            }
        });
    });
}

#[cfg(windows)]
fn restore_bounds(window: &WindowHandle, initial: bool) {
    let Some(cursor_monitor) = activation::monitor_at_cursor() else {
        return;
    };
    let saved = LIFETIME.with(|l| l.borrow().saved.clone());
    if let (Some(x), Some(y), Some(width), Some(height)) =
        (saved.x, saved.y, saved.width, saved.height)
        && width > 0
        && height > 0
        && let Some(monitor) = activation::monitor_overlapping_rect(
            x,
            y,
            width,
            (52.0 * cursor_monitor.scale).round() as i32,
        )
    {
        let area = monitor.work_area;
        let scale = monitor.scale;
        let band = (52.0 * scale).round();
        let left = f64::from(x).max(area.x);
        let right = (f64::from(x) + f64::from(width)).min(area.x + area.width);
        if f64::from(y) >= area.y
            && f64::from(y) + band <= area.y + area.height
            && right - left >= band * 2.0
            && f64::from(width) >= (440.0 * scale).round() / 2.0
            && f64::from(height) >= (180.0 * scale).round() / 2.0
        {
            if initial {
                activation::set_window_bounds(
                    window,
                    x,
                    y,
                    width.max((440.0 * scale).round() as i32),
                    height.max((180.0 * scale).round() as i32),
                );
            }
            return;
        }
    }
    let area = cursor_monitor.work_area;
    let scale = cursor_monitor.scale;
    let dimension = |min: f64, preferred: f64, work: f64| {
        (preferred * scale)
            .round()
            .min((work * 0.9).floor())
            .max((min * scale).round())
    };
    let width = dimension(440.0, f64::from(dim::NOTES_WIDTH), area.width);
    let height = dimension(180.0, f64::from(dim::NOTES_HEIGHT), area.height);
    activation::set_window_bounds(
        window,
        (area.x + (area.width - width) / 2.0).round() as i32,
        (area.y + (area.height - height) / 2.0).round() as i32,
        width as i32,
        height as i32,
    );
}

#[cfg(not(windows))]
fn restore_bounds(_: &WindowHandle, _: bool) {}

fn build(
    hub: &Rc<SharedBackendHub>,
    seq: u64,
    formatting_bar_expanded: bool,
) -> (WindowSpec<FridayUiState>, AppHandle<FridayUiState>) {
    let backend = instance_backend(hub, seq);
    let spec = AppSpec::<FridayUiState> {
        fonts: FRIDAY_FONTS,
        families: FRIDAY_FAMILIES,
        poll: Some(poll),
        on_key: Some(|s, ev, tx| {
            let handled = s.handle_key(ev, tx);
            // `poll` hides Notes once the note is saved, then opens what the chord named.
            if let Some(target) = window_switch_target(ev, s.active_window, FridayWindowKind::Notes)
            {
                LIFETIME.with(|life| life.borrow_mut().switch_to = Some(target));
                tx.request_poll();
            }
            handled
        }),
        ..AppSpec::new(
            "Notes",
            (dim::NOTES_WIDTH, dim::NOTES_HEIGHT),
            FridayUiState::new,
            notes_view,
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
            always_on_top: true,
            min_size: Some((440.0, 180.0)),
            ..Default::default()
        })
        .on_window(|window| {
            crate::ensure_raw_input_registered();
            restore_bounds(window, true);
            #[cfg(windows)]
            activation::refresh_frame(window);
            // A recreated native window starts titled "Notes": let the next poll set the note's
            // title on it again.
            LIFETIME.with(|life| life.borrow_mut().title.clear());
            #[cfg(windows)]
            if let Some(hwnd) = activation::raw_hwnd(window) {
                win32::register_pasteable_own_window(hwnd);
            }
        })
        .on_visibility(|s, visible, _| {
            if !is_registered_instance(FridayWindowKind::Notes, s) {
                // A replaced Notes window closing late: the registry belongs to the newer one.
                if !visible {
                    s.window_visible = false;
                    s.release_idle_caches();
                }
                return;
            }
            let was_visible = UI_WINDOWS.with(|cell| {
                let mut reg = cell.borrow_mut();
                let previous = std::mem::replace(&mut reg.notes_visible, visible);
                sync_secondary_count(&reg);
                previous
            });
            if was_visible && !visible {
                s.window_visible = false;
                s.release_idle_caches();
                trim_after_secondary_hide();
            }
        })
        .on_window_geometry(|s, geometry, _| {
            s.note_window_width =
                (f64::from(geometry.physical_size.0) / geometry.scale_factor) as f32;
            s.note_window_height =
                (f64::from(geometry.physical_size.1) / geometry.scale_factor) as f32;
            true
        })
        .init(move || {
            let mut state = FridayUiState::for_window(backend, FridayWindowKind::Notes);
            state.note_toolbar_open = formatting_bar_expanded;
            state
        })
        .on_close_request(|s, tx| {
            s.close_notes();
            tx.request_poll();
            rune::CloseResponse::Defer
        })
        .on_quit_request(|s, tx| {
            if s.commit_note() {
                rune::QuitResponse::Quit
            } else {
                // NotesWindow.PrepareForExitAsync
                s.set_hud(
                    "ノートを保存できていないため、Friday の終了を中止しました。保存先を確認し、保存が終わってからもう一度終了してください。",
                    true,
                );
                tx.request_poll();
                rune::QuitResponse::Defer
            }
        })
        .on_close(|s, _| {
            s.commit_note_if_open();
            win32::register_pasteable_own_window(0);
            on_secondary_closed(FridayWindowKind::Notes, s);
            LIFETIME.with(|life| life.borrow_mut().switch_to = None);
        })
        .on_quit(|s, _| {
            s.commit_note_if_open();
            save(s, s.window_visible);
        });
    let handle = app.handle();
    (WindowSpec::from_app("notes", app), handle)
}

fn poll(s: &mut FridayUiState, now: f64, tx: &mut Tx) -> bool {
    let changed = s.poll_backend() | s.poll_notes(now, tx);
    if s.window_visible && !s.backend.settings().notes_enabled {
        s.close_notes();
    }
    let hide_requested = s.take_hide_request();
    if s.active_window != FridayWindowKind::Notes || hide_requested {
        s.active_window = FridayWindowKind::Notes;
        // Taken either way: a chord whose save failed must not fire on some later hide.
        let switch_to = LIFETIME.with(|life| life.borrow_mut().switch_to.take());
        if s.commit_note() {
            save(s, true);
            s.window_visible = false;
            UI_WINDOWS.with(|cell| {
                if let Some((app, window)) = cell.borrow().notes.as_ref() {
                    // Going to another Friday window: no detour through the previous app.
                    #[cfg(windows)]
                    if switch_to.is_none() {
                        LIFETIME.with(|life| {
                            activation::restore_notes_foreground(window, life.borrow().previous)
                        });
                    }
                    #[cfg(not(windows))]
                    let _ = window;
                    app.hide();
                }
            });
            if let Some(target) = switch_to {
                open_window_target_on_ui(target);
            }
            return true;
        }
    }
    if LIFETIME.with(|life| life.borrow().saved.formatting_bar_expanded != s.note_toolbar_open) {
        save(s, s.window_visible);
    }
    #[cfg(windows)]
    if s.window_visible {
        UI_WINDOWS.with(|cell| {
            if let Some((_, window)) = cell.borrow().notes.as_ref() {
                LIFETIME.with(|life| {
                    let mut life = life.borrow_mut();
                    let title = s.active_note_display_title();
                    if life.title != title {
                        activation::set_notes_title(window, &title);
                        life.title = title;
                    }
                });
            }
        });
    }
    changed
}
