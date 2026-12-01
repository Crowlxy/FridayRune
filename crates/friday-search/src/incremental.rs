//! ディレクトリの更新時刻で、一覧を読み直す場所を選ぶ（ADR-0066）。

use crate::crawler::{CrawlOptions, DEFAULT_EXCLUDED_DIR_NAMES};
use crate::index::{
    CrawlChildren, CrawlChildrenBuilder, DirNode, ItemKind, NO_PARENT, NO_PREV, PrevTree,
};
use rayon::prelude::*;
use std::path::Path;
use std::sync::OnceLock;
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Default)]
pub struct DirectoryCrawl {
    pub dirs: Vec<DirNode>,
    pub errors: usize,
    pub root_unreadable: bool,
    pub reread_dirs: usize,
    pub reused_dirs: usize,
}

/// NTFS のローカルドライブだけで時刻を使う。共有・未知の形式では全走査を維持する。
#[cfg(windows)]
pub fn cache_allowed(root: &str) -> bool {
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
        fn GetVolumeInformationW(
            root: *const u16,
            name: *mut u16,
            name_len: u32,
            serial: *mut u32,
            max_len: *mut u32,
            flags: *mut u32,
            format: *mut u16,
            format_len: u32,
        ) -> i32;
    }
    if root.starts_with(['\\', '/']) || root.as_bytes().get(1) != Some(&b':') {
        return false;
    }
    let drive: Vec<u16> = format!("{}\\", &root[..2])
        .encode_utf16()
        .chain([0])
        .collect();
    let mut format = [0u16; 32];
    // SAFETY: 入出力は終端と容量を持ち、任意の出力引数は NULL にする。
    (unsafe {
        GetDriveTypeW(drive.as_ptr()) == 3
            && GetVolumeInformationW(
                drive.as_ptr(),
                std::ptr::null_mut(),
                0,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                format.as_mut_ptr(),
                format.len() as u32,
            ) != 0
    }) && String::from_utf16_lossy(
        &format[..format.iter().position(|&c| c == 0).unwrap_or(format.len())],
    ) == "NTFS"
}
#[cfg(not(windows))]
pub fn cache_allowed(_root: &str) -> bool {
    false
}

/// 設定が変わったら保存済みの一覧を使わない。標準の除外名も指紋に含める。
pub fn fingerprint(options: &CrawlOptions) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hash = std::collections::hash_map::DefaultHasher::new();
    options.max_depth.hash(&mut hash);
    options.skip_hidden.hash(&mut hash);
    options.excluded_dir_names.hash(&mut hash);
    DEFAULT_EXCLUDED_DIR_NAMES.hash(&mut hash);
    hash.finish()
}

fn stamp(path: &Path) -> i64 {
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .and_then(|d| i64::try_from(d.as_nanos()).ok())
        .unwrap_or(0)
}

fn key(path: &Path) -> String {
    let mut s = path.to_string_lossy().into_owned();
    if !s.ends_with(['\\', '/']) {
        s.push(std::path::MAIN_SEPARATOR);
    }
    s
}

/// 走査専用プールを使い、ネットワーク I/O で検索のワーカーを塞がない。
pub fn crawl_directories(
    root: &Path,
    options: &CrawlOptions,
    prev: Option<&PrevTree>,
    now: SystemTime,
) -> DirectoryCrawl {
    static POOL: OnceLock<Option<rayon::ThreadPool>> = OnceLock::new();
    let pool = POOL.get_or_init(|| {
        rayon::ThreadPoolBuilder::new()
            .thread_name(|i| format!("friday-crawl-{i}"))
            .start_handler(|_| crate::crawler::lower_thread_priority())
            .build()
            .ok()
    });
    let before = now
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_nanos()).ok())
        .unwrap_or(0)
        .saturating_sub(2_000_000_000);
    let scan = || {
        walk(
            root,
            options,
            prev,
            prev.map_or(NO_PREV, PrevTree::root),
            0,
            before,
            key(root),
        )
    };
    // プールの生成失敗時は直列で走査する。
    match pool {
        Some(pool) => pool.install(scan),
        None => walk_serial(
            root,
            options,
            prev,
            prev.map_or(NO_PREV, PrevTree::root),
            0,
            before,
            key(root),
        ),
    }
}

type Children = CrawlChildren;

fn read_children(path: &Path, options: &CrawlOptions) -> std::io::Result<(Children, usize)> {
    let mut children = CrawlChildrenBuilder::default();
    let mut errors = 0;
    for entry in std::fs::read_dir(path)? {
        let entry = match entry {
            Ok(e) => e,
            Err(_) => {
                errors += 1;
                continue;
            }
        };
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = match entry.metadata() {
            Ok(m) => m,
            Err(_) => {
                errors += 1;
                continue;
            }
        };
        #[cfg(windows)]
        let hidden = {
            use std::os::windows::fs::MetadataExt;
            meta.file_attributes() & 2 != 0
        };
        #[cfg(not(windows))]
        let hidden = false;
        if options.skip_hidden && (hidden || name.starts_with('.')) {
            continue;
        }
        let ty = match entry.file_type() {
            Ok(t) => t,
            Err(_) => {
                errors += 1;
                continue;
            }
        };
        // 再解析ポイントへは降りない（従来の走査と同じ種別）。
        let kind = if ty.is_dir() && !ty.is_symlink() {
            ItemKind::Folder
        } else {
            ItemKind::File
        };
        children.push(&name, kind);
    }
    Ok((children.finish(), errors))
}

fn walk(
    path: &Path,
    options: &CrawlOptions,
    prev: Option<&PrevTree>,
    old: u32,
    depth: usize,
    trusted: i64,
    suffix: String,
) -> DirectoryCrawl {
    walk_impl(path, options, prev, old, depth, trusted, suffix, true)
}
fn walk_serial(
    path: &Path,
    options: &CrawlOptions,
    prev: Option<&PrevTree>,
    old: u32,
    depth: usize,
    trusted: i64,
    suffix: String,
) -> DirectoryCrawl {
    walk_impl(path, options, prev, old, depth, trusted, suffix, false)
}
#[allow(clippy::too_many_arguments)]
fn walk_impl(
    path: &Path,
    options: &CrawlOptions,
    prev: Option<&PrevTree>,
    old: u32,
    depth: usize,
    trusted: i64,
    suffix: String,
    parallel: bool,
) -> DirectoryCrawl {
    let mut result = DirectoryCrawl::default();
    let before = stamp(path);
    let reuse = old != NO_PREV
        && before > 0
        && before <= trusted
        && prev.is_some_and(|p| p.mtime(old) == before);
    let mut subs = Vec::new();
    let children = if reuse {
        result.reused_dirs = 1;
        if depth < options.max_depth {
            let p = prev.expect("前回の表がある");
            for &child in p.child_dirs(old) {
                let s = p.suffix(child);
                subs.push((
                    path.join(s.trim_end_matches(['\\', '/'])),
                    child,
                    s.to_owned(),
                ));
            }
        }
        None
    } else {
        result.reread_dirs = 1;
        let (children, errors) = match read_children(path, options) {
            Ok(r) => r,
            Err(_) => {
                result.errors = 1;
                result.root_unreadable = depth == 0;
                if depth > 0 {
                    // 行を落とすと、親が前回と同じ更新時刻で再利用されたとき、この下が二度と訪問されない。
                    // 更新時刻 0 の行を残して、次回に必ず読み直させる（前の内容があればそのまま使う）
                    result.dirs.push(DirNode {
                        parent: NO_PARENT,
                        suffix: suffix.into_boxed_str(),
                        mtime: 0,
                        prev: old,
                        children: if old == NO_PREV {
                            Some(Children::default())
                        } else {
                            None
                        },
                    });
                }
                return result;
            }
        };
        result.errors += errors;
        if depth < options.max_depth {
            for (name, kind) in children.iter() {
                if kind != ItemKind::Folder
                    || options
                        .excluded_dir_names
                        .iter()
                        .any(|x| x.eq_ignore_ascii_case(name))
                {
                    continue;
                }
                let mut s = name.to_string();
                s.push(std::path::MAIN_SEPARATOR);
                let child_old = if old == NO_PREV {
                    NO_PREV
                } else {
                    prev.and_then(|p| {
                        p.child_dirs(old)
                            .iter()
                            .copied()
                            .find(|&c| p.suffix(c) == s)
                    })
                    .unwrap_or(NO_PREV)
                };
                subs.push((path.join(name), child_old, s));
            }
        }
        Some(children)
    };
    // 読み取り中の変更・粗い時計・読み取りエラーを次回に持ち越さない。
    let mtime = if before > 0 && before <= trusted && result.errors == 0 && stamp(path) == before {
        before
    } else {
        0
    };
    result.dirs.push(DirNode {
        parent: NO_PARENT,
        suffix: suffix.into_boxed_str(),
        mtime,
        prev: old,
        children,
    });
    let scan = |(child, row, suffix): &(std::path::PathBuf, u32, String)| {
        walk_impl(
            child,
            options,
            prev,
            *row,
            depth + 1,
            trusted,
            suffix.clone(),
            parallel,
        )
    };
    let parts: Vec<_> = if parallel {
        subs.par_iter().map(scan).collect()
    } else {
        subs.iter().map(scan).collect()
    };
    for mut part in parts {
        let offset = result.dirs.len() as u32;
        for (i, node) in part.dirs.iter_mut().enumerate() {
            node.parent = if i == 0 { 0 } else { node.parent + offset };
        }
        result.dirs.extend(part.dirs);
        result.errors += part.errors;
        result.reread_dirs += part.reread_dirs;
        result.reused_dirs += part.reused_dirs;
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::crawler::{crawl, crawl_changed};
    use crate::index::{
        FULL_CRAWL_INTERVAL_SECS, Index, LegacySnapshot, PreparedCrawl, PreparedItems, Snapshot,
    };
    use std::fs;
    use std::time::Duration;

    struct Tree(std::path::PathBuf);
    impl Tree {
        fn new(name: &str) -> Self {
            let p = std::env::temp_dir()
                .join(format!("friday_incremental_{}_{name}", std::process::id()));
            fs::create_dir_all(p.join("a/b/c")).unwrap();
            fs::create_dir_all(p.join("node_modules/x")).unwrap();
            fs::write(p.join("top.testdata"), "").unwrap();
            fs::write(p.join("a/b/c/deep.testdata"), "").unwrap();
            Self(p)
        }
        fn source(&self) -> String {
            self.0.to_string_lossy().into_owned()
        }
    }
    impl Drop for Tree {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }
    fn ids(index: &Index) -> Vec<String> {
        let mut result: Vec<_> = (0..index.len())
            .map(|p| format!("{:?}\t{}", index.kind_at(p), index.item_at(p).path()))
            .collect();
        result.sort();
        result
    }
    fn baseline(tree: &Tree, options: &CrawlOptions) -> Vec<String> {
        let mut result: Vec<_> = crawl(&tree.0, options)
            .items
            .iter()
            .map(|i| format!("{:?}\t{}", i.kind, i.path()))
            .collect();
        result.sort();
        result
    }
    fn scan(
        tree: &Tree,
        index: &mut Index,
        options: &CrawlOptions,
        now: SystemTime,
    ) -> (usize, usize) {
        let unix = now.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        let plan = index.crawl_plan(&tree.source(), unix, fingerprint(options));
        let result = crawl_directories(&tree.0, options, plan.prev(), now);
        assert!(!result.root_unreadable);
        let stats = (result.reread_dirs, result.reused_dirs);
        index
            .apply_crawl(&tree.source(), PreparedCrawl::new(result.dirs, &plan, unix))
            .unwrap();
        assert_eq!(ids(index), baseline(tree, options));
        stats
    }

    #[test]
    fn 並列と直列の保存内容が一致する() {
        let tree = Tree::new("preorder");
        fs::create_dir_all(tree.0.join("別の枝/子/孫")).unwrap();
        fs::write(tree.0.join("別の枝/子/日本語😀.testdata"), "").unwrap();
        let now = SystemTime::now() + Duration::from_secs(30);
        let unix = now.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        for max_depth in [0, 1, 8] {
            let options = CrawlOptions {
                max_depth,
                ..Default::default()
            };
            let parallel = crawl_directories(&tree.0, &options, None, now);
            let serial = walk_serial(
                &tree.0,
                &options,
                None,
                NO_PREV,
                0,
                (now.duration_since(UNIX_EPOCH).unwrap().as_nanos() as i64) - 2_000_000_000,
                key(&tree.0),
            );
            assert_eq!(parallel.errors, serial.errors);
            assert_eq!(parallel.reread_dirs, serial.reread_dirs);
            let mut snapshots = Vec::new();
            for result in [parallel, serial] {
                let mut index = Index::new();
                let plan = index.crawl_plan(&tree.source(), unix, fingerprint(&options));
                index
                    .apply_crawl(&tree.source(), PreparedCrawl::new(result.dirs, &plan, unix))
                    .unwrap();
                assert_eq!(ids(&index), baseline(&tree, &options));
                snapshots.push(index.to_snapshot().encode().unwrap());
            }
            assert_eq!(snapshots[0], snapshots[1]);
        }
    }

    #[test]
    fn differential_scan_matches_full_scan_through_changes_and_restart() {
        let tree = Tree::new("changes");
        let options = CrawlOptions::default();
        let now = SystemTime::now() + Duration::from_secs(30);
        let mut index = Index::new();
        scan(&tree, &mut index, &options, now);
        assert_eq!(scan(&tree, &mut index, &options, now), (0, 4));
        let id = tree.0.join("top.testdata").to_string_lossy().into_owned();
        index.record_use(&id, "kind:file top", 100);
        index.set_pinned(&id, true);
        fs::write(tree.0.join("a/b/c/new.testdata"), "").unwrap();
        assert_eq!(scan(&tree, &mut index, &options, now).0, 1);
        fs::rename(tree.0.join("a/b"), tree.0.join("a/moved")).unwrap();
        scan(&tree, &mut index, &options, now);
        fs::remove_file(tree.0.join("a/moved/c/new.testdata")).unwrap();
        scan(&tree, &mut index, &options, now);
        let snap = index.to_snapshot().encode().unwrap();
        let mut restored = Index::new();
        restored.import_usage(index.export_usage());
        restored.import_learning(index.export_learning().to_vec());
        restored.load_snapshot(Snapshot::decode(&snap).unwrap());
        assert_eq!(scan(&tree, &mut restored, &options, now).0, 0);
        assert!(
            restored
                .usages()
                .get(restored.position_of(&id).unwrap())
                .pinned
        );
        assert_eq!(restored.export_learning()[0].query, "top");
        fs::remove_dir_all(tree.0.join("a/moved")).unwrap();
        scan(&tree, &mut restored, &options, now);
    }

    #[test]
    fn notifications_invalidate_cached_directories_and_preserve_usage() {
        let tree = Tree::new("notify");
        let options = CrawlOptions::default();
        let now = SystemTime::now() + Duration::from_secs(30);
        let mut index = Index::new();
        scan(&tree, &mut index, &options, now);
        let id = tree.0.join("top.testdata").to_string_lossy().into_owned();
        index.record_use(&id, "top", 100);
        fs::remove_file(&id).unwrap();
        let changes = crawl_changed(&tree.source(), std::slice::from_ref(&id), &options);
        index.replace_within(
            &tree.source(),
            &changes.scopes,
            PreparedItems::new(changes.items),
        );
        scan(&tree, &mut index, &options, now);
        assert_eq!(index.export_usage()[0].uses, 1);
        fs::write(&id, "").unwrap();
        let changes = crawl_changed(&tree.source(), std::slice::from_ref(&id), &options);
        index.replace_within(
            &tree.source(),
            &changes.scopes,
            PreparedItems::new(changes.items),
        );
        scan(&tree, &mut index, &options, now);
        assert_eq!(index.usages().get(index.position_of(&id).unwrap()).uses, 1);
    }

    #[test]
    fn settings_age_and_intervening_changes_reject_the_old_plan() {
        let tree = Tree::new("plans");
        let options = CrawlOptions::default();
        let now = SystemTime::now() + Duration::from_secs(30);
        let unix = now.duration_since(UNIX_EPOCH).unwrap().as_secs() as i64;
        let mut index = Index::new();
        scan(&tree, &mut index, &options, now);
        let plan = index.crawl_plan(&tree.source(), unix, fingerprint(&options));
        let result = crawl_directories(&tree.0, &options, plan.prev(), now);
        index.replace_within(&tree.source(), &[], PreparedItems::new(vec![]));
        assert!(
            index
                .apply_crawl(&tree.source(), PreparedCrawl::new(result.dirs, &plan, unix))
                .is_err()
        );
        let shallow = CrawlOptions {
            max_depth: 0,
            ..options.clone()
        };
        assert!(
            index
                .crawl_plan(&tree.source(), unix, fingerprint(&shallow))
                .is_full()
        );
        scan(&tree, &mut index, &shallow, now);
        scan(&tree, &mut index, &options, now);
        assert!(
            index
                .crawl_plan(
                    &tree.source(),
                    unix + FULL_CRAWL_INTERVAL_SECS,
                    fingerprint(&options)
                )
                .is_full()
        );
        assert!(
            index
                .crawl_plan(&tree.source(), unix - 1, fingerprint(&options))
                .is_full()
        );
    }

    #[test]
    fn legacy_snapshots_and_corrupt_directory_tables_are_handled() {
        let tree = Tree::new("legacy");
        let items = crawl(&tree.0, &CrawlOptions::default()).items;
        let legacy = LegacySnapshot {
            sources: vec![(tree.source(), items)],
        };
        let mut index = Index::new();
        index.load_snapshot(Snapshot::decode(&postcard::to_stdvec(&legacy).unwrap()).unwrap());
        assert_eq!(ids(&index), baseline(&tree, &CrawlOptions::default()));
        let now = SystemTime::now() + Duration::from_secs(30);
        scan(&tree, &mut index, &CrawlOptions::default(), now);
        let mut snap = index.to_snapshot();
        snap.sources[0].dirs[0].parent = 0;
        assert!(Snapshot::decode(&snap.encode().unwrap()).is_err());
        assert!(Snapshot::decode(b"FSN2").is_err());
    }

    #[test]
    fn recent_mtime_is_read_again_and_network_cache_is_disabled() {
        let tree = Tree::new("recent");
        let now = SystemTime::now();
        let mut index = Index::new();
        scan(&tree, &mut index, &CrawlOptions::default(), now);
        assert_eq!(scan(&tree, &mut index, &CrawlOptions::default(), now).1, 0);
        assert!(!cache_allowed(r"\\server\share"));
        assert!(!cache_allowed("relative"));
    }
}
