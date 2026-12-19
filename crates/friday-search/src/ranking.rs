//! スコアリングとランキング。ADR-0011 の加算モデルを実装する。
//!
//! ```text
//! total   = quality + usage
//! quality = cell(役割, 一致段階) + shape     shape ∈ [0, 99]
//! usage   = 学習ランキングの加点              usage ∈ [0, 2_999]
//! ```
//!
//! `usage` が上限を持つことが設計の要。セル表の隙間は「学習した選択回数」で測れ、
//! `name · exact`（防火壁 6_500）はどれだけ学習しても他の一致に抜かれない。
//! 現在時刻は引数で受け取り、I/O を持たない。

use rayon::prelude::*;
use serde::Serialize;

use crate::index::{Index, Item, ItemKind, Usage};
use crate::learning::LearningParams;
use crate::query;
use crate::relevance::{self, Looseness, MAX_USAGE, PackedAlias, Query, Role, Tier};
use crate::syntax::{self, Expr, Subject, SubjectScratch};

/// ランキングのパラメータ。設定から注入する。
#[derive(Debug, Clone, Copy, Default)]
pub struct RankingParams {
    /// クエリありのときの学習（クエリ単位）
    pub learning: LearningParams,
    /// 空クエリのときの項目単位の実績
    pub recent: RecentParams,
}

/// 空クエリで使う、項目単位の実績の重み。
/// クエリが無いときは学習表が何も返さない（どのクエリにも属さない）ので、こちらで並べる。
#[derive(Debug, Clone, Copy)]
pub struct RecentParams {
    /// 最終使用からの経過日数がこの値で recency 項が e 分の 1 になる
    pub recency_days: f64,
    /// 頻度が占める上限
    pub frequency_ceiling: f64,
    /// 直近性が占める上限
    pub recency_ceiling: f64,
    /// お気に入りに与える加点。`usage` の予算の中に収め、防火壁を越えさせない
    pub pin_usage: f64,
}

impl Default for RecentParams {
    fn default() -> Self {
        Self {
            recency_days: 14.0,
            frequency_ceiling: 2_000.0,
            recency_ceiling: 700.0,
            pin_usage: 1_500.0,
        }
    }
}

/// 検索結果 1 件。C# へ JSON で返す。
#[derive(Debug, Clone, Serialize)]
pub struct Hit {
    pub id: String,
    pub kind: ItemKind,
    pub name: String,
    pub path: String,
    pub score: f64,
    /// お気に入り（UI のセクション分けに使う）
    pub pinned: bool,
}

/// 項目単位の実績による加点。**必ず `MAX_USAGE` 以下**に収める。
/// これが崩れると防火壁（ADR-0011 の P1）が崩れる。
///
/// 空クエリの並びと、クエリありのときのお気に入り加点に使う。
pub fn usage_score(usage: &Usage, now_unix: i64, params: &RecentParams) -> i32 {
    let mut total = 0.0;

    if usage.uses > 0 {
        total += params.frequency_ceiling * (1.0 - (usage.uses as f64 + 1.0).powf(-0.30));
    }
    if let Some(last) = usage.last_used_unix() {
        let days = now_unix.saturating_sub(last).max(0) as f64 / 86_400.0;
        total += params.recency_ceiling * (-days / params.recency_days).exp();
    }
    if usage.pinned {
        total += params.pin_usage;
    }

    (total.round() as i32).clamp(0, MAX_USAGE)
}

/// お気に入りの加点だけ。クエリがあるときは順序を学習が決めるので、
/// 項目単位の頻度・直近性は足さない（同じ実績を 2 回数えないため）。
fn pin_score(usage: &Usage, params: &RecentParams) -> i32 {
    if usage.pinned {
        (params.pin_usage.round() as i32).clamp(0, MAX_USAGE)
    } else {
        0
    }
}

/// 前処理済みクエリ。クエリごとに 1 回だけ作る。
pub struct PreparedQuery {
    pub query: Query,
    /// `\` または `/` を含むクエリはパスに対してマッチする
    pub match_path: bool,
    /// パスと照合する形。`/` を `\` に揃える（`icons/vscode` でも `icons\vscode` と同じに当てる）
    path_query: Query,
    /// 区切り文字を含まない 2 語以上のクエリの各語。語ごとにパスへ当てる（`icons vscode`）
    words: Vec<Query>,
}

impl PreparedQuery {
    pub fn new(query: &str) -> Self {
        let match_path = query.contains(['\\', '/']);
        let words: Vec<Query> = if match_path {
            Vec::new()
        } else {
            query
                .split_whitespace()
                .map(Query::new)
                .filter(|q| !q.is_empty())
                .collect()
        };
        Self {
            query: Query::new(query),
            match_path,
            path_query: Query::new(&query.replace('/', "\\")),
            words: if words.len() >= 2 { words } else { Vec::new() },
        }
    }

    /// 語ごとにパスへ当てるクエリか。
    pub fn has_path_words(&self) -> bool {
        !self.words.is_empty()
    }
}

/// パスの区切り文字を `\` に揃え、ASCII の大文字を小文字にした 1 バイト。
fn fold_path_byte(b: u8) -> u8 {
    if b == b'/' {
        b'\\'
    } else {
        b.to_ascii_lowercase()
    }
}

/// ASCII 同士で、区切り文字と大文字小文字を無視して `needle` が含まれるか。
/// `relevance::ascii_icontains` と同じく、連続した一致だけを認める照合の取りこぼしの無い足切り。
fn ascii_path_contains(hay: &[u8], needle: &[u8]) -> bool {
    // ほとんどのパスは `/` を含まない。そのときは区切りを揃える必要が無い
    // （クエリの `/` は `path_query` を作るときに `\` へ揃えてある）
    if !hay.contains(&b'/') {
        return relevance::ascii_icontains(hay, needle);
    }
    if needle.is_empty() {
        return true;
    }
    if hay.len() < needle.len() {
        return false;
    }
    hay.windows(needle.len()).any(|window| {
        window
            .iter()
            .zip(needle)
            .all(|(&h, &n)| fold_path_byte(h) == fold_path_byte(n))
    })
}

/// パスを `buf` へ畳み、区切り文字を `\` に揃える。
fn fold_path_into(path: &str, buf: &mut String) {
    relevance::normalize_into(path, buf);
    if buf.contains('/') {
        *buf = buf.replace('/', "\\");
    }
}

/// パスに対する基礎関連度。マッチしなければ None。
///
/// **パスは畳んだ形を持たない。** 全件ぶん複製すると 20 万件で 24 MB になるうえ、
/// 区切り文字を含むクエリでしか読まない。代わりに、当たらない項目をバイト単位で足切りし、
/// 残ったものだけ `buf` へ畳む（`buf` はスレッドごとに使い回す）。
///
/// パスは部分列一致を許さない（許すとあらゆるクエリがあらゆるパスに当たる）。
/// `/` と `\` は同じ区切りとして扱う。
pub fn path_quality(prepared: &PreparedQuery, path: &str, buf: &mut String) -> Option<i32> {
    #[cfg(feature = "profile")]
    let _span = crate::profile::Span::new(7);
    let query = &prepared.path_query;
    // 連続した一致しか認めないので、包含判定は取りこぼしの無い足切りになる
    if query.is_ascii()
        && path.is_ascii()
        && !ascii_path_contains(path.as_bytes(), query.text().as_bytes())
    {
        return None;
    }
    fold_path_into(path, buf);
    let m = relevance::match_literal(query, buf)?;
    relevance::cell(relevance::Role::Technical, m.tier).map(|base| base + relevance::shape(&m))
}

/// 空白で区切った語をパスへ当てた基礎関連度（`icons vscode` で `…\icons\vscode.ico`）。
/// 少なくとも 1 語が名前に当たり、すべての語がパスのどこかに連続して現れたときだけ当てる。
/// 点数は名前に当たった語のうち最も強いものの `technical` のセル。フォルダの語は絞り込みにだけ使う。
///
/// 名前は投入時に畳んだエイリアス（`name` の役割）で見る。当たらない項目はパスを組み立てずに落とす。
/// フォルダの語はほぼ全件のパスに当たる（`program files`）ので、パスから見ても足切りにならない。
pub fn path_words_quality(
    prepared: &PreparedQuery,
    aliases: &[PackedAlias],
    texts: &str,
    kind: ItemKind,
    path: impl FnOnce(&mut String),
    path_buf: &mut String,
    buf: &mut String,
) -> Option<i32> {
    #[cfg(feature = "profile")]
    let _span = crate::profile::Span::new(7);
    let by_name = path_word_name_quality(prepared, aliases, texts)?;
    path_words_from_name(prepared, by_name, kind, path, path_buf, buf)
}

fn path_word_name_quality(
    prepared: &PreparedQuery,
    aliases: &[PackedAlias],
    texts: &str,
) -> Option<i32> {
    aliases
        .iter()
        // 頭文字（完全一致だけを受け入れる）は名前の文字列ではない
        .filter(|a| a.role() == Role::Name && a.looseness() != Looseness::Exact)
        .flat_map(|a| {
            let text = a.text(texts);
            prepared
                .words
                .iter()
                // 連続した一致だけを認めるので、含まれない語は照合しない（部分列の走査を避ける）
                .filter(move |w| text.contains(w.text()))
                .filter_map(move |w| relevance::match_normalized(w, text))
        })
        .filter(|m| m.tier.is_literal())
        .filter_map(|m| {
            relevance::cell(Role::Technical, m.tier).map(|base| base + relevance::shape(&m))
        })
        .max()
}

fn path_words_from_name(
    prepared: &PreparedQuery,
    by_name: i32,
    kind: ItemKind,
    path: impl FnOnce(&mut String),
    path_buf: &mut String,
    buf: &mut String,
) -> Option<i32> {
    if !matches!(kind, ItemKind::File | ItemKind::Folder) {
        return None;
    }
    // パスは持たない形なので、ここで組み立てる（名前に語が当たった項目だけが来る）
    crate::measure!(6, path(path_buf));
    let path = path_buf.as_str();
    if path.is_ascii() {
        for word in prepared.words.iter().filter(|w| w.is_ascii()) {
            if !relevance::ascii_icontains(path.as_bytes(), word.text().as_bytes()) {
                return None;
            }
        }
        // ASCII 同士の包含判定は畳んでから調べた結果と一致する（語は区切り文字を含まない）
        if prepared.words.iter().all(Query::is_ascii) {
            return Some(by_name);
        }
    }
    fold_path_into(path, buf);
    prepared
        .words
        .iter()
        .all(|w| buf.contains(w.text()))
        .then_some(by_name)
}

/// 作業者が直前に使った親だけを保持する。全件の完全なパスは複製しない。
#[derive(Default)]
struct ParentPath {
    key: Option<(u16, u32)>,
    path: String,
    possible: bool,
    literal: Option<relevance::Match>,
}
impl ParentPath {
    fn update_match(
        &mut self,
        prepared: &PreparedQuery,
        index: &Index,
        key: (u16, u32),
        buf: &mut String,
    ) {
        #[cfg(feature = "profile")]
        let _span = crate::profile::Span::new(7);
        if self.key != Some(key) {
            crate::measure!(6, index.parent_path_into(key, &mut self.path));
            self.key = Some(key);
            self.possible = true;
            let ascii = prepared.path_query.is_ascii() && self.path.is_ascii();
            if ascii && let Some(at) = prepared.path_query.text().rfind('\\') {
                self.possible = ascii_path_contains(
                    self.path.as_bytes(),
                    &prepared.path_query.text().as_bytes()[..=at],
                );
            }
            self.literal = if ascii && self.possible {
                fold_path_into(&self.path, buf);
                relevance::match_literal(&prepared.path_query, buf)
                    .filter(|m| m.tier != relevance::Tier::Exact)
            } else {
                None
            };
        }
    }

    fn quality(
        &mut self,
        prepared: &PreparedQuery,
        index: &Index,
        pos: usize,
        path: &mut String,
        buf: &mut String,
    ) -> Option<i32> {
        if let Some(key) = index.parent_key(pos) {
            self.update_match(prepared, index, key, buf);
            let leaf = index.file_name_at(pos);
            // 非 ASCII の葉は正規化で区切りになる文字を含みうるため、従来の照合へ回す。
            if leaf.is_ascii() {
                if !self.possible {
                    return None;
                }
                // Appending an ASCII leaf preserves an existing literal match in the parent.
                if let Some(mut m) = self.literal {
                    m.candidate_len += leaf.len();
                    return relevance::cell(Role::Technical, m.tier)
                        .map(|base| base + relevance::shape(&m));
                }
            }
        }
        crate::measure!(6, self.path_into(index, pos, path));
        path_quality(prepared, path, buf)
    }
    fn path_into(&mut self, index: &Index, pos: usize, out: &mut String) {
        let Some(key) = index.parent_key(pos) else {
            index.path_into(pos, out);
            return;
        };
        if self.key != Some(key) {
            index.parent_path_into(key, &mut self.path);
            self.key = Some(key);
        }
        out.clear();
        out.push_str(&self.path);
        out.push_str(index.file_name_at(pos));
    }
}

/// ランチャー項目（アプリ・Command・Quicklink・スニペット）に与える種別の加点（ADR-0197）。
///
/// ローマ字の前方一致（`translation · prefix` = 2_200、shape 最小 40）が、ファイル・フォルダの
/// 名前前方一致（`name · prefix` = 3_000、shape 最大 99）より初回から上に来る最小の丸い値。
/// `usage` の予算（`0..=MAX_USAGE`）の中で頭打ちにするため、P1 防火壁（完全一致 6_500）は絶対に越えない。
pub const LAUNCHER_KIND_BOOST: i32 = 900;

/// 種別による基礎の加点。ファイル・フォルダは 0、ランチャーの操作対象は [`LAUNCHER_KIND_BOOST`]。
pub fn kind_boost(kind: ItemKind) -> i32 {
    match kind {
        ItemKind::Application | ItemKind::Quicklink | ItemKind::Command | ItemKind::Snippet => {
            LAUNCHER_KIND_BOOST
        }
        ItemKind::Folder | ItemKind::File => 0,
    }
}

/// 基礎関連度に学習・お気に入り・種別加点を足して、1 件のスコアにする。
fn total(quality: i32, kind: ItemKind, usage: &Usage, learned: i32, params: &RankingParams) -> i32 {
    // 学習・お気に入り・種別加点はすべて `usage` の予算に収め、上限で頭打ちにする（P1 防火壁を守る）
    crate::measure!(
        5,
        quality
            + (learned + pin_score(usage, &params.recent) + kind_boost(kind)).clamp(0, MAX_USAGE)
    )
}

/// スレッドごとの上位候補。`keep` 件より十分に多く溜まったら、上位 `keep` 件まで刈る。
///
/// 並びの第 1 キーはスコアの降順なので、`keep` 番目のスコアより**低い**候補は上位に入れない
/// （同点は名前と登録順で決まるので残す）。最終の順位は呼び出し側が全体で決め直す。
struct TopCandidates {
    keep: usize,
    items: Vec<(usize, i32)>,
    /// これより低いスコアは捨てる（まだ `keep` 件に満たなければ最小値）
    cutoff: i32,
}

impl TopCandidates {
    fn new(keep: usize) -> Self {
        Self {
            keep,
            items: Vec::new(),
            cutoff: i32::MIN,
        }
    }

    fn push(
        &mut self,
        item: (usize, i32),
        order: &impl Fn(&(usize, i32), &(usize, i32)) -> std::cmp::Ordering,
    ) {
        if item.1 < self.cutoff {
            return;
        }
        self.items.push(item);
        if self.items.len() >= self.keep.saturating_mul(4).max(256) {
            self.items.select_nth_unstable_by(self.keep - 1, order);
            self.items.truncate(self.keep);
            // 刈ったあとの最下位が、この先の足切りになる
            self.cutoff = self
                .items
                .iter()
                .map(|&(_, score)| score)
                .min()
                .unwrap_or(i32::MIN);
        }
    }
}

/// 並列検索へ切り替える件数しきい値。これ未満（ランチャー項目や小規模フォルダ等）は
/// 単一スレッドで走査し、Rayon スレッドプールの起床による消費電力・遅延を避ける。
const PARALLEL_THRESHOLD: usize = 8_192;

/// `shared_quality` / `shared_words` の未一致センチネル（`Option<i32>` の 8B ではなく 4B に圧縮）。
const NO_QUALITY: i32 = i32::MIN;

/// クエリに対する上位 `limit` 件を返す。空クエリは学習実績とお気に入りだけで並べる。
///
/// 全件のスコアを並列に計算し、(index, score) だけをソートしてから上位 `limit` 件の
/// 文字列を複製する（大規模インデックスでのアロケーションを抑えるため）。
///
/// 並びは「スコア降順 → 表示名 → 登録順」の全順序。同点で並びが揺れない。
pub fn search(
    index: &Index,
    query: &str,
    now_unix: i64,
    limit: usize,
    params: &RankingParams,
) -> Vec<Hit> {
    search_cancellable(index, query, now_unix, limit, params, &|| false).unwrap_or_default()
}

enum ExtCandidates<'a> {
    Single(&'a [u32]),
    Multi(Vec<u32>),
}

impl ExtCandidates<'_> {
    fn as_slice(&self) -> &[u32] {
        match self {
            Self::Single(s) => s,
            Self::Multi(v) => v.as_slice(),
        }
    }
}

fn extension_candidates<'a>(index: &'a Index, extensions: &[String]) -> Option<ExtCandidates<'a>> {
    if extensions.is_empty() {
        return None;
    }
    let ext_index = index.extension_index();
    if extensions.len() == 1 {
        return Some(ExtCandidates::Single(ext_index.entries_for(&extensions[0])));
    }
    let mut seen: Vec<&str> = Vec::with_capacity(extensions.len());
    let mut slices: Vec<&[u32]> = Vec::with_capacity(extensions.len());
    let mut total = 0usize;
    for ext in extensions {
        if seen.iter().any(|s| s.eq_ignore_ascii_case(ext)) {
            continue;
        }
        seen.push(ext.as_str());
        let slice = ext_index.entries_for(ext);
        if !slice.is_empty() {
            total += slice.len();
            slices.push(slice);
        }
    }
    if slices.is_empty() {
        return Some(ExtCandidates::Single(&[]));
    }
    if slices.len() == 1 {
        return Some(ExtCandidates::Single(slices[0]));
    }
    let mut out = Vec::with_capacity(total);
    for slice in slices {
        out.extend_from_slice(slice);
    }
    Some(ExtCandidates::Multi(out))
}

/// [`search`] に取消を足したもの。`cancelled` が真になったら、実行中の照合やファイルを読む絞り込みの
/// 途中で打ち切って None を返す。パス照合は 4096 件ごと、通常の名前照合は結果を返す前に確認する。
pub fn search_cancellable(
    index: &Index,
    query: &str,
    now_unix: i64,
    limit: usize,
    params: &RankingParams,
    cancelled: &(dyn Fn() -> bool + Sync),
) -> Option<Vec<Hit>> {
    if cancelled() {
        return None;
    }
    if limit == 0 {
        return Some(Vec::new());
    }
    let query = query.trim();
    let usages = index.usages();
    let mut parsed = crate::measure!(0, query::parse(query));
    if let Some(expr) = parsed.expr.as_mut() {
        expr.resolve(now_unix, syntax::local_offset_secs());
    }
    let prepared = crate::measure!(0, PreparedQuery::new(&parsed.text));
    let match_path = parsed.match_path;
    // 演算子の絞り込み（ADR-0132）。式は種別・拡張子と名前の採点が済んだ項目にだけ評価する（`matches_expr`）。
    // 名前の式（除外・OR）でも全件に掛けると、採点で落ちる項目の分まで評価することになる
    let expr_late = parsed.expr.as_ref().is_some_and(Expr::needs_meta);
    let eval_expr = |i: usize, scratch: &mut SubjectScratch| {
        parsed.expr.as_ref().is_none_or(|expr| {
            let path = |buf: &mut String| index.path_into(i, buf);
            expr.eval(&mut Subject::with_scratch(
                index.kind_at(i),
                index.name_at(i),
                &path,
                &syntax::read_meta,
                scratch,
            ))
        })
    };
    let ext_candidates = extension_candidates(index, &parsed.extensions);
    if let Some(cands) = &ext_candidates
        && cands.as_slice().is_empty()
    {
        return Some(Vec::new());
    }
    let matches_filter = |i: usize| {
        (parsed.kinds.is_empty() || parsed.kinds.contains(&index.kind_at(i)))
            && (ext_candidates.is_some()
                || parsed.extensions.is_empty()
                || index
                    .file_name_at(i)
                    .rsplit_once('.')
                    .is_some_and(|(_, actual)| {
                        parsed
                            .extensions
                            .iter()
                            .any(|ext| actual.eq_ignore_ascii_case(ext))
                    }))
    };
    let matches_expr = |i: usize, scratch: &mut SubjectScratch| {
        parsed.expr.is_none() || (!(expr_late && cancelled()) && eval_expr(i, scratch))
    };

    if !parsed.text.is_empty() && prepared.query.is_empty() {
        return Some(Vec::new());
    }

    let order = |a: &(usize, i32), b: &(usize, i32)| {
        b.1.cmp(&a.1)
            .then_with(|| natural_name_order(index.name_at(a.0), index.name_at(b.0)))
            .then_with(|| a.0.cmp(&b.0))
    };

    #[cfg(feature = "profile")]
    let scan_span = crate::profile::Span::new(1);
    let candidate_count = ext_candidates
        .as_ref()
        .map_or(index.len(), |c| c.as_slice().len());
    let use_parallel = candidate_count >= PARALLEL_THRESHOLD;
    let mut scored: Vec<(usize, i32)> = if parsed.text.is_empty() {
        // クエリが無いと学習表は何も返さない。項目単位の実績とお気に入りで並べる
        if parsed.filtered {
            let keep = limit.saturating_mul(2).max(1);
            if let Some(cands) = &ext_candidates {
                let slice = cands.as_slice();
                if !use_parallel {
                    let mut top = TopCandidates::new(keep);
                    let mut scratch = SubjectScratch::default();
                    for (step, &pos) in slice.iter().enumerate() {
                        if step % 4096 == 0 && cancelled() {
                            return None;
                        }
                        let i = pos as usize;
                        if matches_filter(i) && matches_expr(i, &mut scratch) {
                            top.push(
                                (i, usage_score(usages.get(i), now_unix, &params.recent)),
                                &order,
                            );
                        }
                    }
                    top.items
                } else {
                    slice
                        .par_iter()
                        .enumerate()
                        .with_min_len(4096)
                        .try_fold(
                            || (TopCandidates::new(keep), SubjectScratch::default()),
                            |(mut top, mut scratch), (step, &pos)| {
                                if step % 4096 == 0 && cancelled() {
                                    return None;
                                }
                                let i = pos as usize;
                                if matches_filter(i) && matches_expr(i, &mut scratch) {
                                    top.push(
                                        (i, usage_score(usages.get(i), now_unix, &params.recent)),
                                        &order,
                                    );
                                }
                                Some((top, scratch))
                            },
                        )
                        .map(|part| part.map(|(top, _)| top.items))
                        .try_reduce(Vec::new, |mut all, mut part| {
                            all.append(&mut part);
                            if all.len() > keep {
                                all.select_nth_unstable_by(keep - 1, &order);
                                all.truncate(keep);
                            }
                            Some(all)
                        })
                        .unwrap_or_default()
                }
            } else if !use_parallel {
                let mut top = TopCandidates::new(keep);
                let mut scratch = SubjectScratch::default();
                for i in 0..index.len() {
                    if i % 4096 == 0 && cancelled() {
                        return None;
                    }
                    if matches_filter(i) && matches_expr(i, &mut scratch) {
                        top.push(
                            (i, usage_score(usages.get(i), now_unix, &params.recent)),
                            &order,
                        );
                    }
                }
                top.items
            } else {
                (0..index.len())
                    .into_par_iter()
                    .with_min_len(4096)
                    .try_fold(
                        || (TopCandidates::new(keep), SubjectScratch::default()),
                        |(mut top, mut scratch), i| {
                            if i % 4096 == 0 && cancelled() {
                                return None;
                            }
                            if matches_filter(i) && matches_expr(i, &mut scratch) {
                                top.push(
                                    (i, usage_score(usages.get(i), now_unix, &params.recent)),
                                    &order,
                                );
                            }
                            Some((top, scratch))
                        },
                    )
                    .map(|part| part.map(|(top, _)| top.items))
                    .try_reduce(Vec::new, |mut all, mut part| {
                        all.append(&mut part);
                        if all.len() > keep {
                            all.select_nth_unstable_by(keep - 1, &order);
                            all.truncate(keep);
                        }
                        Some(all)
                    })
                    .unwrap_or_default()
            }
        } else {
            // 実績の無い項目の点は 0 なので、実績のある項目だけを見ればよい
            usages
                .iter()
                .filter_map(|(i, usage)| {
                    let s = usage_score(usage, now_unix, &params.recent);
                    (s > 0).then_some((i, s))
                })
                .collect()
        }
    } else {
        // このクエリで学習した加点。位置の昇順なので二分探索で引ける。
        // 高々 1_000 件なので、項目ごとにハッシュを引くより安い
        let learned = index.learned_by_position(&parsed.text, now_unix, &params.learning);
        let texts = index.alias_texts();
        let shared_quality = ((!parsed.filtered
            || (parsed.extensions.is_empty()
                && parsed.kinds.contains(&ItemKind::File)
                && parsed
                    .kinds
                    .iter()
                    .all(|kind| matches!(kind, ItemKind::File | ItemKind::Folder))))
            && !match_path
            && use_parallel)
            .then(|| {
                let groups = index.duplicate_aliases();
                // 種類だけの絞り込みは、重複が少なければ直接照合する。
                if parsed.filtered && groups.shared_count * 4 < index.len() {
                    return None;
                }
                let qualities: Vec<i32> = crate::measure!(
                    4,
                    groups
                        .representatives
                        .par_iter()
                        .with_min_len(1024)
                        .map(|&i| {
                            if i == u32::MAX {
                                NO_QUALITY
                            } else {
                                relevance::quality(
                                    &prepared.query,
                                    index.aliases_of(i as usize),
                                    texts,
                                )
                                .unwrap_or(NO_QUALITY)
                            }
                        })
                        .collect()
                );
                Some((groups, qualities))
            })
            .flatten();
        let shared_words = prepared
            .has_path_words()
            .then(|| {
                shared_quality.as_ref().map(|(groups, _)| {
                    groups
                        .representatives
                        .par_iter()
                        .with_min_len(1024)
                        .map(|&i| {
                            if i == u32::MAX {
                                NO_QUALITY
                            } else {
                                path_word_name_quality(
                                    &prepared,
                                    index.aliases_of(i as usize),
                                    texts,
                                )
                                .unwrap_or(NO_QUALITY)
                            }
                        })
                        .collect::<Vec<i32>>()
                })
            })
            .flatten();
        let quality_at = |i: usize| {
            if let Some((groups, qualities)) = &shared_quality {
                let group = groups.entries[i];
                if group != u32::MAX {
                    let q = qualities[group as usize];
                    return (q != NO_QUALITY).then_some(q);
                }
            }
            relevance::quality(&prepared.query, index.aliases_of(i), texts)
        };
        let lookup = |pos: usize| {
            if learned.is_empty() {
                0
            } else {
                learned
                    .binary_search_by_key(&pos, |&(p, _)| p)
                    .map_or(0, |slot| learned[slot].1)
            }
        };

        if match_path {
            // 全体の選抜と同じ 2*limit 件を残し、パス用のバッファを部分ごとに使い回す。
            let keep = limit.saturating_mul(2).max(1);
            if let Some(cands) = &ext_candidates {
                let slice = cands.as_slice();
                if !use_parallel {
                    let mut top = TopCandidates::new(keep);
                    let mut buf = String::new();
                    let mut path = String::new();
                    let mut parent = ParentPath::default();
                    let mut scratch = SubjectScratch::default();
                    for (step, &pos) in slice.iter().enumerate() {
                        if step % 4096 == 0 && cancelled() {
                            return None;
                        }
                        let i = pos as usize;
                        if (!parsed.filtered || matches_filter(i))
                            && let Some(quality) =
                                parent.quality(&prepared, index, i, &mut path, &mut buf)
                            && quality.saturating_add(MAX_USAGE) >= top.cutoff
                            && matches_expr(i, &mut scratch)
                        {
                            top.push(
                                (
                                    i,
                                    total(
                                        quality,
                                        index.kind_at(i),
                                        usages.get(i),
                                        lookup(i),
                                        params,
                                    ),
                                ),
                                &order,
                            );
                        }
                    }
                    top.items
                } else {
                    slice
                        .par_iter()
                        .enumerate()
                        .with_min_len(4096)
                        .try_fold(
                            || {
                                (
                                    TopCandidates::new(keep),
                                    String::new(),
                                    String::new(),
                                    ParentPath::default(),
                                    SubjectScratch::default(),
                                )
                            },
                            |(mut top, mut buf, mut path, mut parent, mut scratch), (step, &pos)| {
                                if step % 4096 == 0 && cancelled() {
                                    return None;
                                }
                                let i = pos as usize;
                                if (!parsed.filtered || matches_filter(i))
                                    && let Some(quality) =
                                        parent.quality(&prepared, index, i, &mut path, &mut buf)
                                    && quality.saturating_add(MAX_USAGE) >= top.cutoff
                                    && matches_expr(i, &mut scratch)
                                {
                                    top.push(
                                        (
                                            i,
                                            total(
                                                quality,
                                                index.kind_at(i),
                                                usages.get(i),
                                                lookup(i),
                                                params,
                                            ),
                                        ),
                                        &order,
                                    );
                                }
                                Some((top, buf, path, parent, scratch))
                            },
                        )
                        .map(|part| part.map(|(top, ..)| top.items))
                        .try_reduce(Vec::new, |mut all, mut part| {
                            all.append(&mut part);
                            if all.len() > keep {
                                all.select_nth_unstable_by(keep - 1, &order);
                                all.truncate(keep);
                            }
                            Some(all)
                        })
                        .unwrap_or_default()
                }
            } else if !use_parallel {
                let mut top = TopCandidates::new(keep);
                let mut buf = String::new();
                let mut path = String::new();
                let mut parent = ParentPath::default();
                let mut scratch = SubjectScratch::default();
                for i in 0..index.len() {
                    if i % 4096 == 0 && cancelled() {
                        return None;
                    }
                    if (!parsed.filtered || matches_filter(i))
                        && let Some(quality) =
                            parent.quality(&prepared, index, i, &mut path, &mut buf)
                        && quality.saturating_add(MAX_USAGE) >= top.cutoff
                        && matches_expr(i, &mut scratch)
                    {
                        top.push(
                            (
                                i,
                                total(quality, index.kind_at(i), usages.get(i), lookup(i), params),
                            ),
                            &order,
                        );
                    }
                }
                top.items
            } else {
                (0..index.len())
                    .into_par_iter()
                    .with_min_len(4096)
                    .try_fold(
                        || {
                            (
                                TopCandidates::new(keep),
                                String::new(),
                                String::new(),
                                ParentPath::default(),
                                SubjectScratch::default(),
                            )
                        },
                        |(mut top, mut buf, mut path, mut parent, mut scratch), i| {
                            if i % 4096 == 0 && cancelled() {
                                return None;
                            }
                            if (!parsed.filtered || matches_filter(i))
                                && let Some(quality) =
                                    parent.quality(&prepared, index, i, &mut path, &mut buf)
                                && quality.saturating_add(MAX_USAGE) >= top.cutoff
                                && matches_expr(i, &mut scratch)
                            {
                                top.push(
                                    (
                                        i,
                                        total(
                                            quality,
                                            index.kind_at(i),
                                            usages.get(i),
                                            lookup(i),
                                            params,
                                        ),
                                    ),
                                    &order,
                                );
                            }
                            Some((top, buf, path, parent, scratch))
                        },
                    )
                    .map(|part| part.map(|(top, ..)| top.items))
                    .try_reduce(Vec::new, |mut all, mut part| {
                        all.append(&mut part);
                        if all.len() > keep {
                            all.select_nth_unstable_by(keep - 1, &order);
                            all.truncate(keep);
                        }
                        Some(all)
                    })
                    .unwrap_or_default()
            }
        } else if prepared.has_path_words() {
            // 2 語以上のクエリ。エイリアスに加えて、語ごとにパスへ当てる（一部のパスで引く）。
            // パスは名前に語が当たった項目だけが組み立てる。TopCandidates で上位のみ保持しメモリと CPU を抑える。
            let keep = limit.saturating_mul(2).max(1);
            let score_word_item = |i: usize,
                                   buf: &mut String,
                                   path: &mut String,
                                   parent: &mut ParentPath,
                                   scratch: &mut SubjectScratch,
                                   cutoff: i32| {
                if parsed.filtered && !matches_filter(i) {
                    return None;
                }
                let by_alias = quality_at(i);
                let group = shared_quality
                    .as_ref()
                    .map_or(u32::MAX, |(groups, _)| groups.entries[i]);
                let by_path = if let Some(words) = &shared_words
                    && group != u32::MAX
                {
                    let q = words[group as usize];
                    if q != NO_QUALITY {
                        path_words_from_name(
                            &prepared,
                            q,
                            index.kind_at(i),
                            |b| parent.path_into(index, i, b),
                            path,
                            buf,
                        )
                    } else {
                        None
                    }
                } else {
                    path_words_quality(
                        &prepared,
                        index.aliases_of(i),
                        texts,
                        index.kind_at(i),
                        |b| parent.path_into(index, i, b),
                        path,
                        buf,
                    )
                };
                let quality = by_alias.max(by_path)?;
                if quality.saturating_add(MAX_USAGE) < cutoff || !matches_expr(i, scratch) {
                    return None;
                }
                Some((
                    i,
                    total(quality, index.kind_at(i), usages.get(i), lookup(i), params),
                ))
            };
            if let Some(cands) = &ext_candidates {
                let slice = cands.as_slice();
                if !use_parallel {
                    let mut top = TopCandidates::new(keep);
                    let mut buf = String::new();
                    let mut path = String::new();
                    let mut parent = ParentPath::default();
                    let mut scratch = SubjectScratch::default();
                    for (step, &pos) in slice.iter().enumerate() {
                        if step % 4096 == 0 && cancelled() {
                            return None;
                        }
                        if let Some(hit) = score_word_item(
                            pos as usize,
                            &mut buf,
                            &mut path,
                            &mut parent,
                            &mut scratch,
                            top.cutoff,
                        ) {
                            top.push(hit, &order);
                        }
                    }
                    top.items
                } else {
                    slice
                        .par_iter()
                        .enumerate()
                        .with_min_len(4096)
                        .try_fold(
                            || {
                                (
                                    TopCandidates::new(keep),
                                    String::new(),
                                    String::new(),
                                    ParentPath::default(),
                                    SubjectScratch::default(),
                                )
                            },
                            |(mut top, mut buf, mut path, mut parent, mut scratch), (step, &pos)| {
                                if step % 4096 == 0 && cancelled() {
                                    return None;
                                }
                                if let Some(hit) = score_word_item(
                                    pos as usize,
                                    &mut buf,
                                    &mut path,
                                    &mut parent,
                                    &mut scratch,
                                    top.cutoff,
                                ) {
                                    top.push(hit, &order);
                                }
                                Some((top, buf, path, parent, scratch))
                            },
                        )
                        .map(|part| part.map(|(top, ..)| top.items))
                        .try_reduce(Vec::new, |mut all, mut part| {
                            all.append(&mut part);
                            if all.len() > keep {
                                all.select_nth_unstable_by(keep - 1, &order);
                                all.truncate(keep);
                            }
                            Some(all)
                        })
                        .unwrap_or_default()
                }
            } else if !use_parallel {
                let mut top = TopCandidates::new(keep);
                let mut buf = String::new();
                let mut path = String::new();
                let mut parent = ParentPath::default();
                let mut scratch = SubjectScratch::default();
                for i in 0..index.len() {
                    if i % 4096 == 0 && cancelled() {
                        return None;
                    }
                    if let Some(hit) = score_word_item(
                        i,
                        &mut buf,
                        &mut path,
                        &mut parent,
                        &mut scratch,
                        top.cutoff,
                    ) {
                        top.push(hit, &order);
                    }
                }
                top.items
            } else {
                (0..index.len())
                    .into_par_iter()
                    .with_min_len(4096)
                    .try_fold(
                        || {
                            (
                                TopCandidates::new(keep),
                                String::new(),
                                String::new(),
                                ParentPath::default(),
                                SubjectScratch::default(),
                            )
                        },
                        |(mut top, mut buf, mut path, mut parent, mut scratch), i| {
                            if i % 4096 == 0 && cancelled() {
                                return None;
                            }
                            if let Some(hit) = score_word_item(
                                i,
                                &mut buf,
                                &mut path,
                                &mut parent,
                                &mut scratch,
                                top.cutoff,
                            ) {
                                top.push(hit, &order);
                            }
                            Some((top, buf, path, parent, scratch))
                        },
                    )
                    .map(|part| part.map(|(top, ..)| top.items))
                    .try_reduce(Vec::new, |mut all, mut part| {
                        all.append(&mut part);
                        if all.len() > keep {
                            all.select_nth_unstable_by(keep - 1, &order);
                            all.truncate(keep);
                        }
                        Some(all)
                    })
                    .unwrap_or_default()
            }
        } else if parsed.filtered {
            // 各部分で全体の 2*limit 件を残せば、従来の全体選抜で残る候補を捨てない。
            // 重なる登録範囲で同じ ID が返る場合も、最後の重複排除まで候補を保つ。
            let keep = limit.saturating_mul(2).max(1);
            if let Some(cands) = &ext_candidates {
                let slice = cands.as_slice();
                if !use_parallel {
                    let mut top = TopCandidates::new(keep);
                    let mut scratch = SubjectScratch::default();
                    for &pos in slice {
                        let i = pos as usize;
                        if matches_filter(i)
                            && let Some(quality) = quality_at(i)
                            && quality.saturating_add(MAX_USAGE) >= top.cutoff
                            && matches_expr(i, &mut scratch)
                        {
                            top.push(
                                (
                                    i,
                                    total(
                                        quality,
                                        index.kind_at(i),
                                        usages.get(i),
                                        lookup(i),
                                        params,
                                    ),
                                ),
                                &order,
                            );
                        }
                    }
                    top.items
                } else {
                    slice
                        .par_iter()
                        .with_min_len(4096)
                        .fold(
                            || (TopCandidates::new(keep), SubjectScratch::default()),
                            |(mut top, mut scratch), &pos| {
                                let i = pos as usize;
                                if matches_filter(i)
                                    && let Some(quality) = quality_at(i)
                                    && quality.saturating_add(MAX_USAGE) >= top.cutoff
                                    && matches_expr(i, &mut scratch)
                                {
                                    top.push(
                                        (
                                            i,
                                            total(
                                                quality,
                                                index.kind_at(i),
                                                usages.get(i),
                                                lookup(i),
                                                params,
                                            ),
                                        ),
                                        &order,
                                    );
                                }
                                (top, scratch)
                            },
                        )
                        .map(|(top, _)| top.items)
                        .reduce(Vec::new, |mut all, mut part| {
                            all.append(&mut part);
                            if all.len() > keep {
                                all.select_nth_unstable_by(keep - 1, &order);
                                all.truncate(keep);
                            }
                            all
                        })
                }
            } else if !use_parallel {
                let mut top = TopCandidates::new(keep);
                let mut scratch = SubjectScratch::default();
                for i in 0..index.len() {
                    if matches_filter(i)
                        && let Some(quality) = quality_at(i)
                        && quality.saturating_add(MAX_USAGE) >= top.cutoff
                        && matches_expr(i, &mut scratch)
                    {
                        top.push(
                            (
                                i,
                                total(quality, index.kind_at(i), usages.get(i), lookup(i), params),
                            ),
                            &order,
                        );
                    }
                }
                top.items
            } else {
                (0..index.len())
                    .into_par_iter()
                    .with_min_len(4096)
                    .fold(
                        || (TopCandidates::new(keep), SubjectScratch::default()),
                        |(mut top, mut scratch), i| {
                            if matches_filter(i)
                                && let Some(quality) = quality_at(i)
                                && quality.saturating_add(MAX_USAGE) >= top.cutoff
                                && matches_expr(i, &mut scratch)
                            {
                                top.push(
                                    (
                                        i,
                                        total(
                                            quality,
                                            index.kind_at(i),
                                            usages.get(i),
                                            lookup(i),
                                            params,
                                        ),
                                    ),
                                    &order,
                                );
                            }
                            (top, scratch)
                        },
                    )
                    .map(|(top, _)| top.items)
                    .reduce(Vec::new, |mut all, mut part| {
                        all.append(&mut part);
                        if shared_quality.is_some() && all.len() > keep {
                            all.select_nth_unstable_by(keep - 1, &order);
                            all.truncate(keep);
                        }
                        all
                    })
            }
        } else {
            // 通常のクエリ。エイリアスだけを見る。
            // **ここが熱い経路**なので、余計な配列を zip せず `TopCandidates` で上位だけを持つ
            let keep = limit.max(1);
            if !use_parallel {
                let mut top = TopCandidates::new(keep);
                for i in 0..index.len() {
                    if let Some(quality) = quality_at(i)
                        && quality.saturating_add(MAX_USAGE) >= top.cutoff
                    {
                        top.push(
                            (
                                i,
                                total(quality, index.kind_at(i), usages.get(i), lookup(i), params),
                            ),
                            &order,
                        );
                    }
                }
                top.items
            } else {
                (0..index.len())
                    .into_par_iter()
                    .with_min_len(4096)
                    .fold(
                        || TopCandidates::new(keep),
                        |mut top, i| {
                            if let Some(quality) = quality_at(i)
                                && quality.saturating_add(MAX_USAGE) >= top.cutoff
                            {
                                top.push(
                                    (
                                        i,
                                        total(
                                            quality,
                                            index.kind_at(i),
                                            usages.get(i),
                                            lookup(i),
                                            params,
                                        ),
                                    ),
                                    &order,
                                );
                            }
                            top
                        },
                    )
                    .map(|top| top.items)
                    .reduce(Vec::new, |mut all, mut part| {
                        all.append(&mut part);
                        all
                    })
            }
        }
    };

    #[cfg(feature = "profile")]
    drop(scan_span);
    if expr_late {
        // 各スレッドが抱えたフォルダの一覧を手放す（呼び出したスレッドの分は broadcast に含まれないので別に消す）
        rayon::broadcast(|_| syntax::clear_meta_cache());
        syntax::clear_meta_cache();
    }
    if cancelled() {
        return None;
    }

    // 全件を並べ替えると、当たった件数が多いクエリでソートが支配的になる。
    // 上位を選び分けてから、その中だけを並べ替える。登録フォルダが重なると同じファイルが 2 件入るので
    // （下で 1 件にする）、重なりで `limit` 件を割らないよう 2 倍まで残す。
    #[cfg(feature = "profile")]
    let select_span = crate::profile::Span::new(8);
    let keep = limit.saturating_mul(2);
    if scored.len() > keep {
        scored.select_nth_unstable_by(keep - 1, order);
        scored.truncate(keep);
    }
    scored.sort_unstable_by(order);

    #[cfg(feature = "profile")]
    drop(select_span);
    #[cfg(feature = "profile")]
    let _hits_span = crate::profile::Span::new(9);
    let mut seen = std::collections::HashSet::with_capacity(scored.len());
    let mut hits = Vec::with_capacity(limit.min(scored.len()));
    for (i, score) in scored {
        let item = index.item_at(i);
        // 重なる登録フォルダ（`C:\` と `C:\Users\u` など）は同じファイルを別々のソースとして持つ。
        // 並び順で先に来る（使用実績のある方 = 点の高い方）1 件だけを返す
        if !seen.insert(item.id().to_owned()) {
            continue;
        }
        hits.push(Hit {
            id: item.id().to_owned(),
            kind: item.kind,
            name: item.name().to_owned(),
            path: item.path().to_owned(),
            score: f64::from(score),
            pinned: usages.get(i).pinned,
        });
        if hits.len() == limit {
            break;
        }
    }
    Some(hits)
}

/// 同点のときの並び。大文字小文字を区別せずに比較する。
/// ソートの比較ごとに呼ばれるため、文字列を確保しない。
fn natural_name_order(a: &str, b: &str) -> std::cmp::Ordering {
    // 大多数は ASCII。バイト単位で比べれば 1 文字ずつ復号しなくて済む
    if a.is_ascii() && b.is_ascii() {
        return a
            .as_bytes()
            .iter()
            .map(u8::to_ascii_lowercase)
            .cmp(b.as_bytes().iter().map(u8::to_ascii_lowercase));
    }
    a.chars()
        .flat_map(char::to_lowercase)
        .cmp(b.chars().flat_map(char::to_lowercase))
}

/// 種別。同じスコアのときにどちらを先に見せるかは UI のセクション分けが決めるため、
/// スコアには反映しない（ADR-0011。以前は種別ごとの重みを掛けていた）。
pub fn kind_rank(kind: ItemKind) -> u8 {
    match kind {
        ItemKind::Application => 0,
        ItemKind::Quicklink => 1,
        ItemKind::Snippet => 2,
        ItemKind::Command => 3,
        ItemKind::Folder => 4,
        ItemKind::File => 5,
    }
}

/// 一致段階だけを知りたい呼び出し向け（デバッグと計測用）。
pub fn tier_of(query: &str, candidate: &str) -> Option<Tier> {
    relevance::match_candidate(&Query::new(query), candidate).map(|m| m.tier)
}

/// `Item` を組み立てる補助（テストと計測用）。
pub fn item(id: &str, kind: ItemKind, name: &str, path: &str) -> Item {
    Item::new(id, kind, name, path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::relevance::PROTECTION_FLOOR;

    #[test]
    fn cancellation_discards_name_path_and_filter_results() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        let mut index = Index::new();
        index.replace_source(
            "files",
            (0..20000)
                .map(|i| Item::at_path(ItemKind::File, format!(r"C:\reports\report{i}.txt")))
                .collect(),
        );
        for query in [
            "report",
            "path:reports",
            "report ext:txt",
            "reports report",
            "ext:txt",
        ] {
            let calls = AtomicUsize::new(0);
            let hits = search_cancellable(&index, query, 1000, 50, &Default::default(), &|| {
                calls.fetch_add(1, Ordering::Relaxed) > 0
            });
            assert!(hits.is_none(), "{query}");
            assert!(
                calls.load(Ordering::Relaxed) > 1,
                "開始後に取り消す: {query}"
            );
            assert_eq!(
                search(&index, query, 1000, 50, &Default::default()).len(),
                50
            );
        }
    }

    #[test]
    fn bounded_path_and_filter_candidates_equal_full_selection() {
        let mut index = Index::new();
        for source in ["a", "b", "c"] {
            index.replace_source(
                source,
                (0..6000)
                    .map(|i| {
                        let name = if i % 2 == 0 {
                            "生産計画.txt"
                        } else {
                            "Report.md"
                        };
                        Item::at_path(ItemKind::File, format!(r"C:\資料\reports\d{i}\{name}"))
                    })
                    .collect(),
            );
        }
        index.set_pinned(r"C:\資料\reports\d5999\Report.md", true);
        index.record_use(r"C:\資料\reports\d5998\生産計画.txt", "reports", 1000);
        for query in [
            "path:reports",
            "path:資料",
            "path:reports ext:md",
            "path:見つからない",
            "ext:txt",
            "kind:file",
            "kind:folder",
        ] {
            let parsed = query::parse(query);
            let prepared = PreparedQuery::new(&parsed.text);
            let params = RankingParams::default();
            let learned = index.learned_by_position(&parsed.text, 1000, &params.learning);
            let (mut path, mut buf) = (String::new(), String::new());
            let mut expected: Vec<_> = (0..index.len())
                .filter_map(|i| {
                    if !parsed.kinds.is_empty() && !parsed.kinds.contains(&index.kind_at(i)) {
                        return None;
                    }
                    if !parsed.extensions.is_empty()
                        && !parsed
                            .extensions
                            .iter()
                            .any(|ext| index.file_name_at(i).ends_with(&format!(".{ext}")))
                    {
                        return None;
                    }
                    let usage = index.usages().get(i);
                    let score = if parsed.text.is_empty() {
                        usage_score(usage, 1000, &params.recent)
                    } else {
                        index.path_into(i, &mut path);
                        let quality = path_quality(&prepared, &path, &mut buf)?;
                        let learned = learned
                            .iter()
                            .find(|&&(pos, _)| pos == i)
                            .map_or(0, |&(_, score)| score);
                        total(quality, index.kind_at(i), usage, learned, &params)
                    };
                    Some((i, score))
                })
                .collect();
            expected.sort_unstable_by(|a, b| {
                b.1.cmp(&a.1)
                    .then_with(|| natural_name_order(index.name_at(a.0), index.name_at(b.0)))
                    .then_with(|| a.0.cmp(&b.0))
            });
            for limit in [0, 1, 50, 200] {
                let mut seen = std::collections::HashSet::new();
                let expected: Vec<_> = expected
                    .iter()
                    .take(limit * 2)
                    .filter_map(|&(i, score)| {
                        let item = index.item_at(i);
                        seen.insert(item.id().to_owned())
                            .then(|| (item.id().to_owned(), score, index.usages().get(i).pinned))
                    })
                    .take(limit)
                    .collect();
                let actual: Vec<_> = search(&index, query, 1000, limit, &params)
                    .into_iter()
                    .map(|hit| (hit.id, hit.score as i32, hit.pinned))
                    .collect();
                assert_eq!(actual, expected, "{query}, limit={limit}");
            }
        }
    }

    #[test]
    fn filtered_top_candidates_equal_full_selection_with_overlapping_sources() {
        let mut index = Index::new();
        for source in ["a", "b", "c"] {
            index.replace_source(
                source,
                (0..6000)
                    .map(|i| Item::at_path(ItemKind::File, format!(r"C:\data\File{i:05}.txt")))
                    .collect(),
            );
        }
        index.set_pinned(r"C:\data\File05999.txt", true);
        index.record_use(r"C:\data\File05998.txt", "file", 1000);
        for query in [
            "file kind:file,folder",
            "fl0 kind:file",
            "file ext:txt",
            "file kind:folder",
        ] {
            let parsed = query::parse(query);
            let prepared = PreparedQuery::new(&parsed.text);
            let params = RankingParams::default();
            let learned = index.learned_by_position(&parsed.text, 1000, &params.learning);
            let mut scored: Vec<_> = (0..index.len())
                .map(|i| (i, index.usages().get(i)))
                .filter_map(|(i, usage)| {
                    if !parsed.kinds.is_empty() && !parsed.kinds.contains(&index.kind_at(i)) {
                        return None;
                    }
                    let learned = learned
                        .iter()
                        .find(|&&(pos, _)| pos == i)
                        .map_or(0, |&(_, score)| score);
                    relevance::quality(&prepared.query, index.aliases_of(i), index.alias_texts())
                        .map(|quality| {
                            (i, total(quality, index.kind_at(i), usage, learned, &params))
                        })
                })
                .collect();
            scored.sort_unstable_by(|a, b| {
                b.1.cmp(&a.1)
                    .then_with(|| natural_name_order(index.name_at(a.0), index.name_at(b.0)))
                    .then_with(|| a.0.cmp(&b.0))
            });
            let mut seen = std::collections::HashSet::new();
            let expected: Vec<_> = scored
                .into_iter()
                .take(100)
                .filter_map(|(i, score)| {
                    let item = index.item_at(i);
                    seen.insert(item.id().to_owned())
                        .then(|| (item.id().to_owned(), score, index.usages().get(i).pinned))
                })
                .take(50)
                .collect();
            let actual: Vec<_> = search(&index, query, 1000, 50, &params)
                .into_iter()
                .map(|hit| (hit.id, hit.score as i32, hit.pinned))
                .collect();
            assert_eq!(actual, expected, "{query}");
        }
    }

    #[test]
    fn parent_path_reuse_and_word_sharing_equal_direct_scoring() {
        let mut index = Index::new();
        let names = [
            "config.xml",
            "README.md",
            "生産計画.txt",
            "ｾｲｻﾝ.txt",
            "ガイド.md",
            "System32／drivers.txt",
        ];
        index.replace_source(
            r"C:\Windows",
            (0..8500)
                .map(|i| {
                    let dir = if i % 2 == 0 {
                        r"System32\drivers"
                    } else {
                        r"日本語\設定"
                    };
                    Item::at_path(
                        ItemKind::File,
                        format!(r"C:\Windows\{dir}\d{i}\{}", names[i % names.len()]),
                    )
                })
                .collect(),
        );
        index.set_pinned(r"C:\Windows\日本語\設定\d1\README.md", true);
        index.record_use(
            r"C:\Windows\System32\drivers\d0\config.xml",
            "windows config",
            1000,
        );
        for query in [
            r"C:\Windows",
            r"System32\drivers",
            "windows config",
            "設定 生産",
            "windows readme",
            r"windows\system32",
            r"System32\drivers ext:txt",
            "ｾｲｻﾝ",
            "rdme",
        ] {
            let parsed = query::parse(query);
            let prepared = PreparedQuery::new(&parsed.text);
            let learned = index.learned_by_position(&parsed.text, 1000, &Default::default());
            let mut scored = Vec::new();
            let (mut path, mut buf) = (String::new(), String::new());
            for (pos, usage) in (0..index.len()).map(|i| (i, index.usages().get(i))) {
                if !parsed.extensions.is_empty()
                    && !parsed
                        .extensions
                        .iter()
                        .any(|ext| index.file_name_at(pos).ends_with(&format!(".{ext}")))
                {
                    continue;
                }
                let quality = if parsed.match_path {
                    index.path_into(pos, &mut path);
                    path_quality(&prepared, &path, &mut buf)
                } else {
                    relevance::quality(&prepared.query, index.aliases_of(pos), index.alias_texts())
                        .max(
                            prepared
                                .has_path_words()
                                .then(|| {
                                    path_words_quality(
                                        &prepared,
                                        index.aliases_of(pos),
                                        index.alias_texts(),
                                        index.kind_at(pos),
                                        |p| index.path_into(pos, p),
                                        &mut path,
                                        &mut buf,
                                    )
                                })
                                .flatten(),
                        )
                };
                if let Some(quality) = quality {
                    let learned = learned
                        .iter()
                        .find(|&&(i, _)| i == pos)
                        .map_or(0, |&(_, value)| value);
                    scored.push((
                        pos,
                        total(
                            quality,
                            index.kind_at(pos),
                            usage,
                            learned,
                            &Default::default(),
                        ),
                    ));
                }
            }
            scored.sort_unstable_by(|a, b| {
                b.1.cmp(&a.1)
                    .then_with(|| natural_name_order(index.name_at(a.0), index.name_at(b.0)))
                    .then_with(|| a.0.cmp(&b.0))
            });
            let expected: Vec<_> = scored
                .into_iter()
                .take(200)
                .map(|(i, score)| (index.item_at(i).id().to_owned(), score))
                .collect();
            let actual: Vec<_> = search(&index, query, 1000, 200, &Default::default())
                .into_iter()
                .map(|h| (h.id, h.score as i32))
                .collect();
            assert_eq!(actual, expected, "{query}");
        }
    }

    #[test]
    fn duplicate_scoring_preserves_unicode_fuzzy_filters_learning_and_updates() {
        let mut index = Index::new();
        let names = [
            "生産計画.txt",
            "セイサン.md",
            "ｾｲｻﾝ.md",
            "ガイド.txt",
            "か\u{3099}いど.txt",
            "Excel.txt",
            "Report.txt",
        ];
        index.replace_source(
            "files",
            (0..4200)
                .map(|i| {
                    let name = names[i % names.len()];
                    item(
                        &format!("file{i}"),
                        ItemKind::File,
                        name,
                        &format!("C:\\data\\{i}\\{name}"),
                    )
                })
                .collect(),
        );
        index.set_pinned("file4199", true);
        index.record_use("file4198", "生産", 1000);
        let params = RankingParams::default();
        for query in [
            "生産",
            "ｾｲｻﾝ",
            "セイサン",
            "がいど",
            "ＥＸＣＥＬ",
            "rpt",
            "生産 ext:txt",
            "ガイド kind:file",
        ] {
            let parsed = crate::measure!(0, query::parse(query));
            let prepared = crate::measure!(0, PreparedQuery::new(&parsed.text));
            let learned = index.learned_by_position(&parsed.text, 1000, &params.learning);
            let mut expected: Vec<_> = (0..index.len())
                .map(|i| (i, index.usages().get(i)))
                .filter_map(|(i, usage)| {
                    if !parsed.extensions.is_empty()
                        && !parsed
                            .extensions
                            .iter()
                            .any(|ext| index.file_name_at(i).ends_with(&format!(".{ext}")))
                    {
                        return None;
                    }
                    let learned = learned
                        .iter()
                        .find(|&&(pos, _)| pos == i)
                        .map_or(0, |&(_, value)| value);
                    relevance::quality(&prepared.query, index.aliases_of(i), index.alias_texts())
                        .map(|quality| {
                            (i, total(quality, index.kind_at(i), usage, learned, &params))
                        })
                })
                .collect();
            expected.sort_unstable_by(|a, b| {
                b.1.cmp(&a.1)
                    .then_with(|| natural_name_order(index.name_at(a.0), index.name_at(b.0)))
                    .then_with(|| a.0.cmp(&b.0))
            });
            expected.truncate(200);
            let hits = search(&index, query, 1000, 200, &params);
            assert_eq!(
                hits.iter()
                    .map(|h| (h.id.clone(), h.score as i32))
                    .collect::<Vec<_>>(),
                expected
                    .iter()
                    .map(|&(i, score)| (index.item_at(i).id().to_owned(), score))
                    .collect::<Vec<_>>(),
                "{query}"
            );
        }
        index.replace_source(
            "files",
            (0..4200)
                .map(|i| {
                    item(
                        &format!("file{i}"),
                        ItemKind::File,
                        "Budget.txt",
                        &format!("C:\\data\\{i}\\Budget.txt"),
                    )
                })
                .collect(),
        );
        assert!(search(&index, "生産", 1000, 200, &params).is_empty());
        assert_eq!(
            search(&index, "budget", 1000, 200, &params)[0].id,
            "file4199"
        );
    }

    #[test]
    fn a_query_that_normalises_to_nothing_matches_nothing() {
        let idx = index_with(vec![file("a", "alpha", ""), file("b", "beta", "")]);
        for query in ["\u{200B}", "\u{309B}", "\u{FF9E}"] {
            assert!(search(&idx, query, 0, 10, &RankingParams::default()).is_empty());
        }
    }

    fn file(id: &str, name: &str, path: &str) -> Item {
        item(id, ItemKind::File, name, path)
    }

    fn index_with(items: Vec<Item>) -> Index {
        let mut idx = Index::new();
        idx.replace_all(items);
        idx
    }

    #[test]
    fn the_same_file_from_overlapping_sources_is_returned_once() {
        // 登録フォルダが重なる（`C:\` と `C:\Users\u`）と、同じパスの項目が 2 つのソースに入る
        let mut idx = Index::new();
        let shared = || {
            file(
                r"C:\Users\u\納期管理.xlsx",
                "納期管理.xlsx",
                r"C:\Users\u\納期管理.xlsx",
            )
        };
        idx.replace_source(
            "C:\\",
            vec![shared(), file(r"C:\a.txt", "納期 a.txt", r"C:\a.txt")],
        );
        idx.replace_source("C:\\Users\\u", vec![shared()]);

        let hits = search(&idx, "納期", 0, 20, &RankingParams::default());

        let mut ids: Vec<_> = hits.iter().map(|h| h.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, vec![r"C:\Users\u\納期管理.xlsx", r"C:\a.txt"]);
        // 件数の上限は重なりを除いたあとの件数
        assert_eq!(
            search(&idx, "納期", 0, 2, &RankingParams::default()).len(),
            2
        );
        assert_eq!(
            search(&idx, "納期", 0, 1, &RankingParams::default()).len(),
            1
        );
    }

    #[test]
    fn prefix_match_ranks_higher_than_scattered_match() {
        let idx = index_with(vec![
            file("a", "Excel", r"C:\excel.exe"),
            file("b", "Explorer", r"C:\explorer.exe"),
            file("c", "Notepad", r"C:\notepad.exe"),
        ]);
        let hits = search(&idx, "exc", 0, 10, &RankingParams::default());
        assert_eq!(hits[0].id, "a");
        assert!(hits.iter().all(|h| h.id != "c"));
    }

    #[test]
    fn frequently_used_item_ranks_higher() {
        let mut idx = index_with(vec![
            file("a", "Report 2025", r"\\share\a.xlsx"),
            file("b", "Report 2026", r"\\share\b.xlsx"),
        ]);
        let now = 1_000_000;
        for _ in 0..5 {
            idx.record_use("b", "report", now);
        }
        let hits = search(&idx, "report", now, 10, &RankingParams::default());
        assert_eq!(hits[0].id, "b");
    }

    #[test]
    fn empty_query_returns_only_used_or_pinned() {
        let mut idx = index_with(vec![file("a", "A", ""), file("b", "B", "")]);
        idx.record_use("b", "", 10);
        let hits = search(&idx, "", 10, 10, &RankingParams::default());
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].id, "b");
    }

    #[test]
    fn forget_use_drops_item_from_empty_query_but_keeps_favourite() {
        let mut idx = index_with(vec![
            file("a", "A", ""),
            file("b", "B", ""),
            file("c", "C", ""),
        ]);
        idx.record_use("a", "", 10);
        idx.record_use("b", "bb", 10);
        idx.record_use("c", "", 10);
        assert!(idx.set_pinned("c", true));
        idx.forget_use("b");
        idx.forget_use("c");
        let ids: Vec<String> = search(&idx, "", 20, 10, &RankingParams::default())
            .into_iter()
            .map(|h| h.id)
            .collect();
        assert!(ids.contains(&"a".to_string()));
        assert!(!ids.contains(&"b".to_string()));
        assert!(ids.contains(&"c".to_string()), "お気に入りは残る");
        assert!(!idx.learning().has_records("b"));
        // 無い ID でも落ちない
        idx.forget_use("zzz");
    }

    #[test]
    fn empty_query_keeps_favourites_without_any_use() {
        let mut idx = index_with(vec![file("a", "A", ""), file("b", "B", "")]);
        assert!(idx.set_pinned("a", true));
        let hits = search(&idx, "", 0, 10, &RankingParams::default());
        assert_eq!(hits.len(), 1, "お気に入りは実績が無くても出る");
        assert_eq!(hits[0].id, "a");
    }

    #[test]
    fn path_is_matched_only_when_query_has_separator() {
        let idx = index_with(vec![file(
            "a",
            "plan.xlsx",
            r"\\server\share\seisan\plan.xlsx",
        )]);
        assert!(search(&idx, "seisan", 0, 10, &RankingParams::default()).is_empty());
        assert_eq!(
            search(&idx, r"seisan\plan", 0, 10, &RankingParams::default()).len(),
            1
        );
    }

    #[test]
    fn slashes_match_backslashes_in_paths() {
        let idx = index_with(vec![file(
            "a",
            "plan.xlsx",
            r"\\server\share\seisan\plan.xlsx",
        )]);
        let hits = search(&idx, "seisan/plan", 0, 10, &RankingParams::default());
        assert_eq!(hits.len(), 1);
        assert_eq!(
            search(
                &idx,
                "//server/share/seisan/plan.xlsx",
                0,
                10,
                &RankingParams::default()
            )
            .len(),
            1
        );
    }

    #[test]
    fn words_separated_by_spaces_match_parts_of_the_path() {
        let idx = index_with(vec![
            file("a", "plan.xlsx", r"\\server\share\seisan\plan.xlsx"),
            file("b", "plan.xlsx", r"\\server\share\eigyo\plan.xlsx"),
            item(
                "app",
                ItemKind::Application,
                "Seisan Plan",
                r"C:\seisan\plan.exe",
            ),
        ]);
        let params = RankingParams::default();
        let hits = search(&idx, "seisan plan", 0, 10, &params);
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        assert!(
            ids.contains(&"a"),
            "フォルダの語と名前の語で引ける: {ids:?}"
        );
        assert!(!ids.contains(&"b"), "フォルダの語が無いものは出ない");
        assert_eq!(ids[0], "app", "名前に当たるものが先: {ids:?}");
        assert!(search(&idx, "seisan zzz", 0, 10, &params).is_empty());
        assert!(
            search(&idx, "share seisan", 0, 10, &params).is_empty(),
            "どの語も名前に当たらなければ出さない"
        );
    }

    #[test]
    fn typed_initials_put_the_app_above_files_starting_with_them() {
        let idx = index_with(vec![
            file("ico", "vscode.ico", r"C:\icons\vscode.ico"),
            item(
                "app",
                ItemKind::Application,
                "Visual Studio Code",
                r"C:\Code\Code.exe",
            ),
            file("doc", "Very Small Cats.txt", r"C:\Very Small Cats.txt"),
        ]);
        let hits = search(&idx, "vsc", 0, 10, &RankingParams::default());
        assert_eq!(hits[0].id, "app");
        assert!(
            hits.iter().position(|h| h.id == "ico") < hits.iter().position(|h| h.id == "doc")
                || !hits.iter().any(|h| h.id == "doc"),
            "ファイル名の頭文字は別名にしない"
        );
    }

    #[test]
    fn filters_select_kinds_extensions_and_paths_without_changing_scores() {
        let idx = index_with(vec![
            item("app", ItemKind::Application, "Report", r"C:\Report.exe"),
            file("xlsx", "Report", r"C:\Report.xlsx"),
            file("txt", "Report", r"C:\Report.txt"),
            item("folder", ItemKind::Folder, "Report", r"C:\Report"),
            item("cmd", ItemKind::Command, "Report", ""),
            item("link", ItemKind::Quicklink, "Report", "https://example.com"),
        ]);
        let params = RankingParams::default();
        let all = search(&idx, "Report", 0, 20, &params);
        for (filter, expected) in [
            ("kind:app", "app"),
            ("kind:file ext:xlsx", "xlsx"),
            ("kind:folder", "folder"),
            ("kind:cmd", "cmd"),
            ("kind:link", "link"),
        ] {
            let hits = search(&idx, &format!("{filter} Report"), 0, 20, &params);
            assert_eq!(hits.len(), 1, "{filter}");
            assert_eq!(hits[0].id, expected);
            assert_eq!(
                hits[0].score,
                all.iter().find(|h| h.id == expected).unwrap().score
            );
        }
        assert_eq!(search(&idx, "ext:.txt Report", 0, 20, &params)[0].id, "txt");
        let mut ids = search(&idx, "kind:file,folder Report", 0, 20, &params)
            .into_iter()
            .map(|h| h.id)
            .collect::<Vec<_>>();
        ids.sort();
        assert_eq!(ids, vec!["folder", "txt", "xlsx"]);
        let mut ids = search(&idx, "ext:xlsx,TXT Report", 0, 20, &params)
            .into_iter()
            .map(|h| h.id)
            .collect::<Vec<_>>();
        ids.sort();
        assert_eq!(ids, vec!["txt", "xlsx"]);
        assert_eq!(
            search(&idx, "path:Report.xlsx", 0, 20, &params)[0].id,
            "xlsx"
        );
    }

    #[test]
    fn filter_only_returns_all_matching_items_in_empty_query_order() {
        let mut idx = index_with(vec![
            item("b", ItemKind::Application, "Beta", ""),
            item("a", ItemKind::Application, "Alpha", ""),
            file("f", "File", ""),
        ]);
        idx.record_use("b", "", 10);
        let hits = search(&idx, "kind:app", 10, 20, &RankingParams::default());
        assert_eq!(
            hits.iter().map(|h| h.id.as_str()).collect::<Vec<_>>(),
            vec!["b", "a"]
        );
    }

    #[test]
    fn a_small_limit_returns_the_head_of_the_full_ranking() {
        // 候補をスレッドごとに刈る経路が、全件を並べた結果の先頭と一致する（同点が多い一覧で）
        let items: Vec<Item> = (0..6000)
            .map(|n| {
                file(
                    &format!("id{n}"),
                    &format!("report-{}-{}.txt", n % 7, n % 97),
                    &format!(r"C:\docs\report-{}-{}.txt", n % 7, n % 97),
                )
            })
            .collect();
        let index = index_with(items);
        let params = RankingParams::default();
        for query in ["rpt", "report", "t7", "9"] {
            let full = search(&index, query, 0, usize::MAX, &params);
            for limit in [1, 5, 50, 300] {
                let head = search(&index, query, 0, limit, &params);
                let expected: Vec<&str> = full.iter().take(limit).map(|h| h.id.as_str()).collect();
                let actual: Vec<&str> = head.iter().map(|h| h.id.as_str()).collect();
                assert_eq!(actual, expected, "{query} / {limit}");
            }
        }
    }

    #[test]
    fn limit_is_respected() {
        let items = (0..100)
            .map(|i| file(&i.to_string(), &format!("app{i}"), ""))
            .collect();
        let idx = index_with(items);
        let hits = search(&idx, "app", 0, 7, &RankingParams::default());
        assert_eq!(hits.len(), 7);
    }

    // --- ADR-0011 の要点 ---

    #[test]
    fn usage_never_exceeds_its_ceiling() {
        let params = RankingParams::default();
        let extreme = Usage::new(u32::MAX, Some(1_000_000), true);
        assert!(usage_score(&extreme, 1_000_000, &params.recent) <= MAX_USAGE);
    }

    #[test]
    fn an_exact_name_beats_any_amount_of_learning_on_a_weaker_match() {
        let mut idx = index_with(vec![
            file("exact", "Excel", ""),
            file("weak", "Excel Reports 2026 Archive", ""),
        ]);
        // 弱い側を徹底的に使い込み、さらにお気に入りにする
        for _ in 0..100_000 {
            idx.record_use("weak", "excel", 1_000_000);
        }
        assert!(idx.set_pinned("weak", true));

        let hits = search(&idx, "excel", 1_000_000, 10, &RankingParams::default());
        assert_eq!(hits[0].id, "exact", "P1: 完全一致は学習に抜かれない");
        assert!(hits[0].score >= f64::from(PROTECTION_FLOOR));
    }

    #[test]
    fn learning_can_lift_a_weak_match_above_a_stronger_one_below_the_floor() {
        // P3: 保護されない層の中なら、学習で追い越せる
        let mut idx = index_with(vec![
            file("strong", "Explorer", ""),    // "exp" は prefix
            file("weak", "Sample Export", ""), // "exp" は wordStart（より弱い）
        ]);
        let now = 1_000_000;
        let before = search(&idx, "exp", now, 10, &RankingParams::default());
        assert_eq!(before[0].id, "strong", "学習前は強い一致が上");

        for _ in 0..200 {
            idx.record_use("weak", "exp", now);
        }
        let after = search(&idx, "exp", now, 10, &RankingParams::default());
        assert_eq!(after[0].id, "weak", "P3: 学習で追い越せる");
    }

    #[test]
    fn order_is_total_for_equal_scores() {
        let idx = index_with(vec![
            file("b", "Beta", ""),
            file("a", "Alpha", ""),
            file("c", "alpha", ""),
        ]);
        let hits = search(&idx, "a", 0, 10, &RankingParams::default());
        let ids: Vec<&str> = hits.iter().map(|h| h.id.as_str()).collect();
        // Alpha と alpha は同点・同名（正規化後）なので登録順で割れる
        assert_eq!(ids, vec!["a", "c", "b"], "{hits:?}");
    }

    #[test]
    fn an_application_is_found_by_its_executable_name() {
        let idx = index_with(vec![item(
            "a",
            ItemKind::Application,
            "エクスプローラー",
            r"C:\Windows\explorer.exe",
        )]);
        let hits = search(&idx, "explorer", 0, 10, &RankingParams::default());
        assert_eq!(hits.len(), 1, "exe 名で引ける");
    }

    #[test]
    fn a_japanese_name_is_found_by_romaji_and_by_kana() {
        let idx = index_with(vec![item(
            "a",
            ItemKind::Application,
            "でんたく",
            r"C:\calc.exe",
        )]);
        let params = RankingParams::default();
        assert_eq!(search(&idx, "dentaku", 0, 10, &params).len(), 1);
        assert_eq!(search(&idx, "デンタク", 0, 10, &params).len(), 1);
        assert_eq!(search(&idx, "ﾃﾞﾝﾀｸ", 0, 10, &params).len(), 1);
    }

    #[test]
    fn recency_decays_over_the_configured_window() {
        let params = RankingParams::default();
        let usage = Usage::new(0, Some(0), false);
        let fresh = usage_score(&usage, 0, &params.recent);
        let aged = usage_score(&usage, 14 * 86_400, &params.recent);
        assert!(fresh > aged, "{fresh} > {aged}");
        // 14 日後は e 分の 1（約 0.368 倍）
        let ratio = f64::from(aged) / f64::from(fresh);
        assert!(
            (ratio - 1.0 / std::f64::consts::E).abs() < 0.01,
            "ratio={ratio}"
        );
    }

    #[test]
    fn launcher_kind_boost_lifts_romaji_app_above_prefix_file_without_breaking_p1() {
        let mut idx = index_with(vec![
            item(
                "app",
                ItemKind::Application,
                "めもちょう",
                r"C:\notepad.exe",
            ),
            file("file", "memo.txt", r"C:\docs\memo.txt"),
            file("exact", "memo", r"C:\docs\memo"),
        ]);
        let params = RankingParams::default();
        // Exact file match still beats boosted romaji prefix app (P1 firewall).
        let hits = search(&idx, "memo", 1_000, 10, &params);
        assert_eq!(hits[0].id, "exact");
        // Without exact file, romaji prefix app ("めもちょう") beats prefix file ("memo.txt") via ADR-0197.
        let idx2 = index_with(vec![
            item(
                "app",
                ItemKind::Application,
                "めもちょう",
                r"C:\notepad.exe",
            ),
            file("file", "memo.txt", r"C:\docs\memo.txt"),
        ]);
        let hits2 = search(&idx2, "memo", 1_000, 10, &params);
        assert_eq!(hits2[0].id, "app");
        assert_eq!(kind_boost(ItemKind::Application), LAUNCHER_KIND_BOOST);
        assert_eq!(kind_boost(ItemKind::File), 0);
        assert_eq!(kind_boost(ItemKind::Folder), 0);
        // Even pinned + heavy learning cannot let app beat an exact match on file.
        for _ in 0..1000 {
            idx.record_use("app", "memo", 1_000);
        }
        idx.set_pinned("app", true);
        let hits3 = search(&idx, "memo", 1_000, 10, &params);
        assert_eq!(hits3[0].id, "exact");
    }
}
