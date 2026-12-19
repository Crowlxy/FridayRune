//! 検索対象のインデックス。
//!
//! 項目は「ソース」単位で管理する。ソースは Provider 名や登録フォルダのパスで、
//! 再走査時にそのソースの項目だけを差し替えられる。
//! 使用実績は `UsageRecord` として export / import し、項目より先に届いた実績は保留して
//! その ID の項目が投入されたときに適用する。項目自体は `Snapshot` として保存・復元できる。
//!
//! **走査で見つけたファイルとフォルダは「ディレクトリ表の番号 + 名前」で持つ**（ADR-0066）。
//! ディレクトリ表はソースごとに持ち、各行は親の番号と「親のパスに続く部分」だけを持つ（親子の形）。
//! 同じディレクトリの項目は表の 1 行を共有し、親の長いパスも子で繰り返さない。
//! 完全なパスは結果を返すときとパスを照合するときだけ組み立てる。
//! 外から見える `Item`（id / kind / name / path）の形は変わらない。
//!
//! ディレクトリ表は走査の差分判定（ディレクトリの更新時刻）の根拠も兼ねる。

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

use crate::learning::{LearningParams, LearningRecord, LearningTable};
use crate::naming::{self, Sources};
use crate::relevance::PackedAlias;

/// 検索対象の種別。Provider が投入時に指定する。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ItemKind {
    Application,
    File,
    Folder,
    Command,
    Quicklink,
    /// スニペット（ADR-0029）
    Snippet,
}

/// インデックスに登録する 1 件。
///
/// 数十万件を常に持つので、パスと重なる文字列は持たない。ファイルとフォルダは ID がパスそのもので
/// 名前がパスの末尾なので、パス 1 本だけを持ち、ID と名前はそこから引く。違うときだけ別に持つ。
/// ID・名前・パスを読むのは結果を返すときとパスの照合のときだけで、検索の熱い経路（エイリアス）は読まない。
/// 保存と受け渡しの形（JSON・スナップショット）は `id` / `kind` / `name` / `path` の 4 項目のまま。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub kind: ItemKind,
    /// パスや URL。補助的にマッチング対象とする
    path: Box<str>,
    /// ID がパスと違うときだけ持つ
    id: Option<Box<str>>,
    /// 名前がパスの末尾と違うときだけ持つ
    name: Option<Box<str>>,
    /// 名前がパスの末尾のとき、その開始位置（同点の並べ替えで何度も読むので毎回探さない）
    name_at: u32,
}

impl Item {
    pub fn new(
        id: impl Into<String>,
        kind: ItemKind,
        name: impl Into<String>,
        path: impl Into<String>,
    ) -> Self {
        let path: Box<str> = path.into().into_boxed_str();
        let id: String = id.into();
        let name: String = name.into();
        let at = file_name_at(&path);
        let name_at = u32::try_from(at).ok().filter(|_| path[at..] == *name);
        Self {
            kind,
            id: (*id != *path).then(|| id.into_boxed_str()),
            name: name_at.is_none().then(|| name.into_boxed_str()),
            name_at: name_at.unwrap_or(0),
            path,
        }
    }

    /// ID がパス、名前がパスの末尾の項目（走査したファイルとフォルダ）。
    pub fn at_path(kind: ItemKind, path: String) -> Self {
        let path = path.into_boxed_str();
        let at = file_name_at(&path);
        let (name, name_at) = match u32::try_from(at) {
            Ok(name_at) => (None, name_at),
            Err(_) => (Some(path[at..].into()), 0),
        };
        Self {
            kind,
            path,
            id: None,
            name,
            name_at,
        }
    }

    /// Provider 内で一意な ID。実行時に Provider へ返す
    pub fn id(&self) -> &str {
        self.id.as_deref().unwrap_or(&self.path)
    }

    /// 表示名。マッチング対象
    pub fn name(&self) -> &str {
        match &self.name {
            Some(name) => name,
            None => &self.path[self.name_at as usize..],
        }
    }

    pub fn path(&self) -> &str {
        &self.path
    }
}

/// パスの末尾（最後の区切りの次）の位置。
fn file_name_at(path: &str) -> usize {
    path.rfind(['\\', '/']).map_or(0, |i| i + 1)
}

/// パスの区切りか。
fn is_separator(b: u8) -> bool {
    b == b'\\' || b == b'/'
}

/// 範囲の比較に使うバイトの順序。Windows のパスなので ASCII の大文字小文字を区別せず、区切りを最小に置く。
/// 区切りを最小にすると、ある場所の配下（`a\…`）が、同じ名前で始まる別の場所（`a b`・`a.txt`）より前に並ぶ。
fn scope_key(b: u8) -> u8 {
    if is_separator(b) {
        0
    } else {
        b.to_ascii_lowercase()
    }
}

fn scope_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    a.bytes().map(scope_key).cmp(b.bytes().map(scope_key))
}

/// `path` が `scope` そのものか、その配下か。
/// 差分の取り込みでは全件について呼ぶので、ASCII 同士は直後の区切りと末尾 1 バイトで先に外す。
/// 非 ASCII を含む場合は Windows パス仕様（Unicode OrdinalIgnoreCase 相当）で比較する。
pub fn within(path: &str, scope: &str) -> bool {
    if scope.is_empty() {
        return false;
    }
    if path.is_ascii() && scope.is_ascii() {
        let (p, s) = (path.as_bytes(), scope.as_bytes());
        let last = s[s.len() - 1];
        return p.len() >= s.len()
            && (p.len() == s.len() || is_separator(p[s.len()]))
            && scope_key(p[s.len() - 1]) == scope_key(last)
            && (p[..s.len()] == *s
                || p[..s.len()]
                    .iter()
                    .zip(s)
                    .all(|(&x, &y)| scope_key(x) == scope_key(y)));
    }
    let mut p_chars = path.chars();
    for sc in scope.chars() {
        let Some(pc) = p_chars.next() else {
            return false;
        };
        if !same_path_char(pc, sc) {
            return false;
        }
    }
    match p_chars.next() {
        None => true,
        Some('\\' | '/') => true,
        Some(_) => false,
    }
}

fn same_path_char(a: char, b: char) -> bool {
    if a == b {
        return true;
    }
    if matches!(a, '\\' | '/') && matches!(b, '\\' | '/') {
        return true;
    }
    if a.is_ascii() && b.is_ascii() {
        return a.eq_ignore_ascii_case(&b);
    }
    a.to_uppercase().eq(b.to_uppercase()) || a.to_lowercase().eq(b.to_lowercase())
}

/// 範囲の一覧を、ほかの範囲の配下にあるものを除いて並べ替える。末尾の区切りは外す。
pub fn outermost_scopes(mut scopes: Vec<String>) -> Vec<String> {
    for scope in &mut scopes {
        let trimmed = scope.trim_end_matches(['\\', '/']).len();
        if trimmed > 0 {
            scope.truncate(trimmed);
        }
    }
    scopes.sort_unstable_by(|a, b| scope_cmp(a, b));
    let mut out: Vec<String> = Vec::with_capacity(scopes.len());
    for scope in scopes {
        // 配下のものは、その親のすぐ後ろに並んでいる
        if out.last().is_none_or(|last| !within(&scope, last)) {
            out.push(scope);
        }
    }
    out
}

/// `path` が、並べ替えて入れ子を除いた `scopes` のどれかの中にあるか。
/// 候補は `path` 以下で最大の範囲だけ（それより後ろで `path` 以下の範囲は、その候補の配下になり除かれている）。
/// 範囲が少ないうちは順に調べる（`within` はほとんどを 1〜2 バイトで外せるので、二分探索の比較より速い）。
fn within_any(path: &str, scopes: &[String]) -> bool {
    if scopes.len() <= 32 {
        return scopes.iter().any(|scope| within(path, scope));
    }
    let after = scopes.partition_point(|s| scope_cmp(s, path).is_le());
    after > 0 && within(path, &scopes[after - 1])
}

/// 保存と受け渡しの形。前の版のスナップショット（postcard）と C# からの JSON をそのまま読めるよう、
/// 項目の並びと名前を変えない。
#[derive(Serialize)]
struct ItemFields<'a> {
    id: &'a str,
    kind: ItemKind,
    name: &'a str,
    path: &'a str,
}

#[derive(Deserialize)]
struct OwnedItemFields {
    id: String,
    kind: ItemKind,
    name: String,
    path: String,
}

impl Serialize for Item {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        ItemFields {
            id: self.id(),
            kind: self.kind,
            name: self.name(),
            path: self.path(),
        }
        .serialize(serializer)
    }
}

impl<'de> Deserialize<'de> for Item {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let f = OwnedItemFields::deserialize(deserializer)?;
        Ok(Self::new(f.id, f.kind, f.name, f.path))
    }
}

impl Item {
    /// 走査で見つけた項目と同じ形（ID がパス、名前がパスの末尾）なら、パスを「ディレクトリ + 名前」に分ける。
    /// ディレクトリは末尾の区切りを含む。区切りが無い・名前が空の項目は分けられない。
    fn split_path(&self) -> Option<(&str, &str)> {
        (self.id.is_none()
            && self.name.is_none()
            && self.name_at > 0
            && (self.name_at as usize) < self.path.len())
        .then(|| self.path.split_at(self.name_at as usize))
    }
}

/// 使用実績。ランキングの frecency 計算に使う。
///
/// 全項目に 1 つずつ付くので 16 バイトに詰める（最終使用日時の「未使用」は番兵値で表す）。
#[derive(Debug, Clone, Copy)]
pub struct Usage {
    last_used: i64,
    pub uses: u32,
    pub pinned: bool,
}

/// `Usage::last_used` の「未使用」。
const NEVER_USED: i64 = i64::MIN;

impl Default for Usage {
    fn default() -> Self {
        Self {
            last_used: NEVER_USED,
            uses: 0,
            pinned: false,
        }
    }
}

impl Usage {
    pub fn new(uses: u32, last_used_unix: Option<i64>, pinned: bool) -> Self {
        Self {
            last_used: last_used_unix.unwrap_or(NEVER_USED),
            uses,
            pinned,
        }
    }

    /// 最終使用日時（UNIX 秒）。未使用なら None
    pub fn last_used_unix(&self) -> Option<i64> {
        (self.last_used != NEVER_USED).then_some(self.last_used)
    }

    /// 書き出す価値のある実績か。
    fn is_used(&self) -> bool {
        self.uses > 0 || self.pinned
    }
}

/// 実績の無い項目に返す値。
static NO_USAGE: Usage = Usage {
    last_used: NEVER_USED,
    uses: 0,
    pinned: false,
};

/// 項目の位置ごとの使用実績。使われた項目とお気に入りだけを、位置の昇順で持つ疎な表。
///
/// 全項目に 16 バイトずつ持つと、150 万件で 24 MB になる。実績のある項目はふつう数百件。
/// 引くのは二分探索で、実績が無ければ（空の表なら）すぐ既定値を返す。
#[derive(Debug, Default)]
pub struct UsageTable {
    used: Vec<(u32, Usage)>,
}

impl UsageTable {
    /// 位置 `pos` の実績。無ければ既定値（未使用・お気に入りでない）
    pub fn get(&self, pos: usize) -> &Usage {
        if self.used.is_empty() {
            return &NO_USAGE;
        }
        let pos = pos as u32;
        match self.used.binary_search_by_key(&pos, |&(p, _)| p) {
            Ok(slot) => &self.used[slot].1,
            Err(_) => &NO_USAGE,
        }
    }

    /// 実績のある項目の位置と実績（位置の昇順）
    pub fn iter(&self) -> impl Iterator<Item = (usize, &Usage)> {
        self.used.iter().map(|(p, u)| (*p as usize, u))
    }

    /// 位置 `pos` の実績を置き換える。既定値なら表から外す
    fn set(&mut self, pos: usize, usage: Usage) {
        let pos = pos as u32;
        let keep = usage.last_used != NEVER_USED || usage.uses > 0 || usage.pinned;
        match (self.used.binary_search_by_key(&pos, |&(p, _)| p), keep) {
            (Ok(slot), true) => self.used[slot].1 = usage,
            (Ok(slot), false) => {
                self.used.remove(slot);
            }
            (Err(slot), true) => self.used.insert(slot, (pos, usage)),
            (Err(_), false) => {}
        }
    }

    /// 項目を外して詰めた後の位置に付け替える（`moved_to` は元の位置から新しい位置。外したものは `u32::MAX`）。
    /// 並びは変わらない
    fn remap(&mut self, moved_to: &[u32]) {
        self.used.retain_mut(|(p, _)| {
            let to = moved_to[*p as usize];
            *p = to;
            to != u32::MAX
        });
    }
}

/// C# 側から直接投入する項目（アプリ・Command・Quicklink 等）のソース名。
pub const SOURCE_MANUAL: &str = "manual";

/// 永続化する使用実績 1 件。安定 ID に紐付く。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct UsageRecord {
    pub id: String,
    pub uses: u32,
    pub last_used_unix: Option<i64>,
    pub pinned: bool,
}

/// ディレクトリ表で「親が無い」ことを表す番号（走査のルート・パスをそのまま持つ行）。
pub const NO_PARENT: u32 = u32::MAX;

/// 走査の結果で「前回の表に対応する行が無い」ことを表す番号。
pub const NO_PREV: u32 = u32::MAX;

/// ディレクトリ表の 1 行（24 バイト、個別文字列確保ゼロ）。
///
/// 親が小さい番号になるように並べる（走査の結果は前順なので自然にそうなる）。
/// 文字列実体は [`DirTable::texts`] の単一連続領域に詰め、数万ディレクトリの個別 `malloc` を廃止する。
#[derive(Debug, Clone, Copy)]
struct DirInfo {
    mtime: i64,
    parent: u32,
    suffix_off: u32,
    suffix_len: u32,
    // 直接所属する項目、生きている子の行、走査ルートからの参照。
    live_refs: u32,
}

/// ソース 1 つ分のコンパクトなディレクトリ表（全行の `suffix` を単一 `String` アリーナに格納）。
#[derive(Debug, Clone, Default)]
struct DirTable {
    entries: Vec<DirInfo>,
    texts: String,
    dead_rows: usize,
}

impl DirTable {
    fn new() -> Self {
        Self::default()
    }

    fn with_capacity(entries: usize, text_bytes: usize) -> Self {
        Self {
            entries: Vec::with_capacity(entries),
            texts: String::with_capacity(text_bytes),
            dead_rows: 0,
        }
    }

    fn reserve_exact(&mut self, additional_entries: usize, additional_bytes: usize) {
        self.entries.reserve_exact(additional_entries);
        self.texts.reserve_exact(additional_bytes);
    }

    #[inline]
    fn push(&mut self, parent: u32, mtime: i64, suffix: &str) -> u32 {
        let id = self.entries.len() as u32;
        let suffix_off = self.texts.len() as u32;
        self.texts.push_str(suffix);
        self.entries.push(DirInfo {
            mtime,
            parent,
            suffix_off,
            suffix_len: suffix.len() as u32,
            live_refs: 0,
        });
        self.dead_rows += 1;
        id
    }

    fn add_reference(&mut self, mut dir: u32) {
        while dir != NO_PARENT {
            let row = &mut self.entries[dir as usize];
            row.live_refs += 1;
            if row.live_refs != 1 {
                break;
            }
            self.dead_rows -= 1;
            dir = row.parent;
        }
    }

    fn remove_reference(&mut self, mut dir: u32) {
        while dir != NO_PARENT {
            let row = &mut self.entries[dir as usize];
            row.live_refs -= 1;
            if row.live_refs != 0 {
                break;
            }
            self.dead_rows += 1;
            dir = row.parent;
        }
    }

    fn compact_live(&self) -> (Self, Vec<u32>) {
        let mut table = Self::with_capacity(self.len() - self.dead_rows, 0);
        let mut remap = vec![NO_PARENT; self.len()];
        for (old, row) in self.entries.iter().enumerate() {
            let parent = if row.parent == NO_PARENT {
                NO_PARENT
            } else {
                remap[row.parent as usize]
            };
            if row.live_refs != 0 {
                debug_assert!(row.parent == NO_PARENT || parent != NO_PARENT);
                let new = table.push(parent, row.mtime, self.suffix(old));
                remap[old] = new;
                table.entries[new as usize].live_refs = row.live_refs;
            } else if parent != NO_PARENT {
                // 次の差分走査で、空になった子も親の一覧から再発見できるようにする。
                table.entries[parent as usize].mtime = 0;
            }
        }
        table.dead_rows = 0;
        table.shrink_to_fit();
        (table, remap)
    }

    #[inline]
    fn len(&self) -> usize {
        self.entries.len()
    }

    #[inline]
    fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    #[inline]
    fn get(&self, idx: usize) -> Option<&DirInfo> {
        self.entries.get(idx)
    }

    #[inline]
    fn suffix(&self, idx: usize) -> &str {
        let info = &self.entries[idx];
        &self.texts[info.suffix_off as usize..info.suffix_off as usize + info.suffix_len as usize]
    }

    fn shrink_to_fit(&mut self) {
        self.entries.shrink_to_fit();
        self.texts.shrink_to_fit();
    }

    fn heap_bytes(&self) -> usize {
        self.entries.capacity() * std::mem::size_of::<DirInfo>() + self.texts.capacity()
    }
}

/// 走査が返すディレクトリ 1 つ分（走査の結果とスナップショットの保存形ではない。後者は `SnapshotDir`）。
#[derive(Debug, Clone)]
pub struct DirNode {
    /// 親の番号（同じ結果の中。ルートは `NO_PARENT`）。親は必ず自分より前にある
    pub parent: u32,
    /// 親のパスに続く部分（末尾は区切り文字）。ルートは完全なパス（末尾は区切り文字）
    pub suffix: Box<str>,
    /// 読んだときの更新時刻。0 は「覚えない」（取れない・信用しない）
    pub mtime: i64,
    /// 差分走査で、前回の表の同じディレクトリの番号。対応が無ければ `NO_PREV`
    pub prev: u32,
    /// 読み直した直下の子。更新時刻が変わらず前回の子の一覧を使うディレクトリは None
    pub children: Option<CrawlChildren>,
}

/// 走査中だけ持つ名前の連続領域。項目ごとの文字列確保を残さない。
#[derive(Debug, Clone, Default, PartialEq)]
pub struct CrawlChildren {
    names: Box<str>,
    ends: Box<[(u32, ItemKind)]>,
}

/// 読み取り中だけ広げ、読み終えたら余りと容量の管理情報を手放す。
#[derive(Default)]
pub struct CrawlChildrenBuilder {
    names: String,
    ends: Vec<(u32, ItemKind)>,
}

impl CrawlChildrenBuilder {
    pub fn push(&mut self, name: &str, kind: ItemKind) {
        self.names.push_str(name);
        // 索引の文字列位置と同じ 4 GB の上限。UTF-8 の名前の末尾だけを記録する。
        let end = u32::try_from(self.names.len()).expect("走査の名前領域が 4 GB を超えた");
        self.ends.push((end, kind));
    }

    pub fn finish(self) -> CrawlChildren {
        CrawlChildren {
            names: self.names.into_boxed_str(),
            ends: self.ends.into_boxed_slice(),
        }
    }
}

impl CrawlChildren {
    pub fn len(&self) -> usize {
        self.ends.len()
    }

    pub fn is_empty(&self) -> bool {
        self.ends.is_empty()
    }

    pub fn name_bytes(&self) -> usize {
        self.names.len()
    }

    pub fn iter(&self) -> impl Iterator<Item = (&str, ItemKind)> {
        let mut start = 0;
        self.ends.iter().map(move |&(end, kind)| {
            let end = end as usize;
            let name = &self.names[start..end];
            start = end;
            (name, kind)
        })
    }

    pub fn truncate(&mut self, len: usize) {
        if len < self.len() {
            let end = if len == 0 {
                0
            } else {
                self.ends[len - 1].0 as usize
            };
            self.names = self.names[..end].into();
            let mut ends = std::mem::take(&mut self.ends).into_vec();
            ends.truncate(len);
            self.ends = ends.into_boxed_slice();
        }
    }
}

impl From<Vec<(Box<str>, ItemKind)>> for CrawlChildren {
    fn from(children: Vec<(Box<str>, ItemKind)>) -> Self {
        let mut packed = CrawlChildrenBuilder::default();
        for (name, kind) in children {
            packed.push(&name, kind);
        }
        packed.finish()
    }
}

/// 所有する走査結果を項目単位で読む検証器向け。索引の構築は借用の `iter` を使う。
pub struct CrawlChildrenIntoIter {
    names: Box<str>,
    ends: std::vec::IntoIter<(u32, ItemKind)>,
    start: usize,
}

impl Iterator for CrawlChildrenIntoIter {
    type Item = (Box<str>, ItemKind);

    fn next(&mut self) -> Option<Self::Item> {
        let (end, kind) = self.ends.next()?;
        let end = end as usize;
        let name = self.names[self.start..end].into();
        self.start = end;
        Some((name, kind))
    }
}

impl IntoIterator for CrawlChildren {
    type Item = (Box<str>, ItemKind);
    type IntoIter = CrawlChildrenIntoIter;

    fn into_iter(self) -> Self::IntoIter {
        CrawlChildrenIntoIter {
            names: self.names,
            ends: self.ends.into_vec().into_iter(),
            start: 0,
        }
    }
}

/// スナップショットに保存するディレクトリ 1 つ分。
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SnapshotDir {
    pub parent: u32,
    pub suffix: Box<str>,
    pub mtime: i64,
    #[serde(with = "snapshot_children")]
    pub children: CrawlChildren,
}

// Preserve FSN2's length-prefixed sequence of (name, kind) while borrowing the decoded names
// directly from the postcard input and packing them into one arena per directory.
mod snapshot_children {
    use super::{CrawlChildren, CrawlChildrenBuilder, ItemKind};
    use serde::de::{SeqAccess, Visitor};
    use serde::ser::SerializeSeq;
    use serde::{Deserialize, Deserializer, Serializer};
    use std::borrow::Cow;

    #[derive(Deserialize)]
    struct Child<'a>(#[serde(borrow)] Cow<'a, str>, ItemKind);

    pub fn serialize<S: Serializer>(
        children: &CrawlChildren,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        let mut seq = serializer.serialize_seq(Some(children.len()))?;
        for child in children.iter() {
            seq.serialize_element(&child)?;
        }
        seq.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(
        deserializer: D,
    ) -> Result<CrawlChildren, D::Error> {
        struct ChildrenVisitor;

        impl<'de> Visitor<'de> for ChildrenVisitor {
            type Value = CrawlChildren;

            fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                formatter.write_str("a sequence of snapshot children")
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Self::Value, A::Error> {
                let mut children = CrawlChildrenBuilder::default();
                while let Some(Child(name, kind)) = seq.next_element()? {
                    if name.len() > u32::MAX as usize - children.names.len() {
                        return Err(serde::de::Error::custom("snapshot names exceed 4 GiB"));
                    }
                    children.push(&name, kind);
                }
                Ok(children.finish())
            }
        }

        deserializer.deserialize_seq(ChildrenVisitor)
    }
}

/// 1 ソース分のスナップショット。
#[derive(Debug, Serialize, Deserialize)]
pub struct SnapshotSource {
    pub name: String,
    /// 最後に完全な走査をした時刻（UNIX 秒）。0 なら完全な走査をしていない（差分の根拠が無い）
    pub full_crawl_unix: i64,
    /// 最後の完全な走査から数えた差分走査の回数
    pub incremental_runs: u32,
    /// 走査の設定（深さ・除外名・隠し）の指紋。変わっていたら前回の子の一覧を使わない
    pub fingerprint: u64,
    /// 走査のルートの行（`dirs` の番号）。無ければ `NO_PARENT`
    pub root: u32,
    pub dirs: Vec<SnapshotDir>,
    /// ディレクトリの形に分けられない項目（ID・名前・パスが任意の項目）
    pub detached: Vec<Item>,
}

impl Default for SnapshotSource {
    fn default() -> Self {
        Self {
            name: String::new(),
            full_crawl_unix: 0,
            incremental_runs: 0,
            fingerprint: 0,
            root: NO_PARENT,
            dirs: Vec::new(),
            detached: Vec::new(),
        }
    }
}

/// 項目のスナップショット。手動ソースは起動時に必ず再投入されるため含めない。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Snapshot {
    pub sources: Vec<SnapshotSource>,
}

/// 旧形式（ADR-0066 より前）のスナップショット。項目ごとに完全なパスを持つ。読み込みだけ対応する。
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct LegacySnapshot {
    pub sources: Vec<(String, Vec<Item>)>,
}

/// 新形式のスナップショットの先頭に付ける印。旧形式はこれで始まらない。
/// 走査の規則（隠し・除外の扱いなど）を変えて、保存済みの子の一覧を使えなくしたいときは
/// 末尾の数字を上げる。古い印は旧形式として読もうとして失敗し、走査し直しになる。
pub const SNAPSHOT_MAGIC: &[u8; 4] = b"FSN2";

impl Snapshot {
    /// 印を付けて postcard にする。
    pub fn encode(&self) -> Result<Vec<u8>, postcard::Error> {
        postcard::to_extend(self, SNAPSHOT_MAGIC.to_vec())
    }

    /// 保存したバイト列から読む。印が無ければ旧形式として読む（項目はディレクトリ表の形に分けて取り込まれる）。
    /// 壊れている・知らない形ならエラー（呼び出し側は走査し直す）。
    pub fn decode(bytes: &[u8]) -> Result<Self, postcard::Error> {
        if let Some(body) = bytes.strip_prefix(SNAPSHOT_MAGIC.as_slice()) {
            let snapshot: Self = postcard::from_bytes(body)?;
            if snapshot.sources.iter().any(|s| !s.is_consistent()) {
                return Err(postcard::Error::DeserializeBadEncoding);
            }
            return Ok(snapshot);
        }
        let legacy: LegacySnapshot = postcard::from_bytes(bytes)?;
        Ok(Self {
            sources: legacy
                .sources
                .into_iter()
                .map(|(name, detached)| SnapshotSource {
                    name,
                    // 旧形式には更新時刻が無い。detached に入れた項目は取り込み時に
                    // ディレクトリ表の形へ分け直す
                    detached,
                    ..SnapshotSource::default()
                })
                .collect(),
        })
    }
}

impl SnapshotSource {
    /// 表の親子が正しいか（親は自分より前、ルートは範囲内）。壊れた保存は取り込まない。
    fn is_consistent(&self) -> bool {
        self.dirs
            .iter()
            .enumerate()
            .all(|(i, d)| d.parent == NO_PARENT || (d.parent as usize) < i)
            && (self.root == NO_PARENT || (self.root as usize) < self.dirs.len())
            && self.dirs.len() < DETACHED as usize
    }
}

/// 完全な走査をやり直すまでの上限（秒）。
///
/// 差分走査はディレクトリの更新時刻が変わらないものを読み直さない。NTFS では子の追加・削除・
/// 改名で必ず更新されるが、更新時刻を正しく付けない NAS や共有フォルダがある。そういう場所で
/// 変更を取りこぼしても、この時間のうちに必ず完全な走査が拾う。
/// 6 時間にしたのは、アプリが 10 分ごとに再走査する（一日中つけっぱなしでも 1 日 4 回の完全な走査で
/// 済む）ことと、取りこぼしが見えなくなるまでが「午前に直した共有フォルダが午後には載る」程度で
/// 済むことの折り合い。
pub const FULL_CRAWL_INTERVAL_SECS: i64 = 6 * 60 * 60;

/// 完全な走査をやり直すまでの差分走査の回数。変更の通知で走査が頻繁に走る環境で、
/// 時間より先に取りこぼしを拾うための上限。10 分周期だけなら 8 時間分で、上の時間が先に効く。
pub const MAX_INCREMENTAL_RUNS: u32 = 48;

/// 前回の走査の状態（ディレクトリ表の写し）。
///
/// 差分走査が読むのはディレクトリの構造と更新時刻だけで、項目（ファイル）の一覧は要らない
/// （更新時刻が変わらないディレクトリの項目は、インデックスにそのまま残す）。
/// 表は `Arc` で共有するので、走査を始めるときにコピーしない。
#[derive(Debug)]
pub struct PrevTree {
    dirs: Arc<DirTable>,
    root: u32,
    /// 行ごとの子ディレクトリの一覧（`list[first[d]..first[d + 1]]`）
    first: Vec<u32>,
    list: Vec<u32>,
}

impl PrevTree {
    fn new(dirs: Arc<DirTable>, root: u32) -> Self {
        let n = dirs.len();
        let mut first = vec![0u32; n + 1];
        for dir in &dirs.entries {
            if dir.parent != NO_PARENT {
                first[dir.parent as usize + 1] += 1;
            }
        }
        for i in 0..n {
            first[i + 1] += first[i];
        }
        let mut cursor = first.clone();
        let mut list = vec![0u32; first[n] as usize];
        for (i, dir) in dirs.entries.iter().enumerate() {
            if dir.parent != NO_PARENT {
                let slot = &mut cursor[dir.parent as usize];
                list[*slot as usize] = i as u32;
                *slot += 1;
            }
        }
        Self {
            dirs,
            root,
            first,
            list,
        }
    }

    /// 走査のルートの行。
    pub fn root(&self) -> u32 {
        self.root
    }

    /// 行の更新時刻。0 は覚えていない。
    pub fn mtime(&self, dir: u32) -> i64 {
        self.dirs.entries[dir as usize].mtime
    }

    /// 行の「親のパスに続く部分」。
    pub fn suffix(&self, dir: u32) -> &str {
        self.dirs.suffix(dir as usize)
    }

    /// 行の子ディレクトリの行。
    pub fn child_dirs(&self, dir: u32) -> &[u32] {
        let d = dir as usize;
        &self.list[self.first[d] as usize..self.first[d + 1] as usize]
    }
}

/// 次の走査のやり方と、差し替えのときに前回の状態が変わっていないことを確かめる印。
#[derive(Debug)]
pub struct CrawlPlan {
    /// 差分のときの前回の状態。None なら完全な走査
    prev: Option<PrevTree>,
    fingerprint: u64,
    /// 前回までの完全な走査の時刻（UNIX 秒）
    full_crawl_unix: i64,
    /// 完全な走査から数えた、これまでの差分走査の回数
    runs: u32,
    /// 計画を立てたときのソースの世代
    generation: u64,
}

impl CrawlPlan {
    pub fn is_full(&self) -> bool {
        self.prev.is_none()
    }

    /// 差分のときの前回の状態。
    pub fn prev(&self) -> Option<&PrevTree> {
        self.prev.as_ref()
    }
}

/// 走査している間にそのソースが差し替わり、差分の結果を使えなくなった。
/// 呼び出し側は完全な走査をやり直す。
#[derive(Debug, PartialEq, Eq)]
pub struct StaleCrawl;

/// 項目が持つ情報から命名手段を起こす。
/// Provider がこれ以上の情報（ローカライズ名・提供元）を渡せるようになったら、
/// `Sources` を増やしてここで詰める。
fn sources_for(kind: ItemKind, name: &str, path: &str, user_aliases: Vec<String>) -> Sources {
    let mut sources = Sources::new(name.to_owned());
    sources.user_aliases = user_aliases;
    sources.initials = matches!(
        kind,
        ItemKind::Application | ItemKind::Command | ItemKind::Quicklink
    );
    if kind == ItemKind::Application {
        // 実行ファイル名で引けるようにする（`excel` で Excel、`explorer` でエクスプローラー）
        if let Some(file_name) = path.rsplit(['\\', '/']).next().filter(|s| !s.is_empty()) {
            sources.executable_name = Some(file_name.to_owned());
        }
    }
    sources
}

/// 投入の下ごしらえが文字列領域に残す余裕（バイト）。最初の差分の取り込みで領域を確保し直して全体を写さない
const TEXT_SLACK: usize = 256 * 1024;

/// 文字列を領域の末尾へ置き、その位置を返す。
///
/// 位置は 32 ビットで持つので領域は 4 GB まで。50 万件で約 50 MB なので届かない（超えたら投入を止める）。
fn place(texts: &mut String, text: &str) -> u32 {
    let off = u32::try_from(texts.len()).expect("索引の文字列領域が 4 GB を超えた");
    texts.push_str(text);
    off
}

/// 項目の順に、エイリアスを文字列領域へ置いて 1 本へ並べて足す。
///
/// `leaf` は同じ項目の名前で、すでに `leaf_off` に置いてある。畳んだ別名が名前そのもの
/// （小文字だけの名前など）なら、名前の位置を指して二重に持たない。
#[allow(clippy::too_many_arguments)]
fn push_aliases(
    flat: &mut Vec<PackedAlias>,
    start: &mut Vec<u32>,
    texts: &mut String,
    leaf_off: u32,
    leaf: &str,
    kind: ItemKind,
    name: &str,
    path: &str,
    user_aliases: Vec<String>,
) {
    // ASCII のファイル名には読みも頭文字もない。別名がなければ直接パックできる。
    if matches!(kind, ItemKind::File | ItemKind::Folder)
        && user_aliases.is_empty()
        && name.is_ascii()
    {
        if let Some(name) = naming::usable(name) {
            let off = if name == leaf && !name.bytes().any(|b| b.is_ascii_uppercase()) {
                leaf_off
            } else {
                let off = place(texts, name);
                texts[off as usize..].make_ascii_lowercase();
                off
            };
            flat.push(PackedAlias::ascii_name(
                off,
                &texts[off as usize..off as usize + name.len()],
            ));
        }
        start.push(flat.len() as u32);
        return;
    }
    for alias in naming::aliases(&sources_for(kind, name, path, user_aliases)) {
        let off = if *alias.text == *leaf {
            leaf_off
        } else {
            place(texts, &alias.text)
        };
        flat.push(alias.pack(off));
    }
    start.push(flat.len() as u32);
}

/// `Entry::dir` の最上位ビット。立っていれば `SourceData::detached` の番号
const DETACHED: u32 = 1 << 31;

/// 項目 1 件の保持形（16 バイト）。
///
/// - 走査で見つけたファイル・フォルダ（ID がパスで、名前がパスの最後の区切りより後ろ）:
///   パスは「ソースのディレクトリ表の `dir` 番 + `leaf`」。名前は `leaf`
/// - それ以外（アプリ・Command・Quicklink など）: `dir` は `DETACHED` + `detached` の番号。`leaf` は空
///
/// `leaf` はインデックスの文字列領域（`Index::texts`）の範囲で持つ。名前を 1 件ずつ確保すると、
/// 確保のたびにアロケータの管理領域が載る（ADR-0100）。所属するソースの番号も持つ（`kind` の後ろの空きに収まる）。
#[derive(Debug)]
struct Entry {
    leaf_off: u32,
    leaf_len: u32,
    dir: u32,
    source: u16,
    kind: ItemKind,
}

impl Entry {
    /// 名前（パスの最後の区切りより後ろ）。`texts` はこの項目を持つインデックスの文字列領域
    fn leaf<'a>(&self, texts: &'a str) -> &'a str {
        &texts[self.leaf_off as usize..self.leaf_off as usize + self.leaf_len as usize]
    }

    fn is_detached(&self) -> bool {
        self.dir & DETACHED != 0
    }

    fn detached_index(&self) -> usize {
        (self.dir & !DETACHED) as usize
    }
}

/// ソース 1 つ分の情報。表はソースごとに持つ（ソースを差し替えても他のソースの番号が動かない）。
#[derive(Debug)]
struct SourceData {
    name: String,
    dirs: Arc<DirTable>,
    /// このソースの項目が連続して並ぶ区間（位置順）。差分追加で末尾に新しい区間ができる。
    entry_runs: Vec<Range<usize>>,
    /// 走査のルートの行。走査で作った表でなければ `NO_PARENT`
    root: u32,
    /// ディレクトリの形に分けられない項目
    detached: Vec<Item>,
    /// 最後に完全な走査をした時刻（UNIX 秒）。0 は未実施
    full_crawl_unix: i64,
    /// 最後の完全な走査から数えた差分走査の回数
    incremental_runs: u32,
    /// 走査の設定の指紋
    fingerprint: u64,
    /// 項目と表を変えるたびに増える。差分の走査の結果を使ってよいかの確認に使う
    generation: u64,
}

impl SourceData {
    fn new(name: &str) -> Self {
        Self {
            name: name.to_owned(),
            dirs: Arc::new(DirTable::new()),
            entry_runs: Vec::new(),
            root: NO_PARENT,
            detached: Vec::new(),
            full_crawl_unix: 0,
            incremental_runs: 0,
            fingerprint: 0,
            generation: 0,
        }
    }

    fn append_run(&mut self, run: Range<usize>) {
        if run.is_empty() {
            return;
        }
        if let Some(last) = self.entry_runs.last_mut()
            && last.end == run.start
        {
            last.end = run.end;
        } else {
            self.entry_runs.push(run);
        }
    }

    fn remap_runs(&mut self, moved_to: &[u32]) {
        let mut write = 0;
        for read in 0..self.entry_runs.len() {
            let positions = &moved_to[self.entry_runs[read].clone()];
            let Some(start) = positions.iter().position(|&pos| pos != u32::MAX) else {
                continue;
            };
            let end = positions[start..]
                .iter()
                .rfind(|&&pos| pos != u32::MAX)
                .copied()
                .unwrap();
            let run = positions[start] as usize..end as usize + 1;
            if write > 0 && self.entry_runs[write - 1].end == run.start {
                self.entry_runs[write - 1].end = run.end;
            } else {
                self.entry_runs[write] = run;
                write += 1;
            }
        }
        self.entry_runs.truncate(write);
        if self.entry_runs.capacity() > write + (write / 4).max(16) {
            self.entry_runs.shrink_to_fit();
        }
    }
}

/// 行 `dir` の完全なパスを `buf` の末尾に足す。
fn push_dir_path(dirs: &DirTable, dir: u32, buf: &mut String) {
    // 深さはふつう 10 に満たない。スタックの配列で足りる間は確保しない
    let mut stack: [&str; 24] = [""; 24];
    let mut depth = 0;
    let mut cur = dir;
    loop {
        let info = &dirs.entries[cur as usize];
        if depth == stack.len() {
            return push_dir_path_deep(dirs, dir, buf);
        }
        stack[depth] = dirs.suffix(cur as usize);
        depth += 1;
        if info.parent == NO_PARENT {
            break;
        }
        cur = info.parent;
    }
    for part in stack[..depth].iter().rev() {
        buf.push_str(part);
    }
}

fn push_dir_path_deep(dirs: &DirTable, dir: u32, buf: &mut String) {
    let mut parts: Vec<&str> = Vec::new();
    let mut cur = dir;
    loop {
        let info = &dirs.entries[cur as usize];
        parts.push(dirs.suffix(cur as usize));
        if info.parent == NO_PARENT {
            break;
        }
        cur = info.parent;
    }
    for part in parts.iter().rev() {
        buf.push_str(part);
    }
}

/// 全行の完全なパスを単一の連続 `String` アリーナに構築（61k 回の個別 `Box<str>` 確保を 1 回へ削減）。
struct FlatDirPaths {
    buf: String,
    spans: Vec<(u32, u32)>,
}

impl FlatDirPaths {
    #[inline]
    fn get(&self, dir: usize) -> &str {
        let (off, len) = self.spans[dir];
        &self.buf[off as usize..off as usize + len as usize]
    }
}

fn dir_paths(dirs: &DirTable) -> FlatDirPaths {
    let mut spans: Vec<(u32, u32)> = Vec::with_capacity(dirs.len());
    let mut buf = String::with_capacity(dirs.texts.len().saturating_mul(4));
    for (idx, info) in dirs.entries.iter().enumerate() {
        let off = buf.len() as u32;
        if info.parent != NO_PARENT {
            let (poff, plen) = spans[info.parent as usize];
            let p_start = poff as usize;
            let p_end = p_start + plen as usize;
            // Reserve before copying from self-slice to avoid overlapping borrow
            let suffix = dirs.suffix(idx);
            buf.reserve(plen as usize + suffix.len());
            // Copy parent slice from `buf` via bytes safely using range copy
            let old_len = buf.len();
            // SAFETY: `p_start..p_end` is a valid UTF-8 prefix already inside `buf`.
            // Use `extend_from_within` on underlying Vec<u8> for zero extra allocation.
            let vec = unsafe { buf.as_mut_vec() };
            vec.extend_from_within(p_start..p_end);
            debug_assert_eq!(vec.len(), old_len + plen as usize);
            buf.push_str(suffix);
        } else {
            buf.push_str(dirs.suffix(idx));
        }
        let len = (buf.len() as u32) - off;
        spans.push((off, len));
    }
    FlatDirPaths { buf, spans }
}

/// 2 つの断片をつなげた文字列同士を、つなげずに辞書順（バイト順）で比べる。
fn cmp_cat2(a: [&str; 2], b: [&str; 2]) -> Ordering {
    let (mut ai, mut bi) = (0, 0);
    let (mut ar, mut br) = (a[0].as_bytes(), b[0].as_bytes());
    loop {
        while ar.is_empty() && ai < 1 {
            ai += 1;
            ar = a[ai].as_bytes();
        }
        while br.is_empty() && bi < 1 {
            bi += 1;
            br = b[bi].as_bytes();
        }
        if ar.is_empty() || br.is_empty() {
            return ar.len().cmp(&br.len());
        }
        let n = ar.len().min(br.len());
        match ar[..n].cmp(&br[..n]) {
            Ordering::Equal => {
                ar = &ar[n..];
                br = &br[n..];
            }
            other => return other,
        }
    }
}

/// 投入の前に組み立てておく項目・ディレクトリ表・エイリアス。I/O もロックも要らないので、走査したスレッドで作る。
#[derive(Debug)]
pub struct PreparedItems {
    dirs: DirTable,
    /// ディレクトリのパスから行を引く（`push_item` で足した行だけ）
    dir_ids: HashMap<Box<str>, u32>,
    detached: Vec<Item>,
    entries: Vec<Entry>,
    /// 項目の順に並べたエイリアス。区切りは `alias_start`（先頭は 0、項目数 + 1 個）
    alias_flat: Vec<PackedAlias>,
    alias_start: Vec<u32>,
    /// 名前とエイリアスの文字列を、項目の順に 1 本へ並べたもの（位置はこの領域の中）
    texts: String,
    root: u32,
    fingerprint: u64,
    full_crawl_unix: i64,
    incremental_runs: u32,
}

impl PreparedItems {
    fn empty() -> Self {
        Self {
            dirs: DirTable::new(),
            dir_ids: HashMap::new(),
            detached: Vec::new(),
            entries: Vec::new(),
            alias_flat: Vec::new(),
            alias_start: vec![0],
            texts: String::new(),
            root: NO_PARENT,
            fingerprint: 0,
            full_crawl_unix: 0,
            incremental_runs: 0,
        }
    }

    pub fn new(items: Vec<Item>) -> Self {
        Self::with_aliases(items.into_iter().map(|item| (item, Vec::new())))
    }

    /// 利用者の別名も投入時に照合用へ変換する。別名は保存用の `Item` に含めない。
    pub fn with_aliases(items: impl IntoIterator<Item = (Item, Vec<String>)>) -> Self {
        let items = items.into_iter();
        let mut prepared = Self::empty();
        let (len, _) = items.size_hint();
        prepared.entries.reserve_exact(len);
        prepared.alias_start.reserve_exact(len);
        for (item, aliases) in items {
            prepared.push_item_with_aliases(item, aliases);
        }
        prepared.dir_ids = HashMap::new();
        prepared
    }

    /// 検証済みのスナップショットの 1 ソース分から作る。
    fn from_snapshot_source(source: SnapshotSource) -> Self {
        let mut prepared = Self::empty();
        prepared.root = source.root;
        prepared.fingerprint = source.fingerprint;
        prepared.full_crawl_unix = source.full_crawl_unix;
        prepared.incremental_runs = source.incremental_runs;
        let dir_text_bytes: usize = source.dirs.iter().map(|d| d.suffix.len()).sum();
        prepared
            .dirs
            .reserve_exact(source.dirs.len(), dir_text_bytes);
        let total: usize = source.dirs.iter().map(|d| d.children.len()).sum();
        prepared
            .entries
            .reserve_exact(total + source.detached.len());
        prepared
            .alias_start
            .reserve_exact(total + source.detached.len());

        if total >= 4096 {
            const CHUNK_DIRS: usize = 256;
            for node in &source.dirs {
                prepared.dirs.push(node.parent, node.mtime, &node.suffix);
            }
            struct PreparedChunk {
                entries: Vec<Entry>,
                alias_flat: Vec<PackedAlias>,
                alias_start: Vec<u32>,
                texts: String,
            }
            let chunks: Vec<PreparedChunk> = source
                .dirs
                .par_chunks(CHUNK_DIRS)
                .enumerate()
                .map(|(chunk_idx, dirs_slice)| {
                    let dir_base = (chunk_idx * CHUNK_DIRS) as u32;
                    let chunk_items: usize = dirs_slice.iter().map(|dir| dir.children.len()).sum();
                    let chunk_leaf_bytes: usize =
                        dirs_slice.iter().map(|dir| dir.children.name_bytes()).sum();
                    let mut entries = Vec::with_capacity(chunk_items);
                    let mut alias_flat = Vec::with_capacity(chunk_items + chunk_items / 4);
                    let mut alias_start = Vec::with_capacity(chunk_items + 1);
                    alias_start.push(0u32);
                    let mut texts = String::with_capacity(chunk_leaf_bytes + chunk_leaf_bytes / 2);
                    for (local_dir, node) in dirs_slice.iter().enumerate() {
                        let dir = dir_base + local_dir as u32;
                        for (leaf, kind) in node.children.iter() {
                            let leaf_off = place(&mut texts, leaf);
                            push_aliases(
                                &mut alias_flat,
                                &mut alias_start,
                                &mut texts,
                                leaf_off,
                                leaf,
                                kind,
                                leaf,
                                "",
                                Vec::new(),
                            );
                            entries.push(Entry {
                                leaf_off,
                                leaf_len: leaf.len() as u32,
                                dir,
                                source: 0,
                                kind,
                            });
                        }
                    }
                    PreparedChunk {
                        entries,
                        alias_flat,
                        alias_start,
                        texts,
                    }
                })
                .collect();
            drop(source.dirs);
            let total_aliases: usize = chunks.iter().map(|c| c.alias_flat.len()).sum();
            let total_texts: usize = chunks.iter().map(|c| c.texts.len()).sum();
            prepared.alias_flat.reserve_exact(total_aliases);
            prepared.texts.reserve_exact(total_texts);
            for chunk in chunks {
                let base_text = prepared.texts.len() as u32;
                let base_alias = prepared.alias_flat.len() as u32;
                prepared
                    .entries
                    .extend(chunk.entries.into_iter().map(|mut e| {
                        e.leaf_off += base_text;
                        e
                    }));
                prepared
                    .alias_flat
                    .extend(chunk.alias_flat.into_iter().map(|mut a| {
                        a.off += base_text;
                        a
                    }));
                prepared
                    .alias_start
                    .extend(chunk.alias_start[1..].iter().map(|&s| s + base_alias));
                prepared.texts.push_str(&chunk.texts);
            }
        } else {
            let leaf_bytes: usize = source.dirs.iter().map(|d| d.children.name_bytes()).sum();
            prepared.texts.reserve_exact(leaf_bytes * 2);
            for (dir, node) in source.dirs.into_iter().enumerate() {
                prepared.dirs.push(node.parent, node.mtime, &node.suffix);
                for (leaf, kind) in node.children.iter() {
                    prepared.push_scanned(dir as u32, leaf, kind);
                }
            }
        }
        for item in source.detached {
            prepared.push_item(item);
        }
        prepared.texts.shrink_to(prepared.texts.len() + TEXT_SLACK);
        prepared.dirs.shrink_to_fit();
        prepared.dir_ids = HashMap::new();
        prepared
    }

    /// 走査で見つけた項目を足す。種別はファイルかフォルダで、パスは命名に使わない
    fn push_scanned(&mut self, dir: u32, leaf: &str, kind: ItemKind) {
        let leaf_off = place(&mut self.texts, leaf);
        push_aliases(
            &mut self.alias_flat,
            &mut self.alias_start,
            &mut self.texts,
            leaf_off,
            leaf,
            kind,
            leaf,
            "",
            Vec::new(),
        );
        self.entries.push(Entry {
            leaf_off,
            leaf_len: leaf.len() as u32,
            dir,
            source: 0,
            kind,
        });
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 行を足す（同じパスの行があれば共有する）。親の無い行になる。
    fn intern(&mut self, dir: &str) -> u32 {
        if let Some(&id) = self.dir_ids.get(dir) {
            return id;
        }
        let id = self.dirs.push(NO_PARENT, 0, dir);
        self.dir_ids.insert(dir.into(), id);
        id
    }

    /// `item` を足す。走査で見つけた項目と同じ形ならディレクトリ表の形に分け、分けられなければ丸ごと持つ。
    fn push_item(&mut self, item: Item) {
        self.push_item_with_aliases(item, Vec::new());
    }

    fn push_item_with_aliases(&mut self, item: Item, user_aliases: Vec<String>) {
        let split = item.split_path();
        let leaf = split.map_or("", |(_, leaf)| leaf);
        let leaf_off = place(&mut self.texts, leaf);
        push_aliases(
            &mut self.alias_flat,
            &mut self.alias_start,
            &mut self.texts,
            leaf_off,
            leaf,
            item.kind,
            item.name(),
            item.path(),
            user_aliases,
        );
        let leaf_len = leaf.len() as u32;
        if let Some((dir, _)) = split {
            let dir = self.intern(dir);
            self.entries.push(Entry {
                leaf_off,
                leaf_len,
                dir,
                source: 0,
                kind: item.kind,
            });
        } else {
            let dir = DETACHED | self.detached.len() as u32;
            self.entries.push(Entry {
                leaf_off,
                leaf_len: 0,
                dir,
                source: 0,
                kind: item.kind,
            });
            self.detached.push(item);
        }
    }
}

/// 項目の文字列の塊（名前から、いちばん後ろのエイリアスの終わりまで）の範囲。
/// 名前と同じ文字列を指すエイリアスは、名前の範囲に収まる。
fn text_block(entry: &Entry, aliases: &[PackedAlias]) -> (usize, usize) {
    let start = entry.leaf_off as usize;
    let end = aliases
        .iter()
        .map(PackedAlias::end)
        .fold(start + entry.leaf_len as usize, usize::max);
    (start, end)
}

/// 走査の結果を、ロックの外で投入の形に直したもの（エイリアスの組み立ては件数に比例して重い）。
///
/// 差分走査の結果には、読み直したディレクトリの項目だけが入る。
/// 更新時刻が変わらなかったディレクトリの項目は、インデックスにあるものをそのまま使う。
#[derive(Debug)]
pub struct PreparedCrawl {
    /// 新しい表（前順）
    dirs: DirTable,
    /// 新しい表の各行に対応する前回の表の行
    prev: Vec<u32>,
    /// 読み直したディレクトリのうち、前回の表にもあったもの（その行の項目は入れ替わる）
    reread_prev: Vec<u32>,
    entries: Vec<Entry>,
    alias_flat: Vec<PackedAlias>,
    alias_start: Vec<u32>,
    /// 名前とエイリアスの文字列（`PreparedItems::texts` と同じ）
    texts: String,
    full: bool,
    generation: u64,
    fingerprint: u64,
    full_crawl_unix: i64,
    incremental_runs: u32,
}

impl PreparedCrawl {
    /// 走査の結果と、走査の前に立てた計画から作る。`now_unix` は完全な走査の時刻に記録する。
    pub fn new(nodes: Vec<DirNode>, plan: &CrawlPlan, now_unix: i64) -> Self {
        Self::new_observed(nodes, plan, now_unix, |_, _, _| {})
    }

    /// 計測器が構築途中の確保量を読むための入口。通常の構築では何もしない。
    #[doc(hidden)]
    pub fn new_observed(
        nodes: Vec<DirNode>,
        plan: &CrawlPlan,
        now_unix: i64,
        mut observe: impl FnMut(&str, usize, usize),
    ) -> Self {
        let full = plan.is_full();
        let total: usize = nodes
            .iter()
            .map(|n| n.children.as_ref().map_or(0, CrawlChildren::len))
            .sum();
        let dir_text_bytes: usize = nodes.iter().map(|n| n.suffix.len()).sum();
        let mut dirs = DirTable::with_capacity(nodes.len(), dir_text_bytes);
        let mut prev = Vec::with_capacity(nodes.len());
        let mut reread_prev = Vec::new();
        // 項目・エイリアス・文字列の積み方は、投入の下ごしらえ（`PreparedItems`）と同じ
        let mut built = PreparedItems::empty();
        built.entries.reserve_exact(total);
        // 命名は積み込み時の一度だけ。旧来の見積もりを使い、余りはロックの外で手放す。
        let text_bytes = nodes
            .iter()
            .filter_map(|n| n.children.as_ref())
            .map(CrawlChildren::name_bytes)
            .sum::<usize>()
            * 2;
        built.alias_flat.reserve_exact(total);
        built.alias_start.reserve_exact(total);
        built.texts.reserve_exact(text_bytes + TEXT_SLACK);
        observe(
            "prepared_reserved",
            built.texts.len(),
            built.texts.capacity(),
        );
        for (dir, node) in nodes.into_iter().enumerate() {
            dirs.push(node.parent, node.mtime, &node.suffix);
            prev.push(node.prev);
            let Some(children) = node.children else {
                continue;
            };
            if node.prev != NO_PREV {
                reread_prev.push(node.prev);
            }
            for (leaf, kind) in children.iter() {
                built.push_scanned(dir as u32, leaf, kind);
            }
        }
        // 見積もりの不足と余りのどちらでも、容量を len + TEXT_SLACK にそろえる。
        // 余裕を残すのは、最初の差分の取り込みで領域を確保し直して全体を写さないため
        built.texts.reserve_exact(TEXT_SLACK);
        built.texts.shrink_to(built.texts.len() + TEXT_SLACK);
        observe(
            "prepared_complete",
            built.texts.len(),
            built.texts.capacity(),
        );
        Self {
            dirs,
            prev,
            reread_prev,
            entries: built.entries,
            alias_flat: built.alias_flat,
            alias_start: built.alias_start,
            texts: built.texts,
            full,
            generation: plan.generation,
            fingerprint: plan.fingerprint,
            full_crawl_unix: if full { now_unix } else { plan.full_crawl_unix },
            incremental_runs: if full { 0 } else { plan.runs.saturating_add(1) },
        }
    }

    /// 入れ替える項目の数（差分走査では読み直したディレクトリの分だけ）。
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }
}

/// 追加する項目の塊。
struct NewEntries {
    entries: Vec<Entry>,
    alias_flat: Vec<PackedAlias>,
    /// 先頭は 0、項目数 + 1 個
    alias_start: Vec<u32>,
    /// 名前とエイリアスの文字列。位置はこの領域の中（足すときにインデックスの領域の位置へ直す）
    texts: String,
}

#[derive(Debug)]
pub struct Index {
    duplicate_aliases: OnceLock<DuplicateAliases>,
    content_positions: OnceLock<Vec<u32>>,
    /// 遅延生成する拡張子転置インデックス（CSR 形式）。アイドル時・更新時に解放する。
    extension_index: OnceLock<ExtensionIndex>,
    entries: Vec<Entry>,
    usages: UsageTable,
    /// 各項目の検索用エイリアス（投入時に 1 回だけ組み立てる）を、項目の順に 1 本へ並べたもの。
    /// 項目 `i` の分は `alias_flat[alias_start[i]..alias_start[i + 1]]`。
    /// 項目ごとに `Vec` を持つと、最小の確保と 24 バイトの頭が 1 件ごとに載る
    alias_flat: Vec<PackedAlias>,
    /// `alias_flat` の区切り。先頭は 0、`entries.len() + 1` 個
    alias_start: Vec<u32>,
    /// 名前（`Entry::leaf`）とエイリアスの文字列を、項目の順に 1 本へ並べたもの。
    /// 項目の分は「名前、続けて名前と違うエイリアス」の塊で、塊の並びは項目の並びと同じ。
    /// 項目を外すときは、この並びを保ったまま前へ詰める（`compact`）
    texts: String,
    /// `texts` のうち、どの項目にも属さない（外した項目の）バイト数。領域の 4 分の 1 を超えたら詰める
    dead_text: usize,
    sources: Vec<SourceData>,
    source_ids: HashMap<String, u32>,
    /// まだ投入されていない ID の使用実績。投入時に適用する
    pending_usage: HashMap<String, Usage>,
    /// 項目の位置を ID 順に並べたもの。ID から位置を二分探索で引く
    by_id: Vec<u32>,
    /// クエリ単位の学習ランキング
    learning: LearningTable,
}

#[derive(Debug)]
pub(crate) struct DuplicateAliases {
    pub shared_count: usize,
    pub representatives: Vec<u32>,
    /// 重複しない項目は u32::MAX。通常の照合をそのまま使う。
    pub entries: Vec<u32>,
}

/// 拡張子（ASCII 小文字畳み込み済み・`.` なし）→ エントリ位置の CSR 転置インデックス。
///
/// 遅延生成され、[`Index::trim_idle`] やインデックス更新時に自動解放される。
/// 設計着想: LingCore/WinShun (`SearchAccel::extTable`, MIT License)。
#[derive(Debug)]
pub(crate) struct ExtensionIndex {
    ranges: HashMap<Box<str>, (u32, u32)>,
    positions: Vec<u32>,
}

impl ExtensionIndex {
    fn build(index: &Index) -> Self {
        let mut counts: HashMap<Box<str>, u32> = HashMap::new();
        let mut lower_buf = String::new();
        let mut total = 0usize;

        for i in 0..index.entries.len() {
            let Some((_, ext)) = index.file_name_at(i).rsplit_once('.') else {
                continue;
            };
            let key = fold_ext_ascii(ext, &mut lower_buf);
            if let Some(c) = counts.get_mut(key) {
                *c += 1;
            } else {
                counts.insert(Box::<str>::from(key), 1);
            }
            total += 1;
        }

        let mut ranges: HashMap<Box<str>, (u32, u32)> = HashMap::with_capacity(counts.len());
        let mut cursors: HashMap<Box<str>, u32> = HashMap::with_capacity(counts.len());
        let mut offset = 0u32;
        for (ext, count) in counts {
            ranges.insert(ext.clone(), (offset, count));
            cursors.insert(ext, offset);
            offset += count;
        }

        let mut positions = vec![0u32; total];
        for i in 0..index.entries.len() {
            let Some((_, ext)) = index.file_name_at(i).rsplit_once('.') else {
                continue;
            };
            let key = fold_ext_ascii(ext, &mut lower_buf);
            if let Some(cursor) = cursors.get_mut(key) {
                positions[*cursor as usize] = i as u32;
                *cursor += 1;
            }
        }

        Self { ranges, positions }
    }

    /// 指定拡張子（大文字小文字を区別しない）を持つエントリ位置の昇順スライス。
    pub(crate) fn entries_for(&self, ext: &str) -> &[u32] {
        let range = if ext.bytes().all(|b| !b.is_ascii_uppercase()) {
            self.ranges.get(ext)
        } else {
            let folded = ext.to_ascii_lowercase();
            self.ranges.get(folded.as_str())
        };
        match range {
            Some(&(start, len)) => &self.positions[start as usize..(start + len) as usize],
            None => &[],
        }
    }

    fn heap_bytes(&self) -> usize {
        let map_entries = self.ranges.capacity()
            * (size_of::<Box<str>>() + size_of::<(u32, u32)>() + size_of::<u8>());
        let keys: usize = self.ranges.keys().map(|k| k.len()).sum();
        map_entries + keys + self.positions.capacity() * size_of::<u32>()
    }
}

#[inline]
fn fold_ext_ascii<'a>(ext: &'a str, buf: &'a mut String) -> &'a str {
    if ext.bytes().all(|b| !b.is_ascii_uppercase()) {
        ext
    } else {
        buf.clear();
        buf.push_str(ext);
        buf.make_ascii_lowercase();
        buf.as_str()
    }
}

impl Default for Index {
    fn default() -> Self {
        Self::new()
    }
}

/// 内容検索の間だけ持つ小さい写し。長い親パスは既存の不変なディレクトリ表を共有する。
pub struct ContentCandidates {
    dirs: Vec<Arc<DirTable>>,
    names: String,
    entries: Vec<(u16, u32, u32, u32, bool)>,
}

impl ContentCandidates {
    pub fn iter(&self) -> impl Iterator<Item = (Item, bool)> + '_ {
        self.entries.iter().map(|&(source, dir, at, len, pinned)| {
            let mut path = String::new();
            push_dir_path(&self.dirs[source as usize], dir, &mut path);
            path.push_str(&self.names[at as usize..at as usize + len as usize]);
            (Item::at_path(ItemKind::File, path), pinned)
        })
    }
}

impl Index {
    /// 登録フォルダ由来のテキストファイルだけを写す。本文・完全なパスは保持しない。
    pub fn content_candidates(
        &self,
        query: &crate::query::ParsedQuery<'_>,
        scope: &str,
    ) -> ContentCandidates {
        #[cfg(feature = "profile")]
        let _span = crate::profile::Span::new(10);
        let mut out = ContentCandidates {
            dirs: self.sources.iter().map(|s| Arc::clone(&s.dirs)).collect(),
            names: String::new(),
            entries: Vec::new(),
        };
        if !query.kinds.is_empty() && !query.kinds.contains(&ItemKind::File) {
            return out;
        }
        let scope = scope.trim_end_matches(['\\', '/']);
        let mut path = String::new();
        let positions = self.content_positions.get_or_init(|| {
            let mut positions: Vec<u32> = self
                .entries
                .iter()
                .enumerate()
                .filter(|(_, entry)| {
                    entry.kind == ItemKind::File
                        && !entry.is_detached()
                        && self.sources[entry.source as usize].root != NO_PARENT
                        && crate::content::supports(entry.leaf(&self.texts))
                })
                .map(|(pos, _)| pos as u32)
                .collect();
            positions.shrink_to_fit();
            positions
        });
        // 重なる登録フォルダ（`C:\` と `C:\Users\u` など）は同じファイルを別々のソースとして持つ。
        // 同じファイルを 2 回読まず、同じ ID の行を 2 つ返さないよう、先に来た 1 件だけにする。
        // ソースが 1 つだけなら同じパスは出ないので、パスを組み立てる手間をかけない。
        let dedup = self
            .sources
            .iter()
            .filter(|s| s.root != NO_PARENT && !s.entry_runs.is_empty())
            .count()
            > 1;
        let mut seen: HashMap<String, usize> = HashMap::new();
        for &pos in positions {
            let pos = pos as usize;
            let entry = &self.entries[pos];
            let name = entry.leaf(&self.texts);
            let ext = name.rsplit_once('.').map_or("", |(_, ext)| ext);
            if !query.extensions.is_empty()
                && !query.extensions.iter().any(|e| e.eq_ignore_ascii_case(ext))
            {
                continue;
            }
            if dedup || !scope.is_empty() {
                self.path_into(pos, &mut path);
                if !scope.is_empty() && !within(&path, scope) {
                    continue;
                }
            }
            if dedup {
                // Windows のパスは大文字小文字を区別しない。登録の表記が違っても同じファイルとして扱う
                let pinned = self.usages.get(pos).pinned;
                match seen.entry(path.to_lowercase()) {
                    std::collections::hash_map::Entry::Occupied(first) => {
                        out.entries[*first.get()].4 |= pinned;
                        continue;
                    }
                    std::collections::hash_map::Entry::Vacant(slot) => {
                        slot.insert(out.entries.len());
                    }
                }
            }
            let at = u32::try_from(out.names.len()).expect("内容検索の名前が 4 GB を超えた");
            out.names.push_str(name);
            out.entries.push((
                entry.source,
                entry.dir,
                at,
                name.len() as u32,
                self.usages.get(pos).pinned,
            ));
        }
        out
    }

    pub fn new() -> Self {
        Self {
            duplicate_aliases: OnceLock::new(),
            content_positions: OnceLock::new(),
            extension_index: OnceLock::new(),
            entries: Vec::new(),
            usages: UsageTable::default(),
            alias_flat: Vec::new(),
            alias_start: vec![0],
            texts: String::new(),
            dead_text: 0,
            sources: Vec::new(),
            source_ids: HashMap::new(),
            pending_usage: HashMap::new(),
            by_id: Vec::new(),
            learning: LearningTable::default(),
        }
    }

    /// 指定ソースの項目をすべて差し替える。他のソースの項目と使用実績は維持する。
    /// 同じ ID の項目が既にあれば使用実績を引き継ぐ。
    ///
    /// 差分走査の根拠（ディレクトリの更新時刻）は持たない形になる。次の走査は完全な走査になる。
    pub fn replace_source(&mut self, source: &str, items: Vec<Item>) {
        self.replace_source_prepared(source, PreparedItems::new(items));
    }

    /// [`PreparedItems`] で下ごしらえした項目で差し替える。エイリアスの組み立て（件数に比例して重い）を
    /// 呼び出し側がロックの外で済ませておけば、ロックを持つ時間は並べ替えだけになる。
    pub fn replace_source_prepared(&mut self, source: &str, prepared: PreparedItems) {
        self.replace_source_prepared_inner(source, prepared, true);
    }

    fn replace_source_prepared_inner(
        &mut self,
        source: &str,
        prepared: PreparedItems,
        finalize: bool,
    ) {
        let Some(sid) = self.source_id(source) else {
            return;
        };
        let PreparedItems {
            dirs,
            detached,
            entries,
            alias_flat,
            alias_start,
            texts,
            root,
            fingerprint,
            full_crawl_unix,
            incremental_runs,
            ..
        } = prepared;
        let keep: Vec<bool> = self
            .entries
            .iter()
            .map(|e| u32::from(e.source) != sid)
            .collect();
        let kept = self.collect_kept(sid, &keep);
        let data = &mut self.sources[sid as usize];
        data.dirs = Arc::new(dirs);
        data.root = root;
        data.detached = detached;
        data.full_crawl_unix = full_crawl_unix;
        data.incremental_runs = incremental_runs;
        data.fingerprint = fingerprint;
        data.generation += 1;
        self.replace_entries_inner(
            sid,
            Some(keep),
            None,
            kept,
            NewEntries {
                entries,
                alias_flat,
                alias_start,
                texts,
            },
            true,
            finalize,
        );
        self.initialize_dir_references(sid);
    }

    /// 手動投入ソース（`SOURCE_MANUAL`）の全件を差し替える。
    pub fn replace_all(&mut self, items: Vec<Item>) {
        self.replace_source(SOURCE_MANUAL, items);
    }

    /// このソースの次の走査を差分にできるか決め、できるなら前回の状態（表の写し）を返す。
    ///
    /// 差分にするには、前回の走査で各ディレクトリの更新時刻を覚えていて、かつ完全な走査から
    /// `FULL_CRAWL_INTERVAL_SECS` 秒・`MAX_INCREMENTAL_RUNS` 回を超えていないこと。
    /// 走査の設定（`fingerprint`）が前回と同じことも要る（深さや除外名が変わると、前回に読まなかった
    /// ディレクトリが出てくるので、子の一覧を使えない）。
    /// 返すのは表の共有だけでコピーは無いので、ロックを持つ時間は短い。走査はロックの外でする。
    pub fn crawl_plan(&self, source: &str, now_unix: i64, fingerprint: u64) -> CrawlPlan {
        let full = CrawlPlan {
            prev: None,
            fingerprint,
            full_crawl_unix: 0,
            runs: 0,
            generation: 0,
        };
        let Some(&sid) = self.source_ids.get(&source.to_lowercase()) else {
            return full;
        };
        let data = &self.sources[sid as usize];
        let age = now_unix.saturating_sub(data.full_crawl_unix);
        // 時計が戻った（age が負）ときも完全な走査にする。前回がいつだったか信用できない
        if data.full_crawl_unix == 0
            || !(0..FULL_CRAWL_INTERVAL_SECS).contains(&age)
            || data.incremental_runs >= MAX_INCREMENTAL_RUNS
            || data.fingerprint != fingerprint
            || data.root == NO_PARENT
            || data.dirs.entries.iter().all(|d| d.mtime == 0)
        {
            return full;
        }
        CrawlPlan {
            prev: Some(PrevTree::new(Arc::clone(&data.dirs), data.root)),
            fingerprint,
            full_crawl_unix: data.full_crawl_unix,
            runs: data.incremental_runs,
            generation: data.generation,
        }
    }

    /// 走査の結果でソースを差し替える。戻り値はそのソースの項目の数。
    ///
    /// 完全な走査はソースを丸ごと入れ替える。差分の走査は、読み直したディレクトリの項目だけを入れ替え、
    /// 読み直さなかったディレクトリの項目は動かさない。
    /// 走査している間にソースが差し替わっていたら差分の結果は使えず `StaleCrawl` を返す（何も変えない）。
    /// 呼び出し側は完全な走査をやり直す。
    pub fn apply_crawl(
        &mut self,
        source: &str,
        prepared: PreparedCrawl,
    ) -> Result<usize, StaleCrawl> {
        let Some(sid) = self.source_id(source) else {
            return Ok(0);
        };
        if !prepared.full && self.sources[sid as usize].generation != prepared.generation {
            return Err(StaleCrawl);
        }
        let PreparedCrawl {
            dirs,
            prev,
            reread_prev,
            entries,
            alias_flat,
            alias_start,
            texts,
            full,
            fingerprint,
            full_crawl_unix,
            incremental_runs,
            ..
        } = prepared;

        let (keep, remap) = if full {
            let keep: Vec<bool> = self
                .entries
                .iter()
                .map(|e| u32::from(e.source) != sid)
                .collect();
            (keep, None)
        } else {
            // 前回の行 → 新しい行。読み直した行と、今回見つからなかった行は項目を外す
            let old_len = self.sources[sid as usize].dirs.len();
            let mut to_new = vec![NO_PREV; old_len];
            for (new, &old) in prev.iter().enumerate() {
                if old != NO_PREV {
                    to_new[old as usize] = new as u32;
                }
            }
            for &old in &reread_prev {
                to_new[old as usize] = NO_PREV;
            }
            let keep: Vec<bool> = self
                .entries
                .iter()
                .map(|e| {
                    u32::from(e.source) != sid
                        || e.is_detached()
                        || to_new[e.dir as usize] != NO_PREV
                })
                .collect();
            (keep, Some(to_new))
        };
        let kept = self.collect_kept(sid, &keep);
        let data = &mut self.sources[sid as usize];
        data.root = if dirs.is_empty() { NO_PARENT } else { 0 };
        data.dirs = Arc::new(dirs);
        data.full_crawl_unix = full_crawl_unix;
        data.incremental_runs = incremental_runs;
        data.fingerprint = fingerprint;
        data.generation += 1;
        if full {
            data.detached = Vec::new();
        }
        self.replace_entries(
            sid,
            keep,
            remap.as_deref(),
            kept,
            NewEntries {
                entries,
                alias_flat,
                alias_start,
                texts,
            },
            full,
        );
        self.initialize_dir_references(sid);
        Ok(self.sources[sid as usize]
            .entry_runs
            .iter()
            .map(Range::len)
            .sum())
    }

    fn initialize_dir_references(&mut self, sid: u32) {
        let data = &mut self.sources[sid as usize];
        let table = Arc::make_mut(&mut data.dirs);
        table.add_reference(data.root);
        for run in &data.entry_runs {
            for entry in &self.entries[run.clone()] {
                if !entry.is_detached() {
                    table.add_reference(entry.dir);
                }
            }
        }
    }

    fn compact_source_dirs(&mut self, sid: u32) {
        let data = &mut self.sources[sid as usize];
        let (dirs, remap) = data.dirs.compact_live();
        for run in &data.entry_runs {
            for entry in &mut self.entries[run.clone()] {
                if !entry.is_detached() {
                    entry.dir = remap[entry.dir as usize];
                    debug_assert_ne!(entry.dir, NO_PARENT);
                }
            }
        }
        if data.root != NO_PARENT {
            data.root = remap[data.root as usize];
        }
        data.dirs = Arc::new(dirs);
    }

    /// 指定ソースのうち、`scopes` の各場所とその配下にある項目だけを差し替える（変更監視からの差分の取り込み）。
    /// `prepared` はその範囲に今ある項目。範囲の外の項目と、ほかのソースには触れない。
    /// 全体を差し替える [`Self::replace_source_prepared`] と違い、項目を詰めて足すだけなので、
    /// 一時的に 2 倍のメモリを持たない。使用実績の引き継ぎは同じ。戻り値は範囲から外した件数。
    ///
    /// 範囲の項目はパスを組み立てて照合する。範囲の中のディレクトリと、範囲の項目を外したディレクトリは
    /// 更新時刻を消すので、次の差分走査が必ず読み直す。
    /// ディレクトリの形に分けられない項目（アプリなど）は、このソースにあっても外さない。
    pub fn replace_within(
        &mut self,
        source: &str,
        scopes: &[String],
        prepared: PreparedItems,
    ) -> usize {
        let Some(sid) = self.source_id(source) else {
            return 0;
        };
        let scopes = outermost_scopes(scopes.to_vec());
        // 範囲の親（その中に範囲そのものの項目がある）。末尾の区切りと区切りの種類を揃えて並べる
        let mut scope_parents: Vec<String> = scopes
            .iter()
            .filter_map(|s| {
                let cut = s.rfind(['\\', '/'])?;
                Some(s[..cut].to_owned())
            })
            .collect();
        scope_parents.sort_unstable_by(|a, b| scope_cmp(a, b));

        // 1. ディレクトリごとに「範囲の中か」「範囲の親か」を決める（親が範囲の中なら配下も範囲の中）
        let data = &self.sources[sid as usize];
        let dirs: &DirTable = &data.dirs;
        const OUTSIDE: u8 = 0;
        const INSIDE: u8 = 1;
        const PARENT: u8 = 2;
        let mut state = vec![OUTSIDE; dirs.len()];
        // 範囲の中・親のディレクトリのパス → 行（新しく入る項目の行を探すのに使う）
        let mut known: HashMap<String, u32> = HashMap::new();
        let mut buf = String::new();
        let mut cleared = Vec::new();
        let mut has_scope_rows = false;
        for (d, info) in dirs.entries.iter().enumerate() {
            let inside = info.parent != NO_PARENT && state[info.parent as usize] == INSIDE;
            if inside {
                state[d] = INSIDE;
            } else {
                buf.clear();
                push_dir_path(dirs, d as u32, &mut buf);
                if within_any(&buf, &scopes) {
                    state[d] = INSIDE;
                } else {
                    let trimmed = buf.trim_end_matches(['\\', '/']);
                    if scope_parents
                        .binary_search_by(|p| scope_cmp(p, trimmed))
                        .is_ok()
                    {
                        state[d] = PARENT;
                    }
                }
            }
            if state[d] == INSIDE {
                cleared.push(d as u32);
            }
            if state[d] != OUTSIDE {
                has_scope_rows = true;
                if !prepared.dirs.is_empty() {
                    if inside {
                        buf.clear();
                        push_dir_path(dirs, d as u32, &mut buf);
                    }
                    known.insert(buf.clone(), d as u32);
                }
            }
        }

        // 2. 範囲の中の項目を外す
        let mut removed_positions: Vec<usize> = Vec::new();
        let mut last_dir = u32::MAX;
        let mut dir_path = String::new();
        for pos in data
            .entry_runs
            .iter()
            .filter(|_| has_scope_rows)
            .cloned()
            .flatten()
        {
            let entry = &self.entries[pos];
            if entry.is_detached() {
                continue;
            }
            let hit = match state[entry.dir as usize] {
                INSIDE => true,
                PARENT => {
                    if entry.dir != last_dir {
                        dir_path.clear();
                        push_dir_path(dirs, entry.dir, &mut dir_path);
                        last_dir = entry.dir;
                    }
                    buf.clear();
                    buf.push_str(&dir_path);
                    buf.push_str(entry.leaf(&self.texts));
                    let hit = within_any(&buf, &scopes);
                    if hit {
                        cleared.push(entry.dir);
                    }
                    hit
                }
                _ => false,
            };
            if hit {
                removed_positions.push(pos);
            }
        }
        let removed = removed_positions.len();

        // 範囲の中身が前と同じなら、項目表は触らない（一時ファイルが作られて消えた、フォルダの時刻だけが変わった、など）。
        // 項目表の詰め直しと位置表の直しは全件に比例するので、数百万件の索引ではロックを数十 ms 持つ。
        // 更新時刻だけ消すので、次の差分走査は読み直す。
        if self.scope_unchanged(&removed_positions, &known, &prepared) {
            let data = &mut self.sources[sid as usize];
            data.generation += 1;
            if !cleared.is_empty() {
                let table = Arc::make_mut(&mut data.dirs);
                for d in cleared {
                    table.entries[d as usize].mtime = 0;
                }
            }
            return removed;
        }
        let mut kept = HashMap::new();
        let mut id = String::new();
        let keep = (removed != 0).then(|| {
            let mut keep = vec![true; self.entries.len()];
            for &pos in &removed_positions {
                keep[pos] = false;
                let usage = self.usages.get(pos);
                if usage.is_used() {
                    self.id_into(pos, &mut id);
                    kept.insert(id.clone(), *usage);
                }
            }
            keep
        });

        // 3. 表を整える。更新時刻を消し、新しく入るディレクトリの行を足す
        let PreparedItems {
            dirs: new_dirs,
            detached,
            entries: mut new_entries,
            alias_flat,
            alias_start,
            texts,
            ..
        } = prepared;
        let data = &mut self.sources[sid as usize];
        data.generation += 1;
        let table = Arc::make_mut(&mut data.dirs);
        for d in cleared {
            table.entries[d as usize].mtime = 0;
        }
        for pos in removed_positions {
            table.remove_reference(self.entries[pos].dir);
        }
        let mut local_to_row: Vec<u32> = Vec::with_capacity(new_dirs.len());
        for (idx, info) in new_dirs.entries.iter().enumerate() {
            let suffix = new_dirs.suffix(idx);
            let row = match known.get(suffix) {
                Some(&row) => row,
                None => {
                    let row = table.push(info.parent, info.mtime, suffix);
                    known.insert(suffix.to_owned(), row);
                    row
                }
            };
            local_to_row.push(row);
        }
        // 起動時に無かった登録フォルダが変更監視で戻ったときは、走査のルートがまだ無い。
        // ルートが無いソースは内容検索から外れるので、戻った範囲にルート自身の行があれば、それをルートにする。
        // 無ければ（空のフォルダなど）ルートは無いまま。ルートは走査（`apply_crawl`）と同じく参照を 1 つ持つ。
        let new_root = (data.root == NO_PARENT && !new_dirs.is_empty())
            .then(|| {
                let wanted = source.trim_end_matches(['\\', '/']);
                (0..new_dirs.len())
                    .find(|&i| {
                        new_dirs
                            .suffix(i)
                            .trim_end_matches(['\\', '/'])
                            .eq_ignore_ascii_case(wanted)
                    })
                    .map(|i| local_to_row[i])
            })
            .flatten();
        if let Some(row) = new_root {
            data.root = row;
            table.add_reference(row);
        }
        // 分けられなかった項目は表の外に持つ。このソースの一覧に足す
        let base = data.detached.len() as u32;
        data.detached.extend(detached);
        for entry in &mut new_entries {
            entry.dir = if entry.is_detached() {
                DETACHED | (base + entry.detached_index() as u32)
            } else {
                let row = local_to_row[entry.dir as usize];
                table.add_reference(row);
                row
            };
        }
        let compact_dirs = table.dead_rows >= 256 && table.dead_rows >= table.len().div_ceil(4);

        self.replace_entries_inner(
            sid,
            keep,
            None,
            kept,
            NewEntries {
                entries: new_entries,
                alias_flat,
                alias_start,
                texts,
            },
            false,
            true,
        );
        if compact_dirs {
            self.compact_source_dirs(sid);
        }
        removed
    }

    /// 外す項目（`removed`）と、これから入る項目が、同じディレクトリの同じ名前・種別の集まりか。
    /// ディレクトリに分けられない項目があるときと、まだ表に無いディレクトリがあるときは「違う」とする。
    /// `known` は範囲の中・親のディレクトリのパス → 行。
    fn scope_unchanged(
        &self,
        removed: &[usize],
        known: &HashMap<String, u32>,
        prepared: &PreparedItems,
    ) -> bool {
        if !prepared.detached.is_empty() || prepared.entries.len() != removed.len() {
            return false;
        }
        let mut new_keys: Vec<(u32, &str, u8)> = Vec::with_capacity(removed.len());
        for entry in &prepared.entries {
            if entry.is_detached() {
                return false;
            }
            if prepared.dirs.get(entry.dir as usize).is_none() {
                return false;
            }
            let suffix = prepared.dirs.suffix(entry.dir as usize);
            let Some(&row) = known.get(suffix) else {
                return false;
            };
            new_keys.push((row, entry.leaf(&prepared.texts), entry.kind as u8));
        }
        let mut old_keys: Vec<(u32, &str, u8)> = removed
            .iter()
            .map(|&pos| {
                let entry = &self.entries[pos];
                (entry.dir, entry.leaf(&self.texts), entry.kind as u8)
            })
            .collect();
        new_keys.sort_unstable();
        old_keys.sort_unstable();
        new_keys == old_keys
    }

    /// 外す項目のうち実績のあるものを、ID を鍵にして取り出す（戻ってきたときに引き継ぐ）。
    /// `sid` のソースの項目だけが対象。
    fn collect_kept(&self, sid: u32, keep: &[bool]) -> HashMap<String, Usage> {
        let mut kept = HashMap::new();
        let mut buf = String::new();
        for (pos, usage) in self.usages.iter() {
            if !keep[pos] && u32::from(self.entries[pos].source) == sid && usage.is_used() {
                self.id_into(pos, &mut buf);
                kept.insert(buf.clone(), *usage);
            }
        }
        kept
    }

    /// 項目を外して前へ詰める。並びは変えない。戻り値は元の位置から新しい位置への対応（外したものは `u32::MAX`）。
    ///
    /// 配列は作り直さず、その場で詰める（一時的に 2 倍のメモリを持たない）。
    ///
    /// 文字列領域は、外した分が領域の 4 分の 1 に届くまでは詰めず、使われない塊として残す（`dead_text`）。
    /// 変更監視からの差分の取り込みはふつう数件を外すだけで、そのたびに後ろの全部の文字列を前へ写し、
    /// 全項目の位置を直すと、ロックを持つ時間が延びる（50 万件で数 ms）。届いたら、残す項目の塊を前へ写して詰める。
    /// 塊の並びは項目の並びと同じなので、後ろの塊を壊さない。続けて残る塊は 1 回の写しにまとめる。
    fn compact(&mut self, keep: &[bool]) -> Vec<u32> {
        self.duplicate_aliases.take();
        self.content_positions.take();
        self.extension_index.take();
        let n = self.entries.len();
        let mut moved_to = vec![u32::MAX; n];
        let mut start = Vec::with_capacity(self.alias_start.len());
        start.push(0u32);
        let (mut write, mut write_alias, mut write_text) = (0usize, 0usize, 0usize);

        let removed_text: usize = keep
            .iter()
            .enumerate()
            .filter(|&(_, &k)| !k)
            .map(|(read, _)| {
                let range = self.alias_start[read] as usize..self.alias_start[read + 1] as usize;
                let (from, to) = text_block(&self.entries[read], &self.alias_flat[range]);
                to - from
            })
            .sum();
        let compact_text = (self.dead_text + removed_text) * 4 > self.texts.len();
        if !compact_text {
            self.dead_text += removed_text;
        }
        // まだ写していない塊の連なり（元の範囲の始まり・終わり、写し先の始まり）
        let mut run: Option<(usize, usize, usize)> = None;
        // SAFETY: 領域は文字列の塊の並びで、塊は丸ごと（先頭から末尾まで）動く。
        // 動かした後も、各文字列は UTF-8 の境界から始まり境界で終わる
        let mut bytes = compact_text.then_some(unsafe { self.texts.as_mut_vec() });
        for (read, &k) in keep.iter().enumerate() {
            if !k {
                continue;
            }
            let (from, to) = (
                self.alias_start[read] as usize,
                self.alias_start[read + 1] as usize,
            );
            if let Some(bytes) = bytes.as_deref_mut() {
                let (block_start, block_end) =
                    text_block(&self.entries[read], &self.alias_flat[from..to]);
                debug_assert!(
                    block_start >= write_text,
                    "塊が項目の並びと違う順に並んでいる"
                );
                let shift = (block_start - write_text) as u32;
                if let Some((_, end, _)) = &mut run
                    && *end == block_start
                {
                    *end = block_end;
                } else if let Some((s, e, d)) = run.replace((block_start, block_end, write_text))
                    && s != d
                {
                    bytes.copy_within(s..e, d);
                }
                write_text += block_end - block_start;
                if shift != 0 {
                    self.entries[read].leaf_off -= shift;
                    for a in &mut self.alias_flat[from..to] {
                        a.off -= shift;
                    }
                }
            }
            if write != read {
                self.entries.swap(write, read);
            }
            for a in from..to {
                if write_alias != a {
                    self.alias_flat.swap(write_alias, a);
                }
                write_alias += 1;
            }
            start.push(write_alias as u32);
            moved_to[read] = write as u32;
            write += 1;
        }
        if let Some(bytes) = bytes {
            if let Some((s, e, d)) = run
                && s != d
            {
                bytes.copy_within(s..e, d);
            }
            // 切り詰めは `Vec` の側で行う。写した後の領域は、末尾に古い文字列の残りがあり、`String` の境界の確認に通らない
            bytes.truncate(write_text);
            self.dead_text = 0;
        }
        self.entries.truncate(write);
        self.alias_flat.truncate(write_alias);
        self.alias_start = start;
        self.usages.remap(&moved_to);
        for source in &mut self.sources {
            source.remap_runs(&moved_to);
        }
        moved_to
    }

    /// `keep` が false の項目を外し、`new` を足す。`remap` があれば、残す項目のディレクトリの番号を付け替える。
    /// `by_id` は、変わった項目が少なければ差し込みで直し、多ければ作り直す（`rebuild_all` なら必ず作り直す）。
    /// 呼ぶ前に、ディレクトリ表は新しい項目が使う形にしておく（外す項目の ID は `kept` に取り出しておく）。
    fn replace_entries(
        &mut self,
        sid: u32,
        keep: Vec<bool>,
        remap: Option<&[u32]>,
        kept: HashMap<String, Usage>,
        new: NewEntries,
        rebuild_all: bool,
    ) {
        self.replace_entries_inner(sid, Some(keep), remap, kept, new, rebuild_all, true);
    }

    #[allow(clippy::too_many_arguments)]
    fn replace_entries_inner(
        &mut self,
        sid: u32,
        keep: Option<Vec<bool>>,
        remap: Option<&[u32]>,
        mut kept: HashMap<String, Usage>,
        new: NewEntries,
        rebuild_all: bool,
        finalize: bool,
    ) {
        let NewEntries {
            entries: new_entries,
            alias_flat: new_aliases,
            alias_start: new_alias_start,
            texts: new_texts,
        } = new;
        // 位置は 32 ビット。領域が届く前に止める（外す前の大きさで見るので、少し早めに止まる）
        assert!(
            self.texts.len() + new_texts.len() <= u32::MAX as usize,
            "索引の文字列領域が 4 GB を超えた"
        );
        if let (Some(remap), Some(keep)) = (remap, &keep) {
            for (entry, &k) in self.entries.iter_mut().zip(keep) {
                if k && u32::from(entry.source) == sid && !entry.is_detached() {
                    entry.dir = remap[entry.dir as usize];
                }
            }
        }
        let previous_groups = self.duplicate_aliases.take();
        self.content_positions.take();
        self.extension_index.take();
        // 追加だけなら、既存の位置・並びはすべてそのまま使える。
        let moved_to = keep.map(|keep| crate::measure!(19, self.compact(&keep)));
        let old_len = self.entries.len();
        let added = new_entries.len();

        self.entries.reserve_exact(added);
        self.alias_flat.reserve_exact(new_aliases.len());
        self.alias_start.reserve_exact(added);
        let base = self.alias_flat.len() as u32;
        // 新しい項目の文字列は、今の領域の末尾に続く。位置をその分だけずらす
        let base_text = self.texts.len() as u32;

        let carry = !kept.is_empty() || !self.pending_usage.is_empty();
        let data = &self.sources[sid as usize];
        let mut dir_path = String::new();
        let mut last_dir = u32::MAX;
        let mut id = String::new();
        for (pushed, mut entry) in new_entries.into_iter().enumerate() {
            entry.source = sid as u16;
            let usage = if carry {
                id.clear();
                if entry.is_detached() {
                    id.push_str(data.detached[entry.detached_index()].id());
                } else {
                    if entry.dir != last_dir {
                        dir_path.clear();
                        push_dir_path(&data.dirs, entry.dir, &mut dir_path);
                        last_dir = entry.dir;
                    }
                    id.push_str(&dir_path);
                    id.push_str(entry.leaf(&new_texts));
                }
                kept.remove(id.as_str())
                    .or_else(|| self.pending_usage.remove(id.as_str()))
                    .unwrap_or_default()
            } else {
                Usage::default()
            };
            entry.leaf_off += base_text;
            self.entries.push(entry);
            if usage.last_used != NEVER_USED || usage.uses > 0 || usage.pinned {
                self.usages.used.push(((old_len + pushed) as u32, usage));
            }
        }
        self.sources[sid as usize].append_run(old_len..old_len + added);
        self.alias_flat
            .extend(new_aliases.into_iter().map(|mut alias| {
                alias.off += base_text;
                alias
            }));
        self.alias_start
            .extend(new_alias_start[1..].iter().map(|s| s + base));
        if self.texts.is_empty() {
            // 丸ごと入れ替えるときは、写さずに領域ごと受け取る（一時的に 2 倍のメモリを持たない）
            self.texts = new_texts;
        } else {
            // 数件を足すたびに領域全体を確保し直して写さない。足りないときだけ、8 分の 1 の余裕を付けて広げる
            // （余裕は、余った容量を手放す基準の 4 分の 1 より小さい）
            if self.texts.capacity() - self.texts.len() < new_texts.len() {
                self.texts
                    .reserve_exact(new_texts.len() + self.texts.len() / 8);
            }
            self.texts.push_str(&new_texts);
        }
        // 今回の走査に無かった項目の実績は保留に移す。保存の一時ファイルと置き換え・共有フォルダの一時的な不調で
        // 1 回だけ見えなかった項目が次の走査で戻ったとき、お気に入りと回数が消えていないように（古い分は prune_usage が捨てる）
        self.pending_usage.extend(kept);

        // 余った容量は手放す（外した項目が多かったとき）
        let len = self.entries.len();
        if self.entries.capacity() > len + len / 4 {
            self.entries.shrink_to_fit();
            self.alias_start.shrink_to_fit();
        }
        if self.alias_flat.capacity() > self.alias_flat.len() + self.alias_flat.len() / 4 {
            self.alias_flat.shrink_to_fit();
        }
        if self.texts.capacity() > self.texts.len() + self.texts.len() / 4 {
            // 小さい索引でも最初の差分の取り込み用の余裕を落とさない。
            self.texts.shrink_to(self.texts.len() + TEXT_SLACK);
        }

        if !finalize {
            return;
        }
        #[cfg(feature = "profile")]
        let id_span = crate::profile::Span::new(20);
        if rebuild_all || added > 4096 || added * 8 > len {
            self.rebuild_by_id();
        } else {
            self.patch_by_id(moved_to.as_deref(), old_len);
        }
        if self.by_id.capacity() > self.by_id.len() + self.by_id.len() / 4 {
            self.by_id.shrink_to_fit();
        }
        #[cfg(feature = "profile")]
        drop(id_span);
        #[cfg(feature = "profile")]
        let _alias_span = crate::profile::Span::new(21);
        // 少量の更新では既存の共有グループの位置だけを直す。新しい単独名は直接照合できる。
        if !rebuild_all
            && added <= 4096
            && added * 8 <= len
            && let Some(previous) = previous_groups
        {
            let mut shared_count = previous.shared_count;
            let mut representatives = previous.representatives;
            let mut entries = previous.entries;
            if let Some(moved_to) = moved_to {
                shared_count = 0;
                representatives.fill(u32::MAX);
                // 新しい位置は元の位置以下なので、未読のグループを壊さず前へ詰められる。
                for (old, new) in moved_to.into_iter().enumerate() {
                    if new == u32::MAX {
                        continue;
                    }
                    let group = entries[old];
                    entries[new as usize] = group;
                    shared_count += usize::from(group != u32::MAX);
                    if group != u32::MAX && representatives[group as usize] == u32::MAX {
                        representatives[group as usize] = new;
                    }
                }
                entries.truncate(old_len);
            }
            entries.resize(len, u32::MAX);
            if added <= 16 {
                // 数件の更新では、短い文字列の比較で引く。全グループのハッシュ表を作らない。
                for (pos, slot) in entries.iter_mut().enumerate().skip(old_len) {
                    let [alias] = self.aliases_of(pos) else {
                        continue;
                    };
                    if let Some(group) = representatives.iter().position(|&representative| {
                        if representative == u32::MAX {
                            return false;
                        }
                        let previous = &self.aliases_of(representative as usize)[0];
                        previous.role() == alias.role()
                            && previous.looseness() == alias.looseness()
                            && previous.text(&self.texts) == alias.text(&self.texts)
                    }) {
                        *slot = group as u32;
                    }
                }
            } else {
                let keys: HashMap<_, _> = representatives
                    .iter()
                    .enumerate()
                    .filter(|&(_, &pos)| pos != u32::MAX)
                    .map(|(group, &pos)| {
                        let alias = &self.aliases_of(pos as usize)[0];
                        (
                            (
                                alias.text(&self.texts),
                                alias.role() as u8,
                                alias.looseness() as u8,
                            ),
                            group as u32,
                        )
                    })
                    .collect();
                for (pos, slot) in entries.iter_mut().enumerate().skip(old_len) {
                    if let [alias] = self.aliases_of(pos)
                        && let Some(&group) = keys.get(&(
                            alias.text(&self.texts),
                            alias.role() as u8,
                            alias.looseness() as u8,
                        ))
                    {
                        *slot = group;
                    }
                }
            }
            shared_count += entries[old_len..]
                .iter()
                .filter(|&&group| group != u32::MAX)
                .count();
            // 消えたグループは照合しない。番号は維持し、全体再構築時に詰め直す。
            self.duplicate_aliases
                .set(DuplicateAliases {
                    shared_count,
                    representatives,
                    entries,
                })
                .unwrap();
        }
        // 入力後の最初の検索へ構築費を持ち込まない。索引の取り込みはバックグラウンドで行う。
        if self.len() >= 4096 {
            self.duplicate_aliases();
        }
    }

    /// `by_id` を、外した項目の位置の付け替えと、足した項目（`old_len..`）の差し込みで直す。
    /// 全件を ID で並べ直すと、数十万件では変更 1 件ごとにロックを長く持つ。
    fn patch_by_id(&mut self, moved_to: Option<&[u32]>, old_len: usize) {
        if let Some(moved_to) = moved_to {
            self.by_id.retain_mut(|pos| {
                let to = moved_to[*pos as usize];
                *pos = to;
                to != u32::MAX
            });
        }
        let mut buf = String::new();
        let mut added: Vec<(String, u32)> = (old_len..self.entries.len())
            .map(|pos| {
                self.id_into(pos, &mut buf);
                (buf.clone(), pos as u32)
            })
            .collect();
        added.sort_unstable();
        if added.len() <= 1 {
            // 1 件なら既存の容量へ差し込み、全件ぶんの新しい配列を作らない。
            self.by_id.reserve(added.len());
            for (id, pos) in added {
                let at = self.by_id.partition_point(|&other| {
                    self.id_into(other as usize, &mut buf);
                    buf.as_str() <= id.as_str()
                });
                self.by_id.insert(at, pos);
            }
            return;
        }
        // 足すのはふつう数件なので、差し込む位置を二分探索で探し、間は丸ごと写す（全件の文字列比較をしない）
        let mut merged = Vec::with_capacity(self.by_id.len() + added.len());
        let mut from = 0;
        for (id, pos) in &added {
            let at = from
                + self.by_id[from..].partition_point(|&other| {
                    self.id_into(other as usize, &mut buf);
                    buf.as_str() <= id.as_str()
                });
            merged.extend_from_slice(&self.by_id[from..at]);
            merged.push(*pos);
            from = at;
        }
        merged.extend_from_slice(&self.by_id[from..]);
        self.by_id = merged;
    }

    fn rebuild_by_id(&mut self) {
        // 並べ替えの比較ごとにパスを組み立てると遅いので、単一連続アリーナで完全なパスを作る
        let tables: Vec<FlatDirPaths> = self.sources.iter().map(|s| dir_paths(&s.dirs)).collect();
        let mut by_id: Vec<u32> = (0..self.entries.len() as u32).collect();
        by_id.par_sort_unstable_by(|&a, &b| {
            cmp_cat2(
                self.id_parts(&tables, a as usize),
                self.id_parts(&tables, b as usize),
            )
        });
        self.by_id = by_id;
    }

    /// 項目の ID を 2 つの断片で返す（`tables` はソースごとの全行の完全なパス）。
    fn id_parts<'a>(&'a self, tables: &'a [FlatDirPaths], pos: usize) -> [&'a str; 2] {
        let entry = &self.entries[pos];
        let source = entry.source as usize;
        if entry.is_detached() {
            [
                self.sources[source].detached[entry.detached_index()].id(),
                "",
            ]
        } else {
            [
                tables[source].get(entry.dir as usize),
                entry.leaf(&self.texts),
            ]
        }
    }

    /// 項目の ID を `buf` に組み立てる（`buf` は上書きする）。
    fn id_into(&self, pos: usize, buf: &mut String) {
        let entry = &self.entries[pos];
        let data = &self.sources[entry.source as usize];
        buf.clear();
        if entry.is_detached() {
            buf.push_str(data.detached[entry.detached_index()].id());
        } else {
            push_dir_path(&data.dirs, entry.dir, buf);
            buf.push_str(entry.leaf(&self.texts));
        }
    }

    /// 保持しているヒープ量の内訳（要求したバイト数の概算。計測用）。
    pub fn memory_breakdown(&self) -> Vec<(&'static str, usize)> {
        use std::mem::size_of;
        let entries = self.entries.capacity() * size_of::<Entry>()
            + self
                .sources
                .iter()
                .map(|s| s.entry_runs.capacity() * size_of::<Range<usize>>())
                .sum::<usize>();
        let detached: usize = self
            .sources
            .iter()
            .map(|s| {
                s.detached.capacity() * size_of::<Item>()
                    + s.detached
                        .iter()
                        .map(|i| i.id().len() + i.name().len() + i.path().len())
                        .sum::<usize>()
            })
            .sum();
        let dirs: usize = self.sources.iter().map(|s| s.dirs.heap_bytes()).sum();
        vec![
            (
                "duplicate_aliases",
                self.duplicate_aliases.get().map_or(0, |groups| {
                    (groups.entries.capacity() + groups.representatives.capacity())
                        * size_of::<u32>()
                }),
            ),
            (
                "content_positions",
                self.content_positions
                    .get()
                    .map_or(0, |positions| positions.capacity() * 4),
            ),
            (
                "extension_index",
                self.extension_index
                    .get()
                    .map_or(0, ExtensionIndex::heap_bytes),
            ),
            ("entries", entries),
            ("detached_items", detached),
            (
                "aliases",
                self.alias_flat.capacity() * size_of::<PackedAlias>()
                    + self.alias_start.capacity() * 4,
            ),
            // 名前と別名の文字列（名前と同じ別名は名前を指し、二重に持たない）
            ("texts", self.texts.capacity()),
            (
                "usages",
                self.usages.used.capacity() * size_of::<(u32, Usage)>(),
            ),
            ("by_id", self.by_id.capacity() * 4),
            ("dir_table", dirs),
        ]
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// 登録されているディレクトリ表の行の総数（計測とテスト用）。
    pub fn dir_rows(&self) -> usize {
        self.sources.iter().map(|s| s.dirs.len()).sum()
    }

    pub fn usages(&self) -> &UsageTable {
        &self.usages
    }

    /// 項目の検索用エイリアス。位置は `kind_at` などと同じ並び。
    /// 文字列は持たない。読むには [`Self::alias_texts`] を渡す。
    pub fn aliases_of(&self, pos: usize) -> &[PackedAlias] {
        &self.alias_flat[self.alias_start[pos] as usize..self.alias_start[pos + 1] as usize]
    }

    /// エイリアスの文字列を置いた領域。[`PackedAlias::text`] に渡す。
    pub fn alias_texts(&self) -> &str {
        &self.texts
    }

    pub(crate) fn extension_index(&self) -> &ExtensionIndex {
        self.extension_index
            .get_or_init(|| ExtensionIndex::build(self))
    }

    pub(crate) fn duplicate_aliases(&self) -> &DuplicateAliases {
        self.duplicate_aliases.get_or_init(|| {
            use std::hash::{BuildHasherDefault, Hasher};

            #[derive(Default)]
            struct FastHash(u64);
            impl Hasher for FastHash {
                #[inline]
                fn finish(&self) -> u64 {
                    self.0
                }
                #[inline]
                fn write(&mut self, bytes: &[u8]) {
                    let mut h = self.0;
                    for &b in bytes {
                        h = (h ^ u64::from(b)).wrapping_mul(0x517c_c1b7_2722_0a95);
                    }
                    self.0 = h;
                }
            }

            let mut shared_count = 0;
            let mut first: HashMap<(&str, u8, u8), usize, BuildHasherDefault<FastHash>> =
                HashMap::with_capacity_and_hasher(self.len() / 2, BuildHasherDefault::default());
            let mut representatives = Vec::new();
            let mut entries = vec![u32::MAX; self.len()];
            for i in 0..self.len() {
                let [alias] = self.aliases_of(i) else {
                    continue;
                };
                let key = (
                    alias.text(&self.texts),
                    alias.role() as u8,
                    alias.looseness() as u8,
                );
                if let Some(&previous) = first.get(&key) {
                    let group = if entries[previous] == u32::MAX {
                        shared_count += 1;
                        let group = representatives.len() as u32;
                        representatives.push(previous as u32);
                        entries[previous] = group;
                        group
                    } else {
                        entries[previous]
                    };
                    entries[i] = group;
                    shared_count += 1;
                } else {
                    first.insert(key, i);
                }
            }
            DuplicateAliases {
                shared_count,
                representatives,
                entries,
            }
        })
    }

    /// 項目の種別。
    pub fn kind_at(&self, pos: usize) -> ItemKind {
        self.entries[pos].kind
    }

    /// 項目の表示名。
    pub fn name_at(&self, pos: usize) -> &str {
        let entry = &self.entries[pos];
        if entry.is_detached() {
            self.sources[entry.source as usize].detached[entry.detached_index()].name()
        } else {
            entry.leaf(&self.texts)
        }
    }

    /// パスの最後の区切りより後ろ（拡張子の判定に使う）。
    pub fn file_name_at(&self, pos: usize) -> &str {
        let entry = &self.entries[pos];
        if entry.is_detached() {
            let path = self.sources[entry.source as usize].detached[entry.detached_index()].path();
            path.rsplit(['\\', '/']).next().unwrap_or(path)
        } else {
            entry.leaf(&self.texts)
        }
    }

    pub(crate) fn parent_key(&self, pos: usize) -> Option<(u16, u32)> {
        let entry = &self.entries[pos];
        (!entry.is_detached()).then_some((entry.source, entry.dir))
    }

    pub(crate) fn parent_path_into(&self, key: (u16, u32), buf: &mut String) {
        buf.clear();
        push_dir_path(&self.sources[key.0 as usize].dirs, key.1, buf);
    }

    /// 項目のパスを `buf` に組み立てる（`buf` は上書きする）。
    pub fn path_into(&self, pos: usize, buf: &mut String) {
        let entry = &self.entries[pos];
        let data = &self.sources[entry.source as usize];
        buf.clear();
        if entry.is_detached() {
            buf.push_str(data.detached[entry.detached_index()].path());
        } else {
            push_dir_path(&data.dirs, entry.dir, buf);
            buf.push_str(entry.leaf(&self.texts));
        }
    }

    /// 項目を完全な形（id / kind / name / path）で組み立てる。
    pub fn item_at(&self, pos: usize) -> Item {
        let entry = &self.entries[pos];
        if entry.is_detached() {
            return self.sources[entry.source as usize].detached[entry.detached_index()].clone();
        }
        let mut path = String::new();
        self.path_into(pos, &mut path);
        Item::at_path(entry.kind, path)
    }

    /// 使用実績を記録する。該当 ID がなければ何もしない。
    ///
    /// `query` はその選択に至った送信クエリ。空でなければクエリ単位の学習にも 1 行記録する。
    /// 項目単位の実績（`Usage`）は空クエリの並びに使い、学習表はクエリありの並びに使う。
    pub fn record_use(&mut self, id: &str, query: &str, now_unix: i64) {
        let Some(pos) = self.position_of(id) else {
            return;
        };
        let mut u = *self.usages.get(pos);
        u.uses = u.uses.saturating_add(1);
        u.last_used = now_unix;
        self.usages.set(pos, u);
        // 呼び戻し（ranking::search）は絞り込み・引用符・前後の空白を外した語で引くので、同じ形で記録する
        let parsed = crate::query::parse(query);
        self.learning.record(id, &parsed.text, now_unix);
    }

    /// 「最近使った項目」から外す。項目の使用実績（回数と最終使用日時）とクエリ単位の学習を消す。
    /// お気に入りは本人が選んだものなので残す。項目が無ければ保留中の実績だけを消す。
    pub fn forget_use(&mut self, id: &str) {
        match self.position_of(id) {
            Some(pos) => {
                let mut u = *self.usages.get(pos);
                u.uses = 0;
                u.last_used = NEVER_USED;
                self.usages.set(pos, u);
            }
            None => {
                if let Some(u) = self.pending_usage.get_mut(id) {
                    u.uses = 0;
                    u.last_used = NEVER_USED;
                    if !u.pinned {
                        self.pending_usage.remove(id);
                    }
                }
            }
        }
        self.learning.reset(id);
    }

    /// ID から項目の位置を引く。無ければ None。
    pub fn position_of(&self, id: &str) -> Option<usize> {
        let mut buf = String::new();
        self.by_id
            .binary_search_by(|&pos| {
                self.id_into(pos as usize, &mut buf);
                buf.as_str().cmp(id)
            })
            .ok()
            .map(|slot| self.by_id[slot] as usize)
    }

    /// クエリ単位の学習。
    pub fn learning(&self) -> &LearningTable {
        &self.learning
    }

    pub fn learning_mut(&mut self) -> &mut LearningTable {
        &mut self.learning
    }

    /// このクエリで学習した加点を「項目の位置 → 加点」に直し、位置の昇順で返す。
    /// 1 件あたりの参照を安くするため、呼び出し側は二分探索で引く。
    pub fn learned_by_position(
        &self,
        query: &str,
        now_unix: i64,
        params: &LearningParams,
    ) -> Vec<(usize, i32)> {
        let mut out: Vec<(usize, i32)> = self
            .learning
            .usage(query, now_unix, params)
            .into_iter()
            .filter_map(|(key, score)| self.position_of(key).map(|pos| (pos, score)))
            .collect();
        out.sort_unstable_by_key(|&(pos, _)| pos);
        out
    }

    /// 学習行を取り込む。
    pub fn import_learning(&mut self, records: Vec<LearningRecord>) {
        self.learning.import(records);
    }

    /// 学習行を書き出す。
    pub fn export_learning(&self) -> &[LearningRecord] {
        self.learning.export()
    }

    /// お気に入りを設定する。項目が無ければ何もしない。戻り値は項目が見つかったか。
    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> bool {
        match self.position_of(id) {
            Some(pos) => {
                let mut u = *self.usages.get(pos);
                u.pinned = pinned;
                self.usages.set(pos, u);
                true
            }
            None => false,
        }
    }

    /// 使用実績を取り込む。既存項目には即適用し、未投入の ID は保留する。
    pub fn import_usage(&mut self, records: Vec<UsageRecord>) {
        for r in records {
            let usage = Usage::new(r.uses, r.last_used_unix, r.pinned);
            match self.position_of(&r.id) {
                Some(pos) => self.usages.set(pos, usage),
                None => {
                    self.pending_usage.insert(r.id, usage);
                }
            }
        }
    }

    /// 未投入 ID の古い使用実績を削除する。固定済みと最終使用日時が無い実績は維持する。
    /// 戻り値は削除した件数。
    pub fn prune_usage(&mut self, now_unix: i64, max_age_days: u32) -> usize {
        let max_age_seconds = i64::from(max_age_days).saturating_mul(24 * 60 * 60);
        let cutoff = now_unix.saturating_sub(max_age_seconds);
        let before = self.pending_usage.len();
        self.pending_usage.retain(|_, usage| {
            usage.pinned
                || usage
                    .last_used_unix()
                    .is_none_or(|last_used| last_used >= cutoff)
        });
        before - self.pending_usage.len()
    }

    /// 実績のある項目と保留中の実績を書き出す。
    pub fn export_usage(&self) -> Vec<UsageRecord> {
        let mut buf = String::new();
        let mut out: Vec<UsageRecord> = Vec::new();
        for (pos, usage) in self.usages.iter() {
            if usage.is_used() {
                self.id_into(pos, &mut buf);
                out.push(UsageRecord {
                    id: buf.clone(),
                    uses: usage.uses,
                    last_used_unix: usage.last_used_unix(),
                    pinned: usage.pinned,
                });
            }
        }
        out.extend(self.pending_usage.iter().map(|(id, u)| UsageRecord {
            id: id.clone(),
            uses: u.uses,
            last_used_unix: u.last_used_unix(),
            pinned: u.pinned,
        }));
        out
    }

    /// 手動ソース以外の項目をスナップショットにする。
    pub fn to_snapshot(&self) -> Snapshot {
        let mut children: Vec<Vec<CrawlChildrenBuilder>> = self
            .sources
            .iter()
            .map(|source| {
                if source.name == SOURCE_MANUAL {
                    Vec::new()
                } else {
                    (0..source.dirs.len())
                        .map(|_| CrawlChildrenBuilder::default())
                        .collect()
                }
            })
            .collect();
        for entry in &self.entries {
            if !entry.is_detached()
                && let Some(dir) = children[entry.source as usize].get_mut(entry.dir as usize)
            {
                dir.push(entry.leaf(&self.texts), entry.kind);
            }
        }
        let sources = self
            .sources
            .iter()
            .zip(children)
            .filter(|(data, _)| {
                data.name != SOURCE_MANUAL && (!data.dirs.is_empty() || !data.detached.is_empty())
            })
            .map(|(data, children)| SnapshotSource {
                name: data.name.clone(),
                full_crawl_unix: data.full_crawl_unix,
                incremental_runs: data.incremental_runs,
                fingerprint: data.fingerprint,
                root: data.root,
                dirs: data
                    .dirs
                    .entries
                    .iter()
                    .enumerate()
                    .zip(children)
                    .map(|((idx, info), children)| SnapshotDir {
                        parent: info.parent,
                        suffix: data.dirs.suffix(idx).into(),
                        mtime: info.mtime,
                        children: children.finish(),
                    })
                    .collect(),
                detached: data.detached.clone(),
            })
            .collect();
        Snapshot { sources }
    }

    /// スナップショットの各ソースを差し替える。戻り値は取り込んだ件数。
    /// 表が壊れているソースは取り込まない（呼び出し側が走査し直す）。
    pub fn load_snapshot(&mut self, snapshot: Snapshot) -> usize {
        let mut sources = snapshot
            .sources
            .into_iter()
            .filter(|source| source.name != SOURCE_MANUAL && source.is_consistent())
            .peekable();
        let mut n = 0;
        while let Some(mut source) = sources.next() {
            let name = std::mem::take(&mut source.name);
            let prepared = crate::measure!(25, PreparedItems::from_snapshot_source(source));
            n += prepared.len();
            self.replace_source_prepared_inner(&name, prepared, sources.peek().is_none());
        }
        // Release transient over-allocation after bulk snapshot load.
        self.entries.shrink_to_fit();
        self.alias_flat.shrink_to_fit();
        self.alias_start.shrink_to_fit();
        self.by_id.shrink_to_fit();
        self.texts.shrink_to(self.texts.len() + TEXT_SLACK);
        n
    }

    /// Drops lazily built acceleration tables and returns excess allocation capacity at rest.
    pub fn trim_idle(&mut self) {
        self.content_positions.take();
        self.extension_index.take();
        if self.entries.capacity() > self.entries.len() + self.entries.len() / 8 {
            self.entries.shrink_to_fit();
        }
        if self.alias_flat.capacity() > self.alias_flat.len() + self.alias_flat.len() / 8 {
            self.alias_flat.shrink_to_fit();
        }
        if self.alias_start.capacity() > self.alias_start.len() + self.alias_start.len() / 8 {
            self.alias_start.shrink_to_fit();
        }
        if self.by_id.capacity() > self.by_id.len() + self.by_id.len() / 8 {
            self.by_id.shrink_to_fit();
        }
        if self.texts.capacity() > self.texts.len() + TEXT_SLACK * 2 {
            self.texts.shrink_to(self.texts.len() + TEXT_SLACK);
        }
    }

    /// 登録フォルダ由来の項目のうち、`keep` に無いフォルダのものを捨てる。戻り値は捨てた件数。
    ///
    /// スナップショットは保存した時点で登録されていた全フォルダを持つので、復元の直後に呼び、
    /// 設定から外したフォルダの項目が戻ってこないようにする。手動ソースは対象外。
    /// パスの比較は大文字小文字を区別しない（Windows のパス）。
    pub fn retain_folders(&mut self, keep: &[String]) -> usize {
        let keep: std::collections::HashSet<String> =
            keep.iter().map(|k| k.to_lowercase()).collect();
        let drop: std::collections::HashSet<u32> = self
            .sources
            .iter()
            .enumerate()
            .filter(|(_, data)| {
                data.name != SOURCE_MANUAL && !keep.contains(&data.name.to_lowercase())
            })
            .map(|(i, _)| i as u32)
            .collect();
        if drop.is_empty() {
            return 0;
        }

        // 1 回の走査でまとめて落とす。外したフォルダが数百万件あることもあるので、ソースごとには回さない
        let before = self.entries.len();
        let keep_mask: Vec<bool> = self
            .entries
            .iter()
            .map(|e| !drop.contains(&u32::from(e.source)))
            .collect();
        self.compact(&keep_mask);
        let len = self.entries.len();
        self.entries.shrink_to_fit();
        self.alias_flat.shrink_to_fit();
        self.alias_start.shrink_to_fit();
        self.texts.shrink_to_fit();
        // 外したソースの表は使わないので手放す
        for &s in &drop {
            let data = &mut self.sources[s as usize];
            let generation = data.generation.wrapping_add(1);
            let name = std::mem::take(&mut data.name);
            *data = SourceData::new(&name);
            data.generation = generation;
        }
        self.rebuild_by_id();
        if self.len() >= 4096 {
            self.duplicate_aliases();
        }
        before - len
    }

    /// ソース（登録フォルダのパス）の番号。Windows のパスなので大文字小文字を区別しない。
    /// 区別すると、設定でパスの大文字小文字だけを直したときに同じフォルダが 2 つのソースになり、項目が二重に出る
    /// （C# 側も retain_folders も区別しないので、古い方を外す呼び出しが来ない）。表記は最後に渡されたものにする。
    /// ソースの番号は項目に 16 ビットで持つので、65535 件を超える数のソースは作れない（None）。
    fn source_id(&mut self, source: &str) -> Option<u32> {
        let key = source.to_lowercase();
        if let Some(&id) = self.source_ids.get(&key) {
            source.clone_into(&mut self.sources[id as usize].name);
            return Some(id);
        }
        if self.sources.len() > u16::MAX as usize {
            return None;
        }
        let id = self.sources.len() as u32;
        self.sources.push(SourceData::new(source));
        self.source_ids.insert(key, id);
        Some(id)
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_updates_reuse_id_and_alias_tables_and_preserve_usage() {
        let mut index = Index::new();
        index.replace_source(
            "files",
            (0..9000)
                .map(|i| Item::at_path(ItemKind::File, format!(r"C:\data\{i}\report.txt")))
                .collect(),
        );
        let pinned = r"C:\data\8999\report.txt";
        index.set_pinned(pinned, true);
        index.record_use(pinned, "report", 1000);
        for (scope, replacement) in [
            (r"C:\data\0", r"C:\data\0\report.txt"),
            (r"C:\data\1", r"C:\data\1\生産.txt"),
            (r"C:\data\2", r"C:\data\2\report.txt"),
        ] {
            let aliases = index.duplicate_aliases().entries.as_ptr();
            let ids = index.by_id.as_ptr();
            index.replace_within(
                "files",
                &[scope.into()],
                PreparedItems::new(vec![Item::at_path(ItemKind::File, replacement.into())]),
            );
            assert_eq!(index.duplicate_aliases().entries.as_ptr(), aliases);
            assert_eq!(index.by_id.as_ptr(), ids);
            assert_eq!(index.len(), 9000);
            assert!(index.position_of(replacement).is_some());
            let pos = index.position_of(pinned).unwrap();
            assert!(index.usages().get(pos).pinned);
            assert_eq!(index.usages().get(pos).uses, 1);
            let hits = crate::ranking::search(&index, "report", 1000, 50, &Default::default());
            assert_eq!(hits[0].id, pinned);
            let direct = index.duplicate_aliases.take().unwrap();
            let rebuilt = crate::ranking::search(&index, "report", 1000, 50, &Default::default());
            assert_eq!(
                serde_json::to_vec(&hits).unwrap(),
                serde_json::to_vec(&rebuilt).unwrap()
            );
            index.duplicate_aliases.take();
            index.duplicate_aliases.set(direct).unwrap();
        }
    }

    #[test]
    fn 完全走査の後の一件追加で文字列領域を持ち直さない() {
        let mut children = CrawlChildrenBuilder::default();
        for i in 0..3315 {
            children.push(&format!("sample-{i:04}.txt"), ItemKind::File);
        }
        let mut index = Index::new();
        let plan = index.crawl_plan(r"C:\data", 0, 0);
        index
            .apply_crawl(
                r"C:\data",
                PreparedCrawl::new(
                    vec![DirNode {
                        parent: NO_PARENT,
                        suffix: r"C:\data\".into(),
                        mtime: 0,
                        prev: NO_PREV,
                        children: Some(children.finish()),
                    }],
                    &plan,
                    0,
                ),
            )
            .unwrap();
        assert!(index.texts.capacity() >= index.texts.len() + TEXT_SLACK);
        let pointer = index.texts.as_ptr();
        index.alias_start.reserve(1);
        let aliases = index.alias_start.as_ptr();
        index.replace_within(
            r"C:\data",
            &[r"C:\data\added.txt".into()],
            PreparedItems::new(vec![at(r"C:\data\added.txt")]),
        );
        assert_eq!(index.texts.as_ptr(), pointer);
        assert_eq!(index.alias_start.as_ptr(), aliases);
        assert_eq!(index.len(), 3316);
        assert!(index.position_of(r"C:\data\added.txt").is_some());
    }

    #[test]
    fn 先行ソースがあっても走査の取り込みと従来の組み立てが一致する() {
        let manual = Item::new(
            "command:keep",
            ItemKind::Command,
            "Keep Report",
            "keep-command",
        );
        for other_source in [false, true] {
            let mut results = Vec::new();
            for scanned in [false, true] {
                let mut index = Index::new();
                index.replace_source(SOURCE_MANUAL, vec![manual.clone()]);
                index.record_use("command:keep", "keep", 10);
                if other_source {
                    index.replace_source(r"C:\other", vec![at(r"C:\other\keep.txt")]);
                }
                index.import_usage(vec![UsageRecord {
                    id: r"C:\data\Report.txt".into(),
                    uses: 3,
                    last_used_unix: Some(20),
                    pinned: true,
                }]);
                if scanned {
                    let plan = index.crawl_plan(r"C:\data", 0, 0);
                    index
                        .apply_crawl(
                            r"C:\data",
                            PreparedCrawl::new(
                                vec![
                                    DirNode {
                                        parent: NO_PARENT,
                                        suffix: r"C:\data\".into(),
                                        mtime: 0,
                                        prev: NO_PREV,
                                        children: Some(
                                            vec![
                                                ("Report.txt".into(), ItemKind::File),
                                                ("せいさん.txt".into(), ItemKind::File),
                                                ("sub".into(), ItemKind::Folder),
                                            ]
                                            .into(),
                                        ),
                                    },
                                    DirNode {
                                        parent: 0,
                                        suffix: "sub\\".into(),
                                        mtime: 0,
                                        prev: NO_PREV,
                                        children: Some(
                                            vec![("Case.txt".into(), ItemKind::File)].into(),
                                        ),
                                    },
                                ],
                                &plan,
                                0,
                            ),
                        )
                        .unwrap();
                } else {
                    index.replace_source(
                        r"C:\data",
                        vec![
                            at(r"C:\data\Report.txt"),
                            at(r"C:\data\せいさん.txt"),
                            Item::at_path(ItemKind::Folder, r"C:\data\sub".into()),
                            at(r"C:\data\sub\Case.txt"),
                        ],
                    );
                }
                let queries = [
                    "report",
                    "seisan",
                    "keep",
                    "case",
                    "kind:file report",
                    "report ext:txt",
                ];
                let hits: Vec<_> = queries
                    .iter()
                    .map(|query| {
                        serde_json::to_vec(&crate::ranking::search(
                            &index,
                            query,
                            40,
                            50,
                            &Default::default(),
                        ))
                        .unwrap()
                    })
                    .collect();
                let items: Vec<_> = (0..index.len()).map(|pos| index.item_at(pos)).collect();
                let usage = index.export_usage();
                let learning = index.export_learning().to_vec();
                let mut restored = Index::new();
                restored.replace_source(SOURCE_MANUAL, vec![manual.clone()]);
                restored.import_usage(usage.clone());
                restored.import_learning(learning.clone());
                restored.load_snapshot(
                    Snapshot::decode(&index.to_snapshot().encode().unwrap()).unwrap(),
                );
                let restored_hits: Vec<_> = queries
                    .iter()
                    .map(|query| {
                        serde_json::to_vec(&crate::ranking::search(
                            &restored,
                            query,
                            40,
                            50,
                            &Default::default(),
                        ))
                        .unwrap()
                    })
                    .collect();
                assert_eq!(hits, restored_hits);
                assert_eq!(
                    items,
                    (0..restored.len())
                        .map(|pos| restored.item_at(pos))
                        .collect::<Vec<_>>()
                );
                assert_eq!(usage, restored.export_usage());
                results.push((items, usage, learning, hits));
            }
            assert_eq!(results[0], results[1]);
        }
    }

    #[test]
    fn 空の索引で下ごしらえの余りによらず使用実績と順位と保持量が同じ() {
        let mut results = Vec::new();
        for extra_capacity in [false, true] {
            let mut index = Index::new();
            index.replace_source(SOURCE_MANUAL, vec![]);
            index.import_usage(vec![UsageRecord {
                id: r"C:\data\Report.txt".into(),
                uses: 3,
                last_used_unix: Some(10),
                pinned: true,
            }]);
            let plan = index.crawl_plan(r"C:\data", 0, 0);
            let mut prepared = PreparedCrawl::new(
                vec![DirNode {
                    parent: NO_PARENT,
                    suffix: r"C:\data\".into(),
                    mtime: 0,
                    prev: NO_PREV,
                    children: Some(
                        vec![
                            ("Report.txt".into(), ItemKind::File),
                            ("せいさん.txt".into(), ItemKind::File),
                            (" Case.txt".into(), ItemKind::File),
                        ]
                        .into(),
                    ),
                }],
                &plan,
                0,
            );
            assert!(prepared.alias_flat.capacity() >= prepared.alias_flat.len());
            assert!(prepared.texts.capacity() >= prepared.texts.len() + TEXT_SLACK);
            if extra_capacity {
                let spare = prepared.alias_flat.capacity() - prepared.alias_flat.len();
                prepared.alias_flat.reserve_exact(spare + 1);
            }
            index.apply_crawl(r"C:\data", prepared).unwrap();
            let pos = index.position_of(r"C:\data\Report.txt").unwrap();
            assert_eq!(index.usages().get(pos).uses, 3);
            assert!(index.usages().get(pos).pinned);
            let memory = index.memory_breakdown();
            let hits: Vec<_> = ["report", "seisan", "case"]
                .iter()
                .map(|query| {
                    serde_json::to_vec(&crate::ranking::search(
                        &index,
                        query,
                        20,
                        50,
                        &Default::default(),
                    ))
                    .unwrap()
                })
                .collect();
            results.push((
                index.to_snapshot().encode().unwrap(),
                index.export_usage(),
                memory,
                hits,
            ));
        }
        assert_eq!(results[0], results[1]);
    }

    #[test]
    fn 変更前の走査で保存したスナップショットを読める() {
        // 変更前の計測器で相対パス fixture を走査し、保存した postcard の固定見本。
        let hex = concat!(
            "010766697874757265C6D5F8AC0D00988CDFD79ACFCED2790005FFFFFFFF0F08666978747572655C",
            "E8EEC6B990AEA7DE310405616C706861020C6E6F64655F6D6F64756C6573020F524541444D452E74657374646174610109E588A5E381AEE69E9D02",
            "0006616C7068615C80E7AFC990AEA7DE31020462657461020F434F4E4649472E746573746461746101",
            "0105626574615CA094CFCB90AEA7DE310116E697A5E69CACE8AA9EF09F98802E746573746461746101",
            "000AE588A5E381AEE69E9D5CD8B9C1AA90AEA7DE310103E5AD90020304E5AD905CA094CFCB90AEA7DE31010FE7949FE794A32E74657374646174610100"
        );
        let mut bytes = SNAPSHOT_MAGIC.to_vec();
        bytes.extend(
            (0..hex.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).unwrap()),
        );
        let snapshot = Snapshot::decode(&bytes).unwrap();
        assert_eq!(snapshot.encode().unwrap(), bytes);
        let mut index = Index::new();
        index.load_snapshot(snapshot);
        assert_eq!(index.len(), 9);
        for path in [
            r"fixture\README.testdata",
            r"fixture\alpha\CONFIG.testdata",
            r"fixture\alpha\beta\日本語😀.testdata",
            r"fixture\別の枝\子\生産.testdata",
        ] {
            let pos = index.position_of(path).unwrap();
            assert_eq!(index.item_at(pos).id(), path);
            assert_eq!(index.kind_at(pos), ItemKind::File);
        }
        assert_eq!(index.to_snapshot().encode().unwrap(), bytes);
    }

    #[test]
    fn 走査の名前領域は日本語と空の名前と切り詰めを保つ() {
        let mut builder = CrawlChildrenBuilder::default();
        builder.push("日本語😀.txt", super::ItemKind::File);
        builder.push("", super::ItemKind::Folder);
        builder.push("CONFIG", super::ItemKind::File);
        let mut children = builder.finish();
        let copy = children.clone();
        assert_eq!(
            children.iter().collect::<Vec<_>>(),
            vec![
                ("日本語😀.txt", super::ItemKind::File),
                ("", super::ItemKind::Folder),
                ("CONFIG", super::ItemKind::File)
            ]
        );
        children.truncate(2);
        assert_eq!(children.len(), 2);
        assert_eq!(children.iter().nth(1).unwrap().0, "");
        assert_eq!(
            copy.into_iter().map(|(name, _)| name).collect::<Vec<_>>(),
            vec![Box::<str>::from("日本語😀.txt"), "".into(), "CONFIG".into()]
        );
        children.truncate(0);
        assert!(children.is_empty());
        assert_eq!(children.name_bytes(), 0);
    }
    fn item(id: &str) -> Item {
        Item::new(id, ItemKind::File, id, "")
    }

    /// 前の版の `Item`（4 項目の文字列をそのまま持っていた形）。
    #[derive(Serialize, Deserialize)]
    struct OldItem {
        id: String,
        kind: ItemKind,
        name: String,
        path: String,
    }

    #[test]
    fn partial_alias_updates_keep_evidence_when_representatives_disappear() {
        let mut index = Index::new();
        index.replace_source(
            r"C:\data",
            (0..5000)
                .map(|i| Item::at_path(ItemKind::File, format!(r"C:\data\d{i}\Report.txt")))
                .collect(),
        );
        assert!(!index.duplicate_aliases().representatives.is_empty());
        for round in 0..4 {
            let scope = format!(r"C:\data\d{round}");
            index.replace_within(
                r"C:\data",
                std::slice::from_ref(&scope),
                PreparedItems::new(vec![
                    Item::at_path(ItemKind::File, format!(r"{scope}\Report.txt")),
                    Item::at_path(ItemKind::File, format!(r"{scope}\新規.txt")),
                ]),
            );
            if round == 2 {
                let items = (0..24)
                    .map(|i| Item::at_path(ItemKind::File, format!(r"{scope}\extra{i}\Report.txt")))
                    .collect();
                index.replace_within(
                    r"C:\data",
                    std::slice::from_ref(&scope),
                    PreparedItems::new(items),
                );
            }
            let groups = index.duplicate_aliases();
            for query in ["rpt", "report", "新規", "ＥＸＣＥＬ"] {
                let query = crate::relevance::Query::new(query);
                for pos in 0..index.len() {
                    let actual = crate::relevance::quality(
                        &query,
                        index.aliases_of(pos),
                        index.alias_texts(),
                    );
                    let group = groups.entries[pos];
                    if group != u32::MAX {
                        let representative = groups.representatives[group as usize] as usize;
                        assert_eq!(
                            actual,
                            crate::relevance::quality(
                                &query,
                                index.aliases_of(representative),
                                index.alias_texts()
                            )
                        );
                    }
                }
            }
        }
        // 最後の共有項目が外れた番号も残るが、検索でその番号を参照しない。
        index.replace_within(r"C:\data", &[r"C:\data".into()], PreparedItems::new(vec![]));
        assert!(crate::ranking::search(&index, "report", 0, 200, &Default::default()).is_empty());
    }

    #[test]
    fn emptied_shared_groups_are_not_read_after_a_partial_removal() {
        let mut index = Index::new();
        for (source, name) in [(r"C:\reports", "Report.txt"), (r"C:\budgets", "Budget.txt")] {
            index.replace_source(
                source,
                (0..5000)
                    .map(|i| Item::at_path(ItemKind::File, format!(r"{source}\d{i}\{name}")))
                    .collect(),
            );
        }
        assert!(index.duplicate_aliases().representatives.len() >= 2);
        index.replace_within(
            r"C:\reports",
            &[r"C:\reports".into()],
            PreparedItems::new(vec![]),
        );
        assert_eq!(index.len(), 5000);
        assert!(
            index
                .duplicate_aliases()
                .representatives
                .contains(&u32::MAX)
        );
        let params = Default::default();
        assert!(crate::ranking::search(&index, "report", 0, 200, &params).is_empty());
        assert_eq!(
            crate::ranking::search(&index, "budget", 0, 200, &params).len(),
            200
        );
    }

    #[test]
    fn content_position_reuse_keeps_filters_pins_and_changes_current() {
        let mut index = Index::new();
        let plan = index.crawl_plan(r"C:\data", 0, 0);
        let prepared = PreparedCrawl::new(
            vec![DirNode {
                parent: NO_PARENT,
                suffix: r"C:\data\".into(),
                mtime: 0,
                prev: NO_PREV,
                children: Some(
                    vec![
                        ("a.txt".into(), ItemKind::File),
                        ("b.md".into(), ItemKind::File),
                        ("c.exe".into(), ItemKind::File),
                    ]
                    .into(),
                ),
            }],
            &plan,
            0,
        );
        index.apply_crawl(r"C:\data", prepared).unwrap();
        let query = crate::query::parse("needle");
        assert_eq!(index.content_candidates(&query, "").iter().count(), 2);
        index.set_pinned(r"C:\data\a.txt", true);
        assert!(
            index
                .content_candidates(&query, "")
                .iter()
                .next()
                .unwrap()
                .1
        );
        let md = crate::query::parse("needle ext:md");
        assert_eq!(index.content_candidates(&md, "").iter().count(), 1);
        index.trim_idle();
        assert!(index.content_positions.get().is_none());
        assert!(index.extension_index.get().is_none());
        assert_eq!(index.content_candidates(&md, "").iter().count(), 1);
        index.replace_within(
            r"C:\data",
            &[r"C:\data\a.txt".into()],
            PreparedItems::new(vec![at(r"C:\data\new.rs")]),
        );
        let paths: Vec<_> = index
            .content_candidates(&query, "")
            .iter()
            .map(|(item, _)| item.path().to_owned())
            .collect();
        assert_eq!(paths, vec![r"C:\data\b.md", r"C:\data\new.rs"]);
        index.retain_folders(&[]);
        assert_eq!(index.content_candidates(&query, "").iter().count(), 0);
    }

    #[test]
    fn extension_index_tracks_case_updates_and_idle_trim() {
        let mut index = Index::new();
        index.replace_source(
            "files",
            vec![
                Item::at_path(ItemKind::File, r"C:\data\Report.PDF".into()),
                Item::at_path(ItemKind::File, r"C:\data\notes.pdf".into()),
                Item::at_path(ItemKind::File, r"C:\data\main.rs".into()),
                Item::at_path(ItemKind::File, r"C:\data\Makefile".into()),
            ],
        );

        let pdf_hits = crate::ranking::search(&index, "ext:pdf", 1000, 20, &Default::default());
        assert_eq!(pdf_hits.len(), 2);
        assert!(index.extension_index.get().is_some());

        let multi_hits =
            crate::ranking::search(&index, "ext:PDF;rs;pdf", 1000, 20, &Default::default());
        assert_eq!(multi_hits.len(), 3);

        let none_hits = crate::ranking::search(&index, "ext:zzzz", 1000, 20, &Default::default());
        assert!(none_hits.is_empty());

        index.trim_idle();
        assert!(index.extension_index.get().is_none());

        // Rebuilds lazily after trim and invalidates on updates.
        let rs_hits = crate::ranking::search(&index, "main ext:RS", 1000, 20, &Default::default());
        assert_eq!(rs_hits.len(), 1);
        assert_eq!(rs_hits[0].name, "main.rs");

        index.replace_source(
            "files",
            vec![Item::at_path(ItemKind::File, r"C:\data\only.toml".into())],
        );
        assert!(index.extension_index.get().is_none());
        assert!(
            crate::ranking::search(&index, "ext:pdf", 1000, 20, &Default::default()).is_empty()
        );
        assert_eq!(
            crate::ranking::search(&index, "ext:toml", 1000, 20, &Default::default()).len(),
            1
        );
    }

    #[test]
    fn replace_within_on_a_source_without_a_crawl_root_gives_it_one_for_content_search() {
        let mut index = Index::new();
        // 起動時に無かった登録フォルダ（`replace_source(.., 空)`）が、変更監視で戻る
        index.replace_source(r"C:\data", Vec::new());
        let query = crate::query::parse("needle");
        assert_eq!(index.content_candidates(&query, "").iter().count(), 0);

        let removed = index.replace_within(
            r"C:\data",
            &[r"C:\data".into()],
            PreparedItems::new(vec![
                Item::at_path(ItemKind::Folder, r"C:\data\sub".into()),
                Item::at_path(ItemKind::File, r"C:\data\a.txt".into()),
                Item::at_path(ItemKind::File, r"C:\data\sub\b.md".into()),
                Item::at_path(ItemKind::File, r"C:\data\c.exe".into()),
            ]),
        );
        assert_eq!(removed, 0);
        let data = &index.sources[index.source_ids[r"c:\data"] as usize];
        assert_ne!(data.root, NO_PARENT);
        let mut paths: Vec<_> = index
            .content_candidates(&query, "")
            .iter()
            .map(|(item, _)| item.path().to_owned())
            .collect();
        paths.sort();
        assert_eq!(paths, vec![r"C:\data\a.txt", r"C:\data\sub\b.md"]);

        // ルートの行は参照を持ち続け、次の差分の取り込みでも内容検索から外れない
        index.replace_within(
            r"C:\data",
            &[r"C:\data\sub".into()],
            PreparedItems::new(vec![Item::at_path(
                ItemKind::File,
                r"C:\data\sub\d.rs".into(),
            )]),
        );
        let mut paths: Vec<_> = index
            .content_candidates(&query, "")
            .iter()
            .map(|(item, _)| item.path().to_owned())
            .collect();
        paths.sort();
        assert_eq!(paths, vec![r"C:\data\a.txt", r"C:\data\sub\d.rs"]);
    }

    #[test]
    fn content_candidates_return_one_row_for_a_file_in_overlapping_folders() {
        let mut index = Index::new();
        let crawl = |index: &mut Index, root: &str, dirs: Vec<DirNode>| {
            let plan = index.crawl_plan(root, 0, 0);
            let prepared = PreparedCrawl::new(dirs, &plan, 0);
            index.apply_crawl(root, prepared).unwrap();
        };
        let dir = |parent: u32, suffix: &str, files: &[&str]| DirNode {
            parent,
            suffix: suffix.into(),
            mtime: 0,
            prev: NO_PREV,
            children: Some(
                files
                    .iter()
                    .map(|f| ((*f).into(), ItemKind::File))
                    .collect::<Vec<_>>()
                    .into(),
            ),
        };
        crawl(
            &mut index,
            r"C:\data",
            vec![
                dir(NO_PARENT, r"C:\data\", &["a.txt"]),
                dir(0, r"sub\", &["b.md"]),
            ],
        );
        // 大文字小文字だけ違う表記で、内側のフォルダも登録されている
        crawl(
            &mut index,
            r"c:\DATA\sub",
            vec![dir(NO_PARENT, r"c:\DATA\sub\", &["b.md", "z.txt"])],
        );
        index.set_pinned(r"c:\DATA\sub\b.md", true);

        let query = crate::query::parse("needle");
        let rows: Vec<_> = index
            .content_candidates(&query, "")
            .iter()
            .map(|(item, pinned)| (item.path().to_lowercase(), pinned))
            .collect();
        let mut paths: Vec<_> = rows.iter().map(|(p, _)| p.clone()).collect();
        paths.sort();
        assert_eq!(
            paths,
            vec![r"c:\data\a.txt", r"c:\data\sub\b.md", r"c:\data\sub\z.txt"],
            "同じファイルは 1 行"
        );
        let scoped = index.content_candidates(&query, r"C:\data\sub");
        assert_eq!(scoped.iter().count(), 2, "範囲を絞っても重ならない");
    }

    #[test]
    fn a_file_keeps_only_its_path() {
        let path = r"C:\work\見積.xlsx";
        let item = Item::at_path(ItemKind::File, path.to_owned());
        assert_eq!(item.id(), path);
        assert_eq!(item.name(), "見積.xlsx");
        assert_eq!(item.path(), path);
        assert!(item.id.is_none() && item.name.is_none());
        assert_eq!(Item::new(path, ItemKind::File, "見積.xlsx", path), item);
        // 区切りの無いパス・区切りで終わるパス
        assert_eq!(Item::at_path(ItemKind::Folder, "x".into()).name(), "x");
        assert_eq!(Item::at_path(ItemKind::Folder, r"C:\".into()).name(), "");
    }

    #[test]
    fn an_item_whose_id_or_name_differs_from_its_path_keeps_them() {
        let app = Item::new(
            "app:excel",
            ItemKind::Application,
            "Excel",
            r"C:\x\EXCEL.EXE",
        );
        assert_eq!(app.id(), "app:excel");
        assert_eq!(app.name(), "Excel");
        assert_eq!(app.path(), r"C:\x\EXCEL.EXE");
        let command = Item::new("cmd", ItemKind::Command, "Lock", "");
        assert_eq!(
            (command.id(), command.name(), command.path()),
            ("cmd", "Lock", "")
        );
    }

    #[test]
    fn items_are_stored_and_read_in_the_previous_form() {
        let old = vec![
            OldItem {
                id: r"C:\a\b.txt".into(),
                kind: ItemKind::File,
                name: "b.txt".into(),
                path: r"C:\a\b.txt".into(),
            },
            OldItem {
                id: "q1".into(),
                kind: ItemKind::Quicklink,
                name: "検索".into(),
                path: "https://example.com/?q={q}".into(),
            },
        ];
        let expected = vec![
            Item::at_path(ItemKind::File, r"C:\a\b.txt".into()),
            Item::new(
                "q1",
                ItemKind::Quicklink,
                "検索",
                "https://example.com/?q={q}",
            ),
        ];
        // 前の版のスナップショット（postcard）を読め、同じバイト列に書き戻す
        let bytes = postcard::to_stdvec(&old).unwrap();
        let items: Vec<Item> = postcard::from_bytes(&bytes).unwrap();
        assert_eq!(items, expected);
        assert_eq!(postcard::to_stdvec(&items).unwrap(), bytes);
        // C# から届く JSON も同じ
        let json = serde_json::to_string(&old).unwrap();
        let items: Vec<Item> = serde_json::from_str(&json).unwrap();
        assert_eq!(items, expected);
        assert_eq!(serde_json::to_string(&items).unwrap(), json);
    }

    #[test]
    fn application_and_quicklink_aliases_use_the_existing_user_alias_role() {
        use crate::relevance::Role;

        for kind in [ItemKind::Application, ItemKind::Quicklink] {
            let mut index = Index::new();
            index.replace_source_prepared(
                SOURCE_MANUAL,
                PreparedItems::with_aliases([(
                    Item::new("item", kind, "Excel", ""),
                    vec![
                        "ＥＸＣＥＬ".into(),
                        "けいさん".into(),
                        "けいさん".into(),
                        " ".into(),
                    ],
                )]),
            );
            let aliases = index.aliases_of(index.position_of("item").unwrap());
            let texts = index.alias_texts();
            let excel: Vec<_> = aliases
                .iter()
                .filter(|a| a.text(texts) == "excel")
                .collect();
            assert_eq!(excel.len(), 1, "表示名と重なる別名は正規化してまとめる");
            assert_eq!(excel[0].role(), Role::UserAlias);
            let custom: Vec<_> = aliases
                .iter()
                .filter(|a| a.text(texts) == "けいさん")
                .collect();
            assert_eq!(custom.len(), 1, "同じ別名は繰り返し持たない");
            assert_eq!(custom[0].role(), Role::UserAlias);
            assert!(aliases.iter().all(|a| !a.is_empty()));
            assert_eq!(
                index.to_snapshot().sources.len(),
                0,
                "別名付き手動項目も保存しない"
            );
        }
    }

    #[test]
    fn a_scope_covers_itself_and_what_is_under_it() {
        assert!(within(r"C:\Users\µ\docs\a.txt", r"C:\Users\Μ"));
        assert!(within(r"C:\Docs\Été\notes.md", r"C:\docs\été"));
        assert!(!within(r"C:\Docs\Été2\notes.md", r"C:\docs\été"));
        assert!(within(r"C:\a", r"C:\a"));
        assert!(within(r"C:\a\b.txt", r"C:\a"));
        assert!(within(r"c:\A\b.txt", r"C:\a"), "大文字小文字は区別しない");
        assert!(within("C:/a/b", r"C:\a"), "区切りはどちらでもよい");
        assert!(!within(r"C:\a b", r"C:\a"));
        assert!(!within(r"C:\a.txt", r"C:\a"));
        assert!(!within(r"C:\", r"C:\a"));
    }

    #[test]
    fn nested_scopes_are_folded_into_the_outer_one() {
        let scopes = outermost_scopes(vec![
            r"C:\a b".into(),
            r"C:\a\x".into(),
            r"C:\A\".into(),
            r"C:\a.txt".into(),
            r"C:\a\x\y".into(),
        ]);
        assert_eq!(scopes, vec![r"C:\A", r"C:\a b", r"C:\a.txt"]);
        // 配下の後ろに、同じ名前で始まる別の範囲が並んでいても見つかる
        assert!(within_any(r"C:\a\z", &scopes));
        assert!(within_any(r"C:\a b\z", &scopes));
        assert!(within_any(r"C:\a.txt", &scopes));
        assert!(!within_any(r"C:\a c", &scopes));
        assert!(!within_any(r"C:\", &scopes));
        // 範囲が多いときは二分探索で引く。結果は順に調べたときと同じ
        let many = outermost_scopes(
            (0..100)
                .map(|i| format!(r"C:\d{i}"))
                .chain(scopes.iter().cloned())
                .collect(),
        );
        for path in [r"C:\a\z", r"C:\a b\z", r"C:\a.txt", r"C:\d7\x", r"C:\D42"] {
            assert!(within_any(path, &many), "{path}");
        }
        for path in [r"C:\a c", r"C:\", r"C:\d100", r"C:\d7x"] {
            assert!(!within_any(path, &many), "{path}");
        }
    }

    /// パスを ID とする項目（走査したファイル）。
    fn at(path: &str) -> Item {
        Item::at_path(ItemKind::File, path.to_owned())
    }

    #[test]
    fn replace_within_with_same_contents_keeps_the_entry_table() {
        let mut idx = Index::new();
        idx.replace_source(
            r"C:\r",
            vec![
                at(r"C:\r\a"),
                at(r"C:\r\a\1"),
                at(r"C:\r\b"),
                at(r"C:\r\a\2"),
            ],
        );
        idx.record_use(r"C:\r\a\1", "", 10);
        let before: Vec<String> = (0..idx.len())
            .map(|p| idx.item_at(p).id().to_owned())
            .collect();

        // 同じ中身: 並びも実績もそのまま
        let removed = idx.replace_within(
            r"C:\r",
            &[r"C:\r\a".into()],
            PreparedItems::new(vec![at(r"C:\r\a"), at(r"C:\r\a\1"), at(r"C:\r\a\2")]),
        );
        assert_eq!(removed, 3);
        let after: Vec<String> = (0..idx.len())
            .map(|p| idx.item_at(p).id().to_owned())
            .collect();
        assert_eq!(after, before);
        let one = idx.position_of(r"C:\r\a\1").unwrap();
        assert!(idx.usages().get(one).is_used(), "実績を保つ");

        // 1 件消えた: 通常どおり差し替わる
        idx.replace_within(
            r"C:\r",
            &[r"C:\r\a".into()],
            PreparedItems::new(vec![at(r"C:\r\a"), at(r"C:\r\a\2")]),
        );
        assert!(idx.position_of(r"C:\r\a\1").is_none());
        assert_eq!(idx.len(), 3);

        // 何も無かった範囲に何も無い: 変わらない
        let removed = idx.replace_within(r"C:\r", &[r"C:\r\c".into()], PreparedItems::new(vec![]));
        assert_eq!(removed, 0);
        assert_eq!(idx.len(), 3);
    }

    #[test]
    fn replace_within_reclaims_dead_rows_without_changing_live_paths() {
        let source = r"C:\r";
        let nested = r"C:\r\kept\nested\report.txt";
        let mut children = CrawlChildrenBuilder::default();
        children.push("report.txt", ItemKind::File);
        let mut index = Index::new();
        index.load_snapshot(Snapshot {
            sources: vec![SnapshotSource {
                name: source.into(),
                root: 1,
                dirs: vec![
                    SnapshotDir {
                        parent: NO_PARENT,
                        suffix: r"C:\r\old\".into(),
                        mtime: 0,
                        children: CrawlChildren::default(),
                    },
                    SnapshotDir {
                        parent: NO_PARENT,
                        suffix: r"C:\r\".into(),
                        mtime: 0,
                        children: CrawlChildren::default(),
                    },
                    SnapshotDir {
                        parent: 1,
                        suffix: r"kept\".into(),
                        mtime: 0,
                        children: CrawlChildren::default(),
                    },
                    SnapshotDir {
                        parent: 2,
                        suffix: r"nested\".into(),
                        mtime: 0,
                        children: children.finish(),
                    },
                ],
                ..SnapshotSource::default()
            }],
        });
        let other = r"D:\other\report.txt";
        index.replace_source("other", vec![at(other)]);
        index.set_pinned(nested, true);

        let appended = r"C:\r\stay\report.txt";
        for i in 0..800 {
            if i == 200 {
                index.replace_within(
                    source,
                    &[appended.into()],
                    PreparedItems::new(vec![at(appended)]),
                );
            }
            let scope = [format!(r"C:\r\temp-{i}")];
            let path = format!(r"{}\file.txt", scope[0]);
            assert_eq!(
                index.replace_within(source, &scope, PreparedItems::new(vec![at(&path)])),
                0
            );
            assert!(index.position_of(&path).is_some());
            assert_eq!(
                index.replace_within(source, &scope, PreparedItems::new(vec![])),
                1
            );
            assert!(index.position_of(&path).is_none());
            assert!(index.dir_rows() <= 5 + 255);
        }
        let data = &index.sources[0];
        assert_eq!(data.root, 0);
        assert_eq!(data.dirs.entries[1].parent, 0);
        assert_eq!(data.dirs.entries[2].parent, 1);
        assert_eq!(index.len(), 3);
        for path in [nested, other, appended] {
            let pos = index.position_of(path).unwrap();
            assert_eq!(index.item_at(pos).path(), path);
        }
        assert!(
            index
                .usages()
                .get(index.position_of(nested).unwrap())
                .pinned
        );
        let hits = crate::ranking::search(&index, "report", 0, 10, &Default::default());
        assert_eq!(hits.len(), 3);
        assert_eq!(hits[0].id, nested);
    }

    #[test]
    fn replace_within_touches_only_the_scopes_of_that_source() {
        let mut idx = Index::new();
        idx.replace_all(vec![at(r"C:\r\a\manual")]);
        idx.replace_source(
            r"C:\r",
            vec![
                at(r"C:\r\a"),
                at(r"C:\r\a\1"),
                at(r"C:\r\b"),
                at(r"C:\r\a b"),
            ],
        );
        idx.record_use(r"C:\r\a\1", "", 10);
        idx.set_pinned(r"C:\r\a", true);

        let removed = idx.replace_within(
            r"C:\r",
            &[r"C:\r\a".into()],
            PreparedItems::new(vec![at(r"C:\r\a"), at(r"C:\r\a\2")]),
        );

        assert_eq!(removed, 2);
        let ids: Vec<String> = (0..idx.len())
            .map(|p| idx.item_at(p).id().to_owned())
            .collect();
        assert_eq!(
            ids,
            vec![
                r"C:\r\a\manual",
                r"C:\r\b",
                r"C:\r\a b",
                r"C:\r\a",
                r"C:\r\a\2"
            ],
            "範囲の外とほかのソースは並びも変えない"
        );
        for pos in 0..idx.len() {
            let item = idx.item_at(pos);
            assert_eq!(idx.position_of(item.id()), Some(pos), "ID で引ける");
        }
        assert!(idx.position_of(r"C:\r\a\1").is_none());
        let a = idx.position_of(r"C:\r\a").unwrap();
        assert!(idx.usages().get(a).pinned, "戻った項目は実績を引き継ぐ");
        let pending = idx.export_usage();
        assert!(
            pending.iter().any(|r| r.id == r"C:\r\a\1" && r.uses == 1),
            "消えた項目の実績は保留に残る"
        );
        assert_eq!(idx.alias_start.len(), idx.len() + 1);
    }

    /// 文字列領域の不変条件: 塊が項目の並びのまま隙間なく並び、名前とエイリアスが読み戻せる。
    fn assert_texts_are_consistent(idx: &Index) {
        use crate::relevance::normalize;
        let texts = idx.alias_texts();
        let mut cursor = 0usize;
        let mut gaps = 0usize;
        for pos in 0..idx.len() {
            let entry = &idx.entries[pos];
            assert!(
                entry.leaf_off as usize >= cursor,
                "項目 {pos} の塊が項目の並びのまま続く"
            );
            gaps += entry.leaf_off as usize - cursor;
            let mut end = entry.leaf_off as usize + entry.leaf_len as usize;
            for alias in idx.aliases_of(pos) {
                assert!(alias.off >= entry.leaf_off, "別名は名前より後ろ");
                end = end.max(alias.end());
            }
            cursor = end;
            if !entry.is_detached() {
                let name = idx.item_at(pos).name().to_owned();
                assert_eq!(idx.name_at(pos), name);
                let folded = normalize(&name);
                assert!(
                    idx.aliases_of(pos).iter().any(|a| a.text(texts) == folded),
                    "{name} の名前の別名がある"
                );
            }
        }
        gaps += texts.len() - cursor;
        assert_eq!(
            gaps, idx.dead_text,
            "使われない塊の大きさを数え違えていない"
        );
        assert!(
            idx.dead_text * 4 <= texts.len(),
            "使われない塊は領域の 4 分の 1 以下"
        );
    }

    #[test]
    fn the_text_arena_stays_consistent_through_random_replacements() {
        use std::collections::{BTreeSet, HashMap};
        // 名前を畳んだ結果が名前と同じもの（領域を共有する）と違うもの（別に置く）、複数バイトの文字を混ぜる
        const NAMES: [&str; 9] = [
            "plain.txt",
            "Report.XLSX",
            "readme.md",
            "日本語のファイル.txt",
            "ｶﾀｶﾅ.TXT",
            "ＡＢＣ.doc",
            "x",
            "Résumé.pdf",
            "a b c.log",
        ];
        let mut seed = 12345u64;
        let mut rand = move |n: usize| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize % n
        };
        let universe = |source: usize, dir: usize| -> Vec<String> {
            NAMES
                .iter()
                .map(|name| format!(r"C:\r{source}\d{dir}\{name}"))
                .collect()
        };

        let mut idx = Index::new();
        let mut model: HashMap<usize, BTreeSet<String>> = HashMap::new();
        // 詰めずに残す経路と、たまった分を詰める経路の両方を通ること
        let (mut saw_dead, mut saw_compacted, mut was_dead) = (false, false, 0usize);
        for step in 0..120 {
            let source = rand(3);
            let name = format!(r"C:\r{source}");
            if rand(3) == 0 {
                // 丸ごと入れ替える
                let mut ids = BTreeSet::new();
                for dir in 0..4 {
                    for id in universe(source, dir) {
                        if rand(2) == 0 {
                            ids.insert(id);
                        }
                    }
                }
                let items = ids.iter().map(|id| at(id)).collect();
                idx.replace_source(&name, items);
                model.insert(source, ids);
            } else {
                // 1 つのフォルダの範囲だけを入れ替える
                let dir = rand(4);
                let scope = format!(r"C:\r{source}\d{dir}");
                let mut fresh = BTreeSet::new();
                for id in universe(source, dir) {
                    if rand(2) == 0 {
                        fresh.insert(id);
                    }
                }
                let items = fresh.iter().map(|id| at(id)).collect();
                idx.replace_within(
                    &name,
                    std::slice::from_ref(&scope),
                    PreparedItems::new(items),
                );
                let ids = model.entry(source).or_default();
                ids.retain(|id| !id.starts_with(&format!("{scope}\\")));
                ids.extend(fresh);
            }
            assert_texts_are_consistent(&idx);
            saw_dead |= idx.dead_text > 0;
            saw_compacted |= was_dead > 0 && idx.dead_text == 0;
            was_dead = idx.dead_text;
            let mut have: Vec<String> = (0..idx.len())
                .map(|p| idx.item_at(p).id().to_owned())
                .collect();
            have.sort();
            let want: Vec<String> = model
                .values()
                .flatten()
                .cloned()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .collect();
            assert_eq!(have, want, "step {step}");
        }
        assert!(saw_dead, "外した分を詰めずに残す経路を通った");
        assert!(saw_compacted, "たまった分を詰める経路を通った");
        // 登録から外したフォルダの項目もまとめて落とせる
        idx.retain_folders(&[r"C:\r0".to_owned()]);
        assert_texts_are_consistent(&idx);
        assert!((0..idx.len()).all(|p| idx.item_at(p).id().starts_with(r"C:\r0\")));
    }

    #[test]
    fn replace_source_keeps_other_sources() {
        let mut idx = Index::new();
        idx.replace_source("a", vec![item("a1"), item("a2")]);
        idx.replace_source("b", vec![item("b1")]);
        assert_eq!(idx.len(), 3);

        idx.replace_source("a", vec![item("a3")]);
        let ids: Vec<String> = (0..idx.len())
            .map(|p| idx.item_at(p).id().to_owned())
            .collect();
        assert_eq!(ids, vec!["b1", "a3"]);
    }

    #[test]
    fn replace_source_carries_usage_by_id() {
        let mut idx = Index::new();
        idx.replace_source("a", vec![item("a1"), item("a2")]);
        idx.record_use("a1", "", 100);
        idx.replace_source("a", vec![item("a2"), item("a1")]);
        let pos = (0..idx.len())
            .position(|p| idx.item_at(p).id() == "a1")
            .unwrap();
        assert_eq!(idx.usages().get(pos).uses, 1);
        assert_eq!(idx.usages().get(pos).last_used_unix(), Some(100));
    }

    #[test]
    fn usage_survives_an_item_missing_from_one_rescan() {
        let mut idx = Index::new();
        idx.replace_source("a", vec![item("a1"), item("a2")]);
        idx.record_use("a1", "", 100);
        assert!(idx.set_pinned("a1", true));
        // 保存の置き換えの途中などで 1 回だけ見えなかった
        idx.replace_source("a", vec![item("a2")]);
        assert_eq!(idx.export_usage().len(), 1, "見えない間も書き出される");
        idx.replace_source("a", vec![item("a1"), item("a2")]);
        let pos = idx.position_of("a1").unwrap();
        assert_eq!(idx.usages().get(pos).uses, 1);
        assert!(idx.usages().get(pos).pinned);
    }

    #[test]
    fn a_source_differing_only_in_case_is_the_same_source() {
        let mut idx = Index::new();
        idx.replace_source(r"C:\work", vec![item(r"C:\work\x")]);
        idx.replace_source(r"C:\Work", vec![item(r"C:\Work\x")]);
        assert_eq!(
            idx.len(),
            1,
            "大文字小文字だけを直したフォルダが二重にならない"
        );
        assert_eq!(idx.retain_folders(&[r"C:\WORK".to_owned()]), 0);
        let snapshot = idx.to_snapshot();
        assert_eq!(snapshot.sources.len(), 1);
        assert_eq!(
            snapshot.sources[0].name, r"C:\Work",
            "表記は最後に渡されたもの"
        );
    }

    #[test]
    fn learning_is_recorded_without_filters_quotes_or_spaces() {
        let mut idx = Index::new();
        idx.replace_source("a", vec![item("a1")]);
        idx.record_use("a1", "  kind:file exc ", 100);
        let records = idx.export_learning();
        assert_eq!(records.len(), 1);
        assert_eq!(records[0].query, "exc");
    }

    #[test]
    fn imported_usage_is_held_until_item_arrives() {
        let mut idx = Index::new();
        idx.import_usage(vec![UsageRecord {
            id: "late".into(),
            uses: 3,
            last_used_unix: Some(50),
            pinned: false,
        }]);
        assert_eq!(idx.export_usage().len(), 1, "保留中も書き出される");

        idx.replace_source("a", vec![item("late"), item("other")]);
        let pos = idx.position_of("late").unwrap();
        assert_eq!(idx.usages().get(pos).uses, 3);
        assert_eq!(idx.usages().get(pos).last_used_unix(), Some(50));

        let exported = idx.export_usage();
        assert_eq!(exported.len(), 1);
        assert_eq!(exported[0].id, "late");
    }

    #[test]
    fn import_usage_applies_to_existing_items() {
        let mut idx = Index::new();
        idx.replace_source("a", vec![item("x")]);
        idx.import_usage(vec![UsageRecord {
            id: "x".into(),
            uses: 7,
            last_used_unix: None,
            pinned: true,
        }]);
        assert_eq!(idx.usages().get(0).uses, 7);
        assert!(idx.usages().get(0).pinned);
    }

    #[test]
    fn prune_usage_removes_only_old_unpinned_pending_records() {
        const DAY: i64 = 24 * 60 * 60;
        let now = 200 * DAY;
        let mut idx = Index::new();
        idx.replace_source("a", vec![item("existing")]);
        idx.import_usage(vec![
            UsageRecord {
                id: "old_pending".into(),
                uses: 1,
                last_used_unix: Some(now - 91 * DAY),
                pinned: false,
            },
            UsageRecord {
                id: "recent_pending".into(),
                uses: 1,
                last_used_unix: Some(now - 89 * DAY),
                pinned: false,
            },
            UsageRecord {
                id: "pinned_pending".into(),
                uses: 1,
                last_used_unix: Some(now - 91 * DAY),
                pinned: true,
            },
            UsageRecord {
                id: "existing".into(),
                uses: 1,
                last_used_unix: Some(now - 200 * DAY),
                pinned: false,
            },
        ]);

        assert_eq!(idx.prune_usage(now, 90), 1);
        let records = idx.export_usage();
        let ids: Vec<&str> = records.iter().map(|record| record.id.as_str()).collect();
        assert!(!ids.contains(&"old_pending"));
        assert!(ids.contains(&"recent_pending"));
        assert!(ids.contains(&"pinned_pending"));
        assert!(ids.contains(&"existing"));
    }

    #[test]
    fn retain_folders_drops_unregistered_folders_only() {
        let mut idx = Index::new();
        idx.replace_all(vec![item("manual1")]);
        idx.replace_source(r"C:\Keep", vec![item("k1"), item("k2")]);
        idx.replace_source(r"Z:\", vec![item("z1"), item("z2"), item("z3")]);
        assert_eq!(idx.len(), 6);

        // 大文字小文字の違いは同じフォルダとみなす
        let removed = idx.retain_folders(&[r"c:\keep".to_string()]);

        assert_eq!(removed, 3);
        let ids: Vec<String> = (0..idx.len())
            .map(|p| idx.item_at(p).id().to_owned())
            .collect();
        assert_eq!(ids, vec!["manual1", "k1", "k2"]);
        // 残した項目は ID で引ける（by_id を作り直している）
        assert!(idx.position_of("k2").is_some());
        assert!(idx.position_of("z1").is_none());
        // 何も捨てるものが無ければ 0
        assert_eq!(idx.retain_folders(&[r"C:\Keep".to_string()]), 0);
    }

    #[test]
    fn snapshot_roundtrip_excludes_manual_source() {
        let mut idx = Index::new();
        idx.replace_all(vec![item("manual1")]);
        idx.replace_source("folder", vec![item("f1"), item("f2")]);
        let snap = idx.to_snapshot();
        assert_eq!(snap.sources.len(), 1);
        assert_eq!(snap.sources[0].name, "folder");

        let bytes = snap.encode().unwrap();
        let restored: Snapshot = Snapshot::decode(&bytes).unwrap();
        let mut idx2 = Index::new();
        assert_eq!(idx2.load_snapshot(restored), 2);
        assert_eq!(idx2.len(), 2);
    }

    #[test]
    fn replace_source_with_empty_removes_source_items() {
        let mut idx = Index::new();
        idx.replace_source("a", vec![item("a1")]);
        idx.replace_source("a", vec![]);
        assert!(idx.is_empty());
    }
}
