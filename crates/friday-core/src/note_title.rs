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
    scan_note_inlines(input, 0, 0, &mut inlines);
    inlines
}

fn strip_inline_markers(input: &str) -> String {
    let mut markers: Vec<_> = note_inlines(input)
        .into_iter()
        .flat_map(|inline| {
            [
                inline.outer.start..inline.content.start,
                inline.content.end..inline.outer.end,
            ]
        })
        .collect();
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

fn scan_note_inlines(input: &str, offset: usize, depth: u8, out: &mut Vec<NoteInline>) {
    if depth == 24 {
        return;
    }
    let mut index = 0;
    while let Some(ch) = input[index..].chars().next() {
        if let Some((kind, content, end)) = inline_at(input, index, ch) {
            let inner = &input[content.clone()];
            let inner_offset = offset + content.start;
            out.push(NoteInline {
                kind,
                outer: offset + index..offset + end,
                content: inner_offset..offset + content.end,
            });
            if kind != NoteInlineKind::Code {
                scan_note_inlines(inner, inner_offset, depth + 1, out);
            }
            index = end;
        } else {
            index += ch.len_utf8();
        }
    }
}

fn inline_at(
    input: &str,
    index: usize,
    ch: char,
) -> Option<(NoteInlineKind, std::ops::Range<usize>, usize)> {
    use NoteInlineKind::*;
    match ch {
        '`' => {
            let count = input[index..].bytes().take_while(|&b| b == b'`').count();
            let start = index + count;
            let close = start + find_closing_backticks(&input[start..], count)?;
            let inner = &input[start..close];
            let trim = usize::from(
                inner.len() >= 2
                    && inner.starts_with(' ')
                    && inner.ends_with(' ')
                    && !inner.bytes().all(|b| b == b' '),
            );
            Some((Code, start + trim..close - trim, close + count))
        }
        '[' => {
            let (label, end) = parse_inline_link(input, index)?;
            Some((Link, index + 1..index + 1 + label.len(), end))
        }
        '~' => {
            let inner = input[index..].strip_prefix("~~")?;
            let close = inner.find("~~").filter(|&i| i > 0)? + index + 2;
            Some((Strike, index + 2..close, close + 2))
        }
        '*' | '_' => {
            let pattern = if ch == '*' { "***" } else { "___" };
            let run = input[index..]
                .bytes()
                .take_while(|&b| b == ch as u8)
                .count()
                .min(3);
            (1..=run).rev().find_map(|width| {
                let start = index + width;
                let close = start + find_closing_delim(&input[start..], &pattern[..width])?;
                let inner = &input[start..close];
                if inner.is_empty() || inner.starts_with(' ') || inner.ends_with(' ') {
                    return None;
                }
                let kind = [Italic, Bold, BoldItalic][width - 1];
                Some((kind, start..close, close + width))
            })
        }
        _ => None,
    }
}

fn find_closing_backticks(s: &str, count: usize) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0usize;
    while i < bytes.len() {
        if bytes[i] == b'`' {
            let run = bytes[i..].iter().take_while(|&&b| b == b'`').count();
            if run == count {
                return Some(i);
            }
            i += run;
        } else {
            i += 1;
        }
    }
    None
}

fn find_closing_delim(s: &str, pat: &str) -> Option<usize> {
    let mut search_from = 0usize;
    while let Some(pos) = s[search_from..].find(pat) {
        let abs = search_from + pos;
        let before = if abs > 0 {
            Some(s.as_bytes()[abs - 1])
        } else {
            None
        };
        let after = s.as_bytes().get(abs + pat.len()).copied();
        let d = pat.as_bytes()[0];
        if before != Some(d) && after != Some(d) {
            return Some(abs);
        }
        search_from = abs + 1;
    }
    None
}

fn parse_inline_link(input: &str, start: usize) -> Option<(&str, usize)> {
    let rest = &input[start + 1..];
    let close_bracket = rest.find(']')?;
    let after_bracket = &rest[close_bracket + 1..];
    if !after_bracket.starts_with('(') {
        return None;
    }
    let url_part = &after_bracket[1..];
    let close_paren = url_part.find(')')?;
    let label = &rest[..close_bracket];
    let end = start + 1 + close_bracket + 1 + 1 + close_paren + 1;
    Some((label, end))
}

#[cfg(test)]
mod tests {
    use super::*;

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
    fn note_display_title_only_overrides_unnamed_notes() {
        assert_eq!(
            note_display_title("無題 2", "\n---\n# **Deploy** now\nrest"),
            "Deploy now"
        );
        assert_eq!(note_display_title("無題 2", "   \n"), "無題 2");
        assert_eq!(note_display_title("議事録", "# 別の見出し"), "議事録");
    }
}
