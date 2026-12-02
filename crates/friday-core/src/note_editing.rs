//! Markdown editing helpers for Notes, ported from the WinUI `NoteEditing`, the block part of
//! `NoteMarkdown`, `NoteDates` and `NoteTasks.AddDoneChanges` (ADR-0037 "4").
//!
//! Every position is a UTF-16 index into the source, exactly as in the original, so the recorded
//! C# behaviour carries over unchanged. [`apply_utf8`] converts for UTF-8 editors.

/// One edit: replace `[start, start + length)` with `text`, then select
/// `[selection_start, selection_start + selection_length)` in the new text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NoteEdit {
    pub start: usize,
    pub length: usize,
    pub text: Vec<u16>,
    pub selection_start: usize,
    pub selection_length: usize,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineKind {
    Blank,
    Paragraph,
    Heading,
    Bullet,
    Ordered,
    Task,
    Quote,
    Rule,
    FenceOpen,
    FenceClose,
    Code,
    Table,
}

/// The line-level formatting actions of the formatting bar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineFormat {
    CodeBlock,
    Quote,
    OrderedList,
    BulletList,
    TaskList,
    /// `Heading(0)` is the plain paragraph.
    Heading(u8),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum ListKind {
    #[default]
    None,
    Bullet,
    Ordered,
    Task,
}

/// Line-level formatting at the selection (the inline styles are read elsewhere).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct LineFormatting {
    pub heading_level: usize,
    pub is_quote: bool,
    pub is_code_block: bool,
    pub list: ListKind,
}

/// A calendar date (proleptic Gregorian), enough for the `@明日` phrases.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct Date {
    pub year: i32,
    pub month: u32,
    pub day: u32,
}

#[derive(Clone, Debug)]
struct Line {
    kind: LineKind,
    start: usize,
    end: usize,
    next: usize,
    content_start: usize,
    marker_end: Option<usize>,
    checkbox_start: Option<usize>,
    indent: usize,
    heading_level: usize,
    number: i64,
    delimiter: u16,
    bullet: u16,
    checked: bool,
}

impl Line {
    fn whole(kind: LineKind, start: usize, end: usize, next: usize) -> Self {
        Line {
            kind,
            start,
            end,
            next,
            content_start: start,
            marker_end: None,
            checkbox_start: None,
            indent: 0,
            heading_level: 0,
            number: 0,
            delimiter: u16::from(b'.'),
            bullet: u16::from(b'-'),
            checked: false,
        }
    }

    fn has_marker(&self) -> bool {
        self.marker_end.is_some()
    }

    fn is_list(&self) -> bool {
        matches!(
            self.kind,
            LineKind::Bullet | LineKind::Ordered | LineKind::Task
        )
    }

    fn is_fenced(&self) -> bool {
        matches!(
            self.kind,
            LineKind::FenceOpen | LineKind::FenceClose | LineKind::Code
        )
    }

    fn body_start(&self) -> usize {
        if self.has_marker() {
            self.content_start
        } else {
            self.start
        }
    }
}

struct Markdown {
    lines: Vec<Line>,
    fences: Vec<(usize, usize)>,
}

const SPACE: u16 = b' ' as u16;
const TAB: u16 = b'\t' as u16;

fn u(text: &str) -> Vec<u16> {
    text.encode_utf16().collect()
}

fn is_space_or_tab(c: u16) -> bool {
    c == SPACE || c == TAB
}

/// .NET `char.IsWhiteSpace` and the regex `\s`, for one UTF-16 unit.
fn is_white(c: u16) -> bool {
    matches!(
        c,
        0x09..=0x0D
            | 0x20
            | 0x85
            | 0xA0
            | 0x1680
            | 0x2000..=0x200A
            | 0x2028
            | 0x2029
            | 0x202F
            | 0x205F
            | 0x3000
    )
}

fn trim(s: &[u16]) -> &[u16] {
    let start = s.iter().position(|&c| !is_white(c)).unwrap_or(s.len());
    let end = s
        .iter()
        .rposition(|&c| !is_white(c))
        .map_or(start, |i| i + 1);
    &s[start..end]
}

fn trim_end(s: &[u16]) -> &[u16] {
    let end = s.iter().rposition(|&c| !is_white(c)).map_or(0, |i| i + 1);
    &s[..end]
}

fn is_ascii_digit(c: u16) -> bool {
    (u16::from(b'0')..=u16::from(b'9')).contains(&c)
}

fn is_blank(s: &[u16], start: usize, end: usize) -> bool {
    s[start..end].iter().all(|&c| is_space_or_tab(c))
}

fn skip_indent(s: &[u16], start: usize, end: usize) -> usize {
    let mut i = start;
    while i < end && is_space_or_tab(s[i]) {
        i += 1;
    }
    i
}

fn run_of(s: &[u16], from: usize, end: usize, c: u16) -> usize {
    let mut i = from;
    while i < end && s[i] == c {
        i += 1;
    }
    i - from
}

impl Markdown {
    fn parse(s: &[u16]) -> Self {
        let raw = split_lines(s);
        let mut lines = Vec::with_capacity(raw.len());
        let mut fences = Vec::new();
        let mut fence: Option<(u16, usize, usize)> = None;
        for (i, &(start, end, next)) in raw.iter().enumerate() {
            if let Some((c, length, first)) = fence {
                if closes_fence(s, start, end, c, length) {
                    lines.push(Line::whole(LineKind::FenceClose, start, end, next));
                    fences.push((first, i));
                    fence = None;
                } else {
                    lines.push(Line::whole(LineKind::Code, start, end, next));
                }
                continue;
            }
            if let Some((c, length)) = opens_fence(s, start, end) {
                fence = Some((c, length, i));
                lines.push(Line::whole(LineKind::FenceOpen, start, end, next));
                continue;
            }
            lines.push(block(s, start, end, next));
        }
        if let Some((_, _, first)) = fence {
            fences.push((first, raw.len() - 1));
        }
        mark_tables(s, &mut lines);
        Markdown { lines, fences }
    }

    fn line_index_at(&self, position: usize) -> usize {
        let (mut low, mut high) = (0, self.lines.len() - 1);
        while low < high {
            let middle = (low + high).div_ceil(2);
            if self.lines[middle].start <= position {
                low = middle;
            } else {
                high = middle - 1;
            }
        }
        low
    }

    fn lines_touching(&self, start: usize, length: usize) -> (usize, usize) {
        let first = self.line_index_at(start);
        if length == 0 {
            return (first, first);
        }
        let last = self.line_index_at(start + length - 1);
        (first, first.max(last))
    }

    fn fence_block_of(&self, index: usize) -> Option<(usize, usize)> {
        self.fences
            .iter()
            .copied()
            .find(|&(first, last)| index >= first && index <= last)
    }

    fn touched(&self, start: usize, length: usize) -> (usize, usize, Vec<&Line>) {
        let (first, last) = self.lines_touching(start, length);
        (first, last, self.lines[first..=last].iter().collect())
    }
}

fn split_lines(s: &[u16]) -> Vec<(usize, usize, usize)> {
    let mut result = Vec::new();
    let mut start = 0;
    let mut i = 0;
    while i < s.len() {
        if s[i] == u16::from(b'\n') {
            result.push((start, i, i + 1));
            start = i + 1;
        } else if s[i] == u16::from(b'\r') {
            let next = if i + 1 < s.len() && s[i + 1] == u16::from(b'\n') {
                i + 2
            } else {
                i + 1
            };
            result.push((start, i, next));
            start = next;
            i = next - 1;
        }
        i += 1;
    }
    result.push((start, s.len(), s.len()));
    result
}

fn opens_fence(s: &[u16], start: usize, end: usize) -> Option<(u16, usize)> {
    let at = skip_indent(s, start, end);
    if at - start > 3 || at >= end || !(s[at] == u16::from(b'`') || s[at] == u16::from(b'~')) {
        return None;
    }
    let c = s[at];
    let run = run_of(s, at, end, c);
    if run < 3 {
        return None;
    }
    if c == u16::from(b'`') && s[at + run..end].contains(&u16::from(b'`')) {
        return None;
    }
    Some((c, run))
}

fn closes_fence(s: &[u16], start: usize, end: usize, c: u16, length: usize) -> bool {
    let at = skip_indent(s, start, end);
    if at - start > 3 {
        return false;
    }
    let run = run_of(s, at, end, c);
    run >= length && is_blank(s, at + run, end)
}

fn block(s: &[u16], start: usize, end: usize, next: usize) -> Line {
    if is_blank(s, start, end) {
        return Line::whole(LineKind::Blank, start, end, next);
    }
    let at = skip_indent(s, start, end);
    let indent = at - start;
    let shallow = indent <= 3;
    let ch = s[at];
    let is = |c: u16, ascii: &[u8]| ascii.iter().any(|&a| c == u16::from(a));
    let base = Line {
        indent,
        ..Line::whole(LineKind::Paragraph, start, end, next)
    };

    if shallow && is(ch, b"-*_") && is_rule(s, at, end, ch) {
        return Line {
            kind: LineKind::Rule,
            ..base
        };
    }

    if shallow && ch == u16::from(b'#') {
        let hashes = run_of(s, at, end, ch);
        let after = at + hashes;
        if hashes <= 6 && (after == end || is_space_or_tab(s[after])) {
            let content = skip_indent(s, after, end);
            return Line {
                kind: LineKind::Heading,
                content_start: content,
                marker_end: Some(content),
                heading_level: hashes,
                ..base
            };
        }
    }

    if shallow && ch == u16::from(b'>') {
        let mut i = at;
        while i < end && s[i] == u16::from(b'>') {
            i += 1;
            if i < end && is_space_or_tab(s[i]) {
                i += 1;
            }
            let probe = skip_indent(s, i, end);
            if probe < end && s[probe] == u16::from(b'>') {
                i = probe;
            }
        }
        return Line {
            kind: LineKind::Quote,
            content_start: i,
            marker_end: Some(i),
            ..base
        };
    }

    if is(ch, b"-*+") && (at + 1 == end || is_space_or_tab(s[at + 1])) {
        let marker_end = end.min(at + 2);
        if marker_end + 3 <= end
            && s[marker_end] == u16::from(b'[')
            && is(s[marker_end + 1], b" xX")
            && s[marker_end + 2] == u16::from(b']')
            && (marker_end + 3 == end || is_space_or_tab(s[marker_end + 3]))
        {
            let task_end = end.min(marker_end + 4);
            return Line {
                kind: LineKind::Task,
                content_start: task_end,
                marker_end: Some(task_end),
                checkbox_start: Some(marker_end),
                bullet: ch,
                checked: is(s[marker_end + 1], b"xX"),
                ..base
            };
        }
        return Line {
            kind: LineKind::Bullet,
            content_start: marker_end,
            marker_end: Some(marker_end),
            bullet: ch,
            ..base
        };
    }

    let mut digits = 0;
    while at + digits < end && is_ascii_digit(s[at + digits]) && digits < 10 {
        digits += 1;
    }
    if (1..=9).contains(&digits)
        && at + digits < end
        && is(s[at + digits], b".)")
        && (at + digits + 1 == end || is_space_or_tab(s[at + digits + 1]))
    {
        let marker_end = end.min(at + digits + 2);
        let number = s[at..at + digits]
            .iter()
            .fold(0i64, |n, &d| n * 10 + i64::from(d - u16::from(b'0')));
        return Line {
            kind: LineKind::Ordered,
            content_start: marker_end,
            marker_end: Some(marker_end),
            number,
            delimiter: s[at + digits],
            ..base
        };
    }

    base
}

fn is_rule(s: &[u16], at: usize, end: usize, c: u16) -> bool {
    let mut count = 0;
    for &x in &s[at..end] {
        if x == c {
            count += 1;
        } else if !is_space_or_tab(x) {
            return false;
        }
    }
    count >= 3
}

fn mark_tables(s: &[u16], lines: &mut [Line]) {
    let mut i = 0;
    while i + 1 < lines.len() {
        let header_kind = lines[i].kind;
        let below = lines[i + 1].kind;
        if header_kind != LineKind::Paragraph
            || !matches!(
                below,
                LineKind::Paragraph | LineKind::Rule | LineKind::Bullet
            )
        {
            i += 1;
            continue;
        }
        let header = cells(s, &lines[i]);
        let delimiter = cells(s, &lines[i + 1]);
        let (Some(header), Some(delimiter)) = (header, delimiter) else {
            i += 1;
            continue;
        };
        if header.len() != delimiter.len() || !delimiter.iter().all(|c| is_delimiter_cell(c)) {
            i += 1;
            continue;
        }
        to_table(&mut lines[i]);
        to_table(&mut lines[i + 1]);
        let mut j = i + 2;
        while j < lines.len()
            && lines[j].kind == LineKind::Paragraph
            && cells(s, &lines[j]).is_some()
        {
            to_table(&mut lines[j]);
            j += 1;
        }
        i = j;
    }
}

fn to_table(line: &mut Line) {
    line.kind = LineKind::Table;
    line.content_start = line.start;
    line.marker_end = None;
    line.checkbox_start = None;
}

fn cells(s: &[u16], line: &Line) -> Option<Vec<Vec<u16>>> {
    let bar = u16::from(b'|');
    let mut text = trim(&s[line.start..line.end]);
    if !text.contains(&bar) {
        return None;
    }
    if text.first() == Some(&bar) {
        text = &text[1..];
    }
    if text.last() == Some(&bar) && !text.ends_with(&[u16::from(b'\\'), bar]) {
        text = &text[..text.len() - 1];
    }
    Some(
        text.split(|&c| c == bar)
            .map(|c| trim(c).to_vec())
            .collect(),
    )
}

fn is_delimiter_cell(cell: &[u16]) -> bool {
    let colon = u16::from(b':');
    let start = cell.iter().position(|&c| c != colon).unwrap_or(cell.len());
    let end = cell
        .iter()
        .rposition(|&c| c != colon)
        .map_or(start, |i| i + 1);
    let body = &cell[start..end];
    !body.is_empty() && body.iter().all(|&c| c == u16::from(b'-'))
}

// ---- Changes ----

/// Non-overlapping replacements in original positions, applied together.
#[derive(Default)]
struct Changes {
    items: Vec<(usize, usize, Vec<u16>)>,
}

impl Changes {
    fn add(&mut self, start: usize, length: usize, text: &[u16]) {
        self.items.push((start, length, text.to_vec()));
    }

    fn count(&self) -> usize {
        self.items.len()
    }

    fn ordered(&self) -> Vec<&(usize, usize, Vec<u16>)> {
        let mut items: Vec<_> = self.items.iter().collect();
        items.sort_by_key(|&&(start, length, _)| (start, length));
        items
    }

    fn apply(&self, s: &[u16]) -> Vec<u16> {
        let mut out = Vec::with_capacity(s.len() + 16);
        let mut cursor = 0;
        for (start, length, text) in self.ordered() {
            out.extend_from_slice(&s[cursor..*start]);
            out.extend_from_slice(text);
            cursor = start + length;
        }
        out.extend_from_slice(&s[cursor..]);
        out
    }

    fn map(&self, position: usize, after: bool) -> usize {
        let mut delta: i64 = 0;
        for &(start, length, ref text) in self.ordered() {
            if position < start || (position == start && length == 0 && !after) {
                break;
            }
            if position >= start + length && !(length > 0 && position == start) {
                delta += text.len() as i64 - length as i64;
                continue;
            }
            let extra = if after && length == 0 { text.len() } else { 0 };
            return (start as i64 + delta) as usize + extra;
        }
        (position as i64 + delta) as usize
    }
}

fn finish(
    s: &[u16],
    changes: &Changes,
    selection_start: usize,
    selection_length: usize,
    renumber_at: &[usize],
    mapped: bool,
) -> Option<NoteEdit> {
    let mut updated = changes.apply(s);
    let (mut sel_start, mut sel_end) = if mapped {
        (selection_start, selection_start + selection_length)
    } else {
        let a = changes.map(selection_start, selection_length == 0);
        let b = if selection_length == 0 {
            a
        } else {
            changes.map(selection_start + selection_length, true)
        };
        (a, b)
    };
    if !renumber_at.is_empty() {
        let positions: Vec<usize> = if mapped {
            renumber_at.to_vec()
        } else {
            renumber_at.iter().map(|&p| changes.map(p, true)).collect()
        };
        let renumber = renumber(&updated, &positions);
        if renumber.count() > 0 {
            updated = renumber.apply(&updated);
            let caret_only = sel_end == sel_start;
            sel_start = renumber.map(sel_start, caret_only);
            sel_end = if caret_only {
                sel_start
            } else {
                renumber.map(sel_end, true)
            };
        }
    }
    edit_between(s, &updated, sel_start, sel_end)
}

fn edit_between(s: &[u16], updated: &[u16], sel_start: usize, sel_end: usize) -> Option<NoteEdit> {
    if updated == s {
        return None;
    }
    let max = s.len().min(updated.len());
    let mut prefix = 0;
    while prefix < max && s[prefix] == updated[prefix] {
        prefix += 1;
    }
    let mut suffix = 0;
    while suffix < max - prefix && s[s.len() - 1 - suffix] == updated[updated.len() - 1 - suffix] {
        suffix += 1;
    }
    let start = sel_start.min(updated.len());
    let length =
        (sel_end as i64 - sel_start as i64).clamp(0, (updated.len() - start) as i64) as usize;
    Some(NoteEdit {
        start: prefix,
        length: s.len() - prefix - suffix,
        text: updated[prefix..updated.len() - suffix].to_vec(),
        selection_start: start,
        selection_length: length,
    })
}

fn renumber(s: &[u16], positions: &[usize]) -> Changes {
    let md = Markdown::parse(s);
    let mut changes = Changes::default();
    let mut done = Vec::new();
    for &position in positions {
        let index = md.line_index_at(position.min(s.len()));
        for candidate in [index as i64 - 1, index as i64, index as i64 + 1] {
            if candidate < 0
                || candidate as usize >= md.lines.len()
                || md.lines[candidate as usize].kind != LineKind::Ordered
            {
                continue;
            }
            let run = run_of_list(&md, candidate as usize);
            if done.contains(&run[0]) {
                continue;
            }
            done.push(run[0]);
            let head = &md.lines[run[0]];
            let mut number = head.number;
            if run[0] == index
                && run[0] > 0
                && md.lines[run[0] - 1].is_list()
                && md.lines[run[0] - 1].indent < head.indent
            {
                number = 1;
            }
            for &i in &run {
                let line = &md.lines[i];
                let digits_start = line.start + line.indent;
                let mut digits_end = digits_start;
                while is_ascii_digit(s[digits_end]) {
                    digits_end += 1;
                }
                let text = u(&number.to_string());
                if s[digits_start..digits_end] != text[..] {
                    changes.add(digits_start, digits_end - digits_start, &text);
                }
                number += 1;
            }
        }
    }
    changes
}

fn run_of_list(md: &Markdown, index: usize) -> Vec<usize> {
    let indent = md.lines[index].indent;
    let member = |l: &Line| l.kind == LineKind::Ordered && l.indent == indent;
    let passable = |l: &Line| {
        l.indent > indent
            && matches!(
                l.kind,
                LineKind::Bullet | LineKind::Ordered | LineKind::Task | LineKind::Paragraph
            )
    };
    let mut first = index;
    for i in (0..index).rev() {
        if member(&md.lines[i]) {
            first = i;
        } else if !passable(&md.lines[i]) {
            break;
        }
    }
    let mut run = Vec::new();
    for i in first..md.lines.len() {
        if member(&md.lines[i]) {
            run.push(i);
        } else if !passable(&md.lines[i]) {
            break;
        }
    }
    run
}

fn outdent_width(s: &[u16], line: &Line) -> usize {
    if line.indent == 0 {
        return 0;
    }
    if s[line.start] == TAB {
        return 1;
    }
    let mut width = 0;
    while width < 4 && width < line.indent && s[line.start + width] == SPACE {
        width += 1;
    }
    width
}

fn is_white_range(s: &[u16], start: usize, end: usize) -> bool {
    s[start..end].iter().all(|&c| is_white(c))
}

// ---- Keys ----

const MAX_ORDERED_NUMBER: i64 = 999_999_999;
const INDENT_UNIT: &str = "    ";

/// Enter: continue lists and quotes; an empty item leaves the list.
pub fn return_key(s: &[u16], start: usize, length: usize) -> Option<NoteEdit> {
    if length != 0 {
        return None;
    }
    let md = Markdown::parse(s);
    let line = &md.lines[md.line_index_at(start)];
    if !(line.is_list() || line.kind == LineKind::Quote) || start < line.content_start {
        return None;
    }
    let mut changes = Changes::default();
    if is_white_range(s, line.content_start, line.end) {
        changes.add(line.start, line.end - line.start, &[]);
        return finish(s, &changes, line.start, 0, &[line.start], false);
    }
    if line.kind == LineKind::Ordered && line.number >= MAX_ORDERED_NUMBER {
        return None;
    }
    let mut insert = vec![u16::from(b'\n')];
    if line.kind == LineKind::Quote {
        insert.extend_from_slice(&s[line.start..line.content_start]);
    } else {
        insert.extend_from_slice(&s[line.start..line.start + line.indent]);
        match line.kind {
            LineKind::Task => {
                insert.push(line.bullet);
                insert.extend(u(" [ ] "));
            }
            LineKind::Ordered => {
                insert.extend(u(&(line.number + 1).to_string()));
                insert.push(line.delimiter);
                insert.push(SPACE);
            }
            _ => {
                insert.push(line.bullet);
                insert.push(SPACE);
            }
        }
    }
    changes.add(start, 0, &insert);
    let caret = start + insert.len();
    finish(s, &changes, caret, 0, &[caret], true)
}

/// Tab / Shift+Tab: nest the touched list items by four spaces. `None` when no list is touched.
pub fn indent(s: &[u16], start: usize, length: usize, outdent: bool) -> Option<NoteEdit> {
    let md = Markdown::parse(s);
    let (_, _, touched) = md.touched(start, length);
    let lists: Vec<&Line> = touched.into_iter().filter(|l| l.is_list()).collect();
    if lists.is_empty() {
        return None;
    }
    let mut changes = Changes::default();
    for line in &lists {
        if !outdent {
            changes.add(line.start, 0, &u(INDENT_UNIT));
        } else {
            let width = outdent_width(s, line);
            if width > 0 {
                changes.add(line.start, width, &[]);
            }
        }
    }
    if changes.count() == 0 {
        return Some(NoteEdit {
            start,
            length: 0,
            text: Vec::new(),
            selection_start: start,
            selection_length: length,
        });
    }
    let starts: Vec<usize> = lists.iter().map(|l| l.start).collect();
    finish(s, &changes, start, length, &starts, false)
}

/// Backspace at the start of a list item's text outdents it, or removes the marker.
pub fn backspace(s: &[u16], start: usize, length: usize) -> Option<NoteEdit> {
    if length != 0 {
        return None;
    }
    let md = Markdown::parse(s);
    let line = &md.lines[md.line_index_at(start)];
    if !(line.is_list() || line.kind == LineKind::Quote)
        || start != line.content_start
        || !line.has_marker()
        || start <= line.start
    {
        return None;
    }
    let mut changes = Changes::default();
    let width = if line.is_list() {
        outdent_width(s, line)
    } else {
        0
    };
    if width > 0 {
        changes.add(line.start, width, &[]);
    } else {
        changes.add(
            line.start + line.indent,
            line.content_start - line.start - line.indent,
            &[],
        );
    }
    finish(s, &changes, start, 0, &[line.start], false)
}

/// `[] ` / `[ ] ` typed at a paragraph start becomes `- [ ] `; `- [] ` becomes `- [ ] `.
pub fn auto_task(s: &[u16], caret: usize) -> Option<NoteEdit> {
    if caret == 0 || caret > s.len() || s[caret - 1] != SPACE {
        return None;
    }
    let md = Markdown::parse(s);
    let line = &md.lines[md.line_index_at(caret)];
    let mut changes = Changes::default();
    if line.kind == LineKind::Paragraph && caret >= line.start + line.indent {
        let at = line.start + line.indent;
        let typed = &s[at..caret];
        if typed == u("[] ") || typed == u("[ ] ") {
            changes.add(at, caret - at, &u("- [ ] "));
            return finish(s, &changes, at + 6, 0, &[], false);
        }
    } else if line.kind == LineKind::Bullet
        && caret >= line.content_start
        && s[line.content_start..caret] == u("[] ")[..]
    {
        changes.add(line.content_start, 2, &u("[ ]"));
        return finish(s, &changes, caret + 1, 0, &[], false);
    }
    None
}

/// Ctrl+Enter: toggle the touched tasks (adding or removing `✅ date`), or make the lines tasks.
pub fn toggle_task(s: &[u16], start: usize, length: usize, today: Date) -> Option<NoteEdit> {
    let md = Markdown::parse(s);
    let (_, _, touched) = md.touched(start, length);
    let tasks: Vec<&Line> = touched
        .iter()
        .copied()
        .filter(|l| l.kind == LineKind::Task)
        .collect();
    if tasks.is_empty()
        || touched
            .iter()
            .any(|l| l.kind != LineKind::Task && l.kind != LineKind::Blank)
    {
        return format_line(s, start, length, LineFormat::TaskList);
    }
    let check = tasks.iter().any(|t| !t.checked);
    let mut changes = Changes::default();
    for task in tasks {
        if task.checked != check {
            add_done_changes(&mut changes, s, task, check, today);
        }
    }
    finish(s, &changes, start, length, &[], false)
}

fn add_done_changes(changes: &mut Changes, s: &[u16], line: &Line, done: bool, today: Date) {
    let checkbox = line.checkbox_start.unwrap_or(line.start);
    changes.add(checkbox + 1, 1, &u(if done { "x" } else { " " }));
    let content = &s[line.content_start..line.end];
    let mark = done_stamp(content);
    if done && mark.is_none() {
        let end = line.content_start + trim_end(content).len();
        changes.add(end, 0, &u(&format!(" ✅ {}", today.iso())));
    } else if let (false, Some((at, len))) = (done, mark) {
        changes.add(line.content_start + at, len, &[]);
    }
}

/// The regex `\s*✅\s*[0-9]{4}-[0-9]{2}-[0-9]{2}`: first match as (start, length).
fn done_stamp(s: &[u16]) -> Option<(usize, usize)> {
    let check = '✅' as u16;
    for (i, &c) in s.iter().enumerate() {
        if c != check {
            continue;
        }
        let mut j = i + 1;
        while j < s.len() && is_white(s[j]) {
            j += 1;
        }
        let date = s.get(j..j + 10);
        let ok = date.is_some_and(|d| {
            d.iter().enumerate().all(|(k, &x)| {
                if k == 4 || k == 7 {
                    x == u16::from(b'-')
                } else {
                    is_ascii_digit(x)
                }
            })
        });
        if ok {
            let mut from = i;
            while from > 0 && is_white(s[from - 1]) {
                from -= 1;
            }
            return Some((from, j + 10 - from));
        }
    }
    None
}

/// `@明日 ` typed (a space right after the phrase) becomes `📅 yyyy-MM-dd `.
pub fn auto_date(s: &[u16], caret: usize, today: Date) -> Option<NoteEdit> {
    if caret == 0 || caret > s.len() || s[caret - 1] != SPACE {
        return None;
    }
    expand_date_at(s, caret - 1, today, true)
}

/// The `@phrase` left of the caret becomes `📅 yyyy-MM-dd` (used before Enter).
pub fn expand_date(s: &[u16], caret: usize, today: Date) -> Option<NoteEdit> {
    expand_date_at(s, caret, today, false)
}

fn expand_date_at(s: &[u16], end: usize, today: Date, trailing_space: bool) -> Option<NoteEdit> {
    let md = Markdown::parse(s);
    let line = &md.lines[md.line_index_at(end)];
    if line.is_fenced() || matches!(line.kind, LineKind::Table | LineKind::Rule) {
        return None;
    }
    let (found, phrase) = phrase_at_end(&s[line.start..end])?;
    let date = parse_date_phrase(&String::from_utf16_lossy(phrase), today)?;
    let start = line.start + found;
    let mut text = u(&format!("📅 {}", date.iso()));
    if trailing_space {
        text.push(SPACE);
    }
    let selection_start = start + text.len();
    Some(NoteEdit {
        start,
        length: end - start + usize::from(trailing_space),
        text,
        selection_start,
        selection_length: 0,
    })
}

/// The regex `(^|\s)@(\S+)$`: the `@` position and the phrase after it.
fn phrase_at_end(before: &[u16]) -> Option<(usize, &[u16])> {
    let at = before
        .iter()
        .rposition(|&c| is_white(c))
        .map_or(0, |i| i + 1);
    (before.get(at) == Some(&u16::from(b'@')) && at + 1 < before.len())
        .then(|| (at, &before[at + 1..]))
}

/// Append the palette's task outside any unclosed fenced code block.
pub fn append_task(source: &str, content: &str, today: Date) -> String {
    let line = content
        .split_whitespace()
        .map(|word| {
            word.strip_prefix('@')
                .and_then(|phrase| parse_date_phrase(phrase, today))
                .map_or_else(|| word.to_owned(), |date| format!("📅 {}", date.iso()))
        })
        .collect::<Vec<_>>()
        .join(" ");
    let units = u(source);
    let markdown = Markdown::parse(&units);
    let mut output = source.to_owned();
    if !source.is_empty() && !source.ends_with('\n') {
        output.push('\n');
    }
    if let Some(&(first, last)) = markdown.fences.last()
        && markdown.lines[last].kind != LineKind::FenceClose
        && let Some((marker, len)) = opens_fence(
            &units,
            markdown.lines[first].start,
            markdown.lines[first].end,
        )
    {
        output.extend(std::iter::repeat_n(
            char::from_u32(u32::from(marker)).unwrap_or('`'),
            len,
        ));
        output.push('\n');
    }
    output.push_str("- [ ] ");
    output.push_str(&line);
    output.push('\n');
    output
}

/// Paste an http(s) URL over a one-line selection: `[selection](url)`.
pub fn paste_url(s: &[u16], start: usize, length: usize, pasted: &[u16]) -> Option<NoteEdit> {
    let url = trim(pasted);
    if length == 0 || !is_web_url(url) {
        return None;
    }
    let selected = &s[start..start + length];
    if selected.contains(&u16::from(b'\n'))
        || selected.contains(&u16::from(b'\r'))
        || is_web_url(trim(selected))
    {
        return None;
    }
    let mut text = vec![u16::from(b'[')];
    text.extend_from_slice(selected);
    text.extend(u("]("));
    text.extend_from_slice(url);
    text.push(u16::from(b')'));
    let selection_start = start + text.len();
    Some(NoteEdit {
        start,
        length,
        text,
        selection_start,
        selection_length: 0,
    })
}

/// An absolute http/https URL as `Uri.TryCreate` accepts it (no whitespace, a host).
pub fn is_web_url(url: &[u16]) -> bool {
    if url.iter().any(|&c| is_white(c)) {
        return false;
    }
    let text = String::from_utf16_lossy(url);
    let lower = text.to_ascii_lowercase();
    let rest = if let Some(rest) = lower.strip_prefix("http://") {
        &text[text.len() - rest.len()..]
    } else if let Some(rest) = lower.strip_prefix("https://") {
        &text[text.len() - rest.len()..]
    } else {
        return false;
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let host_port = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
    let split = if host_port.starts_with('[') {
        match host_port.find(']') {
            Some(close) => close + 1,
            None => return false,
        }
    } else {
        host_port.rfind(':').unwrap_or(host_port.len())
    };
    let (host, port) = host_port.split_at(split);
    if host.is_empty() || host.chars().any(|c| "<>\"{}|\\^`".contains(c)) {
        return false;
    }
    match port.strip_prefix(':') {
        None => port.is_empty(),
        Some("") => true,
        Some(p) => {
            p.bytes().all(|b| b.is_ascii_digit()) && p.parse::<u32>().is_ok_and(|n| n <= 65535)
        }
    }
}

// ---- Line formats ----

fn eligible<'a>(touched: &[&'a Line]) -> Vec<&'a Line> {
    let result: Vec<&Line> = touched
        .iter()
        .copied()
        .filter(|l| !l.is_fenced() && !matches!(l.kind, LineKind::Table | LineKind::Rule))
        .collect();
    if result.len() > 1 {
        result
            .into_iter()
            .filter(|l| l.kind != LineKind::Blank)
            .collect()
    } else {
        result
    }
}

fn list_kind(line: &Line) -> ListKind {
    match line.kind {
        LineKind::Bullet => ListKind::Bullet,
        LineKind::Ordered => ListKind::Ordered,
        LineKind::Task => ListKind::Task,
        _ => ListKind::None,
    }
}

/// Apply a line format: on when absent, off when present.
pub fn format_line(s: &[u16], start: usize, length: usize, format: LineFormat) -> Option<NoteEdit> {
    match format {
        LineFormat::CodeBlock => toggle_code_block(s, start, length),
        LineFormat::Quote => toggle_quote(s, start, length),
        LineFormat::OrderedList => toggle_list(s, start, length, ListKind::Ordered),
        LineFormat::BulletList => toggle_list(s, start, length, ListKind::Bullet),
        LineFormat::TaskList => toggle_list(s, start, length, ListKind::Task),
        LineFormat::Heading(level) => set_heading(s, start, length, usize::from(level.min(3))),
    }
}

/// Line formatting at the selection, with the same rules the toggles use.
pub fn line_formatting(s: &[u16], start: usize, length: usize) -> LineFormatting {
    let md = Markdown::parse(s);
    let (first, _, touched) = md.touched(start, length);
    let line = &md.lines[first];
    let eligible = eligible(&touched);
    let list = match eligible.first() {
        Some(head) if eligible.iter().all(|l| list_kind(l) == list_kind(head)) => list_kind(head),
        _ => ListKind::None,
    };
    LineFormatting {
        heading_level: if line.kind == LineKind::Heading {
            line.heading_level
        } else {
            0
        },
        is_quote: !eligible.is_empty() && eligible.iter().all(|l| l.kind == LineKind::Quote),
        is_code_block: md.fence_block_of(first).is_some(),
        list,
    }
}

fn set_heading(s: &[u16], start: usize, length: usize, level: usize) -> Option<NoteEdit> {
    let md = Markdown::parse(s);
    let (_, _, touched) = md.touched(start, length);
    let lines = eligible(&touched);
    if lines.is_empty() {
        return None;
    }
    let level = if level > 0
        && lines
            .iter()
            .all(|l| l.kind == LineKind::Heading && l.heading_level.min(3) == level)
    {
        0
    } else {
        level
    };
    let prefix = if level > 0 {
        u(&format!("{} ", "#".repeat(level)))
    } else {
        Vec::new()
    };
    let mut changes = Changes::default();
    for line in &lines {
        let body = if matches!(line.kind, LineKind::Paragraph | LineKind::Blank) {
            line.start + line.indent
        } else {
            line.body_start()
        };
        if s[line.start..body] != prefix[..] {
            changes.add(line.start, body - line.start, &prefix);
        }
    }
    if changes.count() == 0 {
        return None;
    }
    let starts: Vec<usize> = lines.iter().map(|l| l.start).collect();
    finish(s, &changes, start, length, &starts, false)
}

fn toggle_list(s: &[u16], start: usize, length: usize, kind: ListKind) -> Option<NoteEdit> {
    let md = Markdown::parse(s);
    let (first, _, touched) = md.touched(start, length);
    let lines = eligible(&touched);
    if lines.is_empty() {
        return None;
    }
    let starts: Vec<usize> = lines.iter().map(|l| l.start).collect();
    let mut changes = Changes::default();
    if lines.iter().all(|l| list_kind(l) == kind) {
        for line in &lines {
            changes.add(
                line.start + line.indent,
                line.content_start - line.start - line.indent,
                &[],
            );
        }
        return finish(s, &changes, start, length, &starts, false);
    }
    let mut number = 1;
    if kind == ListKind::Ordered && first > 0 && md.lines[first - 1].kind == LineKind::Ordered {
        number = md.lines[first - 1].number + 1;
    }
    for line in &lines {
        let plain = matches!(line.kind, LineKind::Paragraph | LineKind::Blank);
        let mut marker = if line.is_list() || plain {
            s[line.start..line.start + line.indent].to_vec()
        } else {
            Vec::new()
        };
        let body = if plain {
            line.start + line.indent
        } else {
            line.body_start()
        };
        match kind {
            ListKind::Bullet => marker.extend(u("- ")),
            ListKind::Task if line.kind == LineKind::Task => {
                marker.extend_from_slice(&s[line.start + line.indent..line.content_start]);
            }
            ListKind::Task => marker.extend(u("- [ ] ")),
            _ => {
                marker.extend(u(&format!("{number}. ")));
                number += 1;
            }
        }
        changes.add(line.start, body - line.start, &marker);
    }
    finish(s, &changes, start, length, &starts, false)
}

fn toggle_quote(s: &[u16], start: usize, length: usize) -> Option<NoteEdit> {
    let md = Markdown::parse(s);
    let (first, last, touched) = md.touched(start, length);
    let lines: Vec<&Line> = touched
        .into_iter()
        .filter(|l| {
            !l.is_fenced() && !matches!(l.kind, LineKind::Table | LineKind::Rule | LineKind::Blank)
        })
        .collect();
    let mut changes = Changes::default();
    if lines.is_empty() {
        if first == last && md.lines[first].kind == LineKind::Blank {
            let blank = &md.lines[first];
            changes.add(blank.start, 0, &u("> "));
            return finish(s, &changes, blank.end + 2, 0, &[], true);
        }
        return None;
    }
    if lines.iter().all(|l| l.kind == LineKind::Quote) {
        for line in &lines {
            let at = line.start + line.indent;
            let width = if at + 1 < line.end && is_space_or_tab(s[at + 1]) {
                2
            } else {
                1
            };
            changes.add(at, width, &[]);
        }
    } else {
        for line in &lines {
            changes.add(line.start, 0, &u("> "));
        }
    }
    finish(s, &changes, start, length, &[], false)
}

fn toggle_code_block(s: &[u16], start: usize, length: usize) -> Option<NoteEdit> {
    let md = Markdown::parse(s);
    let (first, last) = md.lines_touching(start, length);
    let mut changes = Changes::default();
    if let Some((block_first, block_last)) = md.fence_block_of(first) {
        let open = &md.lines[block_first];
        let close = &md.lines[block_last];
        if close.kind == LineKind::FenceClose
            && block_last == block_first + 1
            && close.next == close.end
        {
            changes.add(open.start, close.end - open.start, &[]);
            return finish(s, &changes, start, length, &[], false);
        }
        changes.add(open.start, open.next - open.start, &[]);
        if close.kind == LineKind::FenceClose && block_last != block_first {
            if close.next > close.end {
                changes.add(close.start, close.next - close.start, &[]);
            } else {
                let previous = &md.lines[block_last - 1];
                changes.add(previous.end, close.end - previous.end, &[]);
            }
        }
        return finish(s, &changes, start, length, &[], false);
    }
    let first_line = &md.lines[first];
    let last_line = &md.lines[last];
    if first == last && first_line.kind == LineKind::Blank {
        changes.add(
            first_line.start,
            first_line.end - first_line.start,
            &u("```\n\n```"),
        );
        return finish(s, &changes, first_line.start + 4, 0, &[], true);
    }
    changes.add(first_line.start, 0, &u("```\n"));
    changes.add(last_line.end, 0, &u("\n```"));
    finish(s, &changes, start + 4, length, &[], true)
}

// ---- Dates ----

impl Date {
    pub fn iso(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    /// `yyyy-MM-dd`, strictly.
    pub fn parse_iso(text: &str) -> Option<Date> {
        let b = text.as_bytes();
        if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
            return None;
        }
        let num = |r: std::ops::Range<usize>| -> Option<u32> {
            b[r.clone()]
                .iter()
                .all(u8::is_ascii_digit)
                .then(|| text[r].parse().ok())
                .flatten()
        };
        Date::new(num(0..4)? as i32, num(5..7)?, num(8..10)?)
    }

    pub fn new(year: i32, month: u32, day: u32) -> Option<Date> {
        ((1..=9999).contains(&year)
            && (1..=12).contains(&month)
            && day >= 1
            && day <= days_in_month(year, month))
        .then_some(Date { year, month, day })
    }

    fn days(self) -> i64 {
        // Days from civil (Howard Hinnant), 1970-01-01 = 0.
        let y = i64::from(self.year) - i64::from(self.month <= 2);
        let era = y.div_euclid(400);
        let yoe = y - era * 400;
        let m = i64::from(self.month);
        let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + i64::from(self.day) - 1;
        let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
        era * 146_097 + doe - 719_468
    }

    fn from_days(z: i64) -> Date {
        let z = z + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z - era * 146_097;
        let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u32;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
        let year = (yoe + era * 400 + i64::from(month <= 2)) as i32;
        Date { year, month, day }
    }

    /// The date `days` after 1970-01-01.
    pub fn from_unix_days(days: i64) -> Date {
        Date::from_days(days)
    }

    pub fn add_days(self, days: i64) -> Date {
        Date::from_days(self.days() + days)
    }

    /// Sunday = 0, as .NET `DayOfWeek`.
    fn day_of_week(self) -> i64 {
        (self.days() + 4).rem_euclid(7)
    }

    fn monday(self) -> Date {
        self.add_days(-((self.day_of_week() + 6) % 7))
    }
}

fn days_in_month(year: i32, month: u32) -> u32 {
    match month {
        2 if (year % 4 == 0 && year % 100 != 0) || year % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// NFKC for the characters a date phrase uses: full-width ASCII becomes ASCII.
fn fold_width(text: &str) -> String {
    text.chars()
        .map(|c| match c {
            '\u{FF01}'..='\u{FF5E}' => char::from_u32(c as u32 - 0xFEE0).unwrap_or(c),
            '\u{3000}' => ' ',
            _ => c,
        })
        .collect()
}

/// `今日 / 明日 / 明後日 / 3日後 / 金曜 / 来週 / 来週金曜 / 今週金曜 / 10/3 / 10月3日 / 2026-10-03`.
pub fn parse_date_phrase(phrase: &str, today: Date) -> Option<Date> {
    let text = fold_width(phrase.trim_matches(|c: char| c.is_whitespace()));
    match text.as_str() {
        "" => return None,
        "今日" | "きょう" | "本日" => return Some(today),
        "明日" | "あした" | "あす" => return Some(today.add_days(1)),
        "明後日" | "あさって" => return Some(today.add_days(2)),
        "来週" => return Some(today.monday().add_days(7)),
        _ => {}
    }
    let digits = |s: &str, min: usize, max: usize| {
        (s.len() >= min && s.len() <= max && s.bytes().all(|b| b.is_ascii_digit()))
            .then(|| s.parse::<i64>().ok())
            .flatten()
    };
    if let Some(n) = text.strip_suffix("日後").and_then(|n| digits(n, 1, 3)) {
        return Some(today.add_days(n));
    }
    let (week, rest) = if let Some(rest) = text.strip_prefix("来週") {
        (Some(7), rest)
    } else if let Some(rest) = text.strip_prefix("今週") {
        (Some(0), rest)
    } else {
        (None, text.as_str())
    };
    let mut chars = rest.chars();
    if let Some(day) = chars
        .next()
        .and_then(|c| "日月火水木金土".find(c).map(|i| i as i64 / 3))
        && matches!(chars.as_str(), "曜" | "曜日")
    {
        let offset = (day + 6) % 7;
        return Some(match week {
            Some(base) => today.monday().add_days(base + offset),
            None => {
                let ahead = (day - today.day_of_week() + 7) % 7;
                today.add_days(if ahead == 0 { 7 } else { ahead })
            }
        });
    }
    let parts: Vec<&str> = text.split(['-', '/', '.']).collect();
    if let [y, m, d] = parts[..]
        && let (Some(y), Some(m), Some(d)) = (digits(y, 4, 4), digits(m, 1, 2), digits(d, 1, 2))
    {
        return Date::new(y as i32, m as u32, d as u32);
    }
    let (m, d) = text
        .split_once('/')
        .or_else(|| text.split_once('月'))
        .map(|(m, d)| (m, d.strip_suffix('日').unwrap_or(d)))?;
    let (m, d) = (digits(m, 1, 2)?, digits(d, 1, 2)?);
    (today.year..=today.year + 8)
        .filter_map(|year| Date::new(year, m as u32, d as u32))
        .find(|&date| date >= today)
}

// ---- UTF-8 editors ----

/// Run `f` on the UTF-16 form of `text` with a UTF-8 selection, and return the edited text with the
/// new UTF-8 selection.
pub fn apply_utf8(
    text: &str,
    selection: (usize, usize),
    f: impl FnOnce(&[u16], usize, usize) -> Option<NoteEdit>,
) -> Option<(String, usize, usize)> {
    let units: Vec<u16> = text.encode_utf16().collect();
    let start = utf16_len(&text[..selection.0]);
    let end = utf16_len(&text[..selection.1]);
    let edit = f(&units, start, end - start)?;
    let mut updated = units[..edit.start].to_vec();
    updated.extend_from_slice(&edit.text);
    updated.extend_from_slice(&units[edit.start + edit.length..]);
    let updated = String::from_utf16_lossy(&updated);
    let a = utf8_offset(&updated, edit.selection_start);
    let b = utf8_offset(&updated, edit.selection_start + edit.selection_length);
    Some((updated, a, b))
}

pub fn utf16_len(text: &str) -> usize {
    text.chars().map(char::len_utf16).sum()
}

/// The UTF-8 offset of a UTF-16 index (rounded down to a character boundary).
pub fn utf8_offset(text: &str, units: usize) -> usize {
    let mut seen = 0;
    for (offset, ch) in text.char_indices() {
        if seen + ch.len_utf16() > units {
            return offset;
        }
        seen += ch.len_utf16();
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(
        text: &str,
        at: usize,
        f: fn(&[u16], usize, usize) -> Option<NoteEdit>,
    ) -> Option<String> {
        apply_utf8(text, (at, at), f).map(|(t, _, _)| t)
    }

    #[test]
    fn enter_continues_and_leaves_lists() {
        assert_eq!(
            run("* [x] a", 7, return_key).as_deref(),
            Some("* [x] a\n* [ ] ")
        );
        assert_eq!(
            run("1) a\n2) b", 4, return_key).as_deref(),
            Some("1) a\n2) \n3) b")
        );
        assert_eq!(run("- ", 2, return_key).as_deref(), Some(""));
    }

    #[test]
    fn dates_follow_the_phrases() {
        let today = Date::new(2026, 10, 3).unwrap(); // Saturday
        let p = |s| parse_date_phrase(s, today).map(Date::iso);
        assert_eq!(p("明日").as_deref(), Some("2026-10-04"));
        assert_eq!(p("金曜").as_deref(), Some("2026-10-09"));
        assert_eq!(p("来週").as_deref(), Some("2026-10-05"));
        assert_eq!(p("今週月曜日").as_deref(), Some("2026-09-28"));
        assert_eq!(p("１０/３").as_deref(), Some("2026-10-03"));
        assert_eq!(p("2/29").as_deref(), Some("2028-02-29"));
    }
}
