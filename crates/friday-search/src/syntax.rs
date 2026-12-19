//! 検索式（Everything 互換の演算子と関数）。ADR-0132。
//!
//! 解析した式の木と、1 項目に対する評価を持つ。文字列の解析は `query` が行い、ここは述語の中身
//! （サイズ・日付・ワイルドカード・属性の解析と照合）と評価だけを持つ。
//! 項目の名前・パス・メタデータは `Subject` を通して必要になったときだけ読む。現在時刻と時差は引数で受ける。

use crate::index::ItemKind;
use crate::relevance::normalize_into;

/// 述語の木。OR は AND より先に結びつく（Everything の既定）ので、構文木ではその形で持つ。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Expr {
    And(Vec<Expr>),
    Or(Vec<Expr>),
    Not(Box<Expr>),
    Pred(Pred),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Pred {
    Str(StrPred),
    Kinds(Vec<ItemKind>),
    /// 小文字、先頭の点なし
    Exts(Vec<String>),
    Size(Cond),
    Date {
        field: DateField,
        spec: DateSpec,
        /// `Expr::resolve` で現在時刻に対して決める。決める前は何にも当たらない
        cond: Option<Cond>,
    },
    /// 属性のビットがすべて立っている
    Attr(u32),
    /// 直接の親フォルダのパス（畳んだもの、末尾の区切りなし）
    Parent(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateField {
    Modified,
    Created,
    Accessed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StrOp {
    Contains,
    Whole,
    Prefix,
    Suffix,
    WholeWord,
    Wild,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    Name,
    Path,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StrPred {
    pub op: StrOp,
    pub target: Target,
    pub case: bool,
    /// 大文字小文字を区別しないときは畳んだ文字列
    pub pat: String,
    pat_ascii: bool,
    wild: Vec<Wild>,
    wild_ascii: Option<Vec<WildAscii>>,
    /// Fast path for `*.ext` / `*suffix` ASCII wildcards with a single leading `*` and literal ASCII tail.
    wild_ascii_suffix: Option<(bool, Vec<u8>)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum WildAscii {
    Star { cross: bool },
    One,
    Lit(u8),
}

impl StrPred {
    pub fn new(op: StrOp, target: Target, case: bool, pattern: &str) -> Self {
        let mut pat = if case {
            pattern.to_owned()
        } else {
            let mut out = String::new();
            normalize_into(pattern, &mut out);
            out
        };
        if target == Target::Path {
            pat = pat.replace('/', "\\");
        }
        let pat_ascii = pat.is_ascii();
        let wild = if op == StrOp::Wild {
            compile_wild(&pat)
        } else {
            Vec::new()
        };
        let wild_ascii = (op == StrOp::Wild && pat_ascii).then(|| {
            wild.iter()
                .map(|w| match *w {
                    Wild::Star { cross } => WildAscii::Star { cross },
                    Wild::One => WildAscii::One,
                    Wild::Lit(c) => WildAscii::Lit(c as u8),
                })
                .collect::<Vec<_>>()
        });
        let wild_ascii_suffix = wild_ascii.as_deref().and_then(|wa| {
            if let [WildAscii::Star { cross }, rest @ ..] = wa
                && !rest.is_empty()
                && rest.iter().all(|t| matches!(t, WildAscii::Lit(_)))
            {
                let suffix: Vec<u8> = rest
                    .iter()
                    .map(|t| match *t {
                        WildAscii::Lit(b) => b,
                        _ => unreachable!(),
                    })
                    .collect();
                Some((*cross, suffix))
            } else {
                None
            }
        });
        Self {
            op,
            target,
            case,
            pat,
            pat_ascii,
            wild,
            wild_ascii,
            wild_ascii_suffix,
        }
    }
}

/// 閉区間 `[lo, hi]`。`negate` なら外側。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Cond {
    pub lo: i64,
    pub hi: i64,
    pub negate: bool,
}

impl Cond {
    pub fn contains(&self, value: i64) -> bool {
        (self.lo..=self.hi).contains(&value) != self.negate
    }
}

/// 1980-01-02 00:00:00 UTC。これより前のタイムスタンプ（Unix エポック 1970-01-01、
/// DOS エポック 1980-01-01、未設定 FILETIME=0 等）は「日時不明」として扱う。
/// 設計着想: LingCore/WinShun (`kFirstKnownTime` / `knownTime`, MIT License)。
pub const FIRST_KNOWN_TIME: i64 = 315_619_200;

#[inline]
pub const fn known_time(unix_secs: i64) -> Option<i64> {
    if unix_secs < FIRST_KNOWN_TIME {
        None
    } else {
        Some(unix_secs)
    }
}

/// 項目のメタデータ。走査では持たず、評価のときに 1 件ずつ読む（ADR-0132）。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Meta {
    pub size: i64,
    pub modified: i64,
    pub created: i64,
    pub accessed: i64,
    pub attrs: u32,
    pub is_dir: bool,
}

const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;

/// ファイルシステムから 1 件分を読む。リンクは辿らない（切れた共有で待たされない）。
///
/// 1 件ずつ開くと 1 件 40 µs ほどかかり、`size:>100mb` のように名前で絞れない検索は全件で十数秒になる。
/// 評価は索引の並び（フォルダごとに連続）で進むので、同じフォルダの項目が続けて来たら、
/// そのフォルダの一覧を 1 回読んで引く（一覧の各項目は読み取りの追加なしで属性を持つ）。
/// 保持するのはスレッドごとに直近の 1 フォルダだけで、検索が終われば次の呼び出しで捨てる。
pub fn read_meta(path: &str) -> Option<Meta> {
    let Some((dir, name)) = path.rsplit_once(['\\', '/']) else {
        return stat_meta(path);
    };
    DIR_CACHE.with(|cell| {
        let mut cache = cell.borrow_mut();
        if !cache.dir.eq_ignore_ascii_case(dir) {
            cache.dir.clear();
            cache.dir.push_str(dir);
            cache.lookups = 0;
            cache.listing = None;
        }
        cache.lookups += 1;
        // 続けて 2 件目からフォルダの一覧を読む（1 件だけなら直接引く方が安い）
        if cache.lookups == 2 {
            cache.listing = read_listing(dir);
        }
        if let Some(found) = cache.listing.as_ref().and_then(|l| l.get(name)) {
            return Some(*found);
        }
        stat_meta(path)
    })
}

/// 一覧に持つ項目の上限。巨大なフォルダでも保持を抑える。超えた分は直接引く。
const LISTING_LIMIT: usize = 4096;

#[derive(Default)]
struct DirCache {
    dir: String,
    lookups: u32,
    listing: Option<std::collections::HashMap<String, Meta>>,
}

thread_local! {
    static DIR_CACHE: std::cell::RefCell<DirCache> = std::cell::RefCell::new(DirCache::default());
}

/// 検索の終わりに、スレッドに残った一覧を手放す（待機中に抱えない）。
pub fn clear_meta_cache() {
    DIR_CACHE.with(|cell| *cell.borrow_mut() = DirCache::default());
}

fn read_listing(dir: &str) -> Option<std::collections::HashMap<String, Meta>> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut map = std::collections::HashMap::new();
    for entry in entries.flatten().take(LISTING_LIMIT) {
        if let (Ok(meta), Some(name)) = (entry.metadata(), entry.file_name().to_str()) {
            map.insert(name.to_owned(), to_meta(&meta));
        }
    }
    Some(map)
}

fn stat_meta(path: &str) -> Option<Meta> {
    std::fs::symlink_metadata(path).ok().map(|m| to_meta(&m))
}

fn to_meta(meta: &std::fs::Metadata) -> Meta {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        // FILETIME（1601-01-01 からの 100 ns）→ Unix 秒
        let unix = |t: u64| (t / 10_000_000) as i64 - 11_644_473_600;
        Meta {
            size: i64::try_from(meta.file_size()).unwrap_or(i64::MAX),
            modified: unix(meta.last_write_time()),
            created: unix(meta.creation_time()),
            accessed: unix(meta.last_access_time()),
            attrs: meta.file_attributes(),
            is_dir: meta.is_dir(),
        }
    }
    #[cfg(not(windows))]
    {
        let unix = |t: std::io::Result<std::time::SystemTime>| {
            t.ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map_or(0, |d| d.as_secs() as i64)
        };
        Meta {
            size: i64::try_from(meta.len()).unwrap_or(i64::MAX),
            modified: unix(meta.modified()),
            created: unix(meta.created()),
            accessed: unix(meta.accessed()),
            attrs: if meta.is_dir() {
                FILE_ATTRIBUTE_DIRECTORY
            } else {
                0
            },
            is_dir: meta.is_dir(),
        }
    }
}

/// UTC からの時差（秒）。夏時間があればいまの値。Windows 以外は 0。
pub fn local_offset_secs() -> i64 {
    #[cfg(windows)]
    {
        #[repr(C)]
        struct TimeZoneInformation {
            bias: i32,
            standard_name: [u16; 32],
            standard_date: [u16; 8],
            standard_bias: i32,
            daylight_name: [u16; 32],
            daylight_date: [u16; 8],
            daylight_bias: i32,
        }
        unsafe extern "system" {
            fn GetTimeZoneInformation(info: *mut TimeZoneInformation) -> u32;
        }
        // SAFETY: 出力は十分な大きさの構造体。ゼロ初期化は全フィールドで有効。
        let mut info: TimeZoneInformation = unsafe { std::mem::zeroed() };
        // SAFETY: `info` is a valid, properly aligned, writable `TIME_ZONE_INFORMATION` struct.
        let state = unsafe { GetTimeZoneInformation(&mut info) };
        let extra = match state {
            1 => info.standard_bias,
            2 => info.daylight_bias,
            _ => 0,
        };
        -(i64::from(info.bias) + i64::from(extra)) * 60
    }
    #[cfg(not(windows))]
    {
        0
    }
}

/// Reusable per-thread scratch buffers for [`Subject::with_scratch`] so expression evaluation
/// never allocates per item on hot search loops.
#[derive(Default)]
pub struct SubjectScratch {
    path: String,
    folded: String,
    chars: Vec<char>,
}

enum ScratchSlot<'a> {
    Owned(SubjectScratch),
    Borrowed(&'a mut SubjectScratch),
}

impl ScratchSlot<'_> {
    fn get_mut(&mut self) -> &mut SubjectScratch {
        match self {
            Self::Owned(s) => s,
            Self::Borrowed(s) => s,
        }
    }
}

/// 評価の対象 1 件。パスとメタデータは必要になるまで作らない。
pub struct Subject<'a> {
    pub kind: ItemKind,
    pub name: &'a str,
    path_source: &'a dyn Fn(&mut String),
    meta_source: &'a dyn Fn(&str) -> Option<Meta>,
    has_path: bool,
    meta: Option<Option<Meta>>,
    scratch: ScratchSlot<'a>,
}

impl<'a> Subject<'a> {
    pub fn new(
        kind: ItemKind,
        name: &'a str,
        path_source: &'a dyn Fn(&mut String),
        meta_source: &'a dyn Fn(&str) -> Option<Meta>,
    ) -> Self {
        Self {
            kind,
            name,
            path_source,
            meta_source,
            has_path: false,
            meta: None,
            scratch: ScratchSlot::Owned(SubjectScratch::default()),
        }
    }

    pub fn with_scratch(
        kind: ItemKind,
        name: &'a str,
        path_source: &'a dyn Fn(&mut String),
        meta_source: &'a dyn Fn(&str) -> Option<Meta>,
        scratch: &'a mut SubjectScratch,
    ) -> Self {
        Self {
            kind,
            name,
            path_source,
            meta_source,
            has_path: false,
            meta: None,
            scratch: ScratchSlot::Borrowed(scratch),
        }
    }

    fn ensure_path(&mut self) {
        if !self.has_path {
            let path_buf = &mut self.scratch.get_mut().path;
            path_buf.clear();
            (self.path_source)(path_buf);
            self.has_path = true;
        }
    }

    fn path(&mut self) -> &str {
        self.ensure_path();
        self.scratch.get_mut().path.as_str()
    }

    fn meta(&mut self) -> Option<Meta> {
        if self.meta.is_none() {
            let found = matches!(self.kind, ItemKind::File | ItemKind::Folder)
                .then(|| {
                    self.ensure_path();
                    (self.meta_source)(self.scratch.get_mut().path.as_str())
                })
                .flatten();
            self.meta = Some(found);
        }
        self.meta.flatten()
    }
}

impl Expr {
    /// 評価の費用の目安（小さいほど先に評価する）。0 = 種別・拡張子、1 = 名前、2 = パス、3 = メタデータ。
    fn cost(&self) -> u8 {
        match self {
            Expr::And(items) | Expr::Or(items) => items.iter().map(Expr::cost).max().unwrap_or(0),
            Expr::Not(inner) => inner.cost(),
            Expr::Pred(pred) => match pred {
                Pred::Kinds(_) | Pred::Exts(_) => 0,
                Pred::Str(s) if s.target == Target::Name => 1,
                Pred::Str(_) | Pred::Parent(_) => 2,
                Pred::Size(_) | Pred::Date { .. } | Pred::Attr(_) => 3,
            },
        }
    }

    /// メタデータを読む述語を含むか。
    pub fn needs_meta(&self) -> bool {
        self.cost() >= 3
    }

    /// 安い述語から先に評価する並びにする。AND の短絡で高い述語（ファイルの問い合わせ）を後ろへ回すため。
    pub fn order_by_cost(&mut self) {
        match self {
            Expr::And(items) | Expr::Or(items) => {
                items.iter_mut().for_each(Expr::order_by_cost);
                items.sort_by_key(Expr::cost);
            }
            Expr::Not(inner) => inner.order_by_cost(),
            Expr::Pred(_) => {}
        }
    }

    /// 相対的な日付（今日・7days など）を `now_unix` に対して決める。`tz` は UTC からの時差（秒）。
    pub fn resolve(&mut self, now_unix: i64, tz: i64) {
        match self {
            Expr::And(items) | Expr::Or(items) => {
                items.iter_mut().for_each(|e| e.resolve(now_unix, tz));
            }
            Expr::Not(inner) => inner.resolve(now_unix, tz),
            Expr::Pred(Pred::Date { spec, cond, .. }) => *cond = Some(spec.resolve(now_unix, tz)),
            Expr::Pred(_) => {}
        }
    }

    pub fn eval(&self, subject: &mut Subject<'_>) -> bool {
        match self {
            Expr::And(items) => items.iter().all(|e| e.eval(subject)),
            Expr::Or(items) => items.iter().any(|e| e.eval(subject)),
            Expr::Not(inner) => !inner.eval(subject),
            Expr::Pred(pred) => pred.eval(subject),
        }
    }
}

impl Pred {
    fn eval(&self, s: &mut Subject<'_>) -> bool {
        match self {
            Pred::Kinds(kinds) => kinds.contains(&s.kind),
            Pred::Exts(exts) => {
                s.kind == ItemKind::File
                    && s.name
                        .rsplit_once('.')
                        .is_some_and(|(_, ext)| exts.iter().any(|e| e.eq_ignore_ascii_case(ext)))
            }
            Pred::Str(p) => p.eval(s),
            Pred::Size(cond) => s.meta().is_some_and(|m| !m.is_dir && cond.contains(m.size)),
            Pred::Date { field, cond, .. } => {
                let Some(cond) = cond else { return false };
                s.meta().is_some_and(|m| {
                    let ts = match field {
                        DateField::Modified => m.modified,
                        DateField::Created => m.created,
                        DateField::Accessed => m.accessed,
                    };
                    known_time(ts).is_some_and(|t| cond.contains(t))
                })
            }
            Pred::Attr(mask) => s.meta().is_some_and(|m| m.attrs & mask == *mask),
            Pred::Parent(parent) => {
                if !matches!(s.kind, ItemKind::File | ItemKind::Folder) {
                    return false;
                }
                let path = s.path().to_owned();
                path.rsplit_once('\\').is_some_and(|(dir, _)| {
                    let mut folded = String::new();
                    normalize_into(dir.trim_end_matches('\\'), &mut folded);
                    folded == *parent
                })
            }
        }
    }
}

impl StrPred {
    fn eval(&self, s: &mut Subject<'_>) -> bool {
        if self.target == Target::Path {
            s.ensure_path();
        }
        let scratch = s.scratch.get_mut();
        let hay_raw: &str = match self.target {
            Target::Name => s.name,
            Target::Path => scratch.path.as_str(),
        };

        // Zero-allocation ASCII fast path: on ASCII haystacks `normalize_into` is identical to
        // `to_ascii_lowercase`, so we can compare bytes directly without folding or allocating.
        if self.pat_ascii && hay_raw.is_ascii() {
            let hb = hay_raw.as_bytes();
            let pb = self.pat.as_bytes();
            return match self.op {
                StrOp::Contains => {
                    if self.case {
                        hay_raw.contains(&self.pat)
                    } else {
                        crate::relevance::ascii_icontains(hb, pb)
                    }
                }
                StrOp::Whole => {
                    if self.case {
                        hb == pb
                    } else {
                        hb.eq_ignore_ascii_case(pb)
                    }
                }
                StrOp::Prefix => {
                    hb.len() >= pb.len()
                        && if self.case {
                            &hb[..pb.len()] == pb
                        } else {
                            hb[..pb.len()].eq_ignore_ascii_case(pb)
                        }
                }
                StrOp::Suffix => {
                    hb.len() >= pb.len()
                        && if self.case {
                            &hb[hb.len() - pb.len()..] == pb
                        } else {
                            hb[hb.len() - pb.len()..].eq_ignore_ascii_case(pb)
                        }
                }
                StrOp::WholeWord => contains_whole_word_ascii(hb, pb, self.case),
                StrOp::Wild => {
                    if let Some((cross, suffix)) = self.wild_ascii_suffix.as_ref() {
                        let tail_ok = hb.len() >= suffix.len()
                            && if self.case {
                                &hb[hb.len() - suffix.len()..] == suffix.as_slice()
                            } else {
                                hb[hb.len() - suffix.len()..].eq_ignore_ascii_case(suffix)
                            };
                        if !tail_ok {
                            return false;
                        }
                        if *cross || self.target == Target::Name {
                            return *cross || !hb[..hb.len() - suffix.len()].contains(&b'\\');
                        }
                        return !hb[..hb.len() - suffix.len()].contains(&b'\\');
                    }
                    if let Some(wa) = self.wild_ascii.as_deref() {
                        wild_match_ascii(wa, hb, self.case)
                    } else {
                        false
                    }
                }
            };
        }

        let hay: &str = if self.case {
            hay_raw
        } else {
            normalize_into(hay_raw, &mut scratch.folded);
            scratch.folded.as_str()
        };
        match self.op {
            StrOp::Contains => hay.contains(&self.pat),
            StrOp::Whole => hay == self.pat,
            StrOp::Prefix => hay.starts_with(&self.pat),
            StrOp::Suffix => hay.ends_with(&self.pat),
            StrOp::WholeWord => contains_whole_word(hay, &self.pat),
            StrOp::Wild => {
                scratch.chars.clear();
                scratch.chars.extend(hay.chars());
                wild_match(&self.wild, &scratch.chars)
            }
        }
    }
}

fn contains_whole_word_ascii(hay: &[u8], word: &[u8], case: bool) -> bool {
    if word.is_empty() || hay.len() < word.len() {
        return false;
    }
    let last = hay.len() - word.len();
    for i in 0..=last {
        let eq = if case {
            &hay[i..i + word.len()] == word
        } else {
            hay[i..i + word.len()].eq_ignore_ascii_case(word)
        };
        if eq {
            let before_ok = i == 0 || !hay[i - 1].is_ascii_alphanumeric();
            let after_ok =
                i + word.len() == hay.len() || !hay[i + word.len()].is_ascii_alphanumeric();
            if before_ok && after_ok {
                return true;
            }
        }
    }
    false
}

fn wild_match_ascii(pattern: &[WildAscii], text: &[u8], case: bool) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    let mut star: Option<(usize, usize, bool)> = None;
    while t < text.len() {
        if let Some(&token) = pattern.get(p) {
            match token {
                WildAscii::Star { cross } => {
                    star = Some((p + 1, t, cross));
                    p += 1;
                    continue;
                }
                WildAscii::One if text[t] != b'\\' => {
                    p += 1;
                    t += 1;
                    continue;
                }
                WildAscii::Lit(c)
                    if if case {
                        c == text[t]
                    } else {
                        c == text[t].to_ascii_lowercase()
                    } =>
                {
                    p += 1;
                    t += 1;
                    continue;
                }
                _ => {}
            }
        }
        match star {
            Some((next, start, cross)) if start < text.len() && (cross || text[start] != b'\\') => {
                star = Some((next, start + 1, cross));
                p = next;
                t = start + 1;
            }
            _ => return false,
        }
    }
    pattern[p..]
        .iter()
        .all(|token| matches!(token, WildAscii::Star { .. }))
}

fn contains_whole_word(hay: &str, word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    hay.match_indices(word).any(|(at, found)| {
        let before = hay[..at].chars().next_back();
        let after = hay[at + found.len()..].chars().next();
        !before.is_some_and(char::is_alphanumeric) && !after.is_some_and(char::is_alphanumeric)
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wild {
    /// `*`（区切りを越えない）と `**`（越える）
    Star {
        cross: bool,
    },
    One,
    Lit(char),
}

fn compile_wild(pattern: &str) -> Vec<Wild> {
    let mut out = Vec::new();
    let mut chars = pattern.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '*' => {
                let mut cross = false;
                while chars.peek() == Some(&'*') {
                    chars.next();
                    cross = true;
                }
                out.push(Wild::Star { cross });
            }
            '?' => out.push(Wild::One),
            c => out.push(Wild::Lit(c)),
        }
    }
    out
}

/// 全体一致のワイルドカード。`*` は `\` を越えない（名前の照合には区切りが無いので影響しない）。
fn wild_match(pattern: &[Wild], text: &[char]) -> bool {
    let (mut p, mut t) = (0usize, 0usize);
    // 直近の `*` の次の位置、`*` が食べ始めた位置、区切りを越えてよいか
    let mut star: Option<(usize, usize, bool)> = None;
    while t < text.len() {
        if let Some(&token) = pattern.get(p) {
            match token {
                Wild::Star { cross } => {
                    star = Some((p + 1, t, cross));
                    p += 1;
                    continue;
                }
                Wild::One if text[t] != '\\' => {
                    p += 1;
                    t += 1;
                    continue;
                }
                Wild::Lit(c) if c == text[t] => {
                    p += 1;
                    t += 1;
                    continue;
                }
                _ => {}
            }
        }
        match star {
            Some((next, start, cross)) if start < text.len() && (cross || text[start] != '\\') => {
                star = Some((next, start + 1, cross));
                p = next;
                t = start + 1;
            }
            _ => return false,
        }
    }
    pattern[p..]
        .iter()
        .all(|token| matches!(token, Wild::Star { .. }))
}

pub fn has_wildcard(value: &str) -> bool {
    value.contains(['*', '?'])
}

// ---------- サイズ ----------

const KB: i64 = 1024;

/// `size:` の値。`>10mb`・`10mb..50mb`・`large` など。解釈できなければ None。
pub fn parse_size(value: &str) -> Option<Cond> {
    let value = value.trim().to_lowercase();
    if value.is_empty() {
        return None;
    }
    if let Some((a, b)) = value.split_once("..") {
        let lo = parse_size_value(a)?.0;
        let hi = parse_size_value(b)?.0;
        return Some(Cond {
            lo,
            hi,
            negate: false,
        });
    }
    let (op, rest) = split_op(&value);
    // 名前つきの区分（Windows のエクスプローラーと同じ範囲）
    if let Some((lo, hi)) = size_class(rest) {
        let cond = Cond {
            lo,
            hi,
            negate: false,
        };
        return match op {
            Op::Eq => Some(cond),
            Op::Ne => Some(Cond {
                negate: true,
                ..cond
            }),
            Op::Gt => Some(open_above(hi)),
            Op::Ge => Some(open_above(lo - 1)),
            Op::Lt => Some(open_below(lo)),
            Op::Le => Some(open_below(hi.saturating_add(1))),
        };
    }
    let (bytes, unit) = parse_size_value(rest)?;
    Some(match op {
        // 単位つきの整数は単位の幅で一致させる（`size:1kb` = 1024..2047）
        Op::Eq if unit > 1 && rest_is_integer(rest) => Cond {
            lo: bytes,
            hi: bytes + unit - 1,
            negate: false,
        },
        Op::Eq => Cond {
            lo: bytes,
            hi: bytes,
            negate: false,
        },
        Op::Ne => Cond {
            lo: bytes,
            hi: bytes,
            negate: true,
        },
        Op::Gt => open_above(bytes),
        Op::Ge => open_above(bytes - 1),
        Op::Lt => open_below(bytes),
        Op::Le => open_below(bytes.saturating_add(1)),
    })
}

/// `x > below` を表す。
fn open_above(below: i64) -> Cond {
    Cond {
        lo: below.saturating_add(1),
        hi: i64::MAX,
        negate: false,
    }
}

/// `x < above` を表す。
fn open_below(above: i64) -> Cond {
    Cond {
        lo: i64::MIN,
        hi: above.saturating_sub(1),
        negate: false,
    }
}

fn rest_is_integer(value: &str) -> bool {
    let digits = value.trim_end_matches(|c: char| c.is_ascii_alphabetic());
    !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit())
}

fn size_class(name: &str) -> Option<(i64, i64)> {
    const MB: i64 = KB * KB;
    Some(match name {
        "empty" => (0, 0),
        "tiny" => (1, 10 * KB),
        "small" => (10 * KB + 1, 100 * KB),
        "medium" => (100 * KB + 1, MB),
        "large" => (MB + 1, 16 * MB),
        "huge" => (16 * MB + 1, 128 * MB),
        "gigantic" => (128 * MB + 1, i64::MAX),
        _ => return None,
    })
}

/// `10mb`・`1.5gb`・`300`（バイト）。戻り値は（バイト数, 単位のバイト数）。
fn parse_size_value(value: &str) -> Option<(i64, i64)> {
    let value = value.trim();
    let split = value
        .find(|c: char| !(c.is_ascii_digit() || c == '.'))
        .unwrap_or(value.len());
    let (number, unit) = value.split_at(split);
    let number: f64 = number.parse().ok()?;
    let unit_bytes = match unit.trim() {
        "" | "b" | "byte" | "bytes" => 1,
        "k" | "kb" | "kib" => KB,
        "m" | "mb" | "mib" => KB * KB,
        "g" | "gb" | "gib" => KB * KB * KB,
        "t" | "tb" | "tib" => KB * KB * KB * KB,
        _ => return None,
    };
    if !number.is_finite() || number < 0.0 {
        return None;
    }
    Some(((number * unit_bytes as f64).round() as i64, unit_bytes))
}

// ---------- 比較演算子 ----------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Op {
    Eq,
    Ne,
    Gt,
    Ge,
    Lt,
    Le,
}

fn split_op(value: &str) -> (Op, &str) {
    for (text, op) in [
        ("==", Op::Eq),
        ("!=", Op::Ne),
        (">=", Op::Ge),
        ("<=", Op::Le),
        ("=", Op::Eq),
        (">", Op::Gt),
        ("<", Op::Lt),
        ("!", Op::Ne),
    ] {
        if let Some(rest) = value.strip_prefix(text) {
            return (op, rest);
        }
    }
    (Op::Eq, value)
}

// ---------- 日付 ----------

/// 日付の 1 つの値。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateVal {
    /// 現地時刻の期間 `[lo, hi]`（Unix 秒の形で持つ現地の暦。時差を引く前）
    Local {
        lo: i64,
        hi: i64,
    },
    /// 今から数えて過去 `secs` 秒
    Within(i64),
    Named(Named),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Named {
    Today,
    Yesterday,
    ThisWeek,
    LastWeek,
    ThisMonth,
    LastMonth,
    ThisYear,
    LastYear,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DateSpec {
    Cmp(Op, DateVal),
    Range(DateVal, DateVal),
}

impl DateSpec {
    /// `[下限, 上限]` ではなく、条件の閉区間へ落とす。日付は粒度で比べる（`>2022` は 2022 年の後）。
    pub fn resolve(&self, now: i64, tz: i64) -> Cond {
        match *self {
            DateSpec::Range(a, b) => Cond {
                lo: val_bounds(a, now, tz).0,
                hi: val_bounds(b, now, tz).1,
                negate: false,
            },
            DateSpec::Cmp(op, val) => {
                let (lo, hi) = val_bounds(val, now, tz);
                let within = matches!(val, DateVal::Within(_));
                match op {
                    Op::Eq => Cond {
                        lo,
                        hi,
                        negate: false,
                    },
                    Op::Ne => Cond {
                        lo,
                        hi,
                        negate: true,
                    },
                    // 「7days より新しい」は期間の中、「より古い」は期間の前
                    Op::Gt if within => open_above(lo - 1),
                    Op::Ge if within => open_above(lo - 1),
                    Op::Gt => open_above(hi),
                    Op::Ge => open_above(lo - 1),
                    Op::Lt | Op::Le if within => open_below(lo),
                    Op::Lt => open_below(lo),
                    Op::Le => open_below(hi.saturating_add(1)),
                }
            }
        }
    }
}

fn val_bounds(val: DateVal, now: i64, tz: i64) -> (i64, i64) {
    match val {
        DateVal::Local { lo, hi } => (lo - tz, hi - tz),
        DateVal::Within(secs) => (now - secs, now),
        DateVal::Named(name) => {
            let local_now = now + tz;
            let days = local_now.div_euclid(86_400);
            let (y, m, _) = civil_from_days(days);
            let (lo, hi) = match name {
                Named::Today => (days, days),
                Named::Yesterday => (days - 1, days - 1),
                Named::ThisWeek | Named::LastWeek => {
                    // 週は日曜から（Windows の既定）。1970-01-01 は木曜
                    let start = days - (days + 4).rem_euclid(7);
                    if name == Named::ThisWeek {
                        (start, start + 6)
                    } else {
                        (start - 7, start - 1)
                    }
                }
                Named::ThisMonth => (
                    days_from_civil(y, m, 1),
                    days_from_civil(next_month(y, m).0, next_month(y, m).1, 1) - 1,
                ),
                Named::LastMonth => {
                    let (py, pm) = if m == 1 { (y - 1, 12) } else { (y, m - 1) };
                    (days_from_civil(py, pm, 1), days_from_civil(y, m, 1) - 1)
                }
                Named::ThisYear => (days_from_civil(y, 1, 1), days_from_civil(y + 1, 1, 1) - 1),
                Named::LastYear => (days_from_civil(y - 1, 1, 1), days_from_civil(y, 1, 1) - 1),
            };
            (lo * 86_400 - tz, hi * 86_400 + 86_399 - tz)
        }
    }
}

fn next_month(y: i64, m: i64) -> (i64, i64) {
    if m == 12 { (y + 1, 1) } else { (y, m + 1) }
}

/// 1970-01-01 からの日数（先発グレゴリオ暦）。
pub fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let mp = (m + 9) % 12;
    let doy = (153 * mp + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

pub fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (if m <= 2 { y + 1 } else { y }, m, d)
}

fn days_in_month(y: i64, m: i64) -> i64 {
    let (ny, nm) = next_month(y, m);
    days_from_civil(ny, nm, 1) - days_from_civil(y, m, 1)
}

/// `dm:` などの値。`>2022`・`2025-07-01..2026-06-30`・`today`・`7days` など。
pub fn parse_date(value: &str) -> Option<DateSpec> {
    let value = value.trim().to_lowercase();
    if value.is_empty() {
        return None;
    }
    if let Some((a, b)) = value.split_once("..") {
        return Some(DateSpec::Range(parse_date_val(a)?, parse_date_val(b)?));
    }
    let (op, rest) = split_op(&value);
    Some(DateSpec::Cmp(op, parse_date_val(rest)?))
}

fn named(value: &str) -> Option<Named> {
    Some(match value {
        "today" | "今日" => Named::Today,
        "yesterday" | "昨日" => Named::Yesterday,
        "thisweek" | "今週" => Named::ThisWeek,
        "lastweek" | "先週" => Named::LastWeek,
        "thismonth" | "今月" => Named::ThisMonth,
        "lastmonth" | "先月" => Named::LastMonth,
        "thisyear" | "今年" => Named::ThisYear,
        "lastyear" | "昨年" | "去年" => Named::LastYear,
        _ => return None,
    })
}

fn parse_date_val(value: &str) -> Option<DateVal> {
    let value = value.trim();
    // 「this-week」のような区切りは詰める。日付の `-` は残す
    let compact: String = if value.starts_with(|c: char| c.is_ascii_digit()) {
        value.to_owned()
    } else {
        value
            .chars()
            .filter(|c| !matches!(c, ' ' | '_' | '-'))
            .collect()
    };
    if let Some(name) = named(&compact) {
        return Some(DateVal::Named(name));
    }
    if let Some(secs) = relative_secs(&compact) {
        return Some(DateVal::Within(secs));
    }
    parse_civil(value)
}

/// `7days`・`last2weeks`・`3h`。過去にさかのぼる秒数。
fn relative_secs(value: &str) -> Option<i64> {
    let value = value.strip_prefix("last").unwrap_or(value);
    let split = value.find(|c: char| !c.is_ascii_digit())?;
    if split == 0 {
        return None;
    }
    let count: i64 = value[..split].parse().ok()?;
    let unit = match &value[split..] {
        "s" | "sec" | "secs" | "second" | "seconds" | "秒" => 1,
        "min" | "mins" | "minute" | "minutes" | "分" => 60,
        "h" | "hour" | "hours" | "時間" => 3_600,
        "d" | "day" | "days" | "日" | "日間" => 86_400,
        "w" | "week" | "weeks" | "週間" => 7 * 86_400,
        "month" | "months" | "か月" | "ヶ月" => 30 * 86_400,
        "y" | "year" | "years" | "年" | "年間" => 365 * 86_400,
        _ => return None,
    };
    count.checked_mul(unit)
}

/// 現地時刻の暦の値。粒度（年・月・日・時・分・秒）の期間にする。
fn parse_civil(value: &str) -> Option<DateVal> {
    let mut text: String = value
        .replace(['/', '.'], "-")
        .replace(['年', '月'], "-")
        .replace('日', "");
    text = text.trim_end_matches('-').to_owned();
    let (date, time) = match text.split_once(['t', 'T']) {
        Some((d, t)) => (d.to_owned(), Some(t.to_owned())),
        None => (text, None),
    };
    let numbers: Vec<&str> = date.split('-').collect();
    if numbers
        .iter()
        .any(|n| n.is_empty() || !n.bytes().all(|b| b.is_ascii_digit()))
    {
        return None;
    }
    let num = |s: &str| s.parse::<i64>().ok();
    // （年, 月, 日）。省いたところは None
    let (y, m, d) = match numbers.as_slice() {
        [one] if one.len() == 4 => (num(one)?, None, None),
        [one] if one.len() == 8 => (
            num(&one[..4])?,
            Some(num(&one[4..6])?),
            Some(num(&one[6..])?),
        ),
        [y, m] if y.len() == 4 => (num(y)?, Some(num(m)?), None),
        [m, y] if y.len() == 4 => (num(y)?, Some(num(m)?), None),
        [y, m, d] if y.len() == 4 => (num(y)?, Some(num(m)?), Some(num(d)?)),
        [m, d, y] if y.len() == 4 => (num(y)?, Some(num(m)?), Some(num(d)?)),
        _ => return None,
    };
    if !(1601..=9999).contains(&y) {
        return None;
    }
    if m.is_some_and(|m| !(1..=12).contains(&m)) {
        return None;
    }
    if let (Some(m), Some(d)) = (m, d)
        && !(1..=days_in_month(y, m)).contains(&d)
    {
        return None;
    }
    let (m0, d0) = (m.unwrap_or(1), d.unwrap_or(1));
    let day = days_from_civil(y, m0, d0);
    let (start, end) = match (m, d, &time) {
        (None, _, _) => (
            days_from_civil(y, 1, 1) * 86_400,
            days_from_civil(y + 1, 1, 1) * 86_400 - 1,
        ),
        (Some(_), None, _) => (day * 86_400, (day + days_in_month(y, m0)) * 86_400 - 1),
        (Some(_), Some(_), None) => (day * 86_400, day * 86_400 + 86_399),
        (Some(_), Some(_), Some(time)) => {
            let parts: Vec<i64> = time
                .split(':')
                .map(|p| p.parse::<i64>().ok())
                .collect::<Option<_>>()?;
            let (h, mi, s) = (
                *parts.first()?,
                parts.get(1).copied(),
                parts.get(2).copied(),
            );
            if h > 23 || mi.is_some_and(|v| v > 59) || s.is_some_and(|v| v > 59) || parts.len() > 3
            {
                return None;
            }
            let base = day * 86_400 + h * 3_600 + mi.unwrap_or(0) * 60 + s.unwrap_or(0);
            let width = match (mi, s) {
                (None, _) => 3_599,
                (Some(_), None) => 59,
                _ => 0,
            };
            (base, base + width)
        }
    };
    Some(DateVal::Local { lo: start, hi: end })
}

// ---------- 属性 ----------

/// `attrib:` の値。`RH`（文字の組）か `0x200`・十進の値。
pub fn parse_attributes(value: &str) -> Option<u32> {
    let value = value.trim();
    if let Some(hex) = value
        .strip_prefix("0x")
        .or_else(|| value.strip_prefix("0X"))
    {
        return u32::from_str_radix(hex, 16).ok().filter(|v| *v != 0);
    }
    if value.bytes().all(|b| b.is_ascii_digit()) && !value.is_empty() {
        return value.parse().ok().filter(|v| *v != 0);
    }
    let mut mask = 0u32;
    for c in value.chars() {
        mask |= match c.to_ascii_uppercase() {
            'R' => 0x1,
            'H' => 0x2,
            'S' => 0x4,
            'D' => FILE_ATTRIBUTE_DIRECTORY,
            'A' => 0x20,
            'N' => 0x80,
            'T' => 0x100,
            'L' => 0x400,
            'C' => 0x800,
            'O' => 0x1000,
            'I' => 0x2000,
            'E' => 0x4000,
            _ => return None,
        };
    }
    (mask != 0).then_some(mask)
}

#[cfg(test)]
mod tests {
    use super::*;

    const MB: i64 = 1024 * 1024;

    #[test]
    fn sizes_compare_exactly_and_by_unit_width() {
        let over = parse_size(">10mb").unwrap();
        assert!(over.contains(10 * MB + 1));
        assert!(!over.contains(10 * MB));
        let range = parse_size("1kb..1mb").unwrap();
        assert!(range.contains(1024) && range.contains(MB) && !range.contains(MB + 1));
        // 単位つきの整数は単位の幅で一致させる
        let eq = parse_size("1kb").unwrap();
        assert!(eq.contains(1024) && eq.contains(2047) && !eq.contains(2048));
        assert!(parse_size("1500").unwrap().contains(1500));
        assert!(parse_size("<1.5mb").unwrap().contains(MB));
        assert!(parse_size("!=0").unwrap().contains(5));
        assert!(parse_size("empty").unwrap().contains(0));
        assert!(parse_size("huge").unwrap().contains(20 * MB));
        assert!(parse_size(">=large").unwrap().contains(5 * MB));
        assert!(parse_size("abc").is_none() && parse_size(">").is_none());
    }

    fn day(y: i64, m: i64, d: i64) -> i64 {
        days_from_civil(y, m, d) * 86_400
    }

    #[test]
    fn dates_resolve_with_granularity_and_time_zone() {
        let tz = 9 * 3600;
        // 2026-10-15 09:00 JST = 00:00 UTC
        let now = day(2026, 10, 15);
        let today = parse_date("today").unwrap().resolve(now, tz);
        assert!(today.contains(day(2026, 10, 14) + 15 * 3600)); // 10-15 00:00 JST
        assert!(today.contains(day(2026, 10, 15) + 14 * 3600 + 59 * 60));
        assert!(!today.contains(day(2026, 10, 14) + 14 * 3600));
        assert!(!today.contains(day(2026, 10, 15) + 15 * 3600));
        let year = parse_date("2022").unwrap().resolve(now, tz);
        assert!(year.contains(day(2022, 6, 1)) && !year.contains(day(2023, 1, 1)));
        let after = parse_date(">2022").unwrap().resolve(now, 0);
        assert!(after.contains(day(2023, 1, 1)) && !after.contains(day(2022, 12, 31)));
        let before = parse_date("<2022-05").unwrap().resolve(now, 0);
        assert!(before.contains(day(2022, 4, 30)) && !before.contains(day(2022, 5, 1)));
        let range = parse_date("2025-07-01..2026-06-30")
            .unwrap()
            .resolve(now, 0);
        assert!(range.contains(day(2026, 6, 30) + 86_399) && !range.contains(day(2026, 7, 1)));
        let recent = parse_date("7days").unwrap().resolve(now, 0);
        assert!(recent.contains(now - 6 * 86_400) && !recent.contains(now - 8 * 86_400));
        let older = parse_date("<30days").unwrap().resolve(now, 0);
        assert!(older.contains(now - 31 * 86_400) && !older.contains(now - 29 * 86_400));
        // 2026-10-15 は木曜。週は日曜（10-11）から
        let week = parse_date("thisweek").unwrap().resolve(now, 0);
        assert!(week.contains(day(2026, 10, 11)) && !week.contains(day(2026, 10, 10)));
        let last_month = parse_date("lastmonth").unwrap().resolve(now, 0);
        assert!(last_month.contains(day(2026, 9, 1)) && !last_month.contains(day(2026, 10, 1)));
        assert!(parse_date("昨日").is_some() && parse_date("今月").is_some());
        let jp = parse_date("2024年5月").unwrap().resolve(now, 0);
        assert!(jp.contains(day(2024, 5, 31)) && !jp.contains(day(2024, 6, 1)));
        let hour = parse_date("2024-05-03T14").unwrap().resolve(now, 0);
        assert!(
            hour.contains(day(2024, 5, 3) + 14 * 3600 + 3599)
                && !hour.contains(day(2024, 5, 3) + 15 * 3600)
        );
        assert_eq!(parse_date("12/2024"), parse_date("2024-12"));
        assert!(parse_date("2024-02-30").is_none());
        assert!(parse_date("hello").is_none() && parse_date(">").is_none());
    }

    #[test]
    fn civil_conversions_round_trip() {
        for days in [-1000, 0, 1, 59, 60, 365, 11_000, 20_000, 40_000] {
            let (y, m, d) = civil_from_days(days);
            assert_eq!(days_from_civil(y, m, d), days);
        }
        assert_eq!(days_from_civil(1970, 1, 1), 0);
        assert_eq!(days_from_civil(2000, 3, 1), 11_017);
    }

    fn wild(pattern: &str, text: &str) -> bool {
        let p = StrPred::new(StrOp::Wild, Target::Name, false, pattern);
        let t: Vec<char> = {
            let mut s = String::new();
            normalize_into(text, &mut s);
            s.chars().collect()
        };
        wild_match(&p.wild, &t)
    }

    #[test]
    fn wildcards_match_the_whole_name() {
        assert!(wild("*.xlsx", "生産計画.XLSX"));
        assert!(!wild("*.xlsx", "生産計画.xlsx.bak"));
        assert!(wild("foo*", "foobar") && !wild("foo*", "xfoo"));
        assert!(wild("*foo*", "a-foo-b"));
        assert!(wild("a?c", "abc") && !wild("a?c", "ac") && !wild("a?c", "abbc"));
        assert!(wild("a*b*c", "aXXbYYc") && !wild("a*b*c", "aXXbYY"));
        assert!(wild("**", "") && wild("*", "") && !wild("?", ""));
    }

    #[test]
    fn wildcards_do_not_cross_separators_unless_doubled() {
        let single = compile_wild(r"c:\*\x.txt");
        let double = compile_wild(r"c:\**\x.txt");
        let path: Vec<char> = r"c:\a\b\x.txt".chars().collect();
        assert!(!wild_match(&single, &path));
        assert!(wild_match(&double, &path));
    }

    #[test]
    fn attributes_parse_letters_and_numbers() {
        assert_eq!(parse_attributes("RH"), Some(0x3));
        assert_eq!(parse_attributes("0x200"), Some(0x200));
        assert_eq!(parse_attributes("32"), Some(32));
        assert_eq!(parse_attributes("Z"), None);
        assert_eq!(parse_attributes(""), None);
    }

    fn subject_of<'a>(
        name: &'a str,
        path: &'a dyn Fn(&mut String),
        meta: &'a dyn Fn(&str) -> Option<Meta>,
    ) -> Subject<'a> {
        Subject::new(ItemKind::File, name, path, meta)
    }

    #[test]
    fn metadata_is_read_only_when_a_predicate_needs_it() {
        use std::cell::Cell;
        let calls = Cell::new(0);
        let path = |buf: &mut String| buf.push_str(r"C:\work\a.txt");
        let meta = |_: &str| {
            calls.set(calls.get() + 1);
            Some(Meta {
                size: 20 * MB,
                modified: 0,
                created: 0,
                accessed: 0,
                attrs: 0x20,
                is_dir: false,
            })
        };
        let text = Expr::Pred(Pred::Str(StrPred::new(
            StrOp::Contains,
            Target::Name,
            false,
            "zzz",
        )));
        let size = Expr::Pred(Pred::Size(parse_size(">10mb").unwrap()));
        let mut both = Expr::And(vec![size.clone(), text]);
        both.order_by_cost();
        assert!(!both.eval(&mut subject_of("a.txt", &path, &meta)));
        assert_eq!(calls.get(), 0, "名前が外れた項目はファイルを読まない");
        assert!(size.eval(&mut subject_of("a.txt", &path, &meta)));
        assert_eq!(calls.get(), 1);
        assert!(size.needs_meta());
    }

    #[test]
    fn unknown_timestamps_before_1980_never_match_date_predicates() {
        let path = |buf: &mut String| buf.push_str(r"C:\work\epoch.txt");
        let spec = parse_date("<2025").unwrap();
        let mut expr = Expr::Pred(Pred::Date {
            field: DateField::Modified,
            spec,
            cond: None,
        });
        expr.resolve(1_735_689_600, 0);

        for bogus in [-11_644_473_600_i64, 0, 315_532_800, FIRST_KNOWN_TIME - 1] {
            let meta = |_: &str| {
                Some(Meta {
                    size: 10,
                    modified: bogus,
                    created: bogus,
                    accessed: bogus,
                    attrs: 0x20,
                    is_dir: false,
                })
            };
            assert!(
                !expr.eval(&mut subject_of("epoch.txt", &path, &meta)),
                "bogus timestamp {bogus} must be treated as unknown"
            );
        }

        let valid_meta = |_: &str| {
            Some(Meta {
                size: 10,
                modified: FIRST_KNOWN_TIME,
                created: FIRST_KNOWN_TIME,
                accessed: FIRST_KNOWN_TIME,
                attrs: 0x20,
                is_dir: false,
            })
        };
        assert!(expr.eval(&mut subject_of("epoch.txt", &path, &valid_meta)));
    }
}
