//! SQLite-backed Clipboard History store compatible with Old Friday's
//! `%LOCALAPPDATA%\Friday\clipboard\clipboard.db` plus Win32 change notifications.

use std::fs;
use std::path::{Path, PathBuf};

use friday_core::calculator::try_parse_color;
use friday_core::models::{ClipboardEntry, ClipboardTypeFilter, ItemId};
use rusqlite::{Connection, OptionalExtension, params};

use crate::Wake;
use crate::paths::{format_bytes, format_relative_time, now_unix};
use crate::win32;

#[cfg(windows)]
mod listener;

/// Native clipboard history store backed by SQLite (statically bundled via `rusqlite`).
pub struct ClipboardStore {
    db_path: PathBuf,
    conn: Option<Connection>,
    entries: Vec<ClipboardEntry>,
    last_seq: u32,
    #[cfg(windows)]
    listener: Option<listener::Listener>,
}

impl ClipboardStore {
    pub fn open(db_path: PathBuf) -> Self {
        let conn = open_or_create(&db_path).ok();
        let mut store = Self {
            db_path,
            conn,
            entries: Vec::new(),
            last_seq: win32::clipboard_sequence_number(),
            #[cfg(windows)]
            listener: None,
        };
        store.reload_from_db();
        store
    }

    pub fn entries(&self) -> &[ClipboardEntry] {
        &self.entries
    }

    pub fn db_path(&self) -> &Path {
        &self.db_path
    }

    pub(crate) fn observe(&mut self, enabled: bool, wake: Option<&Wake>) {
        #[cfg(windows)]
        if enabled && self.listener.is_none() {
            if let Some(wake) = wake {
                self.last_seq = win32::clipboard_sequence_number();
                match listener::Listener::new(wake.clone()) {
                    Ok(listener) => self.listener = Some(listener),
                    Err(err) => eprintln!("Friday clipboard listener: {err}"),
                }
            }
        } else if !enabled {
            self.listener = None;
        }
        #[cfg(not(windows))]
        let _ = (enabled, wake);
    }

    /// Checks the sequence before opening the clipboard, including after a change notification.
    /// Returns `true` if a new clipboard entry was captured.
    pub fn poll_system_clipboard(&mut self, enabled: bool) -> bool {
        if !enabled {
            return false;
        }
        #[cfg(windows)]
        if let Some(listener) = &self.listener
            && !listener.take_pending()
        {
            return false;
        }
        let seq = win32::clipboard_sequence_number();
        if seq == 0 || seq == self.last_seq {
            return false;
        }
        let Ok(text) = win32::read_clipboard_text() else {
            #[cfg(windows)]
            if let Some(listener) = &self.listener {
                listener.retry();
            }
            return false;
        };
        self.last_seq = seq;
        let Some(text) = text.filter(|text| !text.trim().is_empty()) else {
            return false;
        };
        self.record_text(text, "Windows".to_owned());
        true
    }

    /// Copies `text` to the Windows clipboard without duplicating it on the next poll.
    pub fn write_to_system_clipboard(&mut self, text: &str) -> Result<(), String> {
        self.last_seq = win32::write_clipboard_text(text)?;
        Ok(())
    }

    /// Inserts or promotes a clipboard text item into SQLite and in-memory cache.
    pub fn record_text(&mut self, text: String, source_app: String) {
        let now = now_unix() as f64;
        let id = format!(
            "clip-{}-{}",
            now as i64,
            simple_hash(text.as_bytes()) & 0xFFFF_FFFF
        );

        if let Some(conn) = &self.conn {
            // Deduplicate if the exact latest item already matches.
            let existing: Option<String> = conn
                .query_row(
                    "SELECT id FROM items WHERE text = ?1 AND lower(kind) IN ('text', 'link', 'color') \
                     ORDER BY created_at DESC LIMIT 1",
                    params![&text],
                    |row| row.get(0),
                )
                .optional()
                .ok()
                .flatten();
            if let Some(old_id) = existing {
                let _ = conn.execute(
                    "UPDATE items SET created_at = ?1, source_app = ?2 WHERE id = ?3",
                    params![now, &source_app, &old_id],
                );
            } else {
                let _ = conn.execute(
                    "INSERT INTO items(id, kind, text, image_path, created_at, source_app, pinned_at) \
                     VALUES(?1, 'text', ?2, NULL, ?3, ?4, NULL)",
                    params![&id, &text, now, &source_app],
                );
            }
        }
        self.reload_from_db();
    }

    /// Toggles pin state in SQLite and returns the new pinned status.
    pub fn toggle_pin(&mut self, id: &ItemId) -> bool {
        let Some(entry) = self.entries.iter_mut().find(|e| &e.id == id) else {
            return false;
        };
        entry.pinned = !entry.pinned;
        let pinned = entry.pinned;
        if let Some(conn) = &self.conn {
            let pinned_val: Option<f64> = pinned.then_some(now_unix() as f64);
            let _ = conn.execute(
                "UPDATE items SET pinned_at = ?1 WHERE id = ?2",
                params![pinned_val, &id.0],
            );
        }
        self.reload_from_db();
        pinned
    }

    /// Removes one clipboard item by id.
    pub fn delete_item(&mut self, id: &ItemId) -> bool {
        if let Some(conn) = &self.conn {
            let _ = conn.execute("DELETE FROM items WHERE id = ?1", params![&id.0]);
        }
        let before = self.entries.len();
        self.entries.retain(|e| &e.id != id);
        self.entries.len() != before
    }

    /// Removes all non-pinned clipboard items from SQLite and returns the number removed.
    pub fn clear_unpinned(&mut self) -> usize {
        if let Some(conn) = &self.conn {
            let _ = conn.execute("DELETE FROM items WHERE pinned_at IS NULL", []);
        }
        let before = self.entries.len();
        self.entries.retain(|e| e.pinned);
        before.saturating_sub(self.entries.len())
    }

    /// Filters clipboard items by query and type filter.
    pub fn search(&self, query: &str, filter: ClipboardTypeFilter) -> Vec<ClipboardEntry> {
        let q = query.trim().to_lowercase();
        let mut out: Vec<ClipboardEntry> = self
            .entries
            .iter()
            .filter(|e| filter == ClipboardTypeFilter::All || e.kind == filter)
            .filter(|e| {
                if q.is_empty() {
                    return true;
                }
                e.title.to_lowercase().contains(&q)
                    || e.full_text.to_lowercase().contains(&q)
                    || e.source_app.to_lowercase().contains(&q)
            })
            .cloned()
            .collect();
        out.sort_by_key(|a| std::cmp::Reverse(a.pinned));
        out
    }

    fn reload_from_db(&mut self) {
        let Some(conn) = &self.conn else {
            return;
        };
        let now = now_unix();
        let Ok(mut stmt) = conn.prepare(
            "SELECT id, kind, COALESCE(text, ''), created_at, COALESCE(source_app, ''), pinned_at \
             FROM items \
             ORDER BY (pinned_at IS NOT NULL) DESC, COALESCE(pinned_at, created_at) DESC, created_at DESC \
             LIMIT 500",
        ) else {
            return;
        };
        let Ok(rows) = stmt.query_map([], |row| {
            let id: String = row.get(0)?;
            let kind_raw: String = row.get(1)?;
            let text: String = row.get(2)?;
            let created_at: f64 = row.get(3)?;
            let source_app: String = row.get(4)?;
            let pinned_at: Option<f64> = row.get(5)?;
            Ok((id, kind_raw, text, created_at, source_app, pinned_at))
        }) else {
            return;
        };

        let mut list = Vec::new();
        for row in rows.flatten() {
            let (id, kind_raw, text, created_at, source_app, pinned_at) = row;
            let (kind, color_rgba) = map_kind(&kind_raw, &text);
            let title = first_nonempty_line(&text, kind);
            let created_unix = created_at.round() as i64;
            let (timestamp_label, date_group) = format_relative_time(created_unix, now);
            let size_label = if kind == ClipboardTypeFilter::Image {
                "画像".to_owned()
            } else {
                let chars = text.chars().count();
                format!("{chars} 文字 ({})", format_bytes(text.len() as u64))
            };
            let file_missing = kind == ClipboardTypeFilter::File
                && !text.trim().is_empty()
                && !Path::new(text.trim()).exists();
            list.push(ClipboardEntry {
                id: ItemId::from(id.as_str()),
                kind,
                title,
                full_text: text,
                source_app: if source_app.is_empty() {
                    "Windows".to_owned()
                } else {
                    source_app
                },
                timestamp_label,
                date_group,
                size_label,
                dimensions: None,
                color_rgba,
                pinned: pinned_at.is_some(),
                file_missing,
            });
        }
        self.entries = list;
    }
}

fn open_or_create(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    let _ = conn.busy_timeout(std::time::Duration::from_millis(250));
    // Ensure schema exists on fresh installations (100% compatible with Old Friday's schema).
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS items(
            id TEXT NOT NULL UNIQUE,
            kind TEXT NOT NULL,
            text TEXT,
            image_path TEXT,
            created_at REAL NOT NULL,
            source_app TEXT,
            pinned_at REAL
        );
        CREATE INDEX IF NOT EXISTS items_created_at ON items(created_at);",
    )?;
    Ok(conn)
}

fn map_kind(raw: &str, text: &str) -> (ClipboardTypeFilter, Option<[u8; 4]>) {
    let lower = raw.to_ascii_lowercase();
    let kind = match lower.as_str() {
        "link" | "url" => ClipboardTypeFilter::Link,
        "image" => ClipboardTypeFilter::Image,
        "color" => ClipboardTypeFilter::Color,
        "file" | "files" => ClipboardTypeFilter::File,
        _ => {
            let t = text.trim();
            if t.starts_with("http://") || t.starts_with("https://") {
                ClipboardTypeFilter::Link
            } else if try_parse_color(t).is_some() {
                ClipboardTypeFilter::Color
            } else {
                ClipboardTypeFilter::Text
            }
        }
    };
    let color_rgba = if kind == ClipboardTypeFilter::Color {
        try_parse_color(text.trim()).map(|c| c.rgba)
    } else {
        None
    };
    (kind, color_rgba)
}

fn first_nonempty_line(text: &str, kind: ClipboardTypeFilter) -> String {
    if kind == ClipboardTypeFilter::Image && text.trim().is_empty() {
        return "クリップボード画像".to_owned();
    }
    let line = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty())
        .unwrap_or("(空)");
    let mut out: String = line.chars().take(120).collect();
    if line.chars().count() > 120 {
        out.push('…');
    }
    out
}

fn simple_hash(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}
