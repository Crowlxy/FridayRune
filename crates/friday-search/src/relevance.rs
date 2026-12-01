//! 検索の関連度。ADR-0011 の「役割付きエイリアス × 一致段階」のセル表を実装する。
//!
//! I/O を持たない純粋ロジック。スコアは `quality + usage` で合成し、`quality` はここが決める。
//! `usage`（学習ランキングの加点）は `ranking` が足す。

/// クエリが候補に当たった強さ。`Subsequence` 以外はクエリの文字がそのまま連続して現れた一致。
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Tier {
    Exact,
    Prefix,
    WordStart,
    Substring,
    Subsequence,
}

impl Tier {
    /// クエリの文字が連続して現れたか。部分列一致だけが false。
    pub fn is_literal(self) -> bool {
        self != Tier::Subsequence
    }

    /// 候補の先頭に固定された一致か。短く意図的なフィールドが要求する強さ。
    pub fn is_anchored(self) -> bool {
        matches!(self, Tier::Exact | Tier::Prefix)
    }
}

/// 一致の段階と、`shape` が読む幾何情報。
#[derive(Debug, Clone, Copy)]
pub struct Match {
    pub tier: Tier,
    /// 候補の先頭から一致開始までの文字数。固定された 2 段階では 0
    pub offset: usize,
    pub query_len: usize,
    pub candidate_len: usize,
    /// 部分列一致の走査で得た加点の合計。連続一致以外の段階では 0
    pub spread: i32,
    /// 連続一致の直後が拡張子区切り（`.`）や語境界（非英数字）で終わっているか。
    /// 例: `readme` が `readme.md` に当たったとき true、`readmes.md` は false。
    pub boundary_end: bool,
}

/// 1 回だけ折りたたんだクエリ。候補ごとに畳み直さないために持つ。
#[derive(Debug, Clone)]
pub struct Query {
    text: String,
    /// 部分列一致の走査が添字で触るため、文字列とは別に保持する
    chars: Vec<char>,
    /// ASCII だけなら候補もバイト単位で走査できる（1 件あたりの費用が効くのはここ）
    ascii: bool,
    /// クエリの文字が要求する `char_mask`。候補がこれを満たさなければ、どの段階でも当たらない
    need: u32,
}

impl Query {
    pub fn new(raw: &str) -> Self {
        let text = normalize(raw);
        let chars: Vec<char> = text.chars().collect();
        let ascii = text.is_ascii();
        let need = char_mask(&text);
        Self {
            text,
            chars,
            ascii,
            need,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.text.is_empty()
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    pub fn len(&self) -> usize {
        self.chars.len()
    }

    /// クエリが ASCII だけか。候補側も ASCII なら、畳まずにバイトで足切りできる。
    pub fn is_ascii(&self) -> bool {
        self.ascii
    }
}

/// クエリが候補に当たった段階。当たらなければ None。
/// 空クエリはすべての候補に等しく当たるものとして `Exact` を返す（役割はセルを主張しない）。
pub fn match_candidate(query: &Query, candidate: &str) -> Option<Match> {
    let c = normalize(candidate);
    match_normalized(query, &c)
}

/// 候補が正規化済みである場合の版。インデックスが投入時に畳んだ文字列へ使う。
pub fn match_normalized(query: &Query, candidate_normalized: &str) -> Option<Match> {
    match_folded(query, candidate_normalized, true, || {
        candidate_normalized.is_ascii()
    })
}

pub(crate) fn match_literal(query: &Query, candidate_normalized: &str) -> Option<Match> {
    match_folded(query, candidate_normalized, false, || {
        candidate_normalized.is_ascii()
    })
}

/// 投入時に畳んだエイリアスへの版。ASCII かどうかと文字集合を投入時に調べてあるので、走査の前に足切りできる。
fn match_alias(query: &Query, alias: &PackedAlias, texts: &str) -> Option<Match> {
    // 一致のどの段階も、クエリの文字がすべて候補にあることを要求する。無ければ文字列を読まずに落とす
    if crate::measure!(2, alias.mask & query.need != query.need) {
        return None;
    }
    crate::measure!(
        3,
        match_folded(query, alias.text(texts), true, || alias.is_ascii())
    )
}

fn match_folded(
    query: &Query,
    candidate_normalized: &str,
    allow_subsequence: bool,
    candidate_is_ascii: impl Fn() -> bool,
) -> Option<Match> {
    let q = query.text.as_str();
    let c = candidate_normalized;
    // 当たらない候補の長さを数えない。文字数は一致が見つかってから点数に使う。
    // ASCII なら文字数はバイト数。数えるために文字列を読み直さない
    let candidate_len = || {
        if candidate_is_ascii() {
            c.len()
        } else {
            c.chars().count()
        }
    };

    if q.is_empty() {
        return Some(Match {
            tier: Tier::Exact,
            offset: 0,
            query_len: 0,
            candidate_len: candidate_len(),
            spread: 0,
            boundary_end: true,
        });
    }

    // どの段階も部分列として現れることを要求する。ASCII なら先に 1 回だけ調べ、当たらない大多数をここで落とす
    // （完全一致・前方一致・部分一致の確認で文字列を何度も読まない）。結果は最後の部分列の段階でも使う
    let ascii_spread = if allow_subsequence && query.ascii && candidate_is_ascii() {
        Some(subsequence_score_ascii(q.as_bytes(), c.as_bytes())?)
    } else {
        None
    };

    if c == q {
        return Some(Match {
            tier: Tier::Exact,
            offset: 0,
            query_len: query.chars.len(),
            candidate_len: candidate_len(),
            spread: 0,
            boundary_end: true,
        });
    }
    if c.starts_with(q) {
        return Some(Match {
            tier: Tier::Prefix,
            offset: 0,
            query_len: query.chars.len(),
            candidate_len: candidate_len(),
            spread: 0,
            boundary_end: is_word_end(c, q.len()),
        });
    }
    if let Some(byte_offset) = c.find(q) {
        let offset = c[..byte_offset].chars().count();
        let tier = if is_word_start(c, byte_offset) {
            Tier::WordStart
        } else {
            Tier::Substring
        };
        return Some(Match {
            tier,
            offset,
            query_len: query.chars.len(),
            candidate_len: candidate_len(),
            spread: 0,
            boundary_end: is_word_end(c, byte_offset + q.len()),
        });
    }

    if !allow_subsequence {
        return None;
    }

    // 候補のほとんどは当たらないので、ここが 1 件あたりの費用を決める。
    // クエリと候補がどちらも ASCII ならバイト単位で走る（UTF-8 の復号を省く）
    let spread = match ascii_spread {
        Some(spread) => spread,
        None => subsequence_score(&query.chars, c)?,
    };
    Some(Match {
        tier: Tier::Subsequence,
        offset: 0,
        query_len: query.chars.len(),
        candidate_len: candidate_len(),
        spread,
        boundary_end: false,
    })
}

/// 一致終了の直後が末尾または英数字以外か（例: `readme` → `readme.md` の `.` や `main_win` の `_`）。
#[inline]
fn is_word_end(s: &str, end_byte: usize) -> bool {
    match s[end_byte..].chars().next() {
        None => true,
        Some(after) => !after.is_alphanumeric(),
    }
}

/// 一致開始の直前が英数字以外か。文字列の先頭も語頭として扱う。
fn is_word_start(s: &str, byte_offset: usize) -> bool {
    if byte_offset == 0 {
        return true;
    }
    match s[..byte_offset].chars().next_back() {
        None => true,
        Some(before) => !before.is_alphanumeric(),
    }
}

/// 部分列一致の走査。連続と語頭に加点する。当たらなければ None。
/// 候補を 1 文字ずつ見ながら直前の文字を持ち回る（毎キーストロークの割り当てを避けるため）。
fn subsequence_score(q: &[char], c: &str) -> Option<i32> {
    let mut qi = 0usize;
    let mut score = 0i32;
    let mut run = 0i32;
    let mut prev: i64 = -2;
    let mut previous: Option<char> = None;

    for (ci, ch) in c.chars().enumerate() {
        let ci = ci as i64;
        if qi < q.len() && ch == q[qi] {
            let mut bonus = 1;
            if ci == prev + 1 {
                run += 1;
                bonus += run * 3;
            } else {
                run = 0;
            }
            if ci == 0 {
                bonus += 12;
            } else if let Some(p) = previous
                && !p.is_alphanumeric()
            {
                bonus += 8;
            }
            score += bonus;
            prev = ci;
            qi += 1;
            if qi == q.len() {
                break;
            }
        }
        previous = Some(ch);
    }

    (qi == q.len()).then_some(score)
}

/// `subsequence_score` の ASCII 版。加点の規則は同じで、走査だけをバイト単位にする。
/// 両者が同じ点数を返すことはテストで固定する。
fn subsequence_score_ascii(q: &[u8], c: &[u8]) -> Option<i32> {
    let mut score = 0i32;
    let mut run = 0i32;
    let mut from = 0;
    for &needle in q {
        let offset = memchr::memchr(needle, &c[from..])?;
        let at = from + offset;
        let mut bonus = 1;
        if offset == 0 && from != 0 {
            run += 1;
            bonus += run * 3;
        } else {
            run = 0;
        }
        if at == 0 {
            bonus += 12;
        } else if !c[at - 1].is_ascii_alphanumeric() {
            bonus += 8;
        }
        score += bonus;
        from = at + 1;
    }
    Some(score)
}

/// 先頭から連続して当たった場合の点数。`spread` を割合へ直すための基準。
pub fn reference_spread(query_len: usize) -> i32 {
    if query_len == 0 {
        return 1;
    }
    let n = query_len as i32;
    13 + (n - 1) + 3 * n * (n - 1) / 2
}

/// エイリアスの役割。どれだけ信用するかの閉じた梯子で、新しい命名手段はここから選ぶ。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// 機械向け: exe 名、AppUserModelID、拡張子
    Technical,
    /// 何であるかではなく、何が提供したか: Extension 名、共有フォルダの登録名
    Owner,
    /// 同じ名前の別の言い方: ローカライズ名、バージョン情報、読み
    Translation,
    /// 提示に使う名前と、それと同じ強さで項目を指すもの
    Name,
    /// 利用者が自分で付けた別名。意図的なので、あらゆるベンダー文字列より強い
    UserAlias,
}

impl Role {
    /// この役割が信用する最も弱い一致段階。共有文字列や機械向け文字列は部分列一致で氾濫する。
    pub fn looseness(self) -> Looseness {
        match self {
            Role::Translation | Role::Name => Looseness::Fuzzy,
            Role::Technical | Role::Owner | Role::UserAlias => Looseness::Literal,
        }
    }
}

/// どれだけ弱い一致まで受け入れるか。氾濫しやすい文字列はこれを締めて抜ける。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Looseness {
    Fuzzy,
    Literal,
    Exact,
}

impl Looseness {
    pub fn accepts(self, tier: Tier) -> bool {
        match self {
            Looseness::Fuzzy => true,
            Looseness::Literal => tier.is_literal(),
            Looseness::Exact => tier == Tier::Exact,
        }
    }
}

/// 項目を見つけられる文字列 1 本（組み立て用。文字列を自分で持つ）。ランキングは `role` と `looseness` しか読まない。
///
/// インデックスは保持するときに [`PackedAlias`] へ詰め直し、文字列を 1 つの領域にまとめる（ADR-0100）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Alias {
    /// 正規化済みの文字列。投入時に 1 回だけ畳む
    pub text: Box<str>,
    pub role: Role,
    pub looseness: Looseness,
    /// `text` が ASCII だけか。投入時に 1 回調べる（照合のたびに走査しない）
    ascii: bool,
    /// `text` の文字集合（`char_mask`）。クエリの文字が揃わない候補を、文字列を読まずに落とす
    mask: u32,
}

/// 文字 1 つが立てる位。
/// - `a..=z`: 固有の 1 ビット (0..=25)
/// - `0..=9`: 数字ビット (26) ＋ 各数字固有の Bloom ビット（`2026` 等の年号・数値クエリの足切りを大幅に強化）
/// - `.`, ` `, `_`, `-`: 固有の 1 ビット (27..=30)
/// - 非 ASCII（漢字・かな等）: 最上位ビット (31) ＋ 31 ビット空間への決定的 Bloom ビット（日本語クエリの 90% 超を文字列非参照で足切り）
///
/// 一致の必要条件にだけ使うため、位が衝突しても取りこぼしは絶対に起きない。
#[inline]
fn char_bit(c: char) -> u32 {
    match c {
        'a'..='z' => 1u32 << (c as u32 - 'a' as u32),
        '0'..='9' => {
            let d = c as u32 - '0' as u32;
            (1u32 << 26) | (1u32 << ((d * 3) % 26))
        }
        '.' => 1u32 << 27,
        ' ' => 1u32 << 28,
        '_' => 1u32 << 29,
        '-' => 1u32 << 30,
        _ => {
            let bloom = ((c as u32).wrapping_mul(0x9E37_79B1) >> 27) % 31;
            (1u32 << 31) | (1u32 << bloom)
        }
    }
}

/// ASCII 1 バイト版 `char_bit`（UTF-8 デコードを省略）。
#[inline]
fn ascii_char_bit(b: u8) -> u32 {
    match b {
        b'a'..=b'z' => 1u32 << (b - b'a'),
        b'0'..=b'9' => {
            let d = u32::from(b - b'0');
            (1u32 << 26) | (1u32 << ((d * 3) % 26))
        }
        b'.' => 1u32 << 27,
        b' ' => 1u32 << 28,
        b'_' => 1u32 << 29,
        b'-' => 1u32 << 30,
        _ => {
            let bloom = (u32::from(b).wrapping_mul(0x9E37_79B1) >> 27) % 31;
            (1u32 << 31) | (1u32 << bloom)
        }
    }
}

/// 畳んだ文字列の文字集合。ASCII 文字列はバイト単位で高速算出する。
#[inline]
fn char_mask(folded: &str) -> u32 {
    if folded.is_ascii() {
        folded
            .as_bytes()
            .iter()
            .fold(0u32, |mask, &b| mask | ascii_char_bit(b))
    } else {
        folded.chars().fold(0u32, |mask, c| mask | char_bit(c))
    }
}

impl Alias {
    pub fn new(text: &str, role: Role) -> Self {
        Self::with_looseness(text, role, role.looseness())
    }

    /// 既定より締めた緩さを指定する。
    pub fn with_looseness(text: &str, role: Role, looseness: Looseness) -> Self {
        let text = normalize(text);
        Self {
            ascii: text.is_ascii(),
            mask: char_mask(&text),
            text: text.into_boxed_str(),
            role,
            looseness,
        }
    }

    pub fn name(text: &str) -> Self {
        Self::new(text, Role::Name)
    }
    pub fn translation(text: &str) -> Self {
        Self::new(text, Role::Translation)
    }
    pub fn owner(text: &str) -> Self {
        Self::new(text, Role::Owner)
    }
    pub fn technical(text: &str) -> Self {
        Self::new(text, Role::Technical)
    }
    pub fn user_alias(text: &str) -> Self {
        Self::new(text, Role::UserAlias)
    }

    /// 保持用に詰める。文字列は呼び出し側が領域へ置き、その位置を `off` で渡す
    pub(crate) fn pack(&self, off: u32) -> PackedAlias {
        PackedAlias::new(
            off,
            self.text.len(),
            self.mask,
            self.role,
            self.looseness,
            self.ascii,
        )
    }
}

const PACKED_LEN_MASK: u32 = 0x00FF_FFFF;
const PACKED_ROLE_SHIFT: u32 = 24;
const PACKED_LOOSE_SHIFT: u32 = 27;
const PACKED_ASCII_BIT: u32 = 1 << 29;

/// インデックスが保持するエイリアス（12 バイト）。文字列は持たず、インデックスの文字列領域の範囲を指す。
///
/// 文字列を 1 本ずつ確保すると、確保のたびにアロケータの管理領域（16 バイト前後）と端数が載る。
/// 50 万件で OS から見た占有が確保要求量より 20 MB 以上多かった（ADR-0100）。
/// 長さ（下位 24 bit = 最大 16 MiB）と `role` / `looseness` / `ascii` を 1 語に詰めて 12 バイトに抑える。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PackedAlias {
    /// 文字列領域の中の位置
    pub(crate) off: u32,
    /// 文字列の文字集合（`char_mask`）。クエリの文字が揃わない候補を、文字列を読まずに落とす
    mask: u32,
    /// `[29: ascii | 28..27: looseness | 26..24: role | 23..0: len]`
    len_flags: u32,
}

impl PackedAlias {
    #[inline]
    fn new(off: u32, len: usize, mask: u32, role: Role, looseness: Looseness, ascii: bool) -> Self {
        debug_assert!(len <= PACKED_LEN_MASK as usize);
        let role_bits = match role {
            Role::Technical => 0u32,
            Role::Owner => 1,
            Role::Translation => 2,
            Role::Name => 3,
            Role::UserAlias => 4,
        };
        let loose_bits = match looseness {
            Looseness::Fuzzy => 0u32,
            Looseness::Literal => 1,
            Looseness::Exact => 2,
        };
        let len_flags = (len as u32 & PACKED_LEN_MASK)
            | (role_bits << PACKED_ROLE_SHIFT)
            | (loose_bits << PACKED_LOOSE_SHIFT)
            | if ascii { PACKED_ASCII_BIT } else { 0 };
        Self {
            off,
            mask,
            len_flags,
        }
    }

    #[inline]
    pub(crate) fn ascii_name(off: u32, folded: &str) -> Self {
        Self::new(
            off,
            folded.len(),
            char_mask(folded),
            Role::Name,
            Role::Name.looseness(),
            true,
        )
    }

    #[inline]
    pub fn role(&self) -> Role {
        match (self.len_flags >> PACKED_ROLE_SHIFT) & 0x7 {
            0 => Role::Technical,
            1 => Role::Owner,
            2 => Role::Translation,
            3 => Role::Name,
            _ => Role::UserAlias,
        }
    }

    #[inline]
    pub fn looseness(&self) -> Looseness {
        match (self.len_flags >> PACKED_LOOSE_SHIFT) & 0x3 {
            0 => Looseness::Fuzzy,
            1 => Looseness::Literal,
            _ => Looseness::Exact,
        }
    }

    #[inline]
    pub fn is_ascii(&self) -> bool {
        (self.len_flags & PACKED_ASCII_BIT) != 0
    }

    /// 正規化済みの文字列。`texts` はこのエイリアスを持つインデックスの文字列領域
    #[inline]
    pub fn text<'a>(&self, texts: &'a str) -> &'a str {
        let len = self.len();
        &texts[self.off as usize..self.off as usize + len]
    }

    /// 文字列の終わりの位置
    #[inline]
    pub(crate) fn end(&self) -> usize {
        self.off as usize + self.len()
    }

    /// 文字列の長さ（バイト）
    #[inline]
    pub fn len(&self) -> usize {
        (self.len_flags & PACKED_LEN_MASK) as usize
    }

    #[inline]
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// 項目が持つエイリアスの集合。**1 本の文字列へ連結しない**。
/// どのエイリアスが当たったかがセルの半分を決めるため。
pub type Fields = Vec<Alias>;

/// 保護される最も低いセル。ここから下はどれだけ学習しても届かない。
pub const PROTECTION_FLOOR: i32 = 6_500;
/// 保護されない層の最上位。インデックスが表示する気のある最も弱い証拠でもある。
pub const POOL_TOP: i32 = 3_100;
pub const POOL_BOTTOM: i32 = 600;
/// `shape` はセル内の順序だけを決め、セルの外へは出られない。
pub const SHAPE_SPAN: i32 = 99;
/// 学習の加点が守るべき排他的上限。これを超えると防火壁が崩れる。
pub const USAGE_CEILING: i32 = 3_000;
/// 学習の加点の最大値。
pub const MAX_USAGE: i32 = USAGE_CEILING - 1;

// セル表を拘束する 3 つの不等式のうち、定数だけで決まる 2 つはコンパイル時に固定する。
// 定数を触ってここが崩れたらビルドが通らない。
// P2（隣接セルの間隔 > shape の幅）は表を走査して求めるため、テストで固定する。

/// P1（防火壁）: 完全一致は、学習をどれだけ積んでも他のあらゆる弱い一致に負けない。
const _: () = assert!(PROTECTION_FLOOR > POOL_TOP + SHAPE_SPAN + MAX_USAGE);
/// P3（到達可能）: インデックスが表示する気のある一致は、学習で保護されない層の最上位まで上がれる。
const _: () = assert!(POOL_BOTTOM + MAX_USAGE > POOL_TOP + SHAPE_SPAN);
/// 学習の加点は上限を排他的に守る。
const _: () = assert!(MAX_USAGE < USAGE_CEILING);

/// 閉じたセル表。新しい命名手段は役割を選ぶだけで、ここに行を足さない。
pub fn cell(role: Role, tier: Tier) -> Option<i32> {
    use Role::*;
    use Tier::*;
    let value = match (role, tier) {
        (UserAlias, Exact) => 7_000,
        (Name, Exact) => PROTECTION_FLOOR,
        (UserAlias, Prefix) => POOL_TOP,
        (Name, Prefix) => 3_000,
        (Translation, Exact) => 2_700,
        (Owner, Exact) => 2_500,
        (Name, WordStart) => 2_400,
        (Translation, Prefix) => 2_200,
        (Owner, Prefix) => 2_000,
        (Name, Substring) => 1_800,
        (Translation, WordStart) => 1_700,
        (Owner, WordStart) => 1_500,
        (Technical, Exact) => 1_400,
        (Translation, Substring) => 1_200,
        (Owner, Substring) => 1_100,
        (Name, Subsequence) => 1_000,
        (Technical, Prefix) => 900,
        (Translation, Subsequence) => 800,
        (Technical, WordStart) => 700,
        (Technical, Substring) => POOL_BOTTOM,
        // `Looseness` が拒否するため、どのクエリもここへは到達しない
        (UserAlias, _) | (Owner, Subsequence) | (Technical, Subsequence) => return None,
    };
    Some(value)
}

/// 同じセルの中での順序。名前のどれだけを覆ったか（6 割）と、どれだけ手前で当たったか（4 割）。
/// 拡張子手前や語境界でちょうど終わる連続一致（例: `readme` → `readme.md`）にはセル内加点（最大 `SHAPE_SPAN`）を与える。
pub fn shape(m: &Match) -> i32 {
    if m.candidate_len == 0 {
        return 0;
    }
    let coverage = (m.query_len as f64 / m.candidate_len as f64).min(1.0);
    // 相対ではなく絶対。5 文字目の一致はどの長さの名前でも等しく深い
    let positional = if m.tier == Tier::Subsequence {
        (m.spread as f64 / reference_spread(m.query_len) as f64).min(1.0)
    } else {
        1.0 / (1.0 + m.offset as f64 / 4.0)
    };
    let base = (SHAPE_SPAN as f64 * (0.6 * coverage + 0.4 * positional)).round() as i32;
    let boundary_bonus = if m.boundary_end && m.tier != Tier::Exact && m.tier != Tier::Subsequence {
        6
    } else {
        0
    };
    (base + boundary_bonus).clamp(0, SHAPE_SPAN)
}

/// 最も強く当たったエイリアスから求めた基礎関連度。どれも当たらなければ None。
/// `texts` は `fields` を持つインデックスの文字列領域。
pub fn quality(query: &Query, fields: &[PackedAlias], texts: &str) -> Option<i32> {
    // 空クエリにはすべての項目が等しく関連するので、どの役割もセルを主張しない
    if query.is_empty() {
        return Some(0);
    }
    let mut best: Option<i32> = None;
    for alias in fields {
        let Some(m) = match_alias(query, alias, texts) else {
            continue;
        };
        if !alias.looseness().accepts(m.tier) {
            continue;
        }
        // 利用者の別名が自分のセルを得るのは先頭から当たったときだけ。内側なら訳語として扱う
        let role = if alias.role() == Role::UserAlias && !m.tier.is_anchored() {
            Role::Translation
        } else {
            alias.role()
        };
        let Some(base) = cell(role, m.tier) else {
            continue;
        };
        let score = base + shape(&m);
        best = Some(best.map_or(score, |b: i32| b.max(score)));
    }
    best
}

/// 組み立て用のエイリアスを、インデックスと同じ形（文字列領域 + 詰めたエイリアス）にする（テスト用）。
#[cfg(test)]
pub(crate) fn pack_all(aliases: &[Alias]) -> (Vec<PackedAlias>, String) {
    let mut texts = String::new();
    let packed = aliases
        .iter()
        .map(|a| {
            let off = texts.len() as u32;
            texts.push_str(&a.text);
            a.pack(off)
        })
        .collect();
    (packed, texts)
}

/// 組み立て用のエイリアスの基礎関連度（テスト用。詰めてから [`quality`] で測る）。
#[cfg(test)]
pub(crate) fn quality_of(query: &Query, aliases: &[Alias]) -> Option<i32> {
    let (packed, texts) = pack_all(aliases);
    quality(query, &packed, &texts)
}

/// 照合・学習キー・重複排除が共有する唯一の折りたたみ。
///
/// 日本語と Windows のメタデータに必要な範囲に絞る。完全な Unicode 正規化は行わない
/// （依存クレートを増やさないため。ADR-0011）。
///
/// 1. 書式用の不可視文字を落とす
/// 2. 半角カナを全角へ、全角英数を半角へ畳む（濁点・半濁点は直前の字へ合成する）
/// 3. カタカナをひらがなへ畳む
/// 4. Latin-1 の発音区別符号を落とす
/// 5. 小文字化する（ロケール非依存）
pub fn normalize(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    normalize_into(value, &mut out);
    out
}

/// 確保済みのバッファへ畳む。多数の候補を畳むときに 1 件ごとの確保を避ける。
/// `out` の元の内容は捨てる。
pub fn normalize_into(value: &str, out: &mut String) {
    out.clear();
    // ASCII だけなら小文字化で済む（大多数の経路）
    if value.is_ascii() {
        out.push_str(value);
        out.make_ascii_lowercase();
        return;
    }

    let mut folded: Vec<char> = Vec::with_capacity(value.len());
    for ch in value.chars() {
        if is_format_char(ch) {
            continue;
        }
        // 濁点・半濁点は直前の字へ合成する。結合形と分解形を同じ結果へ揃えるため
        if let Some(mark) = voiced_mark(ch) {
            if let Some(&last) = folded.last()
                && let Some(composed) = compose_voiced(last, mark)
            {
                *folded.last_mut().expect("直前に出力した文字がある") = composed;
                continue;
            }
            // 合成できない位置の濁点は落とす（単独では検索の手がかりにならない）
            continue;
        }
        for mapped in fold_char(ch) {
            folded.push(mapped);
        }
    }

    // 小文字化は最後に 1 回。ロケール非依存（トルコ語の畳み込みは保存済みのキーを壊す）
    out.extend(folded.into_iter().flat_map(char::to_lowercase));
}

/// ASCII 同士で、大文字小文字を無視して `needle` が含まれるか。
///
/// パス一致は連続した一致（`exact` / `prefix` / `wordStart` / `substring`）しか認めないので、
/// これは**取りこぼしの無い足切り**になる。SIMD `memchr::memchr2` で先頭文字の大小両方を一気に走査する。
pub fn ascii_icontains(hay: &[u8], needle: &[u8]) -> bool {
    let nlen = needle.len();
    if nlen == 0 {
        return true;
    }
    if hay.len() < nlen {
        return false;
    }
    let first_lo = needle[0].to_ascii_lowercase();
    let first_hi = needle[0].to_ascii_uppercase();
    let max_start = hay.len() - nlen;
    let mut pos = 0;
    while pos <= max_start {
        let slice = &hay[pos..=max_start];
        let found = if first_lo == first_hi {
            memchr::memchr(first_lo, slice)
        } else {
            memchr::memchr2(first_lo, first_hi, slice)
        };
        let Some(rel) = found else {
            return false;
        };
        let start = pos + rel;
        if nlen == 1 || hay[start + 1..start + nlen].eq_ignore_ascii_case(&needle[1..]) {
            return true;
        }
        pos = start + 1;
    }
    false
}

/// 書式用の不可視文字（Unicode の Cf カテゴリのうち実際に紛れ込むもの）。
/// アプリのメタデータには双方向制御やゼロ幅文字が入っていることがある。
pub(crate) fn is_format_char(ch: char) -> bool {
    matches!(ch,
        '\u{00AD}'                    // soft hyphen
        | '\u{061C}'                  // arabic letter mark
        | '\u{200B}'..='\u{200F}'     // zero width space 〜 right-to-left mark
        | '\u{202A}'..='\u{202E}'     // bidi 埋め込み・上書き
        | '\u{2060}'..='\u{2064}'     // word joiner 〜 invisible plus
        | '\u{2066}'..='\u{2069}'     // bidi isolate
        | '\u{FEFF}'                  // zero width no-break space (BOM)
        | '\u{FFF9}'..='\u{FFFB}'     // interlinear annotation
    )
}

/// 濁点・半濁点の種別。結合形（U+3099 / U+309A）と単独形（U+309B / U+309C）、
/// および半角形（U+FF9E / U+FF9F）を同じものとして扱う。
#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum VoicedMark {
    Dakuten,
    Handakuten,
}

pub(crate) fn voiced_mark(ch: char) -> Option<VoicedMark> {
    match ch {
        '\u{3099}' | '\u{309B}' | '\u{FF9E}' => Some(VoicedMark::Dakuten),
        '\u{309A}' | '\u{309C}' | '\u{FF9F}' => Some(VoicedMark::Handakuten),
        _ => None,
    }
}

/// ひらがなへ畳んだあとの字に濁点を合成する。合成できない組み合わせは None。
pub(crate) fn compose_voiced(base: char, mark: VoicedMark) -> Option<char> {
    const DAKUTEN: &str = "かきくけこさしすせそたちつてとはひふへほうわゐゑを";
    const DAKUTEN_TO: &str = "がぎぐげござじずぜぞだぢづでどばびぶべぼゔわゐゑを";
    const HANDAKUTEN: &str = "はひふへほ";
    const HANDAKUTEN_TO: &str = "ぱぴぷぺぽ";

    let (from, to) = match mark {
        VoicedMark::Dakuten => (DAKUTEN, DAKUTEN_TO),
        VoicedMark::Handakuten => (HANDAKUTEN, HANDAKUTEN_TO),
    };
    let index = from.chars().position(|c| c == base)?;
    to.chars().nth(index)
}

/// 1 文字の畳み込み。半角カナは 1 文字へ、それ以外も 1 文字へ写す。
/// 戻り値を配列にしているのは、将来 1 対多の写像を足せるようにするため。
pub(crate) fn fold_char(ch: char) -> [char; 1] {
    let folded = match ch {
        // 全角英数・記号 → 半角
        '\u{FF01}'..='\u{FF5E}' => char::from_u32(ch as u32 - 0xFF01 + 0x21).unwrap_or(ch),
        // 全角空白 → 半角空白
        '\u{3000}' => ' ',
        // カタカナ → ひらがな（長音符 U+30FC と中黒は写さない）
        '\u{30A1}'..='\u{30F6}' => char::from_u32(ch as u32 - 0x60).unwrap_or(ch),
        // 半角カナ → ひらがな
        '\u{FF61}'..='\u{FF9D}' => halfwidth_kana(ch),
        // Latin-1 の発音区別符号を落とす
        '\u{00C0}'..='\u{024F}' => strip_latin_diacritic(ch),
        other => other,
    };
    [folded]
}

/// 半角カナ（U+FF61〜U+FF9D）を写すひらがな。濁点は別文字なので清音だけ。
const HALFWIDTH_KANA: [char; 61] = [
    '。', '「', '」', '、', '・', 'を', 'ぁ', 'ぃ', 'ぅ', 'ぇ', 'ぉ', 'ゃ', 'ゅ', 'ょ', 'っ', 'ー',
    'あ', 'い', 'う', 'え', 'お', 'か', 'き', 'く', 'け', 'こ', 'さ', 'し', 'す', 'せ', 'そ', 'た',
    'ち', 'つ', 'て', 'と', 'な', 'に', 'ぬ', 'ね', 'の', 'は', 'ひ', 'ふ', 'へ', 'ほ', 'ま', 'み',
    'む', 'め', 'も', 'や', 'ゆ', 'よ', 'ら', 'り', 'る', 'れ', 'ろ', 'わ', 'ん',
];

/// Latin-1 Supplement（U+00C0〜U+00FF）の基底文字。
const LATIN1_BASE: [char; 64] = [
    'A', 'A', 'A', 'A', 'A', 'A', 'A', 'C', 'E', 'E', 'E', 'E', 'I', 'I', 'I', 'I', 'D', 'N', 'O',
    'O', 'O', 'O', 'O', '×', 'O', 'U', 'U', 'U', 'U', 'Y', 'T', 's', 'a', 'a', 'a', 'a', 'a', 'a',
    'a', 'c', 'e', 'e', 'e', 'e', 'i', 'i', 'i', 'i', 'd', 'n', 'o', 'o', 'o', 'o', 'o', '÷', 'o',
    'u', 'u', 'u', 'u', 'y', 't', 'y',
];

/// Latin Extended-A（U+0100〜U+017F）の基底文字。
const LATIN_A_BASE: [char; 128] = [
    'A', 'a', 'A', 'a', 'A', 'a', 'C', 'c', 'C', 'c', 'C', 'c', 'C', 'c', 'D', 'd', 'D', 'd', 'E',
    'e', 'E', 'e', 'E', 'e', 'E', 'e', 'E', 'e', 'G', 'g', 'G', 'g', 'G', 'g', 'G', 'g', 'H', 'h',
    'H', 'h', 'I', 'i', 'I', 'i', 'I', 'i', 'I', 'i', 'I', 'i', 'I', 'i', 'J', 'j', 'K', 'k', 'k',
    'L', 'l', 'L', 'l', 'L', 'l', 'L', 'l', 'L', 'l', 'N', 'n', 'N', 'n', 'N', 'n', 'n', 'N', 'n',
    'O', 'o', 'O', 'o', 'O', 'o', 'O', 'o', 'R', 'r', 'R', 'r', 'R', 'r', 'S', 's', 'S', 's', 'S',
    's', 'S', 's', 'T', 't', 'T', 't', 'T', 't', 'U', 'u', 'U', 'u', 'U', 'u', 'U', 'u', 'U', 'u',
    'U', 'u', 'W', 'w', 'Y', 'y', 'Y', 'Z', 'z', 'Z', 'z', 'Z', 'z', 's',
];

/// 半角カナをひらがなへ写す。濁点は別文字として届くので、ここでは清音だけを返す。
fn halfwidth_kana(ch: char) -> char {
    let index = (ch as u32 - 0xFF61) as usize;
    HALFWIDTH_KANA.get(index).copied().unwrap_or(ch)
}

/// Latin-1 Supplement と Latin Extended-A の発音区別符号を落とす。
/// 表は基底文字だけを並べたもので、範囲の順序に対応する。
fn strip_latin_diacritic(ch: char) -> char {
    let code = ch as u32;
    if (0x00C0..=0x00FF).contains(&code) {
        LATIN1_BASE
            .get((code - 0x00C0) as usize)
            .copied()
            .unwrap_or(ch)
    } else if (0x0100..=0x017F).contains(&code) {
        LATIN_A_BASE
            .get((code - 0x0100) as usize)
            .copied()
            .unwrap_or(ch)
    } else {
        ch
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // 明示的な取り込みは、`use super::*` の同名（3 引数の `quality`）より優先される
    use super::{pack_all, quality_of as quality};

    #[test]
    fn the_character_mask_never_rejects_a_real_match() {
        let candidates = [
            "excel",
            "visual studio code",
            "readme.md",
            "生産計画.xlsx",
            "ぷろじぇくと plan 2026",
            "システム_設定-1",
            "résumé",
            "a",
            "",
        ];
        let queries = [
            "exc", "vsc", "code", "readme", "計画", "xlsx", "ぷろ", "plan", "2026", "_設", "-1",
            "e", "ex", "sistem", "zzz", "resume",
        ];
        for candidate in candidates {
            let alias = Alias::name(candidate);
            for query in queries {
                let query = Query::new(query);
                let masked = alias.mask & query.need == query.need;
                if match_normalized(&query, &alias.text).is_some() {
                    assert!(masked, "{:?} / {:?}", query.text(), alias.text);
                }
                let (packed, texts) = pack_all(std::slice::from_ref(&alias));
                assert_eq!(
                    match_alias(&query, &packed[0], &texts).is_some(),
                    match_normalized(&query, &alias.text).is_some()
                );
            }
        }
    }

    #[test]
    fn a_packed_alias_is_twelve_bytes() {
        // 位置・文字集合・長さ+役割/緩さ/ASCII の 3 語で 12 バイト（索引のメモリ＆キャッシュ帯域削減）
        assert_eq!(std::mem::size_of::<PackedAlias>(), 12);
    }

    #[test]
    fn a_packed_alias_reads_back_its_text() {
        let aliases = [
            Alias::name("Excel"),
            Alias::translation("エクセル"),
            Alias::technical(""),
            Alias::user_alias("ｾｲｻﾝ"),
        ];
        let (packed, texts) = pack_all(&aliases);
        for (alias, packed) in aliases.iter().zip(&packed) {
            assert_eq!(packed.text(&texts), &*alias.text);
            assert_eq!(packed.len(), alias.text.len());
            assert_eq!(packed.role(), alias.role);
            assert_eq!(packed.looseness(), alias.looseness);
        }
    }

    #[test]
    fn folding_tables_match_their_string_definitions() {
        let half: Vec<char> = "。「」、・をぁぃぅぇぉゃゅょっーあいうえおかきくけこさしすせそたちつてとなにぬねのはひふへほまみむめもやゆよらりるれろわん".chars().collect();
        assert_eq!(HALFWIDTH_KANA.to_vec(), half);
        let latin1: Vec<char> = "AAAAAAACEEEEIIIIDNOOOOO×OUUUUYTsaaaaaaaceeeeiiiidnooooo÷ouuuuyty"
            .chars()
            .collect();
        assert_eq!(LATIN1_BASE.to_vec(), latin1);
        let latin_a: Vec<char> = "AaAaAaCcCcCcCcDdDdEeEeEeEeEeGgGgGgGgHhHhIiIiIiIiIiIiJjKkkLlLlLlLlLlNnNnNnnNnOoOoOoOoRrRrRrSsSsSsSsTtTtTtUuUuUuUuUuUuWwYyYZzZzZzs".chars().collect();
        assert_eq!(LATIN_A_BASE.to_vec(), latin_a);
    }

    fn tier_of(query: &str, candidate: &str) -> Option<Tier> {
        match_candidate(&Query::new(query), candidate).map(|m| m.tier)
    }

    #[test]
    fn tiers_are_recognised_in_order() {
        assert_eq!(tier_of("excel", "Excel"), Some(Tier::Exact));
        assert_eq!(tier_of("exc", "Excel"), Some(Tier::Prefix));
        assert_eq!(tier_of("code", "Visual Studio Code"), Some(Tier::WordStart));
        assert_eq!(tier_of("sual", "Visual Studio"), Some(Tier::Substring));
        assert_eq!(
            tier_of("vsc", "Visual Studio Code"),
            Some(Tier::Subsequence)
        );
        assert_eq!(tier_of("zzz", "Excel"), None);
    }

    #[test]
    fn ascii_icontains_agrees_with_folding_first() {
        let cases = [
            (r"C:\Windows\System32\notepad.exe", "NOTEPAD"),
            (r"C:\Windows\System32\notepad.exe", "system32"),
            (r"C:\Windows", "windows"),
            (r"C:\Windows", "linux"),
            ("abc", "abcd"),
            ("abc", ""),
        ];
        for (hay, needle) in cases {
            let folded_hit = normalize(hay).contains(&normalize(needle));
            assert_eq!(
                ascii_icontains(hay.as_bytes(), needle.as_bytes()),
                folded_hit,
                "{hay} / {needle}"
            );
        }
    }

    #[test]
    fn normalize_into_reuses_its_buffer() {
        let mut buf = String::new();
        normalize_into("ＥＸＣＥＬ", &mut buf);
        assert_eq!(buf, "excel");
        normalize_into("ｾｲｻﾝ", &mut buf);
        assert_eq!(buf, "せいさん", "前の内容が残らない");
        normalize_into("", &mut buf);
        assert_eq!(buf, "");
    }

    #[test]
    fn the_ascii_walk_agrees_with_the_char_walk() {
        let cases = [
            ("vsc", "visual studio code"),
            ("abc", "a-b-c"),
            ("abc", "aabbcc"),
            ("x", "x"),
            ("xyz", "x y z"),
            ("ex", "explorer.exe"),
            ("pf", "program files (x86)"),
            ("abc", "cba"),
        ];
        for (q, c) in cases {
            let chars: Vec<char> = q.chars().collect();
            assert_eq!(
                subsequence_score_ascii(q.as_bytes(), c.as_bytes()),
                subsequence_score(&chars, c),
                "{q} / {c}"
            );
        }
    }

    #[test]
    fn word_start_needs_a_non_alphanumeric_before_it() {
        assert_eq!(tier_of("plan", "生産-plan"), Some(Tier::WordStart));
        assert_eq!(tier_of("lan", "生産-plan"), Some(Tier::Substring));
    }

    #[test]
    fn empty_query_matches_everything_without_claiming_a_cell() {
        let q = Query::new("");
        assert!(q.is_empty());
        assert_eq!(
            match_candidate(&q, "何でも").map(|m| m.tier),
            Some(Tier::Exact)
        );
        assert_eq!(quality(&q, &[Alias::name("何でも")]), Some(0));
    }

    // --- 正規化 ---

    #[test]
    fn normalize_folds_width_case_and_kana() {
        assert_eq!(normalize("ＥＸＣＥＬ"), "excel");
        assert_eq!(normalize("Excel"), "excel");
        assert_eq!(normalize("セイサン"), "せいさん");
        assert_eq!(normalize("ｾｲｻﾝ"), "せいさん");
        assert_eq!(normalize("　"), " ");
    }

    #[test]
    fn normalize_composes_voiced_marks_from_every_form() {
        // 合成済み・結合形・半角形が同じキーになる
        assert_eq!(normalize("ガ"), "が");
        assert_eq!(normalize("か\u{3099}"), "が");
        assert_eq!(normalize("ｶﾞ"), "が");
        assert_eq!(normalize("ﾊﾟｽ"), "ぱす");
        assert_eq!(normalize("パス"), "ぱす");
    }

    #[test]
    fn normalize_keeps_dakuten_distinct() {
        // 濁点は落とさない。「ハンド」と「バンド」は別物
        assert_ne!(normalize("ハンド"), normalize("バンド"));
    }

    #[test]
    fn normalize_drops_invisible_format_characters() {
        assert_eq!(normalize("Ex\u{200B}cel"), "excel");
        assert_eq!(normalize("\u{FEFF}Excel\u{202E}"), "excel");
    }

    #[test]
    fn normalize_strips_latin_diacritics() {
        assert_eq!(normalize("Café"), "cafe");
        assert_eq!(normalize("naïve"), "naive");
        assert_eq!(normalize("Łódź"), "lodz");
    }

    #[test]
    fn normalize_is_locale_independent_for_dotted_i() {
        // トルコ語の畳み込みなら "ı" になり、保存済みの学習キーが壊れる
        assert_eq!(normalize("INDEX"), "index");
    }

    // --- セル表 ---

    /// P1 と P3 は定数だけで決まるのでコンパイル時に固定してある（本体の `const _` を参照）。
    /// ここでは表の実際の値から測り直し、「どのセルが防火壁の上下にいるか」を固定する。
    #[test]
    fn p1_no_unprotected_cell_can_reach_the_floor() {
        let floor = cell(Role::Name, Tier::Exact).expect("name · exact");
        let highest_unprotected = all_cells()
            .into_iter()
            .map(|(_, _, v)| v)
            .filter(|&v| v < floor)
            .max()
            .expect("保護されないセルがある");
        assert!(
            floor > highest_unprotected + SHAPE_SPAN + MAX_USAGE,
            "P1: {floor} > {highest_unprotected} + {SHAPE_SPAN} + {MAX_USAGE}"
        );
    }

    #[test]
    fn p2_adjacent_cells_are_further_apart_than_shape() {
        let mut values: Vec<i32> = all_cells().into_iter().map(|(_, _, v)| v).collect();
        values.sort_unstable();
        values.dedup();
        let min_gap = values
            .windows(2)
            .map(|w| w[1] - w[0])
            .min()
            .expect("セルが 2 つ以上ある");
        assert!(min_gap > SHAPE_SPAN, "P2: {min_gap} > {SHAPE_SPAN}");
    }

    #[test]
    fn p3_the_weakest_shown_cell_can_learn_to_the_top_of_the_pool() {
        let floor = cell(Role::Name, Tier::Exact).expect("name · exact");
        let unprotected: Vec<i32> = all_cells()
            .into_iter()
            .map(|(_, _, v)| v)
            .filter(|&v| v < floor)
            .collect();
        let weakest = *unprotected.iter().min().expect("最も弱いセル");
        let strongest = *unprotected.iter().max().expect("最も強いセル");
        assert!(
            weakest + MAX_USAGE > strongest + SHAPE_SPAN,
            "P3: {weakest} + {MAX_USAGE} > {strongest} + {SHAPE_SPAN}"
        );
    }

    fn all_roles() -> [Role; 5] {
        [
            Role::Technical,
            Role::Owner,
            Role::Translation,
            Role::Name,
            Role::UserAlias,
        ]
    }

    fn all_tiers() -> [Tier; 5] {
        [
            Tier::Exact,
            Tier::Prefix,
            Tier::WordStart,
            Tier::Substring,
            Tier::Subsequence,
        ]
    }

    fn all_cells() -> Vec<(Role, Tier, i32)> {
        let mut out = Vec::new();
        for role in all_roles() {
            for tier in all_tiers() {
                if let Some(v) = cell(role, tier) {
                    out.push((role, tier, v));
                }
            }
        }
        out
    }

    #[test]
    fn cells_decrease_along_both_axes() {
        // 役割を固定して段階をたどると単調減少
        for role in all_roles() {
            let values: Vec<i32> = all_tiers().iter().filter_map(|&t| cell(role, t)).collect();
            assert!(
                values.windows(2).all(|w| w[0] > w[1]),
                "役割 {role:?} で単調減少していない: {values:?}"
            );
        }
        // 段階を固定して役割をたどると単調増加（Technical → UserAlias の順）
        for tier in all_tiers() {
            let values: Vec<i32> = all_roles().iter().filter_map(|&r| cell(r, tier)).collect();
            assert!(
                values.windows(2).all(|w| w[0] < w[1]),
                "段階 {tier:?} で単調増加していない: {values:?}"
            );
        }
    }

    #[test]
    fn cells_are_unique() {
        let mut values: Vec<i32> = all_cells().into_iter().map(|(_, _, v)| v).collect();
        let before = values.len();
        values.sort_unstable();
        values.dedup();
        assert_eq!(values.len(), before, "同じ値のセルがある");
    }

    #[test]
    fn looseness_refuses_every_cell_that_does_not_exist() {
        for role in all_roles() {
            for tier in all_tiers() {
                if cell(role, tier).is_none() {
                    assert!(
                        !role.looseness().accepts(tier) || role == Role::UserAlias,
                        "{role:?} × {tier:?} はセルが無いのに到達できる"
                    );
                }
            }
        }
    }

    #[test]
    fn shape_never_leaves_its_cell() {
        for role in all_roles() {
            for tier in all_tiers() {
                let m = Match {
                    tier,
                    offset: 0,
                    query_len: 8,
                    candidate_len: 8,
                    spread: reference_spread(8),
                    boundary_end: true,
                };
                let s = shape(&m);
                assert!((0..=SHAPE_SPAN).contains(&s), "{role:?} {tier:?} shape={s}");
            }
        }
    }

    // --- quality ---

    #[test]
    fn strongest_alias_wins() {
        let fields = vec![
            Alias::technical("excel.exe"),
            Alias::name("Microsoft Excel"),
            Alias::translation("エクセル"),
        ];
        let q = Query::new("excel");
        // 空白の直後なので name の wordStart（2_400）。technical の prefix（900）より強い
        let score = quality(&q, &fields).expect("当たる");
        assert!(
            (2_400..=2_400 + SHAPE_SPAN).contains(&score),
            "wordStart のセルに入る: score={score}"
        );
    }

    #[test]
    fn stem_boundary_ranks_file_stem_above_longer_prefix_word() {
        let q = Query::new("readme");
        let s_stem = quality(&q, &[Alias::name("README.md")]).unwrap();
        let s_plural = quality(&q, &[Alias::name("readmes.md")]).unwrap();
        let s_digit = quality(&q, &[Alias::name("readme1.c")]).unwrap();
        assert!(
            s_stem > s_plural && s_stem > s_digit,
            "stem={s_stem} should beat plural={s_plural} and digit={s_digit}"
        );
    }

    #[test]
    fn bloom_char_mask_differentiates_japanese_and_digits_soundly() {
        let m_mitsumori = char_mask(&normalize("見積書_2026.pdf"));
        let q_mitsumori = Query::new("見積");
        let q_2026 = Query::new("2026");
        let q_other_jp = Query::new("議事録");
        let q_other_year = Query::new("1999");
        // Soundness: every true match passes the mask.
        assert_eq!(m_mitsumori & q_mitsumori.need, q_mitsumori.need);
        assert_eq!(m_mitsumori & q_2026.need, q_2026.need);
        // Selectivity: distinct Japanese/digit strings differ in bloom bits.
        assert_ne!(q_mitsumori.need, q_other_jp.need);
        assert_ne!(q_2026.need, q_other_year.need);
    }

    #[test]
    fn literal_roles_reject_subsequence() {
        let fields = vec![Alias::technical("com.example.photos")];
        // 部分列としては当たるが technical は literal なので拒否される
        assert_eq!(quality(&Query::new("cop"), &fields), None);
    }

    #[test]
    fn user_alias_earns_its_cell_only_from_the_start() {
        let anchored = vec![Alias::user_alias("けいさん")];
        let from_start = quality(&Query::new("けいさん"), &anchored).expect("当たる");
        assert!(from_start >= 7_000, "完全一致の別名: {from_start}");

        let inside = quality(&Query::new("いさん"), &anchored).expect("当たる");
        // 内側の一致は translation の substring（1_200）として扱われる
        assert!(
            (1_200..1_200 + SHAPE_SPAN).contains(&inside),
            "内側の一致: {inside}"
        );
    }

    #[test]
    fn exact_name_outranks_every_weaker_match_at_maximum_usage() {
        let exact = quality(&Query::new("excel"), &[Alias::name("Excel")]).expect("当たる");
        let weaker = quality(
            &Query::new("excel"),
            &[Alias::user_alias("excel reports 2026")],
        )
        .expect("当たる");
        assert!(
            exact > weaker + MAX_USAGE,
            "P1 の動作確認: {exact} > {weaker} + {MAX_USAGE}"
        );
    }

    #[test]
    fn japanese_name_matches_across_scripts_and_width() {
        let fields = vec![Alias::name("生産計画セイサン")];
        assert!(quality(&Query::new("ｾｲｻﾝ"), &fields).is_some());
        assert!(quality(&Query::new("せいさん"), &fields).is_some());
        assert!(quality(&Query::new("生産"), &fields).is_some());
    }
}
