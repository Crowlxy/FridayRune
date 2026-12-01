//! 検索演算子（Everything 互換）の受け入れ試験。実在のファイルを索引して、検索の入口から確かめる。ADR-0132。

use std::fs::{self, File};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use friday_search::index::{Index, Item, ItemKind};
use friday_search::ranking::{RankingParams, search};

struct Fixture {
    root: PathBuf,
    index: Index,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn make(root: &Path, name: &str, bytes: u64) {
    let file = File::create(root.join(name)).unwrap();
    file.set_len(bytes).unwrap();
}

fn fixture(tag: &str) -> Fixture {
    let root = std::env::temp_dir().join(format!("friday_syntax_{tag}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join("生産フォルダ")).unwrap();
    make(&root, "生産計画.xlsx", 2_000);
    make(&root, "生産計画.xlsx.bak", 2_000);
    make(&root, "旧生産計画.xlsx", 2_000);
    make(&root, "発注計画.xlsx", 2_000);
    make(&root, "生産管理.pdf", 2_000);
    make(&root, "生産 計画メモ.txt", 10);
    make(&root, "big.bin", 11 * 1024 * 1024);
    make(&root, "old.txt", 10);
    let old = SystemTime::now() - Duration::from_secs(60 * 60 * 24 * 400);
    File::options()
        .write(true)
        .open(root.join("old.txt"))
        .unwrap()
        .set_modified(old)
        .unwrap();

    let mut items = Vec::new();
    for entry in fs::read_dir(&root).unwrap() {
        let entry = entry.unwrap();
        let kind = if entry.file_type().unwrap().is_dir() {
            ItemKind::Folder
        } else {
            ItemKind::File
        };
        items.push(Item::at_path(
            kind,
            entry.path().to_string_lossy().into_owned(),
        ));
    }
    let mut index = Index::new();
    index.replace_source("test", items);
    Fixture { root, index }
}

fn names(f: &Fixture, query: &str) -> Vec<String> {
    let now = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut found: Vec<String> = search(&f.index, query, now, 100, &RankingParams::default())
        .into_iter()
        .map(|h| h.name)
        .collect();
    found.sort();
    found
}

fn sorted(items: &[&str]) -> Vec<String> {
    let mut v: Vec<String> = items.iter().map(|s| (*s).to_owned()).collect();
    v.sort();
    v
}

#[test]
fn the_everything_table_works_end_to_end() {
    let f = fixture("table");

    // 名前の部分一致
    let found = names(&f, "生産計画");
    assert!(found.contains(&"生産計画.xlsx".to_owned()));
    assert!(found.contains(&"旧生産計画.xlsx".to_owned()));
    assert!(!found.contains(&"発注計画.xlsx".to_owned()));

    // 連続した文字列の一致（引用符）
    assert_eq!(
        names(&f, "\"生産計画.xlsx\""),
        sorted(&["生産計画.xlsx", "生産計画.xlsx.bak", "旧生産計画.xlsx"])
    );
    // 引用符の中の空白は 1 つの文字列（2 語の AND ではない）
    assert_eq!(names(&f, "\"生産 計画\""), sorted(&["生産 計画メモ.txt"]));

    // ファイル名全体の完全一致
    assert_eq!(
        names(&f, "whole:\"生産計画.xlsx\""),
        sorted(&["生産計画.xlsx"])
    );

    // 拡張子（ワイルドカード）
    assert_eq!(
        names(&f, "*.xlsx"),
        sorted(&["生産計画.xlsx", "旧生産計画.xlsx", "発注計画.xlsx"])
    );

    // 除外
    let found = names(&f, "生産 !旧");
    assert!(found.contains(&"生産計画.xlsx".to_owned()));
    assert!(!found.contains(&"旧生産計画.xlsx".to_owned()));

    // OR
    let found = names(&f, "生産 | 発注");
    assert!(found.contains(&"発注計画.xlsx".to_owned()));
    assert!(found.contains(&"生産管理.pdf".to_owned()));
    assert!(!found.contains(&"big.bin".to_owned()));

    // AND
    let found = names(&f, "生産 計画");
    assert!(found.contains(&"生産計画.xlsx".to_owned()));
    assert!(!found.contains(&"生産管理.pdf".to_owned()));

    // 複数拡張子
    assert_eq!(
        names(&f, "ext:xlsx;pdf"),
        sorted(&[
            "生産計画.xlsx",
            "旧生産計画.xlsx",
            "発注計画.xlsx",
            "生産管理.pdf"
        ])
    );

    // サイズ（実ファイルを読む）
    assert_eq!(names(&f, "size:>10mb"), sorted(&["big.bin"]));
    assert_eq!(names(&f, "size:>10mb ext:bin"), sorted(&["big.bin"]));
    assert!(names(&f, "size:<1kb").contains(&"old.txt".to_owned()));
    assert!(!names(&f, "size:<1kb").contains(&"big.bin".to_owned()));

    // 日付（old.txt だけ 400 日前）
    let today = names(&f, "date-modified:today");
    assert!(today.contains(&"生産計画.xlsx".to_owned()));
    assert!(!today.contains(&"old.txt".to_owned()));
    assert_eq!(names(&f, "dm:<2020 .txt"), Vec::<String>::new());
    assert!(!names(&f, "dm:>365days").contains(&"old.txt".to_owned()));
    assert!(names(&f, "dm:>365days").contains(&"生産計画.xlsx".to_owned()));
    assert!(names(&f, "dm:<365days").contains(&"old.txt".to_owned()));
}

#[test]
fn operators_combine_with_scoring_and_each_other() {
    let f = fixture("combine");
    // OR は AND より先に結びつく
    assert_eq!(
        names(&f, "計画 .pdf | .bak"),
        sorted(&["生産計画.xlsx.bak"])
    );
    // 否定のまとまり
    let found = names(&f, "ext:xlsx !<生産 計画>");
    assert_eq!(found, sorted(&["発注計画.xlsx"]));
    // 大文字の語（Windows 風）
    assert_eq!(
        names(&f, "ext:xlsx NOT 旧 NOT 発注"),
        sorted(&["生産計画.xlsx"])
    );
    assert_eq!(
        names(&f, "発注 OR 管理"),
        sorted(&["発注計画.xlsx", "生産管理.pdf"])
    );
    // 種別
    assert_eq!(names(&f, "folder: 生産"), sorted(&["生産フォルダ"]));
    assert!(!names(&f, "file: 生産").contains(&"生産フォルダ".to_owned()));
    // 先頭一致・末尾一致・大文字小文字
    assert_eq!(names(&f, "startwith:発注"), sorted(&["発注計画.xlsx"]));
    assert_eq!(names(&f, "endwith:.pdf"), sorted(&["生産管理.pdf"]));
    assert!(names(&f, "case:BIG").is_empty());
    assert_eq!(names(&f, "case:big"), sorted(&["big.bin"]));
    // 途中まで打った入力は絞り込みを外さない
    assert_eq!(names(&f, "<ext:pdf 生産 |>"), sorted(&["生産管理.pdf"]));
}

#[test]
fn filtering_never_changes_the_scored_order() {
    let f = fixture("order");
    let now = 1_000;
    let plain: Vec<String> = search(&f.index, "生産", now, 100, &RankingParams::default())
        .into_iter()
        .map(|h| h.name)
        .collect();
    let with_filter: Vec<String> =
        search(&f.index, "生産 !zzz", now, 100, &RankingParams::default())
            .into_iter()
            .map(|h| h.name)
            .collect();
    assert_eq!(plain, with_filter);
}

#[test]
fn a_cancelled_search_that_reads_files_returns_nothing() {
    use friday_search::ranking::search_cancellable;
    let f = fixture("cancel");
    let params = RankingParams::default();
    // ファイルを読む絞り込みは、取消されたら None
    assert!(search_cancellable(&f.index, "size:>1kb", 0, 50, &params, &|| true).is_none());
    // 名前だけの検索でも、取り消された結果は返さない
    assert!(search_cancellable(&f.index, "生産 !旧", 0, 50, &params, &|| true).is_none());
    assert!(search_cancellable(&f.index, "size:>1kb", 0, 50, &params, &|| false).is_some());
}
