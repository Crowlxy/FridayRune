//! Overlapped directory notifications and scoped file-index updates on Windows.

use std::cell::UnsafeCell;
use std::collections::HashSet;
use std::ffi::{OsString, c_void};
use std::fs;
use std::io;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::path::{Component, Path, PathBuf, Prefix};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, RwLock};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use friday_search::crawler::{CrawlOptions, crawl, crawl_changed};
use friday_search::index::{Index, PreparedItems, within};

use crate::{IndexWork, RegisteredFolder, Wake};

const INFINITE: u32 = u32::MAX;
const WAIT_TIMEOUT: u32 = 258;
const WAIT_FAILED: u32 = u32::MAX;
const MAX_ROOTS_PER_THREAD: usize = 63;
const DEBOUNCE: Duration = Duration::from_millis(300);
const RETRY_INITIAL: Duration = Duration::from_millis(250);
const RETRY_MAX: Duration = Duration::from_secs(30);
const CHANGE_FILTER: u32 = 0x1 | 0x2 | 0x4 | 0x10; // File name, directory name, attributes, last write.
const BUFFER_WORDS: usize = 64 * 1024 / size_of::<u32>();
const MAX_PENDING_PATHS: usize = 4096;

#[repr(C)]
pub(crate) struct Overlapped {
    internal: usize,
    internal_high: usize,
    offset: [u32; 2],
    event: isize,
}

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
    fn CreateEventW(security: *const c_void, manual: i32, initial: i32, name: *const u16) -> isize;
    fn GetDriveTypeW(root: *const u16) -> u32;
    fn SetEvent(event: isize) -> i32;
    fn ResetEvent(event: isize) -> i32;
    fn CloseHandle(handle: isize) -> i32;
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
    fn GetOverlappedResult(
        handle: isize,
        overlapped: *mut Overlapped,
        bytes: *mut u32,
        wait: i32,
    ) -> i32;
    fn CancelIoEx(handle: isize, overlapped: *mut Overlapped) -> i32;
    fn WaitForMultipleObjects(count: u32, handles: *const isize, all: i32, timeout: u32) -> u32;
}

struct Handle(isize);

impl Handle {
    fn event() -> io::Result<Self> {
        // SAFETY: An unnamed, initially unsignaled manual-reset event, with default security.
        let handle = unsafe { CreateEventW(null(), 1, 0, null()) };
        if handle == 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(Self(handle))
        }
    }
}

impl Drop for Handle {
    fn drop(&mut self) {
        // SAFETY: This handle is valid and uniquely owned.
        unsafe { CloseHandle(self.0) };
    }
}

/// Owns native subtree watches. Reads are armed before the constructor returns.
pub struct DirectoryWatcher {
    shutdown: Handle,
    stopping: Arc<AtomicBool>,
    work: Arc<IndexWork>,
    workers: Vec<JoinHandle<()>>,
}

impl DirectoryWatcher {
    /// Starts live index updates for existing local roots. The callback runs once per
    /// changed batch on its watch thread and should return promptly.
    pub fn start(
        folders: &[RegisteredFolder],
        index: Arc<RwLock<Index>>,
        count: Arc<AtomicUsize>,
        wake: impl Fn() + Send + Sync + 'static,
    ) -> io::Result<Self> {
        Self::start_with_work(folders, index, count, None, Arc::new(wake), Arc::default())
    }

    pub(crate) fn start_with_work(
        folders: &[RegisteredFolder],
        index: Arc<RwLock<Index>>,
        count: Arc<AtomicUsize>,
        revision: Option<Arc<AtomicUsize>>,
        wake: Wake,
        work: Arc<IndexWork>,
    ) -> io::Result<Self> {
        let mut watcher = Self {
            shutdown: Handle::event()?,
            stopping: Arc::default(),
            work,
            workers: Vec::new(),
        };
        let mut sources: Vec<_> = folders
            .iter()
            .filter_map(|folder| Source::local_path(folder).map(|path| (folder, path)))
            .collect();
        sources.sort_by_key(|(_, path)| path.components().count());
        let mut roots: Vec<WatchSlot> = Vec::new();
        for (folder, path) in sources {
            let source = Source::open(folder, &path);
            if let Ok(source) = &source
                && let Some(slot) = roots.iter_mut().find(|slot| {
                    slot.watch.as_ref().is_some_and(|watch| {
                        within(&source.absolute.to_string_lossy(), &watch.scope)
                    })
                })
            {
                slot.watch.as_mut().unwrap().sources.push(source.clone());
                slot.nested.push(source.clone());
                continue;
            }
            let watch = source.and_then(Watch::open).ok();
            roots.push(WatchSlot {
                root: folder.clone(),
                nested: Vec::new(),
                watch,
                retry_at: Instant::now() + RETRY_INITIAL,
                retry_delay: RETRY_INITIAL,
            });
        }
        let mut roots = roots.into_iter();
        loop {
            let group: Vec<_> = roots.by_ref().take(MAX_ROOTS_PER_THREAD).collect();
            if group.is_empty() {
                break;
            }
            let shutdown = watcher.shutdown.0;
            let stopping = Arc::clone(&watcher.stopping);
            let work = Arc::clone(&watcher.work);
            let index = Arc::clone(&index);
            let count = Arc::clone(&count);
            let revision = revision.clone();
            let wake = Arc::clone(&wake);
            watcher.workers.push(
                thread::Builder::new()
                    .name("friday-directory-watcher".to_owned())
                    .spawn(move || {
                        run(
                            group,
                            shutdown,
                            &stopping,
                            &work,
                            &index,
                            (&count, revision.as_deref()),
                            &wake,
                        )
                    })?,
            );
        }
        Ok(watcher)
    }
}

impl Drop for DirectoryWatcher {
    fn drop(&mut self) {
        self.work.cancel_waits(&self.stopping);
        // SAFETY: The event stays valid until all workers have exited.
        unsafe { SetEvent(self.shutdown.0) };
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

#[derive(Clone)]
struct Source {
    folder: RegisteredFolder,
    absolute: PathBuf,
    options: CrawlOptions,
}

impl Source {
    fn local_path(folder: &RegisteredFolder) -> Option<PathBuf> {
        let path = std::path::absolute(&folder.path).ok()?;
        // Reject UNC and mapped network drives before touching the filesystem.
        let Component::Prefix(prefix) = path.components().next()? else {
            return None;
        };
        let (Prefix::Disk(drive) | Prefix::VerbatimDisk(drive)) = prefix.kind() else {
            return None;
        };
        let drive = [u16::from(drive), b':' as u16, b'\\' as u16, 0];
        // SAFETY: drive is a NUL-terminated drive root.
        if unsafe { GetDriveTypeW(drive.as_ptr()) } == 4 {
            return None;
        }
        Some(path)
    }

    fn open(folder: &RegisteredFolder, path: &Path) -> io::Result<Self> {
        let absolute = path.canonicalize()?;
        if !matches!(
            absolute.components().next(),
            Some(Component::Prefix(prefix)) if matches!(prefix.kind(), Prefix::VerbatimDisk(_))
        ) || !absolute.is_dir()
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "expected a local directory",
            ));
        }
        Ok(Self {
            folder: folder.clone(),
            absolute,
            options: CrawlOptions {
                max_depth: folder.max_depth.min(usize::MAX - 1),
                ..CrawlOptions::default()
            },
        })
    }
}

struct ReadBuffer {
    overlapped: UnsafeCell<Overlapped>,
    words: UnsafeCell<[u32; BUFFER_WORDS]>,
}

struct Watch {
    directory: Handle,
    event: Handle,
    buffer: Box<ReadBuffer>,
    armed: bool,
    scope: String,
    root: PathBuf,
    sources: Vec<Source>,
    changes: HashSet<PathBuf>,
    overflow: bool,
}

impl Watch {
    fn open(source: Source) -> io::Result<Self> {
        let name: Vec<u16> = source
            .absolute
            .as_os_str()
            .encode_wide()
            .chain([0])
            .collect();
        // SAFETY: Valid NUL-terminated directory name with default security.
        let directory = unsafe {
            CreateFileW(
                name.as_ptr(),
                0x1, // FILE_LIST_DIRECTORY
                0x7, // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE
                null(),
                3,                         // OPEN_EXISTING
                0x0200_0000 | 0x4000_0000, // FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OVERLAPPED
                0,
            )
        };
        if directory == -1 {
            return Err(io::Error::last_os_error());
        }
        let directory = Handle(directory);
        let event = Handle::event()?;
        let mut watch = Self {
            directory,
            buffer: Box::new(ReadBuffer {
                overlapped: UnsafeCell::new(Overlapped {
                    internal: 0,
                    internal_high: 0,
                    offset: [0; 2],
                    event: event.0,
                }),
                words: UnsafeCell::new([0; BUFFER_WORDS]),
            }),
            event,
            armed: false,
            scope: source
                .absolute
                .to_string_lossy()
                .trim_end_matches('\\')
                .to_owned(),
            root: source.absolute.clone(),
            sources: vec![source],
            changes: HashSet::new(),
            overflow: false,
        };
        watch.arm()?;
        Ok(watch)
    }

    fn arm(&mut self) -> io::Result<()> {
        debug_assert!(!self.armed);
        // SAFETY: No pending read. The aligned buffer and OVERLAPPED stay in the
        // same allocation until completion, including cancellation on Drop.
        let result = unsafe {
            ResetEvent(self.event.0);
            ReadDirectoryChangesW(
                self.directory.0,
                self.buffer.words.get().cast(),
                size_of::<[u32; BUFFER_WORDS]>() as u32,
                1,
                CHANGE_FILTER,
                null_mut(),
                self.buffer.overlapped.get(),
                null(),
            )
        };
        if result == 0 {
            let error = io::Error::last_os_error();
            if error.raw_os_error() != Some(997) {
                // ERROR_IO_PENDING
                return Err(error);
            }
        }
        self.armed = true;
        Ok(())
    }

    fn receive(&mut self) {
        let mut bytes = 0;
        // SAFETY: The event has signaled completion of this read. Both pointers
        // still refer to the original allocations.
        let completed = unsafe {
            GetOverlappedResult(
                self.directory.0,
                self.buffer.overlapped.get(),
                &mut bytes,
                1,
            )
        };
        self.armed = false;
        let rearm = completed != 0 || io::Error::last_os_error().raw_os_error() == Some(1022); // ERROR_NOTIFY_ENUM_DIR
        if completed == 0 || bytes == 0 || bytes as usize > size_of::<[u32; BUFFER_WORDS]>() {
            self.overflow = true;
        } else if !self.overflow {
            // SAFETY: Completion ended the kernel's access. The view is bounded
            // by the number of bytes in the aligned notification buffer.
            let data = unsafe {
                std::slice::from_raw_parts(self.buffer.words.get().cast::<u8>(), bytes as usize)
            };
            self.overflow = !read_names(data, &mut self.changes);
        }
        if rearm && self.arm().is_err() {
            self.overflow = true;
        }
        if self.overflow {
            self.changes.clear();
        }
    }

    fn apply(
        &mut self,
        index: &RwLock<Index>,
        (count, revision): (&AtomicUsize, Option<&AtomicUsize>),
        stopping: &AtomicBool,
    ) -> bool {
        let changes = std::mem::take(&mut self.changes);
        let overflow = std::mem::take(&mut self.overflow);
        let mut changed = false;
        for source in &self.sources {
            if stopping.load(Ordering::Acquire) {
                break;
            }
            let name = source.folder.path.as_str();
            let path = Path::new(name);
            let scope = source.absolute.to_string_lossy();
            let scope = scope.trim_end_matches('\\');
            let mut full = overflow;
            let mut paths = Vec::new();
            if !full {
                for relative in &changes {
                    let absolute = self.root.join(relative);
                    let absolute_str = absolute.to_string_lossy();
                    if within(scope, &absolute_str) {
                        full = true;
                        break;
                    }
                    if within(&absolute_str, scope) {
                        let suffix: PathBuf = absolute
                            .components()
                            .skip(source.absolute.components().count())
                            .collect();
                        paths.push(path.join(suffix).to_string_lossy().into_owned());
                    }
                }
                if !full && paths.is_empty() {
                    continue;
                }
            }
            let (scopes, items) = if full {
                let crawled = crawl(path, &source.options);
                if crawled.root_unreadable
                    && !fs::metadata(path).is_err_and(|e| e.kind() == io::ErrorKind::NotFound)
                {
                    continue;
                }
                (vec![name.to_owned()], crawled.items)
            } else {
                let crawled = crawl_changed(name, &paths, &source.options);
                if crawled.root_unreadable || crawled.scopes.is_empty() {
                    continue;
                }
                (crawled.scopes, crawled.items)
            };
            if stopping.load(Ordering::Acquire) {
                break;
            }
            let len = items.len();
            // The public watch callback reports visible changes. The backend also
            // invalidates content results for an edit to a file already in the index.
            let identities = revision.is_none().then(|| {
                items
                    .iter()
                    .map(|item| (item.id().to_owned(), item.kind))
                    .collect::<Vec<_>>()
            });
            let prepared = PreparedItems::new(items);
            let Ok(mut index) = index.write() else {
                continue;
            };
            if stopping.load(Ordering::Acquire) {
                break;
            }
            let has_new_item = identities.is_none_or(|items| {
                items.iter().any(|(id, kind)| {
                    index
                        .position_of(id)
                        .is_none_or(|pos| index.kind_at(pos) != *kind)
                })
            });
            let removed = index.replace_within(name, &scopes, prepared);
            count.store(index.len(), Ordering::Relaxed);
            if let Some(revision) = revision {
                revision.fetch_add(1, Ordering::Release);
            }
            changed |= has_new_item || removed != len;
        }
        changed
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        if self.armed {
            let mut bytes = 0;
            // SAFETY: Cancel then wait for the I/O to finish before releasing the
            // OVERLAPPED, buffer, and handles. It may already have completed.
            unsafe {
                CancelIoEx(self.directory.0, self.buffer.overlapped.get());
                GetOverlappedResult(
                    self.directory.0,
                    self.buffer.overlapped.get(),
                    &mut bytes,
                    1,
                );
            }
        }
    }
}

fn read_names(mut data: &[u8], changes: &mut HashSet<PathBuf>) -> bool {
    while let Some((header, tail)) = data.split_first_chunk::<12>() {
        let next = u32::from_le_bytes(header[0..4].try_into().unwrap()) as usize;
        let len = u32::from_le_bytes(header[8..12].try_into().unwrap()) as usize;
        let Some(name) = tail.get(..len) else {
            return false;
        };
        if len == 0 || !len.is_multiple_of(2) || (next != 0 && next < 12 + len) {
            return false;
        }
        // Rename notifications provide both old and new paths; rechecking each
        // path after the batch also handles repeated renames and replacements.
        let wide: Vec<_> = name
            .as_chunks::<2>()
            .0
            .iter()
            .copied()
            .map(u16::from_le_bytes)
            .collect();
        let path = PathBuf::from(OsString::from_wide(&wide));
        if path.components().all(|c| matches!(c, Component::Normal(_))) {
            changes.insert(path);
        }
        if changes.len() > MAX_PENDING_PATHS {
            return false;
        }
        if next == 0 {
            return true;
        }
        let Some(rest) = data.get(next..) else {
            return false;
        };
        data = rest;
    }
    false
}

struct WatchSlot {
    watch: Option<Watch>,
    root: RegisteredFolder,
    nested: Vec<Source>,
    retry_at: Instant,
    retry_delay: Duration,
}

impl WatchSlot {
    fn reopen(&self) -> Option<Watch> {
        let path = Source::local_path(&self.root)?;
        let mut watch = Watch::open(Source::open(&self.root, &path).ok()?).ok()?;
        // Use the last known scope for a nested directory that is absent during
        // recovery. The enclosing watch will notice when it reappears.
        watch.sources.extend(self.nested.iter().map(|source| {
            Source::local_path(&source.folder)
                .and_then(|path| Source::open(&source.folder, &path).ok())
                .unwrap_or_else(|| source.clone())
        }));
        watch.overflow = true;
        Some(watch)
    }
}

fn run(
    mut slots: Vec<WatchSlot>,
    shutdown: isize,
    stopping: &AtomicBool,
    work: &Arc<IndexWork>,
    index: &RwLock<Index>,
    counters: (&AtomicUsize, Option<&AtomicUsize>),
    wake: &Wake,
) {
    let mut deadline: Option<Instant> = None;
    while !stopping.load(Ordering::Acquire) {
        let now = Instant::now();
        for slot in &mut slots {
            if slot.watch.is_none() && now >= slot.retry_at {
                slot.watch = slot.reopen();
                if slot.watch.is_some() {
                    slot.retry_delay = RETRY_INITIAL;
                    deadline.get_or_insert_with(|| Instant::now() + DEBOUNCE);
                } else {
                    slot.retry_delay = (slot.retry_delay * 2).min(RETRY_MAX);
                    slot.retry_at = Instant::now() + slot.retry_delay;
                }
            }
        }
        if deadline.is_some_and(|at| Instant::now() >= at) {
            let Some(guard) = work.acquire(Some(stopping)) else {
                break;
            };
            let mut changed = false;
            for slot in &mut slots {
                if let Some(watch) = &mut slot.watch {
                    changed |= watch.apply(index, counters, stopping);
                    if !watch.armed {
                        slot.watch = None;
                        slot.retry_at = Instant::now() + slot.retry_delay;
                    }
                }
            }
            drop(guard);
            if changed && !stopping.load(Ordering::Acquire) {
                wake();
            }
            deadline = None;
        }
        let mut handles = vec![shutdown];
        let mut active = Vec::new();
        let mut next_wake = deadline;
        for slot in &mut slots {
            match &mut slot.watch {
                Some(watch) if watch.armed => {
                    handles.push(watch.event.0);
                    active.push(watch);
                }
                None => {
                    next_wake = Some(next_wake.map_or(slot.retry_at, |at| at.min(slot.retry_at)));
                }
                Some(_) => {}
            }
        }
        let timeout = next_wake.map_or(INFINITE, |at| {
            at.saturating_duration_since(Instant::now()).as_millis() as u32 + 1
        });
        // SAFETY: All handles stay valid during this wait. Shutdown at index 0
        // takes priority over simultaneous directory notifications.
        match unsafe { WaitForMultipleObjects(handles.len() as u32, handles.as_ptr(), 0, timeout) }
        {
            0 | WAIT_FAILED => break,
            WAIT_TIMEOUT => {}
            signal => {
                let Some(watch) = active.get_mut(signal as usize - 1) else {
                    break;
                };
                watch.receive();
                if watch.overflow || !watch.changes.is_empty() {
                    deadline.get_or_insert_with(|| Instant::now() + DEBOUNCE);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use super::*;
    use crate::tests::temp_root;

    #[test]
    fn a_missing_root_is_retried_and_reconciled() {
        let root = temp_root("watcher-retry");
        let watched = root.join("missing");
        let folder = RegisteredFolder {
            path: watched.to_string_lossy().into_owned(),
            max_depth: 0,
        };
        let index = Arc::new(RwLock::new(Index::new()));
        let (send, events) = mpsc::channel();
        let watcher =
            DirectoryWatcher::start(&[folder], index.clone(), Arc::default(), move || {
                let _ = send.send(());
            })
            .unwrap();

        fs::create_dir(&watched).unwrap();
        let file = watched.join("during-gap.txt");
        fs::write(&file, "new").unwrap();
        events.recv_timeout(Duration::from_secs(5)).unwrap();
        assert!(
            index
                .read()
                .unwrap()
                .position_of(&file.to_string_lossy())
                .is_some()
        );
        drop(watcher);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn real_notifications_update_index_and_shutdown_promptly() {
        let root = temp_root("native-watcher");
        let watched = root.join("watched");
        let nested = watched.join("nested");
        fs::create_dir_all(nested.join("deep").join("too-deep")).unwrap();
        fs::create_dir_all(watched.join("node_modules")).unwrap();
        let folders = [
            RegisteredFolder {
                path: watched.to_string_lossy().into_owned(),
                max_depth: 0,
            },
            RegisteredFolder {
                path: nested.to_string_lossy().into_owned(),
                max_depth: 1,
            },
            RegisteredFolder {
                path: root.join("missing").to_string_lossy().into_owned(),
                max_depth: 0,
            },
            RegisteredFolder {
                path: r"\\unreachable.invalid\share".to_owned(),
                max_depth: 0,
            },
        ];
        let mut initial = Index::new();
        for folder in &folders[..2] {
            let options = CrawlOptions {
                max_depth: folder.max_depth,
                ..Default::default()
            };
            initial.replace_source(&folder.path, crawl(Path::new(&folder.path), &options).items);
        }
        let baseline = initial.len();
        let index = Arc::new(RwLock::new(initial));
        let count = Arc::new(AtomicUsize::new(baseline));
        let (send, events) = mpsc::channel();
        let watcher = DirectoryWatcher::start(&folders, index.clone(), count.clone(), move || {
            send.send(()).unwrap();
        })
        .unwrap();

        let wait = || events.recv_timeout(Duration::from_secs(5)).unwrap();
        let contains = |path: &Path| {
            index
                .read()
                .unwrap()
                .position_of(&path.to_string_lossy())
                .is_some()
        };
        let created = nested.join("ファイル.txt");
        let renamed = nested.join("renamed.txt");
        fs::write(&created, "created").unwrap();
        wait();
        assert!(contains(&created));
        assert_eq!(count.load(Ordering::Relaxed), baseline + 1);

        fs::rename(&created, &renamed).unwrap();
        wait();
        assert!(!contains(&created));
        assert!(contains(&renamed));
        assert_eq!(count.load(Ordering::Relaxed), baseline + 1);

        fs::write(&renamed, "contents only").unwrap();
        fs::write(nested.join("deep").join("too-deep").join("ignored.txt"), "").unwrap();
        fs::write(watched.join("node_modules").join("ignored.txt"), "").unwrap();
        fs::write(watched.join(".hidden"), "").unwrap();
        assert_eq!(
            events.recv_timeout(Duration::from_millis(900)),
            Err(mpsc::RecvTimeoutError::Timeout)
        );
        assert_eq!(count.load(Ordering::Relaxed), baseline + 1);

        fs::remove_file(&renamed).unwrap();
        wait();
        assert!(!contains(&renamed));
        assert_eq!(count.load(Ordering::Relaxed), baseline);

        let staged = root.join("staged");
        fs::create_dir(&staged).unwrap();
        fs::write(staged.join("child.txt"), "").unwrap();
        let moved = nested.join("moved");
        fs::rename(staged, &moved).unwrap();
        wait();
        assert!(contains(&moved));
        assert!(contains(&moved.join("child.txt")));
        fs::remove_dir_all(moved).unwrap();
        wait();
        assert_eq!(count.load(Ordering::Relaxed), baseline);

        let start = Instant::now();
        drop(watcher);
        assert!(start.elapsed() < Duration::from_secs(1));
        fs::remove_dir_all(root).unwrap();
    }
}
