//! 検索語と絞り込み条件の解析。I/O を持たない。
//!
//! Everything 互換の検索式（空白 = AND、`|` = OR、`!` = NOT、`< >` = まとまり、引用符、ワイルドカード、
//! 修飾子と関数）を解析する。OR は AND より先に結びつく。ADR-0013 / ADR-0132。
//!
//! 結果は 2 つに分かれる。ほかの語と AND で結ばれた素の語は `text` に集め、従来の関連度で採点する。
//! それ以外（否定・OR・引用符・ワイルドカード・サイズ・日付など）は `expr` の絞り込みにする。
//! 絞り込みは並びを変えない（ADR-0013）。

use crate::index::ItemKind;
use crate::syntax::{
    self, Cond, DateField, Expr, Pred, StrOp, StrPred, Target, parse_attributes, parse_date,
    parse_size,
};

#[derive(Debug, PartialEq, Eq)]
pub struct ParsedQuery<'a> {
    pub text: std::borrow::Cow<'a, str>,
    /// 空なら種別で絞らない。複数あればどれかに当たれば残す。
    pub kinds: Vec<ItemKind>,
    /// 小文字、先頭の点なし。空なら拡張子で絞らない。複数あればどれかに当たれば残す。
    pub extensions: Vec<String>,
    pub match_path: bool,
    pub filtered: bool,
    /// 種別・拡張子以外の絞り込み（AND で結ぶ）。無ければ None。
    pub expr: Option<Expr>,
}

impl ParsedQuery<'_> {
    fn plain(raw: &str) -> ParsedQuery<'_> {
        ParsedQuery {
            text: raw.into(),
            kinds: Vec::new(),
            extensions: Vec::new(),
            match_path: raw.contains(['\\', '/']),
            filtered: false,
            expr: None,
        }
    }
}

// 種類ごとの拡張子（小文字、点なし）。`Friday.Core/Palette/FileSearch.cs` の種類の絞り込みと同じ表。
const DOCUMENTS: &[&str] = &[
    "txt", "md", "csv", "tsv", "log", "rtf", "pdf", "xps", "oxps", "doc", "docx", "docm", "dot",
    "dotx", "xls", "xlsx", "xlsm", "xlsb", "xlt", "xltx", "ppt", "pptx", "pptm", "pps", "ppsx",
    "odt", "ods", "odp", "json", "xml", "html", "htm",
];
const IMAGES: &[&str] = &[
    "png", "jpg", "jpeg", "jfif", "gif", "bmp", "tif", "tiff", "webp", "heic", "heif", "avif",
    "ico", "svg", "dng", "cr2", "nef", "arw",
];
const AUDIO: &[&str] = &[
    "mp3", "wav", "wma", "m4a", "aac", "flac", "ogg", "opus", "aif", "aiff", "mid", "midi",
];
const VIDEO: &[&str] = &[
    "mp4", "m4v", "mov", "avi", "wmv", "mkv", "webm", "mpg", "mpeg", "3gp", "ts", "mts", "m2ts",
];
const ARCHIVES: &[&str] = &[
    "zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst", "cab", "lzh",
];
const PROGRAMS: &[&str] = &["exe", "msi", "bat", "cmd", "com", "ps1", "scr"];

fn exts(list: &[&str]) -> Vec<String> {
    list.iter().map(|e| (*e).to_owned()).collect()
}

/// Everything のマクロ（`image:` など）と Windows の種類（`kind:picture` など）が指す拡張子。
fn class_extensions(name: &str) -> Option<&'static [&'static str]> {
    Some(match name {
        "doc" | "document" | "documents" => DOCUMENTS,
        "image" | "picture" | "pictures" | "photo" => IMAGES,
        "audio" | "music" | "song" => AUDIO,
        "video" | "movie" => VIDEO,
        "zip" | "archive" | "compressed" => ARCHIVES,
        "exe" | "program" | "executable" => PROGRAMS,
        _ => return None,
    })
}

fn kind(value: &str) -> Option<ItemKind> {
    match value {
        "app" => Some(ItemKind::Application),
        "file" => Some(ItemKind::File),
        "folder" => Some(ItemKind::Folder),
        "cmd" => Some(ItemKind::Command),
        "link" => Some(ItemKind::Quicklink),
        "snip" => Some(ItemKind::Snippet),
        _ => None,
    }
}

/// `app,file` のようなカンマ区切り。1 つでも知らない値があれば演算子として扱わない。
fn kind_list(value: &str) -> Option<Vec<ItemKind>> {
    let mut kinds = Vec::new();
    for part in value.split(',') {
        let k = kind(part)?;
        if !kinds.contains(&k) {
            kinds.push(k);
        }
    }
    Some(kinds)
}

/// `png,.jpg` / `xlsx;pdf` のような区切り。先頭の点は省略可。空や区切り文字を含む値があれば演算子として扱わない。
fn extension_list(value: &str) -> Option<Vec<String>> {
    let mut extensions = Vec::new();
    for part in value.split([',', ';']) {
        let part = part.trim_start_matches('.');
        if part.is_empty() || part.contains(['.', '\\', '/', '*', '?']) {
            return None;
        }
        let part = part.to_lowercase();
        if !extensions.contains(&part) {
            extensions.push(part);
        }
    }
    Some(extensions)
}

// ---------- 字句 ----------

#[derive(Debug, Clone)]
struct Word {
    text: String,
    /// 先頭が引用符。演算子や関数として読まない
    lead_quoted: bool,
    /// 引用符を含む
    quoted: bool,
}

#[derive(Debug, Clone)]
enum Tok {
    Open,
    Close,
    Or {
        /// `OR` という語から作った（前後に項が無ければ語に戻す）
        word: bool,
    },
    Not {
        word: bool,
    },
    Word(Word),
}

/// `size:` のように関数の名前と比較の記号まで読んだ語か。この後ろの `<` `>` は比較の記号。
fn in_function_value(current: &str) -> bool {
    let Some((name, rest)) = current.split_once(':') else {
        return false;
    };
    !name.is_empty()
        && name.chars().all(|c| c.is_ascii_alphabetic() || c == '-')
        && rest.chars().all(|c| matches!(c, '<' | '>' | '=' | '!'))
}

fn lex(raw: &str) -> Vec<Tok> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let (mut lead_quoted, mut quoted, mut in_quotes) = (false, false, false);
    let mut depth = 0usize;

    fn flush(
        tokens: &mut Vec<Tok>,
        current: &mut String,
        lead_quoted: &mut bool,
        quoted: &mut bool,
    ) {
        if current.is_empty() && !*quoted {
            return;
        }
        let text = std::mem::take(current);
        let plain = !*quoted;
        tokens.push(match text.as_str() {
            "OR" if plain => Tok::Or { word: true },
            "NOT" if plain => Tok::Not { word: true },
            "AND" if plain => {
                *lead_quoted = false;
                *quoted = false;
                return;
            }
            _ => Tok::Word(Word {
                text,
                lead_quoted: *lead_quoted,
                quoted: *quoted,
            }),
        });
        *lead_quoted = false;
        *quoted = false;
    }

    for ch in raw.chars() {
        if in_quotes {
            if ch == '"' {
                in_quotes = false;
            } else {
                current.push(ch);
            }
            continue;
        }
        match ch {
            '"' => {
                if current.is_empty() {
                    lead_quoted = true;
                }
                quoted = true;
                in_quotes = true;
            }
            c if c.is_whitespace() => {
                flush(&mut tokens, &mut current, &mut lead_quoted, &mut quoted)
            }
            '|' => {
                flush(&mut tokens, &mut current, &mut lead_quoted, &mut quoted);
                tokens.push(Tok::Or { word: false });
            }
            '!' if current.is_empty() && !quoted => tokens.push(Tok::Not { word: false }),
            '<' if current.is_empty() && !quoted => {
                depth += 1;
                tokens.push(Tok::Open);
            }
            '>' if depth > 0 && !in_function_value(&current) => {
                flush(&mut tokens, &mut current, &mut lead_quoted, &mut quoted);
                depth -= 1;
                tokens.push(Tok::Close);
            }
            c => current.push(c),
        }
    }
    flush(&mut tokens, &mut current, &mut lead_quoted, &mut quoted);

    // 前後に項が無い `OR` / `NOT` は語に戻す（「NOT」と打ちかけただけで一覧が消えないように）
    let operand = |t: Option<&Tok>| matches!(t, Some(Tok::Word(_) | Tok::Open | Tok::Not { .. }));
    for i in 0..tokens.len() {
        let revert = match tokens[i] {
            Tok::Not { word: true } => !operand(tokens.get(i + 1)),
            Tok::Or { word: true } => {
                let before = i
                    .checked_sub(1)
                    .and_then(|j| tokens.get(j))
                    .is_some_and(|t| matches!(t, Tok::Word(_) | Tok::Close));
                !(before && operand(tokens.get(i + 1)))
            }
            _ => false,
        };
        if revert {
            let text = if matches!(tokens[i], Tok::Not { .. }) {
                "NOT"
            } else {
                "OR"
            };
            tokens[i] = Tok::Word(Word {
                text: text.to_owned(),
                lead_quoted: false,
                quoted: false,
            });
        }
    }
    tokens
}

// ---------- 構文 ----------

#[derive(Debug, Clone)]
enum Node {
    Word(Word),
    And(Vec<Node>),
    Or(Vec<Node>),
    Not(Box<Node>),
}

struct Parser {
    tokens: Vec<Tok>,
    at: usize,
}

impl Parser {
    fn peek(&self) -> Option<&Tok> {
        self.tokens.get(self.at)
    }

    /// 暗黙の AND（空白）。閉じ括弧か末尾まで。
    fn and(&mut self) -> Vec<Node> {
        let mut items = Vec::new();
        while let Some(tok) = self.peek() {
            if matches!(tok, Tok::Close) {
                break;
            }
            if matches!(tok, Tok::Or { .. }) {
                // 先頭や連続の `|` は項が無いので読み捨てる
                self.at += 1;
                continue;
            }
            if let Some(node) = self.or() {
                items.push(node);
            }
        }
        items
    }

    fn or(&mut self) -> Option<Node> {
        let mut items: Vec<Node> = self.unary().into_iter().collect();
        while matches!(self.peek(), Some(Tok::Or { .. })) {
            self.at += 1;
            items.extend(self.unary());
        }
        match items.len() {
            0 => None,
            1 => items.pop(),
            _ => Some(Node::Or(items)),
        }
    }

    fn unary(&mut self) -> Option<Node> {
        match self.peek()?.clone() {
            Tok::Not { .. } => {
                self.at += 1;
                self.unary().map(|n| Node::Not(Box::new(n)))
            }
            Tok::Open => {
                self.at += 1;
                let inner = self.and();
                if matches!(self.peek(), Some(Tok::Close)) {
                    self.at += 1;
                }
                (!inner.is_empty()).then_some(Node::And(inner))
            }
            Tok::Word(word) => {
                self.at += 1;
                Some(Node::Word(word))
            }
            // 項の無い位置の `|` と `>` は読み捨てる
            Tok::Or { .. } | Tok::Close => None,
        }
    }
}

// ---------- 語の解釈 ----------

#[derive(Default)]
struct Mods {
    case: bool,
    path: bool,
    whole: bool,
    whole_word: bool,
    start: bool,
    end: bool,
    only: Option<ItemKind>,
}

enum Term {
    /// 何も足さない（`case:` だけなど）
    Nothing,
    /// 採点に使う素の語。`path` は `path:` の指定
    Plain {
        text: String,
        path: bool,
    },
    /// 絞り込み。`score` は採点にも使う語（打った語そのもの）、`path` は `path:` の指定
    Filter {
        expr: Expr,
        score: Option<String>,
        path: bool,
    },
    Kinds(Vec<ItemKind>),
    Exts(Vec<String>),
}

fn canonical(name: &str) -> Option<String> {
    (!name.is_empty() && name.chars().all(|c| c.is_ascii_alphabetic() || c == '-'))
        .then(|| name.to_ascii_lowercase().replace('-', ""))
}

fn date_field(key: &str) -> Option<DateField> {
    Some(match key {
        "dm" | "datemodified" | "modified" | "date" => DateField::Modified,
        "dc" | "datecreated" | "created" => DateField::Created,
        "da" | "dateaccessed" | "accessed" => DateField::Accessed,
        _ => return None,
    })
}

fn pred(p: Pred) -> Expr {
    Expr::Pred(p)
}

/// `kind:` の値。索引の種別だけなら `Kinds`、Windows の種類（document / picture など）を含むなら絞り込み。
fn kind_term(value: &str) -> Option<Term> {
    if let Some(kinds) = kind_list(value) {
        return Some(Term::Kinds(kinds));
    }
    let mut branches = Vec::new();
    for part in value.split([',', ';']) {
        let part = part.to_lowercase();
        if let Some(k) = kind(&part) {
            branches.push(pred(Pred::Kinds(vec![k])));
        } else {
            let list = class_extensions(&part)?;
            branches.push(pred(Pred::Exts(exts(list))));
        }
    }
    Some(Term::Filter {
        expr: if branches.len() == 1 {
            branches.remove(0)
        } else {
            Expr::Or(branches)
        },
        score: None,
        path: false,
    })
}

/// `name:value` の関数。値が不正なら None（語としてそのまま扱う）。
fn function(key: &str, rest: &str) -> Option<Term> {
    let filter = |expr: Expr| Term::Filter {
        expr,
        score: None,
        path: false,
    };
    match key {
        "ext" | "extension" => extension_list(rest).map(Term::Exts),
        "kind" => kind_term(rest),
        "size" => parse_size(rest).map(|c: Cond| filter(pred(Pred::Size(c)))),
        "attrib" | "attributes" | "attr" => {
            parse_attributes(rest).map(|mask| filter(pred(Pred::Attr(mask))))
        }
        "parent" => {
            let dir = rest.trim_end_matches(['\\', '/']);
            (!dir.is_empty()).then(|| {
                let mut folded = String::new();
                crate::relevance::normalize_into(&dir.replace('/', "\\"), &mut folded);
                filter(pred(Pred::Parent(folded)))
            })
        }
        _ if date_field(key).is_some() => {
            let field = date_field(key)?;
            parse_date(rest).map(|spec| {
                filter(pred(Pred::Date {
                    field,
                    spec,
                    cond: None,
                }))
            })
        }
        // マクロ（`image:` など）は `ext:` と違い、ほかの指定と AND で結ぶ
        _ if rest.is_empty() => {
            class_extensions(key).map(|list| filter(pred(Pred::Exts(exts(list)))))
        }
        _ => None,
    }
}

fn str_pred(op: StrOp, value: &str, mods: &Mods, force_path: bool) -> StrPred {
    let target = if mods.path || force_path || value.contains(['\\', '/']) {
        Target::Path
    } else {
        Target::Name
    };
    StrPred::new(op, target, mods.case, value)
}

/// `5*3` や `12*(3+4)` のような式。ランチャーでは計算の入力で、ワイルドカードの検索ではない。
/// 文字を含まず、すべての `*` が数字か括弧にはさまれているものだけ。`*2024*` や `1*.txt` は対象外。
fn looks_like_arithmetic(text: &str) -> bool {
    let chars: Vec<char> = text.chars().collect();
    !chars.iter().any(|c| c.is_alphabetic())
        && chars.iter().enumerate().all(|(i, &c)| {
            c != '*'
                || (i > 0
                    && i + 1 < chars.len()
                    && (chars[i - 1].is_ascii_digit() || chars[i - 1] == ')')
                    && (chars[i + 1].is_ascii_digit() || chars[i + 1] == '('))
        })
}

fn interpret(word: &Word) -> Term {
    let literal = |text: &str| Term::Plain {
        text: text.to_owned(),
        path: false,
    };
    let mut text = word.text.as_str();
    let mut mods = Mods::default();
    if !word.lead_quoted {
        while let Some((name, rest)) = text.split_once(':') {
            let Some(key) = canonical(name) else { break };
            match key.as_str() {
                "case" => mods.case = true,
                "nocase" => mods.case = false,
                "path" => mods.path = true,
                "whole" | "wholefilename" | "wfn" | "entire" | "exact" => mods.whole = true,
                "ww" | "wholeword" | "wholewords" => mods.whole_word = true,
                "startwith" => mods.start = true,
                "endwith" => mods.end = true,
                "wildcards" => {}
                "file" => mods.only = Some(ItemKind::File),
                "folder" => mods.only = Some(ItemKind::Folder),
                // 正規表現は依存の承認待ち（ADR-0132）。語としてそのまま探す
                "regex" => return literal(&word.text),
                _ => match function(&key, rest) {
                    Some(term) => return with_only(term, &mods),
                    None => break,
                },
            }
            text = rest;
        }
    }
    if text.is_empty() {
        return match mods.only {
            Some(k) => Term::Kinds(vec![k]),
            None => Term::Nothing,
        };
    }

    let wildcard = syntax::has_wildcard(text) && !looks_like_arithmetic(text);
    let (op, score) = if mods.whole {
        (StrOp::Whole, None)
    } else if wildcard {
        (StrOp::Wild, None)
    } else if mods.whole_word {
        (StrOp::WholeWord, None)
    } else if mods.start {
        (StrOp::Prefix, None)
    } else if mods.end {
        (StrOp::Suffix, None)
    } else {
        (StrOp::Contains, Some(text.to_owned()))
    };

    // 素の語（引用符・修飾子なし）は従来どおり関連度で採点する。`path:` だけは照合先を選ぶ
    if !word.quoted && op == StrOp::Contains && !mods.case && mods.only.is_none() {
        return Term::Plain {
            text: text.to_owned(),
            path: mods.path,
        };
    }
    let strp = str_pred(op, text, &mods, false);
    let expr = pred(Pred::Str(strp));
    let expr = match mods.only {
        Some(k) => Expr::And(vec![pred(Pred::Kinds(vec![k])), expr]),
        None => expr,
    };
    Term::Filter {
        expr,
        score,
        path: mods.path,
    }
}

/// `file:` / `folder:` を前に置いた関数（`folder:size:>1mb` など）。
fn with_only(term: Term, mods: &Mods) -> Term {
    let Some(only) = mods.only else { return term };
    let kinds = pred(Pred::Kinds(vec![only]));
    match term {
        Term::Filter { expr, score, path } => Term::Filter {
            expr: Expr::And(vec![kinds, expr]),
            score,
            path,
        },
        Term::Exts(list) => Term::Filter {
            expr: Expr::And(vec![kinds, pred(Pred::Exts(list))]),
            score: None,
            path: false,
        },
        Term::Kinds(list) => Term::Filter {
            expr: Expr::And(vec![kinds, pred(Pred::Kinds(list))]),
            score: None,
            path: false,
        },
        other => other,
    }
}

/// 否定・OR の中の項。採点には使わず、絞り込みの述語にする。
fn nested_expr(term: Term) -> Option<Expr> {
    match term {
        Term::Nothing => None,
        Term::Plain { text, path } => {
            let mods = Mods {
                path,
                ..Mods::default()
            };
            Some(pred(Pred::Str(str_pred(
                StrOp::Contains,
                &text,
                &mods,
                false,
            ))))
        }
        Term::Filter { expr, .. } => Some(expr),
        Term::Kinds(kinds) => Some(pred(Pred::Kinds(kinds))),
        Term::Exts(list) => Some(pred(Pred::Exts(list))),
    }
}

fn node_expr(node: &Node) -> Option<Expr> {
    match node {
        Node::Word(word) => nested_expr(interpret(word)),
        Node::And(items) => collapse(Expr::And, items.iter().filter_map(node_expr).collect()),
        Node::Or(items) => collapse(Expr::Or, items.iter().filter_map(node_expr).collect()),
        Node::Not(inner) => node_expr(inner).map(|e| Expr::Not(Box::new(e))),
    }
}

fn collapse(make: fn(Vec<Expr>) -> Expr, mut items: Vec<Expr>) -> Option<Expr> {
    match items.len() {
        0 => None,
        1 => items.pop(),
        _ => Some(make(items)),
    }
}

/// 集めた結果。最上位の AND の項を順に足す。
#[derive(Default)]
struct Collected {
    words: Vec<String>,
    explicit_path: bool,
    kinds: Vec<ItemKind>,
    extensions: Vec<String>,
    filters: Vec<Expr>,
    any_filter: bool,
}

impl Collected {
    fn add(&mut self, node: &Node) {
        match node {
            // 最上位の `< >` は AND と同じ
            Node::And(items) => items.iter().for_each(|n| self.add(n)),
            Node::Word(word) => match interpret(word) {
                Term::Nothing => {}
                Term::Plain { text, path } => {
                    self.explicit_path |= path;
                    self.words.push(text);
                }
                Term::Filter { expr, score, path } => {
                    self.explicit_path |= path && score.is_some();
                    self.words.extend(score);
                    self.filters.push(expr);
                    self.any_filter = true;
                }
                // 同じ種類の指定を繰り返したら最後を使う（ADR-0013）
                Term::Kinds(kinds) => {
                    self.kinds = kinds;
                    self.any_filter = true;
                }
                Term::Exts(list) => {
                    self.extensions = list;
                    self.any_filter = true;
                }
            },
            Node::Or(_) | Node::Not(_) => {
                if let Some(expr) = node_expr(node) {
                    self.filters.push(expr);
                    self.any_filter = true;
                }
            }
        }
    }
}

fn has_word_operator(raw: &str) -> bool {
    raw.split_whitespace()
        .any(|w| matches!(w, "OR" | "AND" | "NOT"))
}

pub fn parse(raw: &str) -> ParsedQuery<'_> {
    let raw = raw.trim();
    if !raw.contains([':', '"', '|', '!', '*', '?', '<', '>']) && !has_word_operator(raw) {
        return ParsedQuery::plain(raw);
    }

    let mut parser = Parser {
        tokens: lex(raw),
        at: 0,
    };
    let nodes = parser.and();
    let mut collected = Collected::default();
    nodes.iter().for_each(|n| collected.add(n));

    let text = collected.words.join(" ");
    let match_path = collected.explicit_path || text.contains(['\\', '/']);
    let expr = collapse(Expr::And, collected.filters).map(|mut e| {
        e.order_by_cost();
        e
    });
    ParsedQuery {
        text: text.into(),
        kinds: collected.kinds,
        extensions: collected.extensions,
        match_path,
        filtered: collected.any_filter,
        expr,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_filters_and_quoted_words() {
        let q = parse("kind:app ext:.xlsx \"生産 計画\"");
        assert_eq!(q.kinds, vec![ItemKind::Application]);
        assert_eq!(q.extensions, vec!["xlsx"]);
        assert_eq!(q.text, "生産 計画");
        assert_eq!(parse("path:reports").text, "reports");
        assert!(parse("path:reports").match_path);
        assert_eq!(parse("path:\"Program Files\"").text, "Program Files");
        assert!(parse("path:\"Program Files\"").match_path);
        assert_eq!(parse("\"kind:app\"").text, "kind:app");
        assert!(parse("\"kind:app\"").kinds.is_empty());
    }

    #[test]
    fn comma_lists_select_any_of_the_values() {
        let q = parse("kind:file,folder,file ext:PNG,.jpg,png 花");
        assert_eq!(q.kinds, vec![ItemKind::File, ItemKind::Folder]);
        assert_eq!(q.extensions, vec!["png", "jpg"]);
        assert_eq!(q.text, "花");
        assert!(q.filtered);
        assert!(q.expr.is_none());
    }

    #[test]
    fn semicolons_separate_extensions_like_everything() {
        let q = parse("ext:xlsx;pdf 生産");
        assert_eq!(q.extensions, vec!["xlsx", "pdf"]);
        assert_eq!(q.text, "生産");
    }

    #[test]
    fn snippets_have_their_own_kind() {
        let q = parse("kind:snip,link 住所");
        assert_eq!(q.kinds, vec![ItemKind::Snippet, ItemKind::Quicklink]);
        assert_eq!(q.text, "住所");
    }

    #[test]
    fn malformed_lists_remain_search_terms() {
        for text in [
            "kind:app,xyz",
            "kind:app,",
            "ext:png,",
            "ext:png,a/b",
            "ext:,",
        ] {
            let q = parse(text);
            assert_eq!(q.text, text);
            assert!(!q.filtered, "{text}");
        }
    }

    #[test]
    fn unknown_colons_remain_search_terms() {
        for text in [r"C:\work", "http://example.com", "10:30", "ratio 16:9"] {
            let q = parse(text);
            assert_eq!(q.text, text);
            assert!(!q.filtered, "{text}");
            assert!(q.expr.is_none());
        }
    }

    #[test]
    fn plain_words_stay_in_the_scored_text() {
        let q = parse("生産 計画");
        assert_eq!(q.text, "生産 計画");
        assert!(!q.filtered);
        // 否定・OR・ワイルドカードは採点に混ぜない
        let q = parse("生産 !旧 計画");
        assert_eq!(q.text, "生産 計画");
        assert!(q.filtered && q.expr.is_some());
        let q = parse("生産 *.xlsx");
        assert_eq!(q.text, "生産");
        assert!(q.expr.is_some());
        let q = parse("生産 | 発注");
        assert_eq!(q.text, "");
        assert!(q.expr.is_some());
    }

    #[test]
    fn or_binds_tighter_than_and() {
        let q = parse("apple banana | orange");
        // apple は採点に、(banana | orange) は絞り込みに
        assert_eq!(q.text, "apple");
        let Some(Expr::Or(branches)) = q.expr else {
            panic!("OR の絞り込みになる: {:?}", q.expr)
        };
        assert_eq!(branches.len(), 2);
        let q = parse("<apple banana> | orange");
        assert_eq!(q.text, "");
        assert!(matches!(q.expr, Some(Expr::Or(_))));
    }

    #[test]
    fn dangling_operators_are_ignored_while_typing() {
        for (typed, text) in [
            ("生産 |", "生産"),
            ("| 生産", "生産"),
            ("生産 !", "生産"),
            ("<生産", "生産"),
        ] {
            let q = parse(typed);
            assert_eq!(q.text, text, "{typed}");
            assert!(q.expr.is_none(), "{typed}");
        }
        // 大文字の語は、項が無ければ語のまま
        assert_eq!(parse("NOT").text, "NOT");
        assert_eq!(parse("a OR").text, "a OR");
        let q = parse("a OR b");
        assert_eq!(q.text, "");
        assert!(q.expr.is_some());
        let q = parse("a NOT b AND c");
        assert_eq!(q.text, "a c");
        assert!(q.expr.is_some());
    }

    #[test]
    fn comparison_symbols_inside_functions_are_not_groups() {
        let q = parse("size:>10mb dm:<2022 <a b>");
        assert_eq!(q.text, "a b");
        let Some(Expr::And(items)) = q.expr else {
            panic!("2 つの絞り込み: {:?}", q.expr)
        };
        assert_eq!(items.len(), 2);
    }

    #[test]
    fn regex_and_path_values_do_not_become_path_matching() {
        // 値の `\` で照合先がパスに変わらない
        assert!(!parse(r"*\.xlsx").match_path);
        assert!(!parse(r"whole:a\b").match_path);
    }

    #[test]
    fn the_file_search_screen_filter_survives_unfinished_input() {
        // FileSearch.Compose が、打った文字をまとまりに入れて種類の演算子を後ろに付ける
        let q = parse("<生産 |> kind:file,folder");
        assert_eq!(q.text, "生産");
        assert_eq!(q.kinds, vec![ItemKind::File, ItemKind::Folder]);
        assert!(q.expr.is_none());
        let q = parse("<生産 !> kind:folder");
        assert_eq!(q.kinds, vec![ItemKind::Folder]);
        assert_eq!(q.text, "生産");
    }

    #[test]
    fn macros_and_windows_kinds_become_filters() {
        let q = parse("image: ext:png");
        assert_eq!(q.extensions, vec!["png"]);
        assert!(q.expr.is_some());
        let q = parse("kind:picture,video");
        assert!(q.kinds.is_empty() && q.extensions.is_empty());
        assert!(matches!(q.expr, Some(Expr::Or(_))));
        assert!(parse("kind:nonsense").expr.is_none());
        assert!(matches!(parse("audio:|video:").expr, Some(Expr::Or(_))));
    }

    #[test]
    fn launcher_style_inputs_keep_working() {
        // 計算の入力はワイルドカードにしない（全件の走査になる）
        for text in ["5*3", "12*(3+4)", "(1+2)*3"] {
            let q = parse(text);
            assert_eq!(q.text, text);
            assert!(q.expr.is_none(), "{text}");
        }
        assert!(parse("*2024*").expr.is_some() && parse("1*.txt").expr.is_some());
        for text in ["5*3", "what?", "https://example.com/a?b=1", "C++", "a|b"] {
            let q = parse(text);
            // 落ちずに解析でき、採点の語か絞り込みのどちらかになる
            assert!(!q.text.is_empty() || q.expr.is_some(), "{text}");
        }
        assert!(!parse("Hello world").filtered);
    }
}
