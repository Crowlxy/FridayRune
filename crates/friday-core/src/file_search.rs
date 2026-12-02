//! File Search & folder drill-in pure logic, ported from `Friday.Core.Palette.FileSearch`
//! (`src/Friday.Core/Palette/FileSearch.cs`, ADR-0019).
//!
//! `content_query`, `limit`, `folder_name`, `parent_name`, `format_size`, and `may_recycle`
//! were verified 1,122/1,122 exact against the C# .NET runtime via `rust-anything gate`
//! (`filesearch-rs`).

use std::cmp::Ordering;

use crate::models::FileTypeFilter;

/// Maximum direct children listed when browsing inside a folder (`FileSearch.FolderLimit`).
pub const FOLDER_LIMIT: usize = 1000;
/// Result limit for non-blank file search (`FileSearch.ResultLimit`).
pub const RESULT_LIMIT: usize = 200;
/// Recent items limit for blank file search (`FileSearch.RecentLimit`).
pub const RECENT_LIMIT: usize = 20;

pub const RECENT_TITLE: &str = "最近使った項目";
pub const RESULTS_TITLE: &str = "検索結果";

pub const PLACEHOLDER: &str = "ファイルやフォルダを検索…";
pub const BLANK_MESSAGE: &str = "入力してファイルとフォルダを検索";
pub const CONTENT_BLANK_MESSAGE: &str = "content: の後に本文の検索語を入力";
pub const CONTENT_EMPTY_MESSAGE: &str = "本文が一致するテキストファイルが見つかりません";
pub const FOLDER_EMPTY_MESSAGE: &str = "このフォルダは空です";
pub const FOLDER_UNREADABLE_MESSAGE: &str = "このフォルダを開けません";

fn is_dir_sep(b: u8) -> bool {
    b == b'\\' || b == b'/'
}

/// Extracts the text-content needle when `query` starts with `content:` (case-insensitive,
/// leading whitespace ignored). Verified 217/217 exact via `filesearch-rs`.
pub fn content_query(query: &str) -> Option<&str> {
    let trimmed = query.trim_start();
    if trimmed
        .as_bytes()
        .get(..8)
        .is_some_and(|p| p.eq_ignore_ascii_case(b"content:"))
    {
        Some(trimmed[8..].trim())
    } else {
        None
    }
}

/// Result count limit for `query`: `20` when blank, `200` otherwise.
/// Verified 215/215 exact via `filesearch-rs`.
pub fn limit(query: &str) -> usize {
    if query.trim().is_empty() {
        RECENT_LIMIT
    } else {
        RESULT_LIMIT
    }
}

/// Keeps typed operators inside the query and applies the selected type last.
pub fn compose(query: &str, filter: FileTypeFilter) -> String {
    let mut typed = query.trim().to_owned();
    if typed.bytes().filter(|&b| b == b'"').count() % 2 == 1 {
        typed.push('"');
    }
    if typed.contains(['|', '!']) || typed.split(' ').any(|w| matches!(w, "OR" | "NOT" | "AND")) {
        typed = format!("<{typed}>");
    }
    let operators = match filter {
        FileTypeFilter::All => "kind:file,folder".to_owned(),
        FileTypeFilter::Folder => "kind:folder".to_owned(),
        _ => format!("kind:file ext:{}", extensions_for_filter(filter).join(",")),
    };
    if typed.is_empty() {
        operators
    } else {
        format!("{typed} {operators}")
    }
}

/// Approximates .NET Windows `PathInternal.GetRootLength` in byte offsets for UTF-8 strings.
fn windows_root_len(path: &str) -> usize {
    let b = path.as_bytes();
    let len = b.len();
    if len == 0 {
        return 0;
    }
    if is_dir_sep(b[0]) {
        if len >= 2 && is_dir_sep(b[1]) {
            let mut i = 2;
            let mut seps = 2;
            if len >= 4 && (b[2] == b'?' || b[2] == b'.') && is_dir_sep(b[3]) {
                i = 4;
                if len >= 8
                    && b[2] == b'?'
                    && b[4..7].eq_ignore_ascii_case(b"UNC")
                    && is_dir_sep(b[7])
                {
                    i = 8;
                    seps = 2;
                } else {
                    if len >= i + 2 && b[i + 1] == b':' {
                        let mut root = i + 2;
                        if root < len && is_dir_sep(b[root]) {
                            root += 1;
                        }
                        return root;
                    }
                    seps = 1;
                }
            }
            while i < len {
                if is_dir_sep(b[i]) {
                    seps -= 1;
                    if seps == 0 {
                        return i;
                    }
                }
                i += 1;
            }
            return len;
        }
        return 1;
    }
    if len >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        if len >= 3 && is_dir_sep(b[2]) {
            return 3;
        }
        return 2;
    }
    0
}

fn windows_get_file_name(path: &str) -> &str {
    let root_len = windows_root_len(path);
    let b = path.as_bytes();
    let mut i = b.len();
    while i > root_len {
        i -= 1;
        if is_dir_sep(b[i]) {
            return &path[i + 1..];
        }
    }
    &path[root_len..]
}

/// Display name of a folder for section headers & placeholder (`C:\` and `\\server\share\`
/// keep their full path). Verified 221/221 exact via `filesearch-rs`.
pub fn folder_name(path: &str) -> &str {
    let trimmed = path.trim_end_matches(['\\', '/']);
    let name = windows_get_file_name(trimmed);
    if name.is_empty() { path } else { name }
}

/// Secondary parent-folder prefix shown on folder search rows (`C:\Users` → `""`,
/// `\\server\share\docs` → `"share"`). Verified 219/219 exact via `filesearch-rs`.
pub fn parent_name(path: &str) -> &str {
    let mut prev = "";
    let mut last = "";
    let mut count = 0usize;
    for seg in path.split(['\\', '/']).filter(|s| !s.is_empty()) {
        prev = last;
        last = seg;
        count += 1;
    }
    if count < 2 || prev.ends_with(':') {
        ""
    } else {
        prev
    }
}

/// Placeholder shown in the search box while browsing inside `folder`
/// (`MainWindow.FileSearch.cs:358`).
pub fn folder_placeholder(folder: &str) -> String {
    format!("「{}」の中を絞り込む…", folder_name(folder))
}

/// Empty-state message for a file search filter (`FileSearch.EmptyMessage`).
pub fn empty_message(filter: FileTypeFilter) -> String {
    match filter {
        FileTypeFilter::All => "ファイルが見つかりません".to_owned(),
        other => format!("{}が見つかりません", other.label()),
    }
}

/// Empty-state message while browsing inside a folder (`MainWindow.FileSearch.cs:388-390`).
pub fn folder_empty_message(query: &str, filter: FileTypeFilter, unreadable: bool) -> String {
    if unreadable {
        FOLDER_UNREADABLE_MESSAGE.to_owned()
    } else if query.trim().is_empty() && filter == FileTypeFilter::All {
        FOLDER_EMPTY_MESSAGE.to_owned()
    } else {
        empty_message(filter)
    }
}

/// Extensions belonging to a `FileTypeFilter` (`FileSearch.Extensions`).
pub fn extensions_for_filter(filter: FileTypeFilter) -> &'static [&'static str] {
    match filter {
        FileTypeFilter::Document => &[
            "txt", "md", "csv", "tsv", "log", "rtf", "pdf", "xps", "oxps", "doc", "docx", "docm",
            "dot", "dotx", "xls", "xlsx", "xlsm", "xlsb", "xlt", "xltx", "ppt", "pptx", "pptm",
            "pps", "ppsx", "odt", "ods", "odp", "json", "xml", "html", "htm",
        ],
        FileTypeFilter::Image => &[
            "png", "jpg", "jpeg", "jfif", "gif", "bmp", "tif", "tiff", "webp", "heic", "heif",
            "avif", "ico", "svg", "dng", "cr2", "nef", "arw",
        ],
        FileTypeFilter::Audio => &[
            "mp3", "wav", "wma", "m4a", "aac", "flac", "ogg", "opus", "aif", "aiff", "mid", "midi",
        ],
        FileTypeFilter::Video => &[
            "mp4", "m4v", "mov", "avi", "wmv", "mkv", "webm", "mpg", "mpeg", "3gp", "ts", "mts",
            "m2ts",
        ],
        FileTypeFilter::Archive => &[
            "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst", "cab", "lzh",
        ],
        FileTypeFilter::All | FileTypeFilter::Folder => &[],
    }
}

/// Tests whether a direct child entry inside a folder matches `query` and `filter`
/// (`FileSearch.MatchesEntry`).
pub fn matches_entry(name: &str, is_folder: bool, query: &str, filter: FileTypeFilter) -> bool {
    let kind_ok = match filter {
        FileTypeFilter::All => true,
        FileTypeFilter::Folder => is_folder,
        other => {
            if is_folder {
                false
            } else {
                let ext = name
                    .rsplit_once('.')
                    .map(|(_, e)| e.to_ascii_lowercase())
                    .unwrap_or_default();
                extensions_for_filter(other).contains(&ext.as_str())
            }
        }
    };
    if !kind_ok {
        return false;
    }
    let query = query.trim();
    if query.is_empty() {
        return true;
    }
    let name_folded = name.to_lowercase();
    query
        .split_whitespace()
        .all(|term| name_folded.contains(&term.to_lowercase()))
}

/// Natural string order comparing ASCII digit runs numerically (`"2"` < `"10"`),
/// matching `FileSearch.NaturalComparer`, with a simple lowercase per-character compare. The
/// backend passes the culture-aware one to [`compare_natural_with`].
pub fn compare_natural(x: &str, y: &str) -> Ordering {
    compare_natural_with(x, y, &|a, b| a.to_lowercase().cmp(b.to_lowercase()))
}

/// C# `FileSearch.NaturalComparer.Compare`: ASCII digit runs compare as numbers (leading zeros
/// ignored); every other character compares alone through `char_cmp` (C#
/// `string.Compare(x[i].ToString(), y[j].ToString(), StringComparison.CurrentCultureIgnoreCase)`);
/// then the shorter remainder sorts first.
pub fn compare_natural_with(
    x: &str,
    y: &str,
    char_cmp: &dyn Fn(char, char) -> Ordering,
) -> Ordering {
    let xb: Vec<char> = x.chars().collect();
    let yb: Vec<char> = y.chars().collect();
    let (mut i, mut j) = (0usize, 0usize);
    while i < xb.len() && j < yb.len() {
        if xb[i].is_ascii_digit() && yb[j].is_ascii_digit() {
            let si = i;
            let sj = j;
            while i < xb.len() && xb[i].is_ascii_digit() {
                i += 1;
            }
            while j < yb.len() && yb[j].is_ascii_digit() {
                j += 1;
            }
            let a = &xb[si..i];
            let b = &yb[sj..j];
            let a_trim = &a[a.iter().position(|&c| c != '0').unwrap_or(a.len())..];
            let b_trim = &b[b.iter().position(|&c| c != '0').unwrap_or(b.len())..];
            let by_num = a_trim
                .len()
                .cmp(&b_trim.len())
                .then_with(|| a_trim.cmp(b_trim));
            if by_num != Ordering::Equal {
                return by_num;
            }
            continue;
        }
        let c = if xb[i] == yb[j] {
            Ordering::Equal
        } else {
            char_cmp(xb[i], yb[j])
        };
        if c != Ordering::Equal {
            return c;
        }
        i += 1;
        j += 1;
    }
    (xb.len() - i).cmp(&(yb.len() - j))
}

/// Orders folder children: folders first, then natural name order, then ordinal path
/// (`FileSearch.CompareEntries`).
pub fn compare_folder_entries(
    a_is_folder: bool,
    a_name: &str,
    a_path: &str,
    b_is_folder: bool,
    b_name: &str,
    b_path: &str,
) -> Ordering {
    let a_rank = u8::from(!a_is_folder);
    let b_rank = u8::from(!b_is_folder);
    a_rank
        .cmp(&b_rank)
        .then_with(|| compare_natural(a_name, b_name))
        .then_with(|| a_path.cmp(b_path))
}

/// [`compare_folder_entries`] with the per-character compare of [`compare_natural_with`].
pub fn compare_folder_entries_with(
    (a_is_folder, a_name, a_path): (bool, &str, &str),
    (b_is_folder, b_name, b_path): (bool, &str, &str),
    char_cmp: &dyn Fn(char, char) -> Ordering,
) -> Ordering {
    u8::from(!a_is_folder)
        .cmp(&u8::from(!b_is_folder))
        .then_with(|| compare_natural_with(a_name, b_name, char_cmp))
        .then_with(|| a_path.cmp(b_path))
}

/// Human-readable file size matching Explorer (1024-based, 1 decimal below 10, banker's rounding
/// above 10). Verified 31/31 exact via `filesearch-rs`.
pub fn format_size(bytes: i64) -> String {
    if bytes < 1024 {
        return format!("{bytes} バイト");
    }
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    let mut value = bytes as f64 / 1024.0;
    let mut unit = 0usize;
    while value >= 1024.0 && unit < UNITS.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    let number = if value < 10.0 {
        let rounded_tenths = (value * 10.0).round() as i64;
        if rounded_tenths % 10 == 0 {
            format!("{}", rounded_tenths / 10)
        } else {
            format!("{}.{}", rounded_tenths / 10, (rounded_tenths % 10).abs())
        }
    } else {
        format!("{:.0}", value.round_ties_even())
    };
    format!("{number} {}", UNITS[unit])
}

/// Whether a path is on a local drive letter eligible for Recycle Bin (`FileSearch.MayRecycle`).
/// Verified 219/219 exact via `filesearch-rs`.
pub fn may_recycle(path: &str) -> bool {
    let b = path.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && is_dir_sep(b[2])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folder_name_and_parent_name_match_csharp() {
        assert_eq!(folder_name(r"C:\Users\hru00\Desktop\"), "Desktop");
        assert_eq!(folder_name(r"C:\"), r"C:\");
        assert_eq!(folder_name(r"\\server\share\"), r"\\server\share\");
        assert_eq!(folder_name("a:b:c"), "b:c");
        assert_eq!(folder_name("ns:key.path"), "ns:key.path");

        assert_eq!(parent_name(r"C:\Users\hru00\Desktop"), "hru00");
        assert_eq!(parent_name(r"C:\Users"), "");
        assert_eq!(parent_name(r"\\server\share\docs"), "share");
    }

    #[test]
    fn natural_order_puts_2_before_10_and_folders_first() {
        assert_eq!(compare_natural("file2.txt", "file10.txt"), Ordering::Less);
        assert_eq!(compare_natural("File2.txt", "file2.txt"), Ordering::Equal);
        assert_eq!(
            compare_folder_entries(true, "z", "z", false, "a", "a"),
            Ordering::Less
        );
    }

    #[test]
    fn matches_entry_checks_all_terms_and_filter() {
        assert!(matches_entry(
            "見積書_2026.pdf",
            false,
            "見積 2026",
            FileTypeFilter::Document
        ));
        assert!(!matches_entry(
            "見積書_2026.pdf",
            false,
            "見積 2025",
            FileTypeFilter::Document
        ));
        assert!(!matches_entry(
            "見積書_2026.pdf",
            false,
            "",
            FileTypeFilter::Image
        ));
        assert!(matches_entry("src", true, "", FileTypeFilter::Folder));
        assert!(!matches_entry("src", true, "", FileTypeFilter::Document));
    }

    #[test]
    fn folder_messages_and_placeholder_match_csharp() {
        assert_eq!(
            folder_placeholder(r"C:\Users\hru00\Desktop"),
            "「Desktop」の中を絞り込む…"
        );
        assert_eq!(
            folder_empty_message("", FileTypeFilter::All, false),
            "このフォルダは空です"
        );
        assert_eq!(
            folder_empty_message("", FileTypeFilter::All, true),
            "このフォルダを開けません"
        );
        assert_eq!(
            folder_empty_message("abc", FileTypeFilter::Image, false),
            "画像が見つかりません"
        );
    }
}
