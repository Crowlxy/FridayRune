//! 登録フォルダの走査。
//!
//! 提案書 §12: ローカル・UNC を問わずディレクトリを走査して `Item` を作る。
//! 変更監視から届いた変わった場所だけを走査し直す `crawl_changed` もここに置く（ADR-0042）。

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs::Metadata;
use std::io::{self, ErrorKind};
use std::path::Path;
use std::sync::{Arc, OnceLock};

use jwalk::{Parallelism, WalkDir};
use rayon::ThreadPool;

use crate::index::{Item, ItemKind};

pub const DEFAULT_EXCLUDED_DIR_NAMES: [&str; 8] = [
    "$RECYCLE.BIN",
    "System Volume Information",
    "node_modules",
    ".git",
    "AppData",
    "obj",
    "bin",
    "target",
];

/// 走査の設定。
#[derive(Debug, Clone)]
pub struct CrawlOptions {
    /// ルートを 0 とした深さの上限。0 ならルート直下のみ
    pub max_depth: usize,
    /// この名前のディレクトリには入らない（大文字小文字を区別しない）
    pub excluded_dir_names: Vec<String>,
    /// 隠し属性（Windows）・`.` 始まりのエントリを除外する
    pub skip_hidden: bool,
}

impl Default for CrawlOptions {
    fn default() -> Self {
        Self {
            max_depth: 6,
            excluded_dir_names: DEFAULT_EXCLUDED_DIR_NAMES
                .iter()
                .map(|s| (*s).to_owned())
                .collect(),
            skip_hidden: true,
        }
    }
}

/// 走査結果。
#[derive(Debug, Default)]
pub struct CrawlResult {
    pub items: Vec<Item>,
    /// 読み取れなかったディレクトリ数（権限なし等）。エラーにはせず数だけ返す
    pub errors: usize,
    /// `root` 自身を読めなかった（共有フォルダに届かない・権限なし等）。
    /// このとき `items` は空だが「中身が 0 件」ではないので、呼び出し側は前の項目を残す
    pub root_unreadable: bool,
}

/// 走査のスレッドを通常より低い優先度にする（ADR-0196）。
/// 共有フォルダの走査は分単位で続き、全コアに散る。入力・描画・検索のスレッドより先に CPU を取らないようにする。
/// 空いているコアでは同じ速さで走る。失敗しても走査は続ける。
#[cfg(windows)]
pub(crate) fn lower_thread_priority() {
    const THREAD_PRIORITY_BELOW_NORMAL: i32 = -1;
    unsafe extern "system" {
        fn GetCurrentThread() -> isize;
        fn SetThreadPriority(thread: isize, priority: i32) -> i32;
    }
    // SAFETY: 疑似ハンドルを呼び出したスレッド自身に使うだけ。
    unsafe {
        SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL);
    }
}
#[cfg(not(windows))]
pub(crate) fn lower_thread_priority() {}

/// 走査専用のスレッドプール。
///
/// jwalk の既定は rayon の共有プールで、走査の間ずっとワーカーを抱える。検索（ranking の並列処理）も同じプールを使うので、
/// 共有フォルダの長い走査の間は検索が待たされ、逆にプールが 1 秒埋まっていると走査が始められず空の結果になる（全件が消える）。
/// 別のプールにして両方を避ける。作れなければ共有プールに戻す。
pub(crate) fn crawl_pool() -> Option<&'static Arc<ThreadPool>> {
    static POOL: OnceLock<Option<Arc<ThreadPool>>> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 8))
            .unwrap_or(4);
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .thread_name(|i| format!("friday-crawl-{i}"))
            .start_handler(|_| lower_thread_priority())
            .build()
            .ok()
            .map(Arc::new)
    })
    .as_ref()
}

fn parallelism() -> Parallelism {
    match crawl_pool() {
        Some(pool) => Parallelism::RayonExistingPool {
            pool: Arc::clone(pool),
            busy_timeout: None,
        },
        None => Parallelism::RayonDefaultPool {
            busy_timeout: std::time::Duration::from_secs(1),
        },
    }
}

/// フォルダ `dir` の子のうち、隠し属性を持つものの名前（`desktop.ini`・`Thumbs.db`・`$Recycle.Bin` など）。
///
/// jwalk の `skip_hidden` は名前が `.` で始まるものしか見ず、jwalk の `DirEntry` は属性を持たない。
/// 1 件ずつ属性を引くとファイルごとに問い合わせが増える（共有フォルダでは 1 件ごとに往復になる）ので、
/// フォルダの一覧をもう一度読んでまとめて得る。Windows の一覧は属性を含むので、1 件ごとの問い合わせは無い。
/// システム属性だけのもの（隠し属性なし）はエクスプローラーも既定で表示するので残す。
#[cfg(windows)]
fn hidden_names(dir: &Path) -> HashSet<OsString> {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    let Ok(entries) = std::fs::read_dir(dir) else {
        // 読めなければ除かない（jwalk 側の読み取りの結果に任せる）
        return HashSet::new();
    };
    entries
        .flatten()
        .filter(|entry| {
            entry
                .metadata()
                .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
        })
        .map(|entry| entry.file_name())
        .collect()
}

/// Windows 以外に隠し属性は無い（`.` 始まりは jwalk が除く）。
#[cfg(not(windows))]
fn hidden_names(_dir: &Path) -> HashSet<OsString> {
    HashSet::new()
}

/// `root` 以下を走査して `Item` を作る。`root` 自身は含めない。
/// ネットワークパスで時間がかかるため、呼び出し側はバックグラウンドで実行すること。
pub fn crawl(root: &Path, options: &CrawlOptions) -> CrawlResult {
    crawl_with(root, options, hidden_names)
}

/// `crawl` の本体。隠し属性の読み取りを差し替えられる（テストは Windows 以外でも除外の経路を通す）。
fn crawl_with(
    root: &Path,
    options: &CrawlOptions,
    hidden: fn(&Path) -> HashSet<OsString>,
) -> CrawlResult {
    // 走査の前に 1 度だけ読んでみる。jwalk はルートを読めなくてもエラーを数えるだけで
    // 空の結果を返すので、そのまま差し替えるとフォルダの項目が全部消える
    if std::fs::read_dir(root).is_err() {
        return CrawlResult {
            root_unreadable: true,
            ..CrawlResult::default()
        };
    }
    let mut result = CrawlResult::default();
    for entry in walker(root, options, hidden) {
        let entry = match entry {
            Ok(e) => e,
            Err(e) => {
                // 先の確認のあとで読めなくなった（接続が切れた等）。
                // スレッドプールが空かずに走査を始められなかったときも、結果は空だが中身が 0 件ではない
                if e.path() == Some(root) || e.is_busy() {
                    result.root_unreadable = true;
                }
                result.errors += 1;
                continue;
            }
        };
        if entry.depth() != 0 {
            result.items.push(item_for_entry(&entry));
        }
    }
    result
}

fn walker(root: &Path, options: &CrawlOptions, hidden: fn(&Path) -> HashSet<OsString>) -> WalkDir {
    let excluded: Vec<String> = options
        .excluded_dir_names
        .iter()
        .map(|s| s.to_lowercase())
        .collect();
    let skip_hidden = options.skip_hidden;

    WalkDir::new(root)
        .parallelism(parallelism())
        .max_depth(options.max_depth + 1)
        .skip_hidden(options.skip_hidden)
        .follow_links(false)
        .process_read_dir(move |depth, path, _state, children| {
            // 隠し属性のものは項目にせず、中にも入らない。depth が None の呼び出しはルート自身なので除かない
            // （隠しフォルダを登録した場合も走査する）
            if skip_hidden && depth.is_some() {
                let names = hidden(path);
                if !names.is_empty() {
                    children.retain(
                        |child| !matches!(child, Ok(entry) if names.contains(&entry.file_name)),
                    );
                }
            }
            // 除外ディレクトリには入らない
            for child in children.iter_mut().flatten() {
                if child.file_type().is_dir() {
                    let name = child.file_name().to_string_lossy().to_lowercase();
                    if excluded.contains(&name) {
                        child.read_children_path = None;
                    }
                }
            }
        })
}

fn item_for_entry(entry: &jwalk::DirEntry<((), ())>) -> Item {
    let kind = if entry.file_type().is_dir() {
        ItemKind::Folder
    } else {
        ItemKind::File
    };
    Item::at_path(kind, entry.path().to_string_lossy().into_owned())
}

/// 範囲内で読めない場所があれば、部分結果で既存の索引を上書きしない。
fn walk_changed_scope(path: &Path, options: &CrawlOptions) -> io::Result<Vec<Item>> {
    let mut items = Vec::new();
    for entry in walker(path, options, hidden_names) {
        let mut entry = match entry {
            Ok(entry) => entry,
            Err(error) => {
                // パスの無い列挙エラーでは、どの場所が消えたか確認できない。
                if error
                    .io_error()
                    .is_some_and(|e| e.kind() == ErrorKind::NotFound)
                    && let Some(missing) = error.path()
                {
                    if missing == path {
                        return Err(io::Error::new(ErrorKind::NotFound, error));
                    }
                    continue;
                }
                return Err(io::Error::other(error));
            }
        };
        // jwalk はディレクトリの read_dir エラーを項目に格納して返す。
        if let Some(error) = entry.read_children_error.take() {
            let kind = error.io_error().map_or(ErrorKind::Other, io::Error::kind);
            if entry.depth() != 0 && kind == ErrorKind::NotFound {
                continue;
            }
            return Err(io::Error::new(kind, error));
        }
        if entry.depth() != 0 {
            items.push(item_for_entry(&entry));
        }
    }
    Ok(items)
}

/// 変わった場所だけを走査し直した結果。
#[derive(Debug, Default)]
pub struct ChangedCrawl {
    /// 差し替える範囲（その場所と配下）。インデックスはこの範囲の項目を外してから `items` を入れる
    pub scopes: Vec<String>,
    /// 範囲の中に今ある項目
    pub items: Vec<Item>,
    pub errors: usize,
    /// `root` 自身を読めなかった。消えたのか届かないだけなのか分からないので、呼び出し側は何も差し替えない
    pub root_unreadable: bool,
}

/// `root` の下で変わった場所（作られた・消えた・名前が変わったファイルやフォルダ）だけを走査し直す。
///
/// 場所ごとに「その場所と配下」を範囲とし、範囲に今ある項目を [`crawl`] と同じ規則（深さ・除外・隠し）で集める。
/// 消えた場所は範囲だけを返す（項目は 0 件）。一時的に読めない場所を含む範囲は差し替えを保留する。
/// `root` の外の場所と `root` 自身は無視する（全体を差し替えるなら `crawl` を使う）。
pub fn crawl_changed(root: &str, changed: &[String], options: &CrawlOptions) -> ChangedCrawl {
    crawl_changed_with(
        root,
        changed,
        options,
        is_hidden,
        |p| std::fs::symlink_metadata(p),
        walk_changed_scope,
    )
}

fn crawl_changed_with(
    root: &str,
    changed: &[String],
    options: &CrawlOptions,
    hidden: fn(&Path) -> bool,
    metadata: impl Fn(&Path) -> io::Result<Metadata>,
    scan: impl Fn(&Path, &CrawlOptions) -> io::Result<Vec<Item>>,
) -> ChangedCrawl {
    if std::fs::read_dir(root).is_err() {
        return ChangedCrawl {
            root_unreadable: true,
            ..ChangedCrawl::default()
        };
    }
    let excluded_names: Vec<String> = options
        .excluded_dir_names
        .iter()
        .map(|s| s.to_lowercase())
        .collect();
    let excluded = |name: &str| excluded_names.contains(&name.to_lowercase());

    // 範囲はパスの組み立て直し（`crawl` の項目と同じ書き方）をしてから、入れ子を除く
    let mut scopes = Vec::new();
    for path in changed {
        let Some(relative) = relative_to(root, path) else {
            continue;
        };
        let segments: Vec<&str> = relative
            .split(['\\', '/'])
            .filter(|s| !s.is_empty())
            .collect();
        // 項目があるのはルートを 0 として深さ max_depth + 1 まで
        if segments.is_empty() || segments.len() > options.max_depth + 1 {
            continue;
        }
        let mut full = std::path::PathBuf::from(root);
        full.extend(&segments);
        scopes.push(full.to_string_lossy().into_owned());
    }
    let scopes = crate::index::outermost_scopes(scopes);

    let mut result = ChangedCrawl::default();
    for scope in scopes {
        let path = Path::new(&scope);
        let segments: Vec<&str> = relative_to(root, &scope)
            .unwrap_or_default()
            .split(['\\', '/'])
            .filter(|s| !s.is_empty())
            .collect();
        let depth = segments.len();
        let Some((last, ancestors)) = segments.split_last() else {
            continue;
        };
        // 除外したフォルダの中と、隠したもの（`.` 始まり・隠し属性）の中には項目が無い
        if ancestors.iter().any(|name| excluded(name))
            || (options.skip_hidden && segments.iter().any(|name| name.starts_with('.')))
        {
            result.scopes.push(scope);
            continue;
        }
        let meta = match metadata(path) {
            Ok(meta) => meta,
            Err(e) => {
                if e.kind() == ErrorKind::NotFound {
                    result.scopes.push(scope);
                } else {
                    result.errors += 1;
                }
                continue;
            }
        };
        if options.skip_hidden
            && std::iter::successors(Some(path), |p| p.parent())
                .take(depth)
                .any(hidden)
        {
            result.scopes.push(scope);
            continue;
        }
        let kind = if meta.is_dir() {
            ItemKind::Folder
        } else {
            ItemKind::File
        };
        let children = if meta.is_dir() && !excluded(last) && depth <= options.max_depth {
            match scan(
                path,
                &CrawlOptions {
                    max_depth: options.max_depth - depth,
                    ..options.clone()
                },
            ) {
                Ok(items) => items,
                Err(e) => {
                    if e.kind() == ErrorKind::NotFound {
                        result.scopes.push(scope);
                    } else {
                        result.errors += 1;
                    }
                    continue;
                }
            }
        } else {
            Vec::new()
        };
        result.items.push(Item::at_path(kind, scope.clone()));
        result.items.extend(children);
        result.scopes.push(scope);
    }
    result
}

/// `path` の `root` からの相対部分。`root` の外なら None。大文字小文字を区別しない（Windows のパス）。
fn relative_to<'a>(root: &str, path: &'a str) -> Option<&'a str> {
    let root = root.trim_end_matches(['\\', '/']);
    let head = path.get(..root.len())?;
    if !head.eq_ignore_ascii_case(root) && head.to_lowercase() != root.to_lowercase() {
        return None;
    }
    let rest = &path[root.len()..];
    (rest.is_empty() || rest.starts_with(['\\', '/'])).then_some(rest)
}

/// 隠し属性を持つか。システム属性だけのものは隠さない（`hidden_names` と同じ）。
#[cfg(windows)]
fn is_hidden(path: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
}

#[cfg(not(windows))]
fn is_hidden(_path: &Path) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_tree(name: &str) -> std::path::PathBuf {
        // テストは並列に走るため、テスト名を含めて一意にする
        let root = std::env::temp_dir().join(format!("friday_crawl_{}_{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a/b/c")).unwrap();
        fs::create_dir_all(root.join("node_modules/x")).unwrap();
        fs::write(root.join("top.txt"), "").unwrap();
        fs::write(root.join("a/one.xlsx"), "").unwrap();
        fs::write(root.join("a/b/two.csv"), "").unwrap();
        fs::write(root.join("a/b/c/three.md"), "").unwrap();
        fs::write(root.join("node_modules/x/ignored.js"), "").unwrap();
        root
    }

    #[test]
    fn crawls_files_and_folders_with_depth_limit() {
        let root = temp_tree("depth");
        let r = crawl(
            &root,
            &CrawlOptions {
                max_depth: 1,
                ..Default::default()
            },
        );
        let names: Vec<&str> = r.items.iter().map(|i| i.name()).collect();
        assert!(names.contains(&"top.txt"));
        assert!(names.contains(&"a"));
        assert!(names.contains(&"one.xlsx"));
        assert!(names.contains(&"b"));
        assert!(!names.contains(&"two.csv"), "深さ 2 は含めない");
        assert!(
            !names.contains(&"ignored.js"),
            "除外ディレクトリには入らない"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn folder_kind_is_set() {
        let root = temp_tree("kind");
        let r = crawl(&root, &CrawlOptions::default());
        let a = r.items.iter().find(|i| i.name() == "a").unwrap();
        assert_eq!(a.kind, ItemKind::Folder);
        let f = r.items.iter().find(|i| i.name() == "three.md").unwrap();
        assert_eq!(f.kind, ItemKind::File);
        let _ = fs::remove_dir_all(&root);
    }

    fn hide_top_and_a(dir: &Path) -> HashSet<OsString> {
        let mut names = HashSet::new();
        // ルート直下の top.txt と a だけを隠し属性とみなす。ルート自身の名前も入れて、ルートが除かれないことを確かめる
        if dir
            .file_name()
            .is_some_and(|n| n.to_string_lossy().ends_with("_hidden"))
        {
            names.insert(OsString::from("top.txt"));
            names.insert(OsString::from("a"));
        } else {
            names.insert(OsString::from(format!(
                "friday_crawl_{}_hidden",
                std::process::id()
            )));
        }
        names
    }

    #[test]
    fn hidden_entries_are_skipped_with_their_contents() {
        let root = temp_tree("hidden");
        let r = crawl_with(&root, &CrawlOptions::default(), hide_top_and_a);
        let names: Vec<&str> = r.items.iter().map(|i| i.name()).collect();
        assert!(!names.contains(&"top.txt"), "隠し属性のファイルは除く");
        assert!(!names.contains(&"a"), "隠し属性のフォルダは除く");
        assert!(!names.contains(&"three.md"), "隠しフォルダの中にも入らない");
        assert!(names.contains(&"node_modules"), "ルート自身は除かない");
        assert!(!r.root_unreadable);
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn hidden_entries_are_kept_when_not_skipping() {
        let root = temp_tree("hidden_kept");
        let options = CrawlOptions {
            skip_hidden: false,
            ..Default::default()
        };
        let r = crawl_with(&root, &options, |_| {
            HashSet::from([OsString::from("top.txt")])
        });
        assert!(r.items.iter().any(|i| i.name() == "top.txt"));
        let _ = fs::remove_dir_all(&root);
    }

    /// 項目の ID を並べ替えたもの。
    fn sorted_ids<'a>(items: impl Iterator<Item = &'a Item>) -> Vec<String> {
        let mut ids: Vec<String> = items.map(|i| i.id().to_owned()).collect();
        ids.sort();
        ids
    }

    #[test]
    fn changed_places_rescanned_match_a_full_crawl() {
        use crate::index::{Index, PreparedItems};

        let root = temp_tree("changed");
        let options = CrawlOptions {
            max_depth: 2,
            ..CrawlOptions::default()
        };
        let root_str = root.to_string_lossy().into_owned();
        let mut idx = Index::new();
        idx.replace_source(&root_str, crawl(&root, &options).items);
        idx.record_use(&root.join("top.txt").to_string_lossy(), "", 1);

        // フォルダの移入・削除・改名・隠し・除外・深さの外
        fs::create_dir_all(root.join("a/new/deep/deeper")).unwrap();
        fs::write(root.join("a/new/n.txt"), "").unwrap();
        fs::write(root.join("a/new/deep/d.txt"), "").unwrap();
        fs::write(root.join("a/new/deep/deeper/too_deep.txt"), "").unwrap();
        fs::remove_dir_all(root.join("a/b")).unwrap();
        fs::rename(root.join("top.txt"), root.join("Top2.txt")).unwrap();
        fs::create_dir_all(root.join(".hidden")).unwrap();
        fs::write(root.join(".hidden/x.txt"), "").unwrap();
        fs::write(root.join("node_modules/y.js"), "").unwrap();
        fs::create_dir_all(root.join("bin")).unwrap();
        fs::write(root.join("bin/tool.exe"), "").unwrap();
        let changed: Vec<String> = [
            "a/new",
            "a/new/n.txt", // 親と一緒に届く通知
            "a/new/deep/d.txt",
            "a/new/deep/deeper/too_deep.txt",
            "a/b",
            "top.txt",
            "Top2.txt",
            ".hidden",
            ".hidden/x.txt",
            "node_modules/y.js",
            "bin",
        ]
        .iter()
        .map(|p| root.join(p).to_string_lossy().replace('/', "\\"))
        .chain([
            root_str.clone(),                        // ルート自身は無視する
            r"C:\__friday_elsewhere__\x".to_owned(), // ルートの外も無視する
        ])
        .collect();

        let changes = crawl_changed(&root_str, &changed, &options);
        assert!(!changes.root_unreadable);
        idx.replace_within(
            &root_str,
            &changes.scopes,
            PreparedItems::new(changes.items),
        );

        let full = crawl(&root, &options);
        assert_eq!(
            sorted_ids(
                (0..idx.len())
                    .map(|p| idx.item_at(p))
                    .collect::<Vec<_>>()
                    .iter()
            ),
            sorted_ids(full.items.iter()),
            "差分で取り込んだ結果は全体の走査と同じ"
        );
        for p in 0..idx.len() {
            let item = idx.item_at(p);
            let pos = idx.position_of(item.id()).unwrap();
            assert_eq!(idx.item_at(pos).id(), item.id(), "ID で引ける");
        }
        // 範囲から外れた項目の実績は保留に残る
        assert_eq!(idx.export_usage().len(), 1);
    }

    #[test]
    fn nothing_changes_when_the_root_is_unreachable() {
        let r = crawl_changed(
            r"C:\__friday_no_such_dir__",
            &[r"C:\__friday_no_such_dir__\a".to_owned()],
            &CrawlOptions::default(),
        );
        assert!(r.root_unreadable);
        assert!(r.scopes.is_empty() && r.items.is_empty());
    }

    #[test]
    fn a_place_under_a_hidden_folder_is_not_added() {
        let root = temp_tree("changed_hidden");
        let root_str = root.to_string_lossy().into_owned();
        let changed = vec![root.join("a").join("b").to_string_lossy().into_owned()];
        let r = crawl_changed_with(
            &root_str,
            &changed,
            &CrawlOptions::default(),
            |p| p.file_name().is_some_and(|n| n == "a"),
            |p| fs::symlink_metadata(p),
            walk_changed_scope,
        );
        assert_eq!(r.scopes, changed, "範囲は外す");
        assert!(r.items.is_empty(), "隠したフォルダの中は足さない");
    }

    #[test]
    fn changed_metadata_errors_preserve_unverified_entries_and_remove_missing_ones() {
        use crate::index::{Index, PreparedItems};

        let root = temp_tree("metadata_errors");
        let root_str = root.to_str().unwrap();
        let options = CrawlOptions::default();
        let unreadable = root.join("top.txt");
        let removed = root.join("a").join("one.xlsx");
        let mut index = Index::new();
        index.replace_source(root_str, crawl(&root, &options).items);
        fs::remove_file(&removed).unwrap();
        let changed = [
            unreadable.to_str().unwrap().into(),
            removed.to_str().unwrap().into(),
        ];
        let result = crawl_changed_with(
            root_str,
            &changed,
            &options,
            is_hidden,
            |path| {
                if path == unreadable {
                    Err(ErrorKind::PermissionDenied.into())
                } else {
                    fs::symlink_metadata(path)
                }
            },
            walk_changed_scope,
        );
        assert_eq!(result.errors, 1);
        assert_eq!(result.scopes, changed[1..]);
        index.replace_within(root_str, &result.scopes, PreparedItems::new(result.items));
        assert!(index.position_of(unreadable.to_str().unwrap()).is_some());
        assert!(index.position_of(removed.to_str().unwrap()).is_none());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn changed_directory_errors_preserve_the_scope_unless_it_is_missing() {
        use crate::index::{Index, PreparedItems};

        let root = temp_tree("directory_errors");
        let root_str = root.to_str().unwrap();
        let options = CrawlOptions::default();
        let directory = root.join("a");
        let changed = [directory.to_str().unwrap().into()];
        let mut index = Index::new();
        index.replace_source(root_str, crawl(&root, &options).items);
        for (kind, keep) in [(ErrorKind::Other, true), (ErrorKind::NotFound, false)] {
            let result = crawl_changed_with(
                root_str,
                &changed,
                &options,
                is_hidden,
                |path| fs::symlink_metadata(path),
                |path, options| {
                    if kind == ErrorKind::NotFound {
                        fs::remove_dir_all(path).unwrap();
                        walk_changed_scope(path, options)
                    } else {
                        Err(kind.into())
                    }
                },
            );
            assert_eq!(result.errors, usize::from(keep));
            assert_eq!(result.scopes.is_empty(), keep);
            assert!(result.items.is_empty());
            index.replace_within(root_str, &result.scopes, PreparedItems::new(result.items));
            for path in [&directory, &directory.join("b").join("two.csv")] {
                assert_eq!(index.position_of(path.to_str().unwrap()).is_some(), keep);
            }
        }
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn missing_root_yields_no_items() {
        let r = crawl(
            Path::new(r"C:\__friday_no_such_dir__"),
            &CrawlOptions::default(),
        );
        assert!(r.items.is_empty());
    }

    #[test]
    fn unreadable_root_is_reported() {
        let root =
            std::env::temp_dir().join(format!("friday_crawl_{}_missing", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        let result = crawl(&root, &CrawlOptions::default());
        assert!(result.root_unreadable);
        assert!(result.items.is_empty());
    }

    #[test]
    fn empty_root_is_readable() {
        let root = std::env::temp_dir().join(format!("friday_crawl_{}_empty", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).unwrap();
        let result = crawl(&root, &CrawlOptions::default());
        assert!(!result.root_unreadable);
        assert!(result.items.is_empty());
        let _ = fs::remove_dir_all(&root);
    }
}
