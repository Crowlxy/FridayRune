use std::cmp::Ordering as SortOrder;
use std::collections::{BTreeMap, BinaryHeap};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use friday_core::file_search::{FOLDER_LIMIT, matches_entry};
use friday_core::models::FileTypeFilter;
use friday_search::index::ItemKind;
use friday_search::ranking::Hit;

use crate::{Wake, matches_file_type_filter};

const LIMIT: usize = 200;

#[derive(Clone, Debug)]
pub(crate) struct BrowseResult {
    pub(crate) hits: Vec<Hit>,
    pub(crate) unreadable: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DirectPath {
    path: PathBuf,
    list_only: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(crate) enum BrowseRequest {
    Path(DirectPath, FileTypeFilter),
    Folder(PathBuf, String, FileTypeFilter),
}

impl BrowseRequest {
    pub(crate) fn browse(&self, cancelled: &(dyn Fn() -> bool + Sync)) -> BrowseResult {
        match self {
            Self::Path(path, filter) => BrowseResult {
                hits: path.browse(*filter),
                unreadable: false,
            },
            Self::Folder(folder, query, filter) => search_folder(folder, query, *filter, cancelled),
        }
    }
}

impl DirectPath {
    pub(crate) fn parse(query: &str, home: Option<&Path>) -> Option<Self> {
        let text = query.trim();
        let text = text
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(text)
            .trim();
        let text = if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\"))
        {
            home?.join(rest).into_os_string().into_string().ok()?
        } else {
            expand_environment(text)
        };
        // Windows Path.GetInvalidPathChars excludes wildcards, including the ? in an extended path.
        if text.bytes().any(|b| matches!(b, 0..=31 | b'"' | b'|')) {
            return None;
        }
        #[cfg(windows)]
        let text = text.replace('/', "\\");
        let path = PathBuf::from(&text);
        path.is_absolute().then_some(Self {
            path,
            list_only: text.ends_with(['\\', '/']),
        })
    }

    pub(crate) fn browse(&self, filter: FileTypeFilter) -> Vec<Hit> {
        if let Ok(metadata) = fs::metadata(&self.path) {
            if metadata.is_file() && !self.list_only {
                let name = self.path.file_name().unwrap_or(self.path.as_os_str());
                return vec![hit(&self.path, name.to_string_lossy().into_owned(), false)];
            }
            if metadata.is_dir() {
                let mut hits = list(&self.path, "", filter);
                // `C:\dir` names the folder, so it comes first and can be opened itself;
                // `C:\dir\` asks only for its contents.
                if !self.list_only {
                    let name = self.path.file_name().unwrap_or(self.path.as_os_str());
                    let folder = hit(&self.path, name.to_string_lossy().into_owned(), true);
                    if matches_file_type_filter(&folder, filter) {
                        hits.insert(0, folder);
                        hits.truncate(LIMIT);
                    }
                }
                return hits;
            }
        }
        if !self.list_only
            && let (Some(parent), Some(prefix)) = (self.path.parent(), self.path.file_name())
        {
            return list(parent, &prefix.to_string_lossy().to_lowercase(), filter);
        }
        Vec::new()
    }
}

fn expand_environment(mut text: &str) -> String {
    let mut expanded = String::new();
    while let Some((before, rest)) = text.split_once('%') {
        expanded.push_str(before);
        let Some((name, after)) = rest.split_once('%') else {
            expanded.push('%');
            text = rest;
            break;
        };
        match std::env::var(name) {
            Ok(value) => expanded.push_str(&value),
            Err(_) => {
                expanded.push('%');
                expanded.push_str(name);
                expanded.push('%');
            }
        }
        text = after;
    }
    expanded.push_str(text);
    expanded
}

fn list(dir: &Path, prefix: &str, filter: FileTypeFilter) -> Vec<Hit> {
    let Ok(entries) = fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut best = BTreeMap::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let folded = name.to_lowercase();
        if !folded.starts_with(prefix) {
            continue;
        }
        let Some(item) = entry_hit(entry, name.clone()) else {
            continue;
        };
        if matches_file_type_filter(&item, filter) {
            best.insert((item.kind != ItemKind::Folder, folded, name), item);
            if best.len() > LIMIT {
                best.pop_last();
            }
        }
    }
    best.into_values().collect()
}

fn is_hidden_or_system(entry: &fs::DirEntry) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
        const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;
        entry.metadata().is_ok_and(|meta| {
            meta.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
        })
    }
    #[cfg(not(windows))]
    {
        let _ = entry;
        false
    }
}

fn search_folder(
    folder: &Path,
    query: &str,
    filter: FileTypeFilter,
    cancelled: &dyn Fn() -> bool,
) -> BrowseResult {
    match folder_listing(folder, query, filter, FOLDER_LIMIT, cancelled) {
        Ok((hits, _)) => BrowseResult {
            hits,
            unreadable: false,
        },
        Err(_) => BrowseResult {
            hits: Vec::new(),
            unreadable: true,
        },
    }
}

struct FolderHit(Hit);

impl Ord for FolderHit {
    fn cmp(&self, other: &Self) -> SortOrder {
        let (a, b) = (&self.0, &other.0);
        // Culture-aware like C# `NaturalComparer` (`CurrentCultureIgnoreCase` per character).
        crate::culture_order::compare_folder_entries(
            (a.kind == ItemKind::Folder, &a.name, &a.path),
            (b.kind == ItemKind::Folder, &b.name, &b.path),
        )
    }
}

impl PartialOrd for FolderHit {
    fn partial_cmp(&self, other: &Self) -> Option<SortOrder> {
        Some(self.cmp(other))
    }
}

impl PartialEq for FolderHit {
    fn eq(&self, other: &Self) -> bool {
        self.cmp(other) == SortOrder::Equal
    }
}

impl Eq for FolderHit {}

pub(crate) fn folder_listing(
    folder: &Path,
    query: &str,
    filter: FileTypeFilter,
    limit: usize,
    cancelled: &dyn Fn() -> bool,
) -> io::Result<(Vec<Hit>, usize)> {
    let mut best = BinaryHeap::new();
    let mut total = 0;
    for entry in fs::read_dir(folder)? {
        if cancelled() {
            return Err(io::ErrorKind::Interrupted.into());
        }
        let entry = entry?;
        if is_hidden_or_system(&entry) {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(hit) = entry_hit(entry, name) else {
            continue;
        };
        if matches_entry(&hit.name, hit.kind == ItemKind::Folder, query, filter) {
            total += 1;
            let hit = FolderHit(hit);
            if best.len() < limit {
                best.push(hit);
            } else if let Some(mut worst) = best.peek_mut()
                && hit < *worst
            {
                *worst = hit;
            }
        }
    }
    Ok((
        best.into_sorted_vec()
            .into_iter()
            .map(|hit| hit.0)
            .collect(),
        total,
    ))
}

fn entry_hit(entry: fs::DirEntry, name: String) -> Option<Hit> {
    let kind = entry.file_type().ok()?;
    let path = entry.path();
    let is_dir = kind.is_dir() || (kind.is_symlink() && path.is_dir());
    Some(hit(&path, name, is_dir))
}

fn hit(path: &Path, name: String, is_dir: bool) -> Hit {
    let path = path.to_string_lossy().into_owned();
    Hit {
        id: path.clone(),
        kind: if is_dir {
            ItemKind::Folder
        } else {
            ItemKind::File
        },
        name,
        path,
        score: 0.0,
        pinned: false,
    }
}

/// Run filesystem work off the UI thread. If a share is slow, retain only the latest request.
pub(crate) struct Lookup<K, V> {
    state: Arc<Mutex<LookupState<K, V>>>,
    work: Arc<dyn Fn(&K) -> V + Send + Sync>,
}

struct LookupState<K, V> {
    running: bool,
    generation: u64,
    requested: Option<K>,
    completed: Option<Arc<V>>,
}

impl<K: Clone + Eq + Send + 'static, V: Send + Sync + 'static> Lookup<K, V> {
    pub(crate) fn new(work: impl Fn(&K) -> V + Send + Sync + 'static) -> Self {
        Self {
            state: Arc::new(Mutex::new(LookupState {
                running: false,
                generation: 0,
                requested: None,
                completed: None,
            })),
            work: Arc::new(work),
        }
    }

    pub(crate) fn get(&self, key: K, wake: &Wake) -> std::io::Result<Option<Arc<V>>> {
        let mut state = self.state.lock().unwrap();
        if state.requested.as_ref() == Some(&key) {
            return Ok(state.completed.clone());
        }
        state.requested = Some(key);
        state.completed = None;
        state.generation = state.generation.wrapping_add(1);
        if state.running {
            return Ok(None);
        }
        state.running = true;
        let shared = Arc::clone(&self.state);
        let wake = Arc::clone(wake);
        let work = Arc::clone(&self.work);
        let started = std::thread::Builder::new()
            .name("friday-path-lookup".into())
            .spawn(move || {
                loop {
                    let mut state = shared.lock().unwrap();
                    let Some(key) = state.requested.clone() else {
                        state.running = false;
                        return;
                    };
                    let generation = state.generation;
                    drop(state);
                    let result = work(&key);
                    let mut state = shared.lock().unwrap();
                    if state.generation == generation {
                        state.completed = Some(Arc::new(result));
                        state.running = false;
                        drop(state);
                        wake();
                        return;
                    }
                }
            });
        if let Err(error) = started {
            state.running = false;
            state.requested = None;
            return Err(error);
        }
        Ok(None)
    }

    pub(crate) fn clear(&self) {
        let mut state = self.state.lock().unwrap();
        state.requested = None;
        state.completed = None;
        state.generation = state.generation.wrapping_add(1);
    }

    #[cfg(test)]
    pub(crate) fn is_requested(&self) -> bool {
        self.state.lock().unwrap().requested.is_some()
    }
}

type CancellableWork<K, V> = Arc<dyn Fn(&K, &(dyn Fn() -> bool + Sync)) -> V + Send + Sync>;

/// Single-flight background lookup with cooperative cancellation (`AtomicU64` epoch) so heavy
/// operations like full-text `content:` search never block the UI thread and abort immediately
/// when the user types/pastes a new query or hides the palette.
pub(crate) struct CancellableLookup<K, V> {
    state: Arc<Mutex<LookupState<K, V>>>,
    epoch: Arc<AtomicU64>,
    work: CancellableWork<K, V>,
}

impl<K: Clone + Eq + Send + 'static, V: Send + Sync + 'static> CancellableLookup<K, V> {
    pub(crate) fn new(
        work: impl Fn(&K, &(dyn Fn() -> bool + Sync)) -> V + Send + Sync + 'static,
    ) -> Self {
        Self {
            state: Arc::new(Mutex::new(LookupState {
                running: false,
                generation: 0,
                requested: None,
                completed: None,
            })),
            epoch: Arc::new(AtomicU64::new(0)),
            work: Arc::new(work),
        }
    }

    pub(crate) fn get(&self, key: K, wake: &Wake) -> std::io::Result<Option<Arc<V>>> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.requested.as_ref() == Some(&key) {
            return Ok(state.completed.clone());
        }
        state.requested = Some(key);
        state.completed = None;
        let next_gen = state.generation.wrapping_add(1);
        state.generation = next_gen;
        self.epoch.store(next_gen, Ordering::Release);
        if state.running {
            return Ok(None);
        }
        state.running = true;
        let shared = Arc::clone(&self.state);
        let epoch = Arc::clone(&self.epoch);
        let wake = Arc::clone(wake);
        let work = Arc::clone(&self.work);
        let started = std::thread::Builder::new()
            .name("friday-content-search".into())
            .spawn(move || {
                loop {
                    let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                    let Some(key) = state.requested.clone() else {
                        state.running = false;
                        return;
                    };
                    let generation = state.generation;
                    drop(state);
                    let cancelled = || epoch.load(Ordering::Acquire) != generation;
                    let result = work(&key, &cancelled);
                    let mut state = shared.lock().unwrap_or_else(|e| e.into_inner());
                    if state.generation == generation {
                        state.completed = Some(Arc::new(result));
                        state.running = false;
                        drop(state);
                        wake();
                        return;
                    }
                }
            });
        if let Err(error) = started {
            state.running = false;
            state.requested = None;
            return Err(error);
        }
        Ok(None)
    }

    #[cfg(test)]
    pub(crate) fn is_requested(&self) -> bool {
        self.state.lock().unwrap().requested.is_some()
    }

    pub(crate) fn clear(&self) {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.requested.is_none() && state.completed.is_none() {
            return;
        }
        state.requested = None;
        state.completed = None;
        let next_gen = state.generation.wrapping_add(1);
        state.generation = next_gen;
        self.epoch.store(next_gen, Ordering::Release);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;
    use std::time::Duration;

    #[cfg(windows)]
    #[test]
    fn normalizes_drive_roots_unc_quotes_home_and_environment() {
        let home = Path::new(r"C:\Users\Test");
        for (query, expected, list_only) in [
            ("C:/", r"C:\", true),
            (
                r#""//server/share/folder/""#,
                r"\\server\share\folder\",
                true,
            ),
            (r"\\server\share", r"\\server\share", false),
            ("~/Desktop", r"C:\Users\Test\Desktop", false),
            (r"\\?\C:\Windows", r"\\?\C:\Windows", false),
        ] {
            let path = DirectPath::parse(query, Some(home)).unwrap();
            assert_eq!(path.path.as_os_str(), expected);
            assert_eq!(path.list_only, list_only);
        }
        let profile = std::env::var_os("USERPROFILE").unwrap();
        let expanded = DirectPath::parse(r"%USERPROFILE%\Desktop", None).unwrap();
        assert_eq!(expanded.path, PathBuf::from(profile).join("Desktop"));
        for query in [
            r"C:relative",
            r"\relative",
            r"\\server",
            "ext:md",
            "content:text",
        ] {
            assert!(DirectPath::parse(query, Some(home)).is_none(), "{query}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn trims_whitespace_inside_path_quotes() {
        let path = DirectPath::parse(r#"" C:\Windows ""#, None).unwrap();
        assert_eq!(path.path, Path::new(r"C:\Windows"));
    }

    #[cfg(windows)]
    #[test]
    fn accepts_wildcards_and_rejects_windows_invalid_path_characters() {
        for query in [r"C:\*.rs", r"C:\a?b", r"\\?\C:\a?b", r"C:\a<b>"] {
            assert!(DirectPath::parse(query, None).is_some(), "{query}");
        }
        for invalid in ('\0'..='\x1f').chain(['"', '|']) {
            let query = format!(r"C:\a{invalid}b");
            assert!(DirectPath::parse(&query, None).is_none(), "{query:?}");
        }
    }

    #[test]
    fn lookup_only_publishes_the_latest_request_after_a_slow_share() {
        let (wake_tx, wake_rx) = mpsc::channel();
        let wake: Wake = Arc::new(move || wake_tx.send(()).unwrap());
        let (started, wait_started) = mpsc::channel();
        let (release, wait_release) = mpsc::channel();
        let wait_release = Mutex::new(wait_release);
        let lookup = Lookup::<u8, u8>::new(move |key| {
            if *key == 1 {
                started.send(()).unwrap();
                wait_release.lock().unwrap().recv().unwrap();
            }
            *key
        });
        assert!(lookup.get(1, &wake).unwrap().is_none());
        wait_started.recv_timeout(Duration::from_secs(2)).unwrap();
        assert!(lookup.get(2, &wake).unwrap().is_none());
        release.send(()).unwrap();
        wake_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        assert_eq!(lookup.get(2, &wake).unwrap().as_deref(), Some(&2));
        assert!(wake_rx.try_recv().is_err());
    }
}
