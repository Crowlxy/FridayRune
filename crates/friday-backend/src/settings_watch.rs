//! Watches `settings.json` for edits made outside Friday (C# `SettingsFileWatcher`).
//!
//! One background thread blocks in a synchronous `ReadDirectoryChangesW` on the roaming data
//! folder, so it costs no CPU while nothing changes. When an entry named `settings.json` is
//! written, created or renamed into place (atomic saves), it raises a flag and wakes the UI;
//! the backend then reads the file again on the UI thread
//! ([`crate::RealBackend::reload_settings_if_changed`]). Friday's own saves trigger it too and are
//! told apart there by comparing the parsed file with the settings already in memory.

use std::ffi::c_void;
use std::os::windows::ffi::OsStrExt;
use std::path::Path;
use std::ptr::null;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use crate::watcher::Overlapped;

const FILE_LIST_DIRECTORY: u32 = 0x0001;
const FILE_SHARE_ALL: u32 = 0x1 | 0x2 | 0x4;
const OPEN_EXISTING: u32 = 3;
const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
const INVALID_HANDLE: isize = -1;
/// File name and last-write changes (atomic saves rename a temp file over `settings.json`).
const FILTER: u32 = 0x1 | 0x10;
const BUFFER_WORDS: usize = 16 * 1024 / size_of::<u32>();
const TARGET: &str = "settings.json";

#[link(name = "kernel32")]
unsafe extern "system" {
    fn CreateFileW(
        name: *const u16,
        access: u32,
        share: u32,
        security: *const c_void,
        creation: u32,
        flags: u32,
        template: isize,
    ) -> isize;
    fn ReadDirectoryChangesW(
        directory: isize,
        buffer: *mut c_void,
        buffer_size: u32,
        subtree: i32,
        filter: u32,
        bytes: *mut u32,
        overlapped: *mut Overlapped,
        completion: *const c_void,
    ) -> i32;
    fn CloseHandle(handle: isize) -> i32;
}

/// Starts the watcher thread for the folder holding `settings_json`. `changed` is set and
/// `wake` called after each batch of notifications that names `settings.json`. Returns `false`
/// when the folder cannot be opened (Friday then works as before, reading the file at start).
pub(crate) fn start(
    settings_json: &Path,
    changed: Arc<AtomicBool>,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> bool {
    let Some(dir) = settings_json.parent() else {
        return false;
    };
    let _ = std::fs::create_dir_all(dir);
    let wide: Vec<u16> = dir.as_os_str().encode_wide().chain(Some(0)).collect();
    // SAFETY: `wide` is a NUL-terminated UTF-16 path that outlives the call; the other
    // arguments are plain flags and null optional pointers.
    let handle = unsafe {
        CreateFileW(
            wide.as_ptr(),
            FILE_LIST_DIRECTORY,
            FILE_SHARE_ALL,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            0,
        )
    };
    if handle == INVALID_HANDLE || handle == 0 {
        return false;
    }
    let spawned = std::thread::Builder::new()
        .name("friday-settings-watch".into())
        .stack_size(64 * 1024)
        .spawn(move || watch(handle, &changed, wake.as_ref()));
    if spawned.is_err() {
        // SAFETY: `handle` was opened above and is not used by any thread.
        unsafe { CloseHandle(handle) };
        return false;
    }
    true
}

fn watch(handle: isize, changed: &AtomicBool, wake: &(dyn Fn() + Send + Sync)) {
    let mut buffer = vec![0u32; BUFFER_WORDS];
    loop {
        let mut bytes = 0u32;
        // SAFETY: `handle` is an open directory handle owned by this thread; `buffer` is a
        // DWORD-aligned writable buffer of the size passed; the call is synchronous (no
        // OVERLAPPED), so the buffer is not used after it returns.
        let ok = unsafe {
            ReadDirectoryChangesW(
                handle,
                buffer.as_mut_ptr().cast(),
                (buffer.len() * size_of::<u32>()) as u32,
                0,
                FILTER,
                &mut bytes,
                std::ptr::null_mut(),
                null(),
            )
        };
        if ok == 0 {
            break;
        }
        // `bytes == 0`: the buffer overflowed and the names were dropped; treat it as a change.
        if bytes == 0 || names_target(&buffer, bytes as usize) {
            changed.store(true, Ordering::Release);
            wake();
        }
    }
    // SAFETY: `handle` is owned by this thread and closed once.
    unsafe { CloseHandle(handle) };
}

/// Whether a `FILE_NOTIFY_INFORMATION` chain in `buffer` names `settings.json`.
fn names_target(buffer: &[u32], len: usize) -> bool {
    let bytes = len.min(size_of_val(buffer));
    let mut offset = 0usize;
    loop {
        let word = offset / size_of::<u32>();
        if offset + 12 > bytes || word + 3 > buffer.len() {
            return false;
        }
        let next = buffer[word] as usize;
        let name_bytes = buffer[word + 2] as usize;
        let start = offset + 12;
        if start + name_bytes > bytes {
            return false;
        }
        let name: Vec<u16> = (0..name_bytes / 2)
            .map(|i| {
                let at = start + i * 2;
                let w = buffer[at / 4];
                if at.is_multiple_of(4) {
                    (w & 0xFFFF) as u16
                } else {
                    (w >> 16) as u16
                }
            })
            .collect();
        if String::from_utf16_lossy(&name).eq_ignore_ascii_case(TARGET) {
            return true;
        }
        if next == 0 {
            return false;
        }
        offset += next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(name: &str, next: u32) -> Vec<u32> {
        let utf16: Vec<u16> = name.encode_utf16().collect();
        let mut words = vec![next, 1, (utf16.len() * 2) as u32];
        for pair in utf16.chunks(2) {
            let lo = u32::from(pair[0]);
            let hi = pair.get(1).map_or(0, |&h| u32::from(h));
            words.push(lo | (hi << 16));
        }
        words
    }

    #[test]
    fn finds_settings_json_in_a_notification_chain() {
        let first = record("snippets.json", 0);
        let mut chain = first.clone();
        chain[0] = (first.len() * 4) as u32;
        chain.extend(record("Settings.JSON", 0));
        assert!(names_target(&chain, chain.len() * 4));
        let only_snippets = record("snippets.json", 0);
        assert!(!names_target(&only_snippets, only_snippets.len() * 4));
        assert!(!names_target(&chain, 4));
    }
}
