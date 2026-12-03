//! Data directory resolution, atomic file writes, and display path helpers.
//!
//! Honors `FRIDAY_DATA_DIR` when set (used by unit/integration tests so real user data
//! under `%APPDATA%\Friday` and `%LOCALAPPDATA%\Friday` is never touched during tests).

use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// Resolved roaming (`%APPDATA%\Friday`) and local (`%LOCALAPPDATA%\Friday`) data directories.
#[derive(Clone, Debug)]
pub struct FridayPaths {
    pub roaming: PathBuf,
    pub local: PathBuf,
    pub home: Option<PathBuf>,
}

impl FridayPaths {
    /// Resolves Friday's standard data directories (or `FRIDAY_DATA_DIR` override for isolated runs).
    pub fn resolve() -> Self {
        let home = env::var_os("USERPROFILE")
            .or_else(|| env::var_os("HOME"))
            .map(PathBuf::from);
        if let Some(override_root) = env::var_os("FRIDAY_DATA_DIR") {
            let root = PathBuf::from(override_root);
            return Self {
                roaming: root.join("roaming"),
                local: root.join("local"),
                home,
            };
        }
        let roaming = env::var_os("APPDATA")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join("AppData").join("Roaming")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Friday");
        let local = env::var_os("LOCALAPPDATA")
            .map(PathBuf::from)
            .or_else(|| home.as_ref().map(|h| h.join("AppData").join("Local")))
            .unwrap_or_else(|| PathBuf::from("."))
            .join("Friday");
        Self {
            roaming,
            local,
            home,
        }
    }

    /// Creates an isolated path set rooted at `root` (for tests).
    pub fn from_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        Self {
            roaming: root.join("roaming"),
            local: root.join("local"),
            home: Some(root),
        }
    }

    pub fn settings_json(&self) -> PathBuf {
        self.roaming.join("settings.json")
    }

    pub fn tiles_json(&self) -> PathBuf {
        self.roaming.join("tiles.json")
    }

    pub fn palette_positions_path(&self) -> PathBuf {
        self.local.join("palette-positions.json")
    }

    pub fn load_notes_window_state(&self) -> friday_core::notes::NotesWindowState {
        fs::read(self.local.join("notes-window.json"))
            .ok()
            .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            .unwrap_or_default()
    }

    pub fn save_notes_window_state(
        &self,
        state: &friday_core::notes::NotesWindowState,
    ) -> io::Result<()> {
        write_atomic(
            &self.local.join("notes-window.json"),
            &serde_json::to_vec_pretty(state)?,
        )
    }

    pub fn snippets_json(&self) -> PathBuf {
        self.roaming.join("snippets.json")
    }

    pub fn default_notes_dir(&self) -> PathBuf {
        self.roaming.join("notes")
    }

    pub fn snapshot_bin(&self) -> PathBuf {
        let nested = self.local.join("index").join("snapshot.bin");
        if nested.exists() {
            return nested;
        }
        let flat = self.local.join("snapshot.bin");
        if flat.exists() { flat } else { nested }
    }

    pub fn clipboard_db(&self) -> PathBuf {
        let nested = self.local.join("clipboard").join("clipboard.db");
        if nested.exists() {
            return nested;
        }
        let flat = self.local.join("clipboard.db");
        if flat.exists() { flat } else { nested }
    }

    pub fn usage_json(&self) -> PathBuf {
        self.local.join("usage.json")
    }

    pub fn learning_json(&self) -> PathBuf {
        self.local.join("learning.json")
    }

    /// Shortens paths under the user's home directory with `~`.
    pub fn shorten_display(&self, path: &str) -> String {
        if let Some(home) = &self.home {
            let home_str = home.to_string_lossy();
            let home_trimmed = home_str.trim_end_matches(['\\', '/']);
            if let Some(rest) = home_relative(path, home_trimmed) {
                return format!("~{rest}");
            }
        }
        path.to_owned()
    }

    pub fn parent_display(&self, path: &str) -> Option<String> {
        let trimmed = path.trim_end_matches(['\\', '/']);
        let (parent, _) = trimmed.rsplit_once(['\\', '/'])?;
        let unc_root = trimmed.starts_with("\\\\") && trimmed.matches(['\\', '/']).count() <= 3;
        if parent.is_empty() || unc_root {
            return None;
        }
        if parent.len() == 2 && parent.ends_with(':') {
            return Some(format!("{parent}\\"));
        }
        Some(self.shorten_display(parent))
    }
}

fn ordinal_eq_ignore_case_char(a: char, b: char) -> bool {
    if a == b {
        return true;
    }
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(&b);
    }
    if a.is_ascii() || b.is_ascii() {
        return false;
    }
    let mut au = a.to_uppercase();
    let mut bu = b.to_uppercase();
    match (au.next(), au.next(), bu.next(), bu.next()) {
        (Some(x), None, Some(y), None) => x == y,
        _ => false,
    }
}

fn home_relative<'a>(path: &'a str, home: &str) -> Option<&'a str> {
    if home.is_empty() {
        return None;
    }
    let mut s_chars = path.char_indices();
    for p_ch in home.chars() {
        let (_, s_ch) = s_chars.next()?;
        if !ordinal_eq_ignore_case_char(s_ch, p_ch) {
            return None;
        }
    }
    let boundary = s_chars.next().map_or(path.len(), |(idx, _)| idx);
    let rest = &path[boundary..];
    (rest.is_empty() || rest.starts_with(['\\', '/'])).then_some(rest)
}

/// Writes `bytes` atomically via a sibling temporary file + replace.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> io::Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    let file_name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".to_owned());
    let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
    let tmp = path.with_file_name(format!(
        ".{file_name}.tmp.{}.{stamp}.{sequence}",
        std::process::id()
    ));
    let result = fs::write(&tmp, bytes).and_then(|()| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    result
}

/// Current Unix timestamp in seconds.
pub fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// Formats a byte size cleanly for Japanese UI metadata rows.
pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.1} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

/// Formats a relative timestamp label in Japanese (`たった今` / `5分前` / `3時間前` / `2日前`).
pub fn format_relative_time(unix_secs: i64, now_secs: i64) -> (String, String) {
    let diff = now_secs.saturating_sub(unix_secs).max(0);
    let label = if diff < 60 {
        "たった今".to_owned()
    } else if diff < 3600 {
        format!("{}分前", diff / 60)
    } else if diff < 86_400 {
        format!("{}時間前", diff / 3600)
    } else {
        format!("{}日前", diff / 86_400)
    };
    let group = if diff < 86_400 {
        "今日".to_owned()
    } else if diff < 86_400 * 2 {
        "昨日".to_owned()
    } else if diff < 86_400 * 7 {
        "今週".to_owned()
    } else {
        "以前".to_owned()
    };
    (label, group)
}

/// Clipboard date heading by calendar day (C# `ClipboardRows.BucketOf`): 今日 / 昨日 / 今週 /
/// 今月 / それ以前. `offset_secs` is the local UTC offset; `first_day_sun0` the first day of the
/// week (0 = Sunday).
pub fn clipboard_date_group(
    unix_secs: i64,
    now_secs: i64,
    offset_secs: i64,
    first_day_sun0: u8,
) -> &'static str {
    use friday_core::template::LocalDateTime;
    let day = (unix_secs + offset_secs).div_euclid(86_400);
    let today = (now_secs + offset_secs).div_euclid(86_400);
    if day == today {
        return "今日";
    }
    if day == today - 1 {
        return "昨日";
    }
    let weekday = (today + 4).rem_euclid(7);
    let week_start = today - (weekday - i64::from(first_day_sun0) + 7) % 7;
    if day >= week_start && day <= today {
        return "今週";
    }
    let at = LocalDateTime::from_unix_with_offset(unix_secs, offset_secs);
    let now = LocalDateTime::from_unix_with_offset(now_secs, offset_secs);
    if at.year == now.year && at.month == now.month {
        return "今月";
    }
    "それ以前"
}

/// Seconds the local clock is ahead of UTC now.
pub fn local_utc_offset_secs() -> i64 {
    let local = crate::win32::local_date_time();
    let local_secs = friday_core::template::days_from_civil(local.year, local.month, local.day)
        * 86_400
        + i64::from(local.hour) * 3600
        + i64::from(local.minute) * 60
        + i64::from(local.second);
    // Rounded to the quarter hour: the two clocks are read a moment apart.
    ((local_secs - now_unix()) as f64 / 900.0).round() as i64 * 900
}

#[cfg(test)]
mod date_group_tests {
    use super::clipboard_date_group;

    #[test]
    fn groups_by_calendar_day_week_and_month() {
        // 2026-12-17 (Thursday) 09:00 JST.
        let offset = 9 * 3600;
        let day = 86_400;
        let now = 1_796_256_000 + 14 * day;
        let group = |secs: i64| clipboard_date_group(secs, now, offset, 0);
        assert_eq!(group(now - 60), "今日");
        // 23:00 yesterday is ten hours ago but still yesterday.
        assert_eq!(group(now - 10 * 3600), "昨日");
        assert_eq!(
            group(now - 3 * day),
            "今週",
            "Monday of the week starting Sunday"
        );
        assert_eq!(group(now - 5 * day), "今月", "last Saturday");
        assert_eq!(group(now - 4 * day), "今週", "Sunday starts the week");
        assert_eq!(clipboard_date_group(now - 4 * day, now, offset, 1), "今月");
        assert_eq!(group(now - 20 * day), "それ以前", "November");
    }
}
