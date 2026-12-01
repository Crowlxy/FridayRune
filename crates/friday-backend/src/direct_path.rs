use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use friday_core::models::FileTypeFilter;
use friday_search::{index::ItemKind, ranking::Hit};

use crate::{Wake, matches_file_type_filter};

const LIMIT: usize = 200;

#[derive(Clone, PartialEq, Eq)]
pub(crate) struct DirectPath {
    path: PathBuf,
    list_only: bool,
}

impl DirectPath {
    pub(crate) fn parse(query: &str, home: Option<&Path>) -> Option<Self> {
        let text = query.trim();
        let text = text
            .strip_prefix('"')
            .and_then(|s| s.strip_suffix('"'))
            .unwrap_or(text);
        let text = if let Some(rest) = text.strip_prefix("~/").or_else(|| text.strip_prefix("~\\"))
        {
            home?.join(rest).into_os_string().into_string().ok()?
        } else {
            expand_environment(text)
        };
        if text.contains(['*', '?', '"', '\0', '\r', '\n']) {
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
                return list(&self.path, "", filter);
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
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        let path = entry.path();
        let is_dir = kind.is_dir() || (kind.is_symlink() && path.is_dir());
        let item = hit(&path, name.clone(), is_dir);
        if matches_file_type_filter(&item, filter) {
            best.insert((!is_dir, folded, name), item);
            if best.len() > LIMIT {
                best.pop_last();
            }
        }
    }
    best.into_values().collect()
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
    requested: Option<K>,
    completed: Option<Arc<V>>,
}

impl<K: Clone + Eq + Send + 'static, V: Send + Sync + 'static> Lookup<K, V> {
    pub(crate) fn new(work: impl Fn(&K) -> V + Send + Sync + 'static) -> Self {
        Self {
            state: Arc::new(Mutex::new(LookupState {
                running: false,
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
                    drop(state);
                    let result = work(&key);
                    let mut state = shared.lock().unwrap();
                    if state.requested.as_ref() == Some(&key) {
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
    }

    pub(crate) fn is_requested(&self) -> bool {
        self.state.lock().unwrap().requested.is_some()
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
            r"C:\*.rs",
            "ext:md",
            "content:text",
        ] {
            assert!(DirectPath::parse(query, Some(home)).is_none(), "{query}");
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
