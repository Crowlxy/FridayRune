//! Note display title derivation matching `Friday.Core.Notes.NoteTitle` (ADR-0037).
//!
//! Unnamed notes (`"無題"`, `"無題 2"`, ...) display the first visible Markdown line with
//! leading block syntax and inline emphasis/code/link markers stripped, capped at 120 UTF-16
//! code units (matching `NoteTitle.FirstLine` verified against `notetitle-rs` cases).

pub const UNTITLED: &str = "無題";
const SCAN_LIMIT_UTF16: usize = 1024;
const DISPLAY_LIMIT_UTF16: usize = 120;

/// Returns `true` when `title` is an auto-generated unnamed title (`"無題"` or `"無題 N"`).
pub fn is_unnamed_note_title(title: &str) -> bool {
    let Some(suffix) = title.strip_prefix(UNTITLED) else {
        return false;
    };
    suffix.is_empty()
        || (suffix.len() > 1
            && suffix.starts_with(' ')
            && suffix[1..].bytes().all(|b| b.is_ascii_digit()))
}

/// Computes the display title for a note: unnamed notes derive from the first visible line
/// of `body`, falling back to `title` when `body` has no visible text.
pub fn note_display_title(title: &str, body: &str) -> String {
    if is_unnamed_note_title(title)
        && let Some(line) = first_visible_note_line(body)
    {
        return line;
    }
    title.to_owned()
}

/// Truncates `text` to at most `limit_utf16` UTF-16 code units without splitting a character
/// (equivalent to C#'s `CutAt` avoiding lone high surrogates).
fn truncate_utf16(text: &str, limit_utf16: usize) -> &str {
    let mut units = 0usize;
    for (idx, ch) in text.char_indices() {
        let len = ch.len_utf16();
        if units + len > limit_utf16 {
            return &text[..idx];
        }
        units += len;
    }
    text
}

/// Extracts the first visible line of a Markdown note body, stripping block prefixes
/// (headings, quotes, lists, tasks) and inline Markdown syntax (`**`, `*`, `_`, `~~`, `` ` ``,
/// `[label](url)`), skipping blank lines, thematic breaks (`---`/`***`/`___`), and fenced code
/// delimiter lines. Returns `None` if no visible text exists.
pub fn first_visible_note_line(source: &str) -> Option<String> {
    let head = truncate_utf16(source, SCAN_LIMIT_UTF16);
    let mut fence: Option<(char, usize)> = None;

    for raw_line in split_lines(head) {
        if let Some((fc, flen)) = fence {
            if closes_fence(raw_line, fc, flen) {
                fence = None;
                continue;
            }
            let trimmed = raw_line.trim();
            if !trimmed.is_empty() {
                return Some(truncate_utf16(trimmed, DISPLAY_LIMIT_UTF16).to_owned());
            }
            continue;
        }

        if let Some((fc, flen)) = opens_fence(raw_line) {
            fence = Some((fc, flen));
            continue;
        }

        if raw_line.trim().is_empty() || is_thematic_break(raw_line) {
            continue;
        }

        let content = strip_block_prefix(raw_line);
        let visible = strip_inline_markers(content);
        let trimmed = visible.trim();
        if !trimmed.is_empty() {
            return Some(truncate_utf16(trimmed, DISPLAY_LIMIT_UTF16).to_owned());
        }
    }
    None
}

fn split_lines(s: &str) -> Vec<&str> {
    let bytes = s.as_bytes();
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'\n' {
            out.push(&s[start..i]);
            i += 1;
            start = i;
        } else if bytes[i] == b'\r' {
            out.push(&s[start..i]);
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
            } else {
                i += 1;
            }
            start = i;
        } else {
            i += 1;
        }
    }
    out.push(&s[start..]);
    out
}

fn leading_spaces_up_to_3(line: &str) -> Option<&str> {
    let spaces = line.bytes().take_while(|&b| b == b' ').count();
    if spaces > 3 {
        return None;
    }
    Some(&line[spaces..])
}

fn opens_fence(line: &str) -> Option<(char, usize)> {
    let rest = leading_spaces_up_to_3(line)?;
    let first = rest.chars().next()?;
    if first != '`' && first != '~' {
        return None;
    }
    let count = rest.bytes().take_while(|&b| b == first as u8).count();
    if count < 3 {
        return None;
    }
    let info = &rest[count..];
    if first == '`' && info.contains('`') {
        return None;
    }
    Some((first, count))
}

fn closes_fence(line: &str, fc: char, flen: usize) -> bool {
    let Some(rest) = leading_spaces_up_to_3(line) else {
        return false;
    };
    let count = rest.bytes().take_while(|&b| b == fc as u8).count();
    count >= flen && rest[count..].bytes().all(|b| b == b' ' || b == b'\t')
}

fn is_thematic_break(line: &str) -> bool {
    let Some(rest) = leading_spaces_up_to_3(line) else {
        return false;
    };
    let mut marker: Option<char> = None;
    let mut count = 0usize;
    for ch in rest.chars() {
        if ch == ' ' || ch == '\t' {
            continue;
        }
        if matches!(ch, '-' | '*' | '_') {
            if let Some(m) = marker {
                if m != ch {
                    return false;
                }
            } else {
                marker = Some(ch);
            }
            count += 1;
        } else {
            return false;
        }
    }
    count >= 3
}

fn strip_block_prefix(line: &str) -> &str {
    // Strip leading indentation (spaces/tabs).
    let trimmed_start = line.trim_start_matches([' ', '\t']);

    // Headings: 1..=6 '#' followed by space/tab or end of line (up to 3 leading spaces).
    if let Some(after_indent) = leading_spaces_up_to_3(line)
        && after_indent.starts_with('#')
    {
        let hashes = after_indent.bytes().take_while(|&b| b == b'#').count();
        if (1..=6).contains(&hashes) {
            let after = &after_indent[hashes..];
            if after.is_empty() || after.starts_with([' ', '\t']) {
                return after.trim_start_matches([' ', '\t']);
            }
        }
    }

    // Blockquotes: one or more `>` markers.
    if let Some(mut rest) = leading_spaces_up_to_3(line)
        && rest.starts_with('>')
    {
        while let Some(after) = rest.strip_prefix('>') {
            rest = after.strip_prefix(' ').unwrap_or(after);
            let next = rest.trim_start_matches(' ');
            if next.starts_with('>') {
                rest = next;
            } else {
                break;
            }
        }
        return rest.trim_start_matches([' ', '\t']);
    }

    // Task or bullet list: `- `, `* `, `+ ` (with optional `[ ] ` / `[x] ` / `[X] `).
    if let Some(first) = trimmed_start.as_bytes().first().copied()
        && matches!(first, b'-' | b'*' | b'+')
    {
        let after = &trimmed_start[1..];
        if after.starts_with([' ', '\t']) {
            let content = after.trim_start_matches([' ', '\t']);
            if let Some(cb_rest) = strip_task_checkbox(content) {
                return cb_rest;
            }
            return content;
        }
    }

    // Ordered list: digits + `.` or `)` + space/tab.
    let digits = trimmed_start
        .bytes()
        .take_while(|b| b.is_ascii_digit())
        .count();
    if (1..=9).contains(&digits) {
        let after_digits = &trimmed_start[digits..];
        if let Some(after_delim) = after_digits
            .strip_prefix('.')
            .or_else(|| after_digits.strip_prefix(')'))
            && after_delim.starts_with([' ', '\t'])
        {
            return after_delim.trim_start_matches([' ', '\t']);
        }
    }

    trimmed_start
}

fn strip_task_checkbox(s: &str) -> Option<&str> {
    let b = s.as_bytes();
    if b.len() >= 3
        && b[0] == b'['
        && matches!(b[1], b' ' | b'x' | b'X')
        && b[2] == b']'
        && (b.len() == 3 || matches!(b[3], b' ' | b'\t'))
    {
        Some(s[3..].trim_start_matches([' ', '\t']))
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NoteInlineKind {
    Code,
    Link,
    Strike,
    Bold,
    Italic,
    BoldItalic,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteInline {
    pub kind: NoteInlineKind,
    pub outer: std::ops::Range<usize>,
    pub content: std::ops::Range<usize>,
}

pub fn note_inlines(input: &str) -> Vec<NoteInline> {
    let mut inlines = Vec::new();
    scan_note_inlines(input, 0, 0, &mut |InlineToken::Span(inline)| {
        inlines.push(inline);
    });
    inlines
}

fn strip_inline_markers(input: &str) -> String {
    let mut markers = Vec::new();
    scan_note_inlines(input, 0, 0, &mut |InlineToken::Span(inline)| {
        markers.extend([
            inline.outer.start..inline.content.start,
            inline.content.end..inline.outer.end,
        ]);
    });
    markers.sort_unstable_by_key(|marker| marker.start);
    let mut cursor = 0;
    let mut visible = String::with_capacity(input.len());
    for marker in markers {
        if marker.start > cursor {
            visible.push_str(&input[cursor..marker.start]);
        }
        cursor = cursor.max(marker.end);
    }
    visible.push_str(&input[cursor..]);
    visible
}

enum InlineToken {
    Span(NoteInline),
}

/// Port of C# `NoteInlineScanner.ScanInto` (`NoteMarkdown.cs`): inline code → link → bare URL →
/// emphasis / strikethrough, with backslash escapes scanned as literal text. `_` never opens or
/// closes inside a word (`foo_bar_baz` stays literal), and a delimiter run longer than the span
/// keeps its extra leading marks as text. Bare URLs are skipped whole so `_` / `*` stay literal.
fn scan_note_inlines(input: &str, offset: usize, depth: u8, emit: &mut impl FnMut(InlineToken)) {
    if depth == 24 {
        return;
    }
    let b = input.as_bytes();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b'\\' && i + 1 < b.len() {
            i += 1 + char_len_at(input, i + 1);
            continue;
        }
        if c == b'`' {
            let run = run_len(b, i, b'`');
            match find_backticks(b, i + run, run) {
                Some(close) => {
                    emit(InlineToken::Span(NoteInline {
                        kind: NoteInlineKind::Code,
                        outer: offset + i..offset + close + run,
                        content: offset + i + run..offset + close,
                    }));
                    i = close + run;
                }
                None => i += run,
            }
            continue;
        }
        if c == b'['
            && let Some((close_bracket, end)) = parse_inline_link(b, i)
        {
            emit(InlineToken::Span(NoteInline {
                kind: NoteInlineKind::Link,
                outer: offset + i..offset + end,
                content: offset + i + 1..offset + close_bracket,
            }));
            scan_note_inlines(
                &input[i + 1..close_bracket],
                offset + i + 1,
                depth + 1,
                emit,
            );
            i = end;
            continue;
        }
        if matches!(c, b'h' | b'H')
            && (i == 0 || !prev_char(input, i).is_some_and(char::is_alphanumeric))
            && let Some(end) = autolink_end(input, i)
        {
            i = end;
            continue;
        }
        if matches!(c, b'*' | b'_' | b'~') {
            if let Some((kind, outer, content)) = delimited(input, i) {
                emit(InlineToken::Span(NoteInline {
                    kind,
                    outer: offset + outer.start..offset + outer.end,
                    content: offset + content.start..offset + content.end,
                }));
                scan_note_inlines(
                    &input[content.clone()],
                    offset + content.start,
                    depth + 1,
                    emit,
                );
                i = outer.end;
            } else {
                i += run_len(b, i, c);
            }
            continue;
        }
        i += char_len_at(input, i);
    }
}

fn run_len(b: &[u8], from: usize, c: u8) -> usize {
    b[from..].iter().take_while(|&&x| x == c).count()
}

fn char_len_at(s: &str, i: usize) -> usize {
    s[i..].chars().next().map_or(1, char::len_utf8)
}

fn prev_char(s: &str, i: usize) -> Option<char> {
    s[..i].chars().next_back()
}

/// Start of the next backtick run exactly `width` long at or after `from`.
fn find_backticks(b: &[u8], from: usize, width: usize) -> Option<usize> {
    let mut i = from;
    while i < b.len() {
        if b[i] == b'`' {
            let run = run_len(b, i, b'`');
            if run == width {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

/// `[label](url)`: the label's `]` may only be escaped, the `(` pairs with its balanced `)`, and
/// the url holds no space or tab. Returns the label's `]` and the end past `)`.
fn parse_inline_link(b: &[u8], open: usize) -> Option<(usize, usize)> {
    let mut i = open + 1;
    while i < b.len() {
        match b[i] {
            b'\\' => i += 2,
            b'[' | b']' => break,
            _ => i += 1,
        }
    }
    if i + 1 >= b.len() || b[i] != b']' || b[i + 1] != b'(' {
        return None;
    }
    let close_bracket = i;
    let mut level = 0usize;
    let mut j = i + 1;
    while j < b.len() {
        match b[j] {
            b' ' | b'\t' => return None,
            b'(' => level += 1,
            b')' => {
                level -= 1;
                if level == 0 {
                    return Some((close_bracket, j + 1));
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

/// End of a bare `http://` / `https://` URL at `at`: stops at whitespace, `<>"` and wide
/// Japanese punctuation, then drops trailing punctuation and an unpaired `)`.
fn autolink_end(s: &str, at: usize) -> Option<usize> {
    let rest = &s.as_bytes()[at..];
    let scheme = if rest.len() >= 8 && rest[..8].eq_ignore_ascii_case(b"https://") {
        8
    } else if rest.len() >= 7 && rest[..7].eq_ignore_ascii_case(b"http://") {
        7
    } else {
        return None;
    };
    let body = at + scheme;
    let mut j = body;
    for ch in s[body..].chars() {
        if ch.is_whitespace()
            || matches!(
                ch,
                '<' | '>' | '"' | '、' | '。' | '「' | '」' | '（' | '）' | '　' | '，' | '．'
            )
        {
            break;
        }
        j += ch.len_utf8();
    }
    let b = s.as_bytes();
    while j > body
        && matches!(
            b[j - 1],
            b'.' | b',' | b';' | b':' | b'!' | b'?' | b'\'' | b'*' | b'_' | b'~'
        )
    {
        j -= 1;
    }
    let count = |c: u8| b[at..j].iter().filter(|&&x| x == c).count();
    if j > body && b[j - 1] == b')' && count(b'(') < count(b')') {
        j -= 1;
    }
    (j > body).then_some(j)
}

type Span = std::ops::Range<usize>;

/// `*` / `_` emphasis (1–3 marks) and `~~` strikethrough. The mark after the opener and the one
/// before the closer are not whitespace; `_` does not open or close inside a word. A closer with
/// the same width wins, else a wider one.
fn delimited(s: &str, at: usize) -> Option<(NoteInlineKind, Span, Span)> {
    use NoteInlineKind::*;
    let b = s.as_bytes();
    let c = b[at];
    let run = run_len(b, at, c);
    let n = if c == b'~' {
        if run != 2 {
            return None;
        }
        2
    } else {
        run.min(3)
    };
    let open = at + run - n;
    let after = at + run;
    if after >= b.len() || s[after..].chars().next().is_some_and(char::is_whitespace) {
        return None;
    }
    if c == b'_' && prev_char(s, at).is_some_and(char::is_alphanumeric) {
        return None;
    }
    let close = closer(s, after, c, n, true).or_else(|| closer(s, after, c, n, false))?;
    let kind = match (c, n) {
        (b'~', _) => Strike,
        (_, 1) => Italic,
        (_, 2) => Bold,
        _ => BoldItalic,
    };
    Some((kind, open..close + n, open + n..close))
}

/// First closing run of `c` at or after `from` (escapes and code spans skipped whole).
fn closer(s: &str, from: usize, c: u8, width: usize, exact: bool) -> Option<usize> {
    let b = s.as_bytes();
    let mut i = from;
    while i < b.len() {
        let ch = b[i];
        if ch == b'\\' {
            i += 1 + if i + 1 < b.len() {
                char_len_at(s, i + 1)
            } else {
                0
            };
        } else if ch == b'`' {
            let run = run_len(b, i, b'`');
            i = find_backticks(b, i + run, run).map_or(i + run, |close| close + run);
        } else if ch == c {
            let run = run_len(b, i, c);
            let fits = if exact { run == width } else { run >= width };
            let closes = i > 0
                && !prev_char(s, i).is_some_and(char::is_whitespace)
                && (c != b'_'
                    || !s[i + run..]
                        .chars()
                        .next()
                        .is_some_and(char::is_alphanumeric));
            if fits && closes {
                return Some(i);
            }
            i += run;
        } else {
            i += char_len_at(s, i);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_intraword_underscores_globs_and_url_marks() {
        // C# NoteInlineScanner parity (audit M30 / M3).
        assert_eq!(
            first_visible_note_line("foo_bar_baz").as_deref(),
            Some("foo_bar_baz")
        );
        assert_eq!(
            first_visible_note_line("./x/**/*.json").as_deref(),
            Some("./x/**/*.json")
        );
        assert_eq!(first_visible_note_line("[a](p_(q))").as_deref(), Some("a"));
        assert_eq!(
            first_visible_note_line("see https://x.io/a_b_c and _em_").as_deref(),
            Some("see https://x.io/a_b_c and em")
        );
        assert!(note_inlines("browser_download_url=x; created_at=y").is_empty());
        let inl = note_inlines("**bold** and _it_");
        assert_eq!(inl.len(), 2);
        assert_eq!(inl[0].kind, NoteInlineKind::Bold);
        assert_eq!(inl[1].kind, NoteInlineKind::Italic);
    }

    #[test]
    fn strips_only_matched_emphasis_delimiters() {
        for (source, expected) in [
            ("foo*bar*baz", "foobarbaz"),
            ("_foo_bar_", "foo_bar"),
            ("foo_bar_", "foo_bar_"),
            ("_foo_bar", "_foo_bar"),
            (
                "keep * spaced * and ~~strike~~",
                "keep * spaced * and strike",
            ),
        ] {
            assert_eq!(
                first_visible_note_line(source).as_deref(),
                Some(expected),
                "{source}"
            );
        }
    }

    #[test]
    fn renders_escaped_punctuation_as_literal_title_text() {
        for (source, expected) in [
            (r"\*not em\*", r"\*not em\*"),
            (r"**[a\]b](url) and \_**", r"a\]b and \_"),
            (r"\\*em*", r"\\em"),
            (r"`\*` C:\notes\", r"\* C:\notes\"),
        ] {
            assert_eq!(note_display_title(UNTITLED, source), expected, "{source}");
        }
        assert!(note_inlines(r"\*not em\*").is_empty());
    }

    #[test]
    fn recognizes_unnamed_titles() {
        assert!(is_unnamed_note_title("無題"));
        assert!(is_unnamed_note_title("無題 2"));
        assert!(is_unnamed_note_title("無題 10"));
        assert!(!is_unnamed_note_title("無題メモ"));
        assert!(!is_unnamed_note_title("無題 a"));
        assert!(!is_unnamed_note_title("設計メモ"));
    }

    #[test]
    fn extracts_first_visible_line_skipping_rules_and_markers() {
        assert_eq!(
            first_visible_note_line("\n---\n# **Deploy** now\nrest").as_deref(),
            Some("Deploy now")
        );
        assert_eq!(
            first_visible_note_line("```rust\nfn main() {}\n```\nHeading").as_deref(),
            Some("fn main() {}")
        );
        assert_eq!(
            first_visible_note_line("- [ ] [Friday](https://example.com) `release`").as_deref(),
            Some("Friday release")
        );
        assert_eq!(first_visible_note_line("   \n---\n***\n"), None);
    }

    #[test]
    fn strips_link_destinations_with_balanced_parentheses() {
        assert_eq!(note_display_title("無題", "[a](p_(q))"), "a");
        assert_eq!(note_display_title("無題", "[a](p_(q_(r))) next"), "a next");
    }

    #[test]
    fn note_display_title_only_overrides_unnamed_notes() {
        assert_eq!(
            note_display_title("無題 2", "\n---\n# **Deploy** now\nrest"),
            "Deploy now"
        );
        assert_eq!(note_display_title("無題 2", "   \n"), "無題 2");
        assert_eq!(note_display_title("議事録", "# 別の見出し"), "議事録");
    }
}
