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
    search_text: Vec<[Option<String>; 3]>,
    /// Items older than the loaded [`LOADED_ITEMS`] that the last search found in the database.
    /// Kept so the found rows can be previewed, pasted, pinned, or deleted.
    older: std::sync::Mutex<Vec<ClipboardEntry>>,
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
            search_text: Vec::new(),
            older: std::sync::Mutex::new(Vec::new()),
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

    /// The item `id`, loaded or found by the last search in the older history.
    pub fn entry(&self, id: &ItemId) -> Option<ClipboardEntry> {
        self.entries
            .iter()
            .find(|e| &e.id == id)
            .cloned()
            .or_else(|| {
                self.older
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .iter()
                    .find(|e| &e.id == id)
                    .cloned()
            })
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
                    Err(err) => crate::log_warn!("Friday clipboard listener: {err}"),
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
            Some((win32::ClipboardCapture::Files(paths), source_app)) => {
                self.record_files(&paths, &source_app);
                true
            }
            None => false,
        }
    }

    fn record_image(&mut self, bytes: &[u8], source_app: &str) -> rusqlite::Result<bool> {
        let Some(conn) = &mut self.conn else {
            return Ok(false);
        };
        let now = next_stamp(conn);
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

    /// Moves a used item to the top of the history (C# `ClipboardStore.Promote`). Pinned items
    /// keep their place.
    pub fn promote(&mut self, id: &ItemId) {
        let Some(conn) = &self.conn else {
            return;
        };
        let now = next_stamp(conn);
        let changed = conn
            .execute(
                "UPDATE items SET created_at = ?1 WHERE id = ?2 AND pinned_at IS NULL",
                params![now, &id.0],
            )
            .unwrap_or(0);
        if changed > 0 {
            self.older
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|e| &e.id != id);
            self.reload_from_db();
        }
    }

    /// Copies text Friday made (a path, a result, an answer) and, with the history on, keeps it
    /// there: the monitor skips Friday's own writes (C# `RecordOwnCopy`).
    pub fn write_own_copy(&mut self, text: &str, record: bool) -> Result<(), String> {
        self.write_to_system_clipboard(text)?;
        if record && !text.trim().is_empty() {
            self.record_text(text.to_owned(), OWN_SOURCE.to_owned());
        }
        Ok(())
    }

    /// [`Self::write_own_copy`] for a file or folder (C# `RecordOwnFileCopy`).
    pub fn write_own_file_copy(&mut self, path: &str, record: bool) -> Result<(), String> {
        self.write_file_to_system_clipboard(path)?;
        if record {
            self.record_files(&[path.to_owned()], OWN_SOURCE);
        }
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
        let now = self.conn.as_ref().map_or(now_unix() as f64, next_stamp);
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

    /// Adds copied files, one item per path (C# `ClipboardStore.AddFiles`). A path already in the
    /// history moves to the top instead of being added again.
    pub(crate) fn record_files(&mut self, paths: &[String], source_app: &str) {
        let Some(conn) = &mut self.conn else {
            return;
        };
        let now = next_stamp(conn);
        let Ok(tx) = conn.transaction() else {
            return;
        };
        // Earlier paths get slightly newer times, so the first copied file lists first.
        for (i, path) in paths.iter().enumerate().rev() {
            let at = now + (paths.len() - i) as f64 * 1e-3;
            let updated = tx
                .execute(
                    "UPDATE items SET created_at = ?1, source_app = ?2 WHERE text = ?3 AND lower(kind) IN ('file', 'files')",
                    params![at, source_app, path],
                )
                .unwrap_or(0);
            if updated == 0 {
                let id = format!(
                    "clip-file-{}-{:08x}",
                    now as i64,
                    simple_hash(path.as_bytes()) & 0xFFFF_FFFF
                );
                let _ = tx.execute(
                    "INSERT INTO items(id, kind, text, created_at, source_app) VALUES(?1, 'file', ?2, ?3, ?4)",
                    params![&id, path, at, source_app],
                );
            }
        }
        let _ = tx.commit();
        self.reload_from_db();
    }

    /// Toggles pin state in SQLite and returns the new pinned status.
    pub fn toggle_pin(&mut self, id: &ItemId) -> bool {
        self.try_toggle_pin(id).unwrap_or(false)
    }

    pub(crate) fn try_toggle_pin(&mut self, id: &ItemId) -> Result<bool, String> {
        let tx = self
            .connection()?
            .unchecked_transaction()
            .map_err(history_write_error)?;
        let updated = tx.execute(
            "UPDATE items SET pinned_at = CASE WHEN pinned_at IS NULL THEN ?1 END WHERE id = ?2",
            params![now_unix() as f64, &id.0],
        ).map_err(history_write_error)?;
        if updated == 0 {
            return Err("ピン留め対象が見つかりません".to_owned());
        }
        let pinned = tx
            .query_row(
                "SELECT pinned_at IS NOT NULL FROM items WHERE id = ?1",
                [&id.0],
                |row| row.get(0),
            )
            .map_err(history_write_error)?;
        let entries = Self::load_entries(&tx).map_err(history_write_error)?;
        tx.commit().map_err(history_write_error)?;
        self.older
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| &e.id != id);
        self.replace_entries(entries);
        Ok(pinned)
    }

    /// Removes one clipboard item by id.
    pub fn delete_item(&mut self, id: &ItemId) -> bool {
        self.try_delete_item(id).is_ok()
    }

    pub(crate) fn try_delete_item(&mut self, id: &ItemId) -> Result<(), String> {
        let removed = self
            .connection()?
            .execute("DELETE FROM items WHERE id = ?1", params![&id.0])
            .map_err(history_write_error)?;
        if removed == 0 {
            return Err("削除対象が見つかりません".to_owned());
        }
        if let Some(position) = self.entries.iter().position(|e| &e.id == id) {
            self.entries.remove(position);
            self.search_text.remove(position);
            self.reload_from_db();
        }
        self.older
            .get_mut()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|e| &e.id != id);
        Ok(())
    }

    /// Removes all non-pinned clipboard items from SQLite and returns the number removed.
    pub fn clear_unpinned(&mut self) -> usize {
        self.try_clear_unpinned().unwrap_or(0)
    }

    pub(crate) fn try_clear_unpinned(&mut self) -> Result<usize, String> {
        let removed = self
            .connection()?
            .execute("DELETE FROM items WHERE pinned_at IS NULL", [])
            .map_err(history_write_error)?;
        if removed > 0 {
            let pins = self.entries.partition_point(|entry| entry.pinned);
            self.entries.truncate(pins);
            self.search_text.truncate(pins);
            self.older
                .get_mut()
                .unwrap_or_else(|e| e.into_inner())
                .retain(|e| e.pinned);
        }
        Ok(removed)
    }

    fn connection(&self) -> Result<&Connection, String> {
        self.conn
            .as_ref()
            .ok_or_else(|| "クリップボード履歴のデータベースを開けません".to_owned())
    }

    pub fn release_idle_caches(&mut self) {
        let older = self.older.get_mut().unwrap_or_else(|e| e.into_inner());
        older.clear();
        older.shrink_to_fit();
        if let Some(conn) = &self.conn {
            let _ = conn.execute_batch("PRAGMA shrink_memory;");
        }
    }

    /// Filters clipboard items by query and type filter.
    pub fn search(&self, query: &str, filter: ClipboardTypeFilter) -> Vec<ClipboardEntry> {
        let q = query.trim().to_lowercase();
        let mut out: Vec<ClipboardEntry> = self
            .entries
            .iter()
            .zip(&self.search_text)
            .filter(|(e, text)| {
                (filter == ClipboardTypeFilter::All || e.kind == filter)
                    && (q.is_empty()
                        || text
                            .iter()
                            .zip([&e.title, &e.full_text, &e.source_app])
                            .any(|(lowercase, original)| {
                                lowercase.as_deref().unwrap_or(original).contains(&q)
                            }))
            })
            .map(|(entry, _)| entry.clone())
            .collect();
        // C# searches the whole database. Older matches follow the cached ones.
        if !q.is_empty() && out.len() < SEARCH_LIMIT {
            let older = self.search_older(&q, filter, SEARCH_LIMIT - out.len());
            out.extend(older.iter().cloned());
            *self.older.lock().unwrap_or_else(|e| e.into_inner()) = older;
        }
        out.sort_by_key(|a| std::cmp::Reverse(a.pinned));
        out
    }

    /// Items past the loaded ones whose text or source app contains `q` (lowercase), newest first.
    fn search_older(
        &self,
        q: &str,
        filter: ClipboardTypeFilter,
        limit: usize,
    ) -> Vec<ClipboardEntry> {
        let Some(conn) = &self.conn else {
            return Vec::new();
        };
        let pattern = format!(
            "%{}%",
            q.replace('\\', r"\\")
                .replace('%', r"\%")
                .replace('_', r"\_")
        );
        let Ok(mut stmt) = conn.prepare(
            r"SELECT id, kind, COALESCE(text, ''), created_at, COALESCE(source_app, ''), pinned_at
              FROM items
              WHERE pinned_at IS NULL
                AND (lower(COALESCE(text, '')) LIKE ?1 ESCAPE '\'
                     OR lower(COALESCE(source_app, '')) LIKE ?1 ESCAPE '\')
              ORDER BY created_at DESC",
        ) else {
            return Vec::new();
        };
        let loaded: std::collections::HashSet<&str> = self
            .entries
            .iter()
            .filter(|e| !e.pinned)
            .map(|e| e.id.0.as_str())
            .collect();
        let now = clock();
        let Ok(rows) = stmt.query_map(params![pattern], read_row) else {
            return Vec::new();
        };
        rows.flatten()
            .filter(|row| !loaded.contains(row.0.as_str()))
            .map(|row| entry_from_row(row, now))
            .filter(|e| filter == ClipboardTypeFilter::All || e.kind == filter)
            .take(limit)
            .collect()
    }

    fn reload_from_db(&mut self) {
        if let Some(conn) = &self.conn
            && let Ok(entries) = Self::load_entries(conn)
        {
            self.replace_entries(entries);
        }
    }

    fn load_entries(conn: &Connection) -> rusqlite::Result<Vec<ClipboardEntry>> {
        let mut stmt = conn.prepare(
            "SELECT id, kind, COALESCE(text, ''), created_at, COALESCE(source_app, ''), pinned_at
             FROM items WHERE pinned_at IS NOT NULL
             UNION ALL
             SELECT * FROM (
                 SELECT id, kind, COALESCE(text, ''), created_at, COALESCE(source_app, ''), pinned_at
                 FROM items WHERE pinned_at IS NULL ORDER BY created_at DESC, rowid DESC LIMIT ?1
             )",
        )?;
        let mut rows = collect_readable_rows(stmt.query_map([LOADED_ITEMS], read_row)?)?;
        rows.sort_by(|a, b| {
            b.5.is_some()
                .cmp(&a.5.is_some())
                .then_with(|| b.5.unwrap_or(b.3).total_cmp(&a.5.unwrap_or(a.3)))
                .then_with(|| b.3.total_cmp(&a.3))
        });
        let now = clock();
        Ok(rows
            .into_iter()
            .map(|row| entry_from_row(row, now))
            .collect())
    }

    fn replace_entries(&mut self, entries: Vec<ClipboardEntry>) {
        self.search_text = entries
            .iter()
            .map(|entry| {
                [
                    lowercase_for_search(&entry.title),
                    lowercase_for_search(&entry.full_text),
                    lowercase_for_search(&entry.source_app),
                ]
            })
            .collect();
        self.entries = entries;
    }
}

fn lowercase_for_search(text: &str) -> Option<String> {
    if text.is_ascii() && !text.bytes().any(|byte| byte.is_ascii_uppercase()) {
        return None;
    }
    let lower = text.to_lowercase();
    (lower != text).then_some(lower)
}

fn history_write_error(error: rusqlite::Error) -> String {
    format!("クリップボード履歴を更新できません: {error}")
}

/// A `created_at` above every item, also one stored earlier within the same second, so the
/// newest copy (or the item just used) lists first.
fn next_stamp(conn: &Connection) -> f64 {
    let latest: f64 = conn
        .query_row(
            "SELECT COALESCE(MAX(created_at), 0) FROM items",
            [],
            |row| row.get(0),
        )
        .unwrap_or(0.0);
    (now_unix() as f64).max(latest + 1e-3)
}

/// Source app shown for what Friday itself copied.
const OWN_SOURCE: &str = "Friday";

/// Items kept in memory, newest (and pinned) first.
const LOADED_ITEMS: usize = 500;
/// Most rows one search lists (C# `ClipboardStore.SearchLimit`).
const SEARCH_LIMIT: usize = 200;

/// `id, kind, text, created_at, source_app, pinned_at` of one `items` row.
type ItemRow = (String, String, String, f64, String, Option<f64>);

fn read_row(row: &rusqlite::Row<'_>) -> rusqlite::Result<ItemRow> {
    Ok((
        row.get(0)?,
        row.get(1)?,
        row.get(2)?,
        row.get(3)?,
        row.get(4)?,
        row.get(5)?,
    ))
}

/// Whether `error` comes from decoding one row's values (a text in a `REAL` column, a `NULL`
/// timestamp, invalid UTF-8) rather than from the database itself (lock, I/O, corruption).
fn is_malformed_row(error: &rusqlite::Error) -> bool {
    matches!(
        error,
        rusqlite::Error::InvalidColumnType(..)
            | rusqlite::Error::FromSqlConversionFailure(..)
            | rusqlite::Error::IntegralValueOutOfRange(..)
            | rusqlite::Error::Utf8Error(..)
            | rusqlite::Error::InvalidColumnIndex(..)
            | rusqlite::Error::InvalidColumnName(..)
    )
}

/// Collects decoded rows. A row that cannot be decoded is logged and skipped so one bad record
/// does not hide the whole history; database-level errors still fail the load.
fn collect_readable_rows(
    rows: impl Iterator<Item = rusqlite::Result<ItemRow>>,
) -> rusqlite::Result<Vec<ItemRow>> {
    let mut out = Vec::new();
    for row in rows {
        match row {
            Ok(row) => out.push(row),
            Err(error) if is_malformed_row(&error) => {
                crate::log_warn!("clipboard: skipped a malformed history row: {error}");
            }
            Err(error) => return Err(error),
        }
    }
    Ok(out)
}

/// `(now, local UTC offset, first day of the week with 0 = Sunday)` for the date headings.
type Clock = (i64, i64, u8);

fn clock() -> Clock {
    (
        now_unix(),
        crate::paths::local_utc_offset_secs(),
        win32::first_day_of_week_sun0(),
    )
}

fn entry_from_row(row: ItemRow, (now, offset, first_day): Clock) -> ClipboardEntry {
    {
        let (id, kind_raw, text, created_at, source_app, pinned_at) = row;
        let (kind, color_rgba) = map_kind(&kind_raw, &text);
        let title = first_nonempty_line(&text, kind);
        let created_unix = created_at.round() as i64;
        let timestamp_label = format_relative_time(created_unix, now).0;
        let date_group =
            crate::paths::clipboard_date_group(created_unix, now, offset, first_day).to_owned();
        let size_label = if kind == ClipboardTypeFilter::Image {
            "画像".to_owned()
        } else {
            let chars = text.chars().count();
            format!("{chars} 文字 ({})", format_bytes(text.len() as u64))
        };
        let file_missing = kind == ClipboardTypeFilter::File
            && !text.trim().is_empty()
            && !Path::new(text.trim()).exists();
        ClipboardEntry {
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
            created_unix: Some(created_unix),
            date_group,
            size_label,
            dimensions: None,
            color_rgba,
            pinned: pinned_at.is_some(),
            file_missing,
        }
    }
}

fn open_or_create(path: &Path) -> rusqlite::Result<Connection> {
    if let Some(parent) = path.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let conn = Connection::open(path)?;
    conn.busy_timeout(std::time::Duration::from_millis(250))?;
    conn.execute_batch(
        "PRAGMA auto_vacuum=INCREMENTAL;
         PRAGMA journal_mode=WAL;
         PRAGMA synchronous=NORMAL;
         PRAGMA cache_size=-512;",
    )?;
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
        _ => classify_text(text),
    };
    let color_rgba = if kind == ClipboardTypeFilter::Color {
        try_parse_color(text.trim()).map(|c| c.rgba)
    } else {
        None
    };
    (kind, color_rgba)
}

/// Longest text still checked for a link, address, or color (C# `TextClassifier.DetectionLimit`).
const DETECTION_LIMIT: usize = 2048;

/// Bare domains ending in one of these are links (C# `CommonTopLevelDomains`): `report.pdf` and
/// `index.html` also look like domains.
const COMMON_TOP_LEVEL_DOMAINS: &[&str] = &[
    "com", "org", "net", "edu", "gov", "io", "co", "ai", "app", "dev", "me", "info", "biz", "xyz",
    "tv", "ly", "gg", "to", "uk", "us", "eu", "de", "fr", "es", "it", "nl", "se", "no", "fi", "dk",
    "ch", "at", "be", "ie", "cz", "ru", "ua", "tr", "cn", "jp", "kr", "hk", "sg", "tw", "au", "nz",
    "ca", "mx", "br", "ar", "za", "in",
];

/// Link, e-mail address, color, or plain text (C# `TextClassifier.Classify`, ADR-0026): long
/// text is prose, then a color, then anything with whitespace is prose, then `scheme://` and
/// `mailto:`, an address, and a bare domain with a common top-level domain.
pub(crate) fn classify_text(text: &str) -> ClipboardTypeFilter {
    if text.encode_utf16().count() > DETECTION_LIMIT {
        return ClipboardTypeFilter::Text;
    }
    let token = text.trim();
    if token.is_empty() {
        return ClipboardTypeFilter::Text;
    }
    if try_parse_color(token).is_some() {
        return ClipboardTypeFilter::Color;
    }
    if token.chars().any(char::is_whitespace) {
        return ClipboardTypeFilter::Text;
    }
    if token
        .get(..7)
        .is_some_and(|head| head.eq_ignore_ascii_case("mailto:"))
    {
        return ClipboardTypeFilter::Email;
    }
    if let Some(separator) = token.find("://")
        && separator > 0
        && token[..separator]
            .chars()
            .all(|c| c.is_ascii_alphabetic() || matches!(c, '+' | '-' | '.'))
    {
        return ClipboardTypeFilter::Link;
    }
    if let [local, domain] = token.split('@').collect::<Vec<_>>()[..]
        && !local.is_empty()
        && top_level_label(domain).is_some()
    {
        return ClipboardTypeFilter::Email;
    }
    let host = token
        .find(['/', '?', '#', ':'])
        .map_or(token, |end| &token[..end]);
    let bare_domain = host
        .get(..4)
        .is_some_and(|head| head.eq_ignore_ascii_case("www."))
        || (!host.chars().any(char::is_uppercase)
            && top_level_label(host).is_some_and(|tld| COMMON_TOP_LEVEL_DOMAINS.contains(&tld)));
    if bare_domain {
        ClipboardTypeFilter::Link
    } else {
        ClipboardTypeFilter::Text
    }
}

/// The last label when every label is a host label (C# `TopLevelLabel`).
fn top_level_label(host: &str) -> Option<&str> {
    let labels: Vec<&str> = host.split('.').collect();
    let host_label =
        |l: &&str| !l.is_empty() && l.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    if labels.len() < 2 || !labels.iter().all(host_label) {
        return None;
    }
    let tld = labels[labels.len() - 1];
    (tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic())).then_some(tld)
}

fn first_nonempty_line(text: &str, kind: ClipboardTypeFilter) -> String {
    if kind == ClipboardTypeFilter::Image && text.trim().is_empty() {
        return "クリップボード画像".to_owned();
    }
    // C# `RowVm`: a file row shows its name (the path is in the preview).
    if kind == ClipboardTypeFilter::File {
        let path = text.trim().trim_end_matches(['\\', '/']);
        if let Some(name) = Path::new(path).file_name() {
            return name.to_string_lossy().into_owned();
        }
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
    fn classifies_links_addresses_and_colors_like_csharp() {
        use ClipboardTypeFilter::{Color, Email, Link, Text};
        for (text, kind) in [
            ("https://example.com/a?b", Link),
            ("HTTPS://EXAMPLE.COM", Link),
            ("vscode://file/c", Link),
            ("example.com", Link),
            ("www.Example.org/x", Link),
            ("docs.example.jp#top", Link),
            ("report.pdf", Text),
            ("Setup.Exe", Text),
            ("index.html", Text),
            ("taro@example.co.jp", Email),
            ("MAILTO:taro@example.com", Email),
            ("a@b@example.com", Text),
            ("@example.com", Text),
            ("#ff8800", Color),
            ("見積 example.com", Text),
            ("", Text),
        ] {
            assert_eq!(classify_text(text), kind, "{text}");
        }
        assert_eq!(classify_text(&"a".repeat(2049)), Text);
    }

    #[test]
    fn search_reaches_items_older_than_the_loaded_ones() {
        let root = crate::tests::temp_root("clipboard-older");
        let mut store = ClipboardStore::open(root.join("clipboard.db"));
        {
            let conn = store.conn.as_mut().unwrap();
            let tx = conn.transaction().unwrap();
            tx.execute(
                "INSERT INTO items(id, kind, text, created_at) VALUES ('old', 'text', '古い見積 100%', 1)",
                [],
            )
            .unwrap();
            for i in 0..LOADED_ITEMS {
                tx.execute(
                    "INSERT INTO items(id, kind, text, created_at) VALUES (?1, 'text', ?2, ?3)",
                    params![format!("n{i}"), format!("新しい {i}"), 10 + i as i64],
                )
                .unwrap();
            }
            tx.commit().unwrap();
        }
        store.reload_from_db();
        assert!(store.entries().iter().all(|e| e.id.0 != "old"));
        let hits = store.search("古い見積", ClipboardTypeFilter::All);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id.0, "old");
        assert_eq!(
            store.search("0%", ClipboardTypeFilter::All).len(),
            1,
            "% is literal"
        );
        assert!(store.search("古い", ClipboardTypeFilter::Image).is_empty());
        // The found item can be used and pinned like a loaded one.
        let old = ItemId::from("old");
        store.search("古い", ClipboardTypeFilter::All);
        assert_eq!(store.entry(&old).unwrap().full_text, "古い見積 100%");
        store.release_idle_caches();
        assert!(store.entry(&old).is_none());
        assert_eq!(store.search("古い", ClipboardTypeFilter::All).len(), 1);
        assert!(store.toggle_pin(&old));
        assert!(store.entries().iter().any(|e| e.id == old && e.pinned));
        drop(store);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_malformed_row_is_skipped_instead_of_hiding_the_whole_history() {
        let root = crate::tests::temp_root("clipboard-malformed-row");
        let mut store = ClipboardStore::open(root.join("clipboard.db"));
        {
            let conn = store.conn.as_ref().unwrap();
            for (id, created_at) in [
                ("good-1", "10"),
                ("bad", "'not a number'"),
                ("good-2", "20"),
            ] {
                conn.execute(
                    &format!(
                        "INSERT INTO items(id, kind, text, created_at) VALUES ('{id}', 'text', '{id}', {created_at})"
                    ),
                    [],
                )
                .unwrap();
            }
        }
        store.reload_from_db();
        let ids: Vec<_> = store.entries().iter().map(|e| e.id.0.as_str()).collect();
        assert_eq!(ids, ["good-2", "good-1"], "the bad row alone is skipped");
        // Pinning another row still works with the bad row in the table.
        assert_eq!(store.try_toggle_pin(&ItemId::from("good-1")), Ok(true));
        assert!(
            store
                .entries()
                .iter()
                .any(|e| e.id.0 == "good-1" && e.pinned)
        );

        // Database-level errors are not swallowed.
        let busy = rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_BUSY),
            None,
        );
        assert!(collect_readable_rows(std::iter::once(Err(busy))).is_err());
        drop(store);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn pins_do_not_consume_the_unpinned_cache_and_failed_writes_leave_it_intact() {
        let root = crate::tests::temp_root("clipboard-write-failure");
        let mut store = ClipboardStore::open(root.join("clipboard.db"));
        let conn = store.conn.as_mut().unwrap();
        let tx = conn.transaction().unwrap();
        for i in 0..=LOADED_ITEMS {
            tx.execute(
                "INSERT INTO items(id, kind, text, created_at, pinned_at)
                 VALUES (?1, 'text', 'pinned', ?2, ?2)",
                params![format!("p{i}"), i as i64 + 1],
            )
            .unwrap();
        }
        tx.execute(
            "INSERT INTO items(id, kind, text, created_at) VALUES ('new', 'text', 'ÄB', 1)",
            [],
        )
        .unwrap();
        tx.commit().unwrap();
        store.reload_from_db();
        assert_eq!(
            store.entries().iter().filter(|entry| entry.pinned).count(),
            LOADED_ITEMS + 1
        );
        assert_eq!(store.search("äb", ClipboardTypeFilter::All).len(), 1);

        let id = ItemId::from("new");
        let conn = store.conn.as_ref().unwrap();
        for (pragma, expected) in [("synchronous", 1), ("cache_size", -512), ("auto_vacuum", 2)] {
            let actual: i64 = conn
                .pragma_query_value(None, pragma, |row| row.get(0))
                .unwrap();
            assert_eq!(actual, expected, "{pragma}");
        }
        let journal: String = conn
            .pragma_query_value(None, "journal_mode", |row| row.get(0))
            .unwrap();
        assert_eq!(journal, "wal");
        conn.execute_batch("PRAGMA query_only=ON;").unwrap();
        assert!(store.try_toggle_pin(&id).is_err());
        assert!(store.try_delete_item(&id).is_err());
        assert!(store.try_clear_unpinned().is_err());
        assert_eq!(store.search("äb", ClipboardTypeFilter::All).len(), 1);
        assert!(!store.entry(&id).unwrap().pinned);
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn older_search_still_runs_with_a_short_cache() {
        let root = crate::tests::temp_root("clipboard-short-cache");
        let mut store = ClipboardStore::open(root.join("clipboard.db"));
        store.record_text("cached".into(), "app".into());
        store.conn.as_ref().unwrap().execute(
            "INSERT INTO items(id, kind, text, created_at) VALUES ('older', 'text', 'fallback', 1)",
            [],
        ).unwrap();
        assert_eq!(store.entries().len(), 1);
        assert_eq!(
            store.search("fallback", ClipboardTypeFilter::All)[0].id.0,
            "older"
        );
        drop(store);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn clear_unpinned_invalidates_older_lookup_results() {
        let root = crate::tests::temp_root("clipboard-clear-older");
        let mut store = ClipboardStore::open(root.join("clipboard.db"));
        store.record_text("cached".into(), "app".into());
        let item = store.entries.pop().unwrap();
        let id = item.id.clone();
        store.older.get_mut().unwrap().push(item);
        assert!(store.entry(&id).is_some());
        store.clear_unpinned();
        assert!(store.entry(&id).is_none());
        drop(store);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn a_used_item_moves_to_the_top_and_pins_stay() {
        let root = crate::tests::temp_root("clipboard-promote");
        let mut store = ClipboardStore::open(root.join("clipboard.db"));
        store.record_text("一".to_owned(), "a".to_owned());
        store.record_text("二".to_owned(), "a".to_owned());
        store.record_text("三".to_owned(), "a".to_owned());
        let id_of = |store: &ClipboardStore, text: &str| {
            store
                .entries()
                .iter()
                .find(|e| e.full_text == text)
                .unwrap()
                .id
                .clone()
        };
        let first = id_of(&store, "一");
        store.promote(&first);
        assert_eq!(store.entries()[0].full_text, "一");
        let second = id_of(&store, "二");
        assert!(store.toggle_pin(&second));
        let before: Vec<_> = store.entries().iter().map(|e| e.id.clone()).collect();
        store.promote(&second);
        let after: Vec<_> = store.entries().iter().map(|e| e.id.clone()).collect();
        assert_eq!(before, after, "a pinned item keeps its place");
        drop(store);
        let _ = fs::remove_dir_all(root);
    }

    #[test]
    fn copied_files_are_one_item_each_and_move_up_when_copied_again() {
        let root = crate::tests::temp_root("clipboard-files");
        let mut store = ClipboardStore::open(root.join("clipboard.db"));
        let a = r"C:\Work\見積.xlsx".to_owned();
        let b = r"C:\Work\資料".to_owned();
        store.record_files(&[a.clone(), b.clone()], "explorer");
        let titles: Vec<_> = store.entries().iter().map(|e| e.title.clone()).collect();
        assert_eq!(titles, ["見積.xlsx", "資料"], "first copied lists first");
        assert!(
            store
                .entries()
                .iter()
                .all(|e| e.kind == ClipboardTypeFilter::File)
        );
        store.record_files(std::slice::from_ref(&b), "explorer");
        assert_eq!(store.entries().len(), 2, "no duplicate");
        assert_eq!(store.entries()[0].full_text, b);
        assert_eq!(store.search("", ClipboardTypeFilter::File).len(), 2);
        drop(store);
        let _ = fs::remove_dir_all(root);
    }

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
