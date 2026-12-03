use std::cell::Cell;
use std::env;
use std::io::BufRead;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use friday_core::bench::{self as trace, Detail};
use friday_core::models::{FridayWindowKind, PaletteMode};
use friday_ui::FridayUiState;
use rune::{App, AppHandle, FrameOutcome, Key, KeyEvent, Mods};

static VISIBLE: AtomicBool = AtomicBool::new(false);

pub fn visibility(visible: bool, source: &'static str) {
    if VISIBLE.swap(visible, Ordering::Relaxed) != visible {
        let event = if visible {
            "window_visible"
        } else {
            "window_hidden"
        };
        trace::record(event, Detail::Visibility { source });
    }
}

pub fn start() {
    let origin = Instant::now();
    let origin_us = performance_counter_us();
    if let Some(path) = env::var_os("FRIDAY_BENCH_LOG").filter(|path| !path.is_empty()) {
        trace::start(path.into(), origin, origin_us);
    }
}

pub fn force_start_hidden() -> bool {
    env::var("FRIDAY_BENCH_START_HIDDEN").as_deref() == Ok("1")
}

#[cfg(windows)]
#[allow(unsafe_code)]
fn performance_counter_us() -> u64 {
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn QueryPerformanceCounter(value: *mut i64) -> i32;
        fn QueryPerformanceFrequency(value: *mut i64) -> i32;
    }
    let mut counter = 0;
    let mut frequency = 0;
    // SAFETY: Both output pointers reference writable i64 values.
    unsafe {
        assert!(QueryPerformanceCounter(&mut counter) != 0);
        assert!(QueryPerformanceFrequency(&mut frequency) != 0);
    }
    (i128::from(counter) * 1_000_000 / i128::from(frequency)) as u64
}

#[cfg(not(windows))]
fn performance_counter_us() -> u64 {
    0
}

pub fn configure_exit(handle: &AppHandle<FridayUiState>) {
    if let Some(ms) = env::var("FRIDAY_BENCH_EXIT_AFTER_MS")
        .ok()
        .and_then(|value| value.parse::<u64>().ok())
    {
        let handle = handle.clone();
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(ms));
            handle.quit();
        });
    }
    if env::var("FRIDAY_BENCH_EXIT_ON_STDIN").as_deref() == Ok("1") {
        let handle = handle.clone();
        std::thread::spawn(move || {
            let stdin = std::io::stdin();
            for line in stdin.lock().lines().map_while(Result::ok) {
                let cmd = line.trim();
                if cmd.is_empty() || cmd == "quit" {
                    handle.quit();
                    break;
                }
                if cmd == "open-launcher" {
                    let h = handle.clone();
                    handle.update_urgent(move |s, tx| {
                        s.open_window(FridayWindowKind::Palette);
                        s.push_mode(PaletteMode::Launcher);
                        s.window_visible = true;
                        h.open();
                        tx.focus_when_shown("search-input", true);
                    });
                } else if cmd == "open-files" {
                    let h = handle.clone();
                    handle.update_urgent(move |s, tx| {
                        s.open_window(FridayWindowKind::Palette);
                        s.push_mode(PaletteMode::FileSearch);
                        s.window_visible = true;
                        h.open();
                        tx.focus_when_shown("search-input", true);
                    });
                } else if let Some(q) = cmd.strip_prefix("query ") {
                    let q = q.to_owned();
                    handle.update_urgent(move |s, tx| {
                        s.set_query(&q);
                        s.selected = 0;
                        s.popover_open = false;
                        s.refresh_results();
                        friday_ui::keys::reveal_selection(s, tx);
                    });
                } else if cmd == "down" {
                    handle.update_urgent(move |s, tx| {
                        let ev = KeyEvent {
                            key: Key::Down,
                            mods: Mods::default(),
                        };
                        let _ = s.handle_key(&ev, tx);
                    });
                } else if cmd == "up" {
                    handle.update_urgent(move |s, tx| {
                        let ev = KeyEvent {
                            key: Key::Up,
                            mods: Mods::default(),
                        };
                        let _ = s.handle_key(&ev, tx);
                    });
                } else if cmd == "open-settings" {
                    handle.update_urgent(move |_s, _tx| {
                        crate::open_independent_window_on_ui(
                            FridayWindowKind::Settings,
                            None,
                            None,
                        );
                    });
                } else if cmd == "close-settings" {
                    handle.update_urgent(move |_s, _tx| {
                        crate::close_secondary_on_ui(FridayWindowKind::Settings);
                    });
                } else if cmd == "toast" {
                    handle.update_urgent(move |s, _tx| {
                        crate::snippet_toast::show("bench", s.backend.settings());
                    });
                } else if cmd == "rescan" {
                    handle.update_urgent(move |s, _tx| {
                        let _ = s.backend.trigger_index_rescan();
                    });
                } else if let Some(kind) = cmd.strip_prefix("open ").and_then(secondary_kind) {
                    handle.update_urgent(move |_s, _tx| {
                        crate::open_independent_window_on_ui(kind, None, None);
                    });
                } else if let Some(kind) = cmd.strip_prefix("close ").and_then(secondary_kind) {
                    handle.update_urgent(move |_s, _tx| {
                        crate::close_secondary_on_ui(kind);
                    });
                } else if cmd == "hide" {
                    let h = handle.clone();
                    handle.update_urgent(move |s, _tx| {
                        s.close_transients();
                        s.commit_note_if_open();
                        s.release_idle_caches();
                        s.window_visible = false;
                        h.hide();
                    });
                }
            }
        });
    }
}

fn secondary_kind(name: &str) -> Option<FridayWindowKind> {
    match name {
        "settings" => Some(FridayWindowKind::Settings),
        "notes" => Some(FridayWindowKind::Notes),
        "tiles" => Some(FridayWindowKind::TileLauncher),
        "switcher" => Some(FridayWindowKind::WindowSwitcher),
        _ => None,
    }
}

pub fn with_frame_hooks(app: App<FridayUiState>) -> App<FridayUiState> {
    let timing = Rc::new(Cell::new((None, None)));
    let encoded = Rc::clone(&timing);
    let first_frame = Rc::new(Cell::new(true));
    let stage_first_frame = Rc::clone(&first_frame);
    let mut index = 0;
    let mut last = None;
    app.on_frame_stage(move |event| {
        use rune::{FrameStage, StageBoundary};
        if stage_first_frame.get() {
            let name = match (event.stage(), event.boundary()) {
                (FrameStage::Encode, StageBoundary::Begin) => "first_frame_encode_begin",
                (FrameStage::Encode, StageBoundary::End) => "first_frame_encode_end",
                (FrameStage::GlyphAtlas, StageBoundary::Begin) => "first_frame_glyph_atlas_begin",
                (FrameStage::GlyphAtlas, StageBoundary::End) => "first_frame_glyph_atlas_end",
                (FrameStage::Upload, StageBoundary::Begin) => "first_frame_upload_begin",
                (FrameStage::Upload, StageBoundary::End) => "first_frame_upload_end",
                (FrameStage::Submit, StageBoundary::Begin) => "first_frame_submit_begin",
                (FrameStage::Submit, StageBoundary::End) => "first_frame_submit_end",
                _ => return,
            };
            trace::record(name, Detail::None);
        }
    })
    .on_frame_encoded(move |frame| {
        if frame.outcome() == FrameOutcome::Drawn {
            encoded.set((frame.update_ms(), frame.encode_ms()));
        }
    })
    .on_frame_drawn(move |runtime| {
        let state = &runtime.state;
        if state.window_visible {
            visibility(true, "first_draw");
            first_frame.set(false);
        }
        let Some(now) = trace::timestamp_us() else {
            return;
        };
        let (update_ms, encode_ms) = timing.take();
        trace::record_at(
            now,
            "frame_drawn",
            Detail::Frame {
                index,
                interval_us: last.map(|last| now - last),
                update_ms,
                encode_ms,
                visible: state.window_visible,
                generation: state.generation,
            },
        );
        index += 1;
        last = Some(now);
    })
}

pub fn flush() {
    if let Err(err) = trace::flush() {
        eprintln!("Friday bench log: {err}");
    }
}
