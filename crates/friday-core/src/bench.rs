use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};
use std::time::Instant;

use serde::Serialize;

#[derive(Serialize)]
#[serde(untagged)]
pub enum Detail {
    None,
    Visibility {
        source: &'static str,
    },
    Success {
        ok: bool,
    },
    Count {
        items: usize,
    },
    Index {
        items: usize,
        snapshot_items: usize,
    },
    Trim {
        reason: &'static str,
        return_code: Option<i32>,
    },
    Input {
        generation: u64,
        query_length: usize,
    },
    Search {
        generation: u64,
        hits: usize,
    },
    Generation {
        generation: u64,
    },
    Frame {
        index: u64,
        interval_us: Option<u64>,
        update_ms: Option<f64>,
        encode_ms: Option<f64>,
        visible: bool,
        generation: u64,
    },
}

#[derive(Serialize)]
struct Event {
    ts_us: u64,
    pid: u32,
    event: &'static str,
    detail: Detail,
}

struct Recorder {
    path: PathBuf,
    origin: Instant,
    origin_us: u64,
    pid: u32,
    events: Mutex<Vec<Event>>,
}

static RECORDER: OnceLock<Recorder> = OnceLock::new();

pub fn start(path: PathBuf, origin: Instant, origin_us: u64) {
    let _ = RECORDER.set(Recorder {
        path,
        origin,
        origin_us,
        pid: std::process::id(),
        events: Mutex::new(Vec::with_capacity(16_384)),
    });
    record("process_start", Detail::None);
}

pub fn timestamp_us() -> Option<u64> {
    let recorder = RECORDER.get()?;
    Some(recorder.origin_us + recorder.origin.elapsed().as_micros() as u64)
}

pub fn record(event: &'static str, detail: Detail) {
    if let Some(ts_us) = timestamp_us() {
        record_at(ts_us, event, detail);
    }
}

pub fn record_at(ts_us: u64, event: &'static str, detail: Detail) {
    if let Some(recorder) = RECORDER.get() {
        recorder.events.lock().unwrap().push(Event {
            ts_us,
            pid: recorder.pid,
            event,
            detail,
        });
    }
}

/// Writes the buffered events in timestamp order after the application has finished.
pub fn flush() -> io::Result<()> {
    if let Some(recorder) = RECORDER.get() {
        let mut events = recorder.events.lock().unwrap();
        events.sort_by_key(|event| event.ts_us);
        let mut out = BufWriter::new(File::create(&recorder.path)?);
        for event in events.iter() {
            serde_json::to_writer(&mut out, event)?;
            out.write_all(b"\n")?;
        }
        out.flush()?;
    }
    Ok(())
}
