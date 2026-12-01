use std::cell::Cell;
use std::env;
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use friday_core::bench::{self as trace, Detail};
use friday_ui::FridayUiState;
use rune::{App, AppHandle, FrameOutcome};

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
            if std::io::stdin().read_line(&mut String::new()).is_ok() {
                handle.quit();
            }
        });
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
