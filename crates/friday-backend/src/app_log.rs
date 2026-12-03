//! `friday.log` (C# `AppLog`, audit M23): a light append-only log in the local data folder for
//! troubleshooting. Never fails the caller. Never write secrets (API keys, tokens) here.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

/// C# `AppLog.MaxBytes`: past this the file moves to `friday.log.1`.
const MAX_BYTES: u64 = 1024 * 1024;

static GATE: Mutex<()> = Mutex::new(());
static STOPPED: AtomicBool = AtomicBool::new(false);
/// Only the real app writes: tests and headless runs never touch the user's log.
static ENABLED: AtomicBool = AtomicBool::new(false);

/// Called once by the app at startup.
pub fn enable() {
    ENABLED.store(true, Ordering::Release);
}

/// `%LOCALAPPDATA%\Friday\friday.log` (or under `FRIDAY_DATA_DIR`).
pub fn path() -> PathBuf {
    crate::paths::FridayPaths::resolve()
        .local
        .join("friday.log")
}

pub fn info(message: &str) {
    write("INFO", message);
}

pub fn warn(message: &str) {
    write("WARN", message);
}

pub fn error(message: &str) {
    write("ERROR", message);
}

/// Stops writing: after an uninstall deleted the data, the log must not recreate its folder.
pub fn stop() {
    STOPPED.store(true, Ordering::Release);
}

fn write(level: &str, message: &str) {
    if !ENABLED.load(Ordering::Acquire) || STOPPED.load(Ordering::Acquire) {
        return;
    }
    let line = format!("{} [{level}] {message}\r\n", timestamp());
    let Ok(_gate) = GATE.lock() else {
        return;
    };
    let path = path();
    write_line(&path, &line);
}

fn write_line(path: &std::path::Path, line: &str) {
    if let Some(dir) = path.parent() {
        let _ = fs::create_dir_all(dir);
    }
    if fs::metadata(path).is_ok_and(|m| m.len() > MAX_BYTES) {
        let mut rotated = path.as_os_str().to_owned();
        rotated.push(".1");
        let _ = fs::remove_file(&rotated);
        let _ = fs::rename(path, &rotated);
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = file.write_all(line.as_bytes());
    }
}

/// Local time as `yyyy-MM-dd HH:mm:ss.fff` (C# format).
fn timestamp() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let local_ms = now.as_millis() as i64 + crate::paths::local_utc_offset_secs() * 1000;
    format_local(local_ms)
}

fn format_local(local_ms: i64) -> String {
    let days = local_ms.div_euclid(86_400_000);
    let ms_of_day = local_ms.rem_euclid(86_400_000);
    // Howard Hinnant's civil_from_days.
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02}.{:03}",
        ms_of_day / 3_600_000,
        ms_of_day / 60_000 % 60,
        ms_of_day / 1000 % 60,
        ms_of_day % 1000
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_local_time_like_csharp() {
        // 2026-12-03 09:05:07.042
        let ms =
            (friday_core::template::days_from_civil(2026, 12, 3) * 86_400 + 9 * 3600 + 5 * 60 + 7)
                * 1000
                + 42;
        assert_eq!(format_local(ms), "2026-12-03 09:05:07.042");
        assert_eq!(format_local(0), "1970-01-01 00:00:00.000");
    }

    #[test]
    fn rotates_past_one_megabyte() {
        let dir = std::env::temp_dir().join(format!("friday-log-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("friday.log");
        write_line(&path, "first\r\n");
        fs::write(&path, vec![b'x'; (MAX_BYTES + 1) as usize]).unwrap();
        write_line(&path, "after\r\n");
        assert_eq!(fs::read_to_string(&path).unwrap(), "after\r\n");
        assert_eq!(
            fs::metadata(dir.join("friday.log.1")).unwrap().len(),
            MAX_BYTES + 1
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
