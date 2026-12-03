//! SQLite-backed Clipboard History store compatible with Old Friday's
//! `%LOCALAPPDATA%\Friday\clipboard\clipboard.db` plus Win32 change notifications.

use std::fs;
use std::path::{Path, PathBuf};

use friday_core::calculator::try_parse_color;
use friday_core::models::{ClipboardEntry, ClipboardTypeFilter, IconBitmap, ItemId};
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
    pub fn poll_system_clipboard(
        &mut self,
        enabled: bool,
        exclude_passwords: bool,
        excluded_apps: &[String],
        excluded_titles: &[String],
    ) -> bool {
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
        let Ok(capture) =
            win32::read_clipboard(exclude_passwords, excluded_apps, excluded_titles, true)
        else {
            #[cfg(windows)]
            if let Some(listener) = &self.listener {
                listener.retry();
            }
            return false;
        };
        self.last_seq = seq;
        match capture {
            Some((win32::ClipboardCapture::Text(text), source_app)) => {
                self.record_text(text, source_app);
                true
            }
            Some((win32::ClipboardCapture::Image(bytes), source_app)) => {
                self.record_image(&bytes, &source_app).unwrap_or(false)
            }
            None => false,
        }
    }

    fn record_image(&mut self, bytes: &[u8], source_app: &str) -> rusqlite::Result<bool> {
        let Some(conn) = &mut self.conn else {
            return Ok(false);
        };
        let now = now_unix() as f64;
        let id = format!("clip-image-{:016x}", simple_hash(bytes));
        let png = bytes.starts_with(b"\x89PNG\r\n\x1a\n");
        if !png && !has_items_blob(conn) {
            conn.execute("ALTER TABLE items ADD COLUMN blob BLOB", [])?;
        }
        let tx = conn.transaction()?;
        tx.execute(
            "INSERT INTO items(id, kind, created_at, source_app) VALUES (?1, 'image', ?2, ?3)
             ON CONFLICT(id) DO UPDATE SET created_at = excluded.created_at, source_app = excluded.source_app",
            params![id, now, source_app],
        )?;
        if png {
            tx.execute(
                "INSERT OR REPLACE INTO item_images(item_id, png) VALUES (?1, ?2)",
                params![id, bytes],
            )?;
        } else {
            tx.execute(
                "UPDATE items SET blob = ?2 WHERE id = ?1",
                params![id, bytes],
            )?;
        }
        tx.commit()?;
        self.reload_from_db();
        Ok(true)
    }

    /// Prunes non-pinned entries older than `retention_days` (if > 0).
    /// Drops the oldest unpinned clips beyond `max_items` (C# `ClipboardStore.Prune` with
    /// `EffectiveMaxItems`). Counts first, so the usual case is one indexed count.
    pub fn prune_excess(&mut self, max_items: u32) -> usize {
        let max = friday_core::settings::effective_clipboard_max_items(max_items);
        let deleted = if let Some(conn) = &self.conn {
            let unpinned: i64 = conn
                .query_row(
                    "SELECT COUNT(*) FROM items WHERE pinned_at IS NULL",
                    [],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            if unpinned > i64::from(max) {
                conn.execute(
                    "DELETE FROM items WHERE rowid IN (SELECT rowid FROM items WHERE pinned_at IS NULL
                     ORDER BY created_at DESC, rowid DESC LIMIT -1 OFFSET ?1)",
                    params![max],
                )
                .unwrap_or(0)
            } else {
                0
            }
        } else {
            0
        };
        if deleted > 0 {
            self.reload_from_db();
        }
        deleted
    }

    pub fn prune_expired(&mut self, retention_days: u32) -> usize {
        if retention_days == 0 {
            return 0;
        }
        let cutoff = (now_unix() - i64::from(retention_days) * 86_400) as f64;
        let deleted = if let Some(conn) = &self.conn {
            conn.execute(
                "DELETE FROM items WHERE pinned_at IS NULL AND created_at < ?1",
                params![cutoff],
            )
            .unwrap_or(0)
        } else {
            0
        };
        if deleted > 0 {
            self.reload_from_db();
        }
        deleted
    }

    /// Copies `text` to the Windows clipboard without duplicating it on the next poll.
    pub fn write_to_system_clipboard(&mut self, text: &str) -> Result<(), String> {
        self.last_seq = win32::write_clipboard_text(text)?;
        Ok(())
    }

    /// Copies `text` to the Windows clipboard with privacy markers so expanded snippets
    /// are excluded from Win+V history and Cloud Clipboard (matching Friday `ClipboardAccess`).
    pub fn write_private_to_system_clipboard(&mut self, text: &str) -> Result<(), String> {
        self.last_seq = win32::write_clipboard_text_private(text)?;
        Ok(())
    }

    /// Copies a file/folder path as both `CF_HDROP` and text to the Windows clipboard
    /// without duplicating it on the next clipboard poll.
    pub fn write_file_to_system_clipboard(&mut self, path: &str) -> Result<(), String> {
        self.last_seq = win32::write_clipboard_file(path)?;
        Ok(())
    }

    /// Writes an image clip back as PNG (when stored as PNG) and `CF_DIB` (C#
    /// `ClipboardAccess.WriteImage`), so both modern apps and old ones paste the picture.
    pub fn write_image_to_system_clipboard(&mut self, id: &ItemId) -> Result<(), String> {
        let bytes = image_bytes(&self.db_path, id)
            .ok_or_else(|| "画像を読めないため、コピーできません".to_owned())?;
        let bitmap = crate::icons::decode_image_bytes_full(&bytes)
            .ok_or_else(|| "画像を読めないため、コピーできません".to_owned())?;
        let png = bytes
            .starts_with(b"\x89PNG\r\n\x1a\n")
            .then_some(bytes.as_slice());
        self.last_seq =
            win32::write_clipboard_image(png, bitmap.width, bitmap.height, &bitmap.rgba)?;
        Ok(())
    }

    pub(crate) fn last_write_sequence(&self) -> u32 {
        self.last_seq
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
        CREATE INDEX IF NOT EXISTS items_created_at ON items(created_at);
        CREATE TABLE IF NOT EXISTS item_images(item_id TEXT NOT NULL UNIQUE, png BLOB NOT NULL);
        CREATE TRIGGER IF NOT EXISTS items_image_ad AFTER DELETE ON items BEGIN
            DELETE FROM item_images WHERE item_id = old.id;
        END;",
    )?;
    Ok(conn)
}

fn has_items_blob(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('items') WHERE name = 'blob')",
        [],
        |row| row.get(0),
    )
    .unwrap_or(false)
}

/// Stored bytes of an image clip (PNG, or BMP from old rows), else its legacy image file.
pub(crate) fn image_bytes(db: &Path, id: &ItemId) -> Option<Vec<u8>> {
    let conn = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok()?;
    let limit = win32::MAX_CLIPBOARD_IMAGE_BYTES as u64;
    let blob = |sql: &str| {
        conn.query_row(sql, params![id.0, limit], |row| row.get::<_, Vec<u8>>(0))
            .ok()
    };
    if let Some(bytes) =
        blob("SELECT png FROM item_images WHERE item_id = ?1 AND length(png) <= ?2")
            .or_else(|| blob("SELECT blob FROM items WHERE id = ?1 AND length(blob) <= ?2"))
    {
        return Some(bytes);
    }
    let path: String = conn
        .query_row(
            "SELECT image_path FROM items WHERE id = ?1",
            [&id.0],
            |row| row.get::<_, Option<String>>(0),
        )
        .ok()
        .flatten()
        .filter(|path| !path.is_empty())?;
    let path = Path::new(&path);
    let path = if path.is_absolute() {
        path.to_owned()
    } else {
        db.parent()?.join(path)
    };
    std::fs::read(path)
        .ok()
        .filter(|bytes| bytes.len() <= win32::MAX_CLIPBOARD_IMAGE_BYTES)
}

pub(crate) fn preview_image(db: &Path, id: &ItemId, fallback_path: &str) -> Option<IconBitmap> {
    let conn = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).ok();
    if let Some(conn) = &conn {
        let limit = win32::MAX_CLIPBOARD_IMAGE_BYTES as u64;
        let blob = |sql: &str| {
            conn.query_row(sql, params![id.0, limit], |row| row.get::<_, Vec<u8>>(0))
                .ok()
        };
        let bytes = blob("SELECT png FROM item_images WHERE item_id = ?1 AND length(png) <= ?2")
            .or_else(|| blob("SELECT blob FROM items WHERE id = ?1 AND length(blob) <= ?2"));
        if let Some(bitmap) = bytes.as_deref().and_then(crate::icons::decode_image_bytes) {
            return Some(bitmap);
        }
        let path: Option<String> = conn
            .query_row(
                "SELECT image_path FROM items WHERE id = ?1",
                [&id.0],
                |row| row.get(0),
            )
            .ok()
            .flatten();
        if let Some(path) = path.filter(|path| !path.is_empty()) {
            let path = Path::new(&path);
            let path = if path.is_absolute() {
                path.to_owned()
            } else {
                db.parent()?.join(path)
            };
            if let Some(bitmap) = crate::icons::decode_image_file(&path.to_string_lossy()) {
                return Some(bitmap);
            }
        }
    }
    (!fallback_path.trim().is_empty())
        .then(|| crate::icons::decode_image_file(fallback_path.trim()))
        .flatten()
}

/// How far `{clipboard offset=N}` reaches back (C# `SnippetHistoryDepth`).
const SNIPPET_HISTORY_DEPTH: u32 = 50;

/// Texts for `{clipboard}` / `{clipboard offset=N}` (C# `CaptureSnippetContextAsync`): offset 0
/// is what is on the Windows clipboard now; then, when history is on, recent text clips newest
/// first (pinned ones are not moved ahead), skipping one equal to the text before it.
pub(crate) fn snippet_clipboard_texts(db: &Path, history_enabled: bool) -> Vec<String> {
    let mut texts: Vec<String> = win32::read_clipboard_text(false, &[], &[])
        .ok()
        .flatten()
        .map(|(text, _)| text)
        .into_iter()
        .collect();
    if history_enabled {
        for text in recent_texts(db) {
            if texts.last() != Some(&text) {
                texts.push(text);
            }
        }
    }
    texts
}

/// C# `ClipboardStore.RecentTexts`: text clips by insertion order, newest first.
fn recent_texts(db: &Path) -> Vec<String> {
    let Ok(conn) = Connection::open_with_flags(db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
    else {
        return Vec::new();
    };
    let Ok(mut statement) = conn.prepare(
        "SELECT text FROM items WHERE kind = 'text' AND text IS NOT NULL ORDER BY rowid DESC LIMIT ?1",
    ) else {
        return Vec::new();
    };
    statement
        .query_map([SNIPPET_HISTORY_DEPTH], |row| row.get(0))
        .map_or_else(|_| Vec::new(), |rows| rows.flatten().collect())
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

#[cfg(all(windows, test))]
mod tests {
    use super::*;

    #[test]
    fn previews_stored_blob_and_legacy_file_path() {
        let root = crate::tests::temp_root("clipboard-images");
        let db = root.join("clipboard.db");
        let mut store = ClipboardStore::open(db.clone());
        let bmp = crate::icons::test_bmp(2, 1);
        assert!(store.record_image(&bmp, "test").unwrap());
        let id = &store.entries()[0].id;
        let bitmap = preview_image(&db, id, "").unwrap();
        assert_eq!((bitmap.width, bitmap.height), (2, 1));
        assert_eq!(&bitmap.rgba[..4], &[219, 110, 15, 255]);
        fs::write(root.join("legacy.bmp"), bmp).unwrap();
        store.conn.as_ref().unwrap().execute(
            "INSERT INTO items(id, kind, image_path, created_at) VALUES ('legacy', 'image', 'legacy.bmp', 0)",
            [],
        ).unwrap();
        assert!(preview_image(&db, &ItemId::from("legacy"), "").is_some());
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn prunes_oldest_unpinned_clips_beyond_the_limit() {
        let root = crate::tests::temp_root("clipboard-max-items");
        let db = root.join("clipboard.db");
        let mut store = ClipboardStore::open(db.clone());
        store.record_text("pinned".into(), "test".into());
        let pinned = store.entries()[0].id.clone();
        assert!(store.toggle_pin(&pinned));
        for i in 0..105 {
            store.record_text(format!("clip {i}"), "test".into());
        }
        assert_eq!(store.prune_excess(50), 5, "limit clamps to 100");
        assert_eq!(store.prune_excess(100), 0);
        let texts: Vec<&str> = store
            .entries()
            .iter()
            .map(|c| c.full_text.as_str())
            .collect();
        assert!(texts.contains(&"pinned"));
        assert!(texts.contains(&"clip 104") && !texts.contains(&"clip 4"));
        assert!(texts.contains(&"clip 5"));
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn snippet_history_is_newest_text_first_without_pins_ahead() {
        let root = crate::tests::temp_root("clipboard-snippet-history");
        let db = root.join("clipboard.db");
        let mut store = ClipboardStore::open(db.clone());
        store.record_text("old pinned".into(), "test".into());
        let pinned = store.entries()[0].id.clone();
        assert!(store.toggle_pin(&pinned));
        store.record_text("middle".into(), "test".into());
        store
            .record_image(&crate::icons::test_bmp(1, 1), "test")
            .unwrap();
        store.record_text("newest".into(), "test".into());
        assert_eq!(recent_texts(&db), ["newest", "middle", "old pinned"]);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }
}
