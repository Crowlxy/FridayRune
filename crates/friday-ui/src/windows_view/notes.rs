//! The Notes editor, its searchable list, and its floating controls.

use std::cell::RefCell;
use std::ops::Range;

use rune::{
    Align, Color, Cx, El, KeyEvent, LineFill, ResizeEdge, ScrollFade, Shape, Span, Spring,
    TextHighlight, TextStyle, Transition, Tx, canvas, col, el, row, spacer, text, text_input,
};
use rune_highlights::{Highlighter, Lang, Token};
use rune_markdown::{CodeBlockKind, Event, LinkType, Options, Parser, Tag, TagEnd};

use super::surface_window;
use crate::glass::{Glass, glass_surface};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::{FridayUiState, NoteFormat};
use crate::tokens::{FridayTheme, dim, typo};
use crate::widgets::{glyph, hairline, settings_button};

const STYLE: [(&str, &str, &str, NoteFormat); 5] = [
    ("bold", "", "太字  Ctrl+B", NoteFormat::Bold),
    ("italic", "", "斜体  Ctrl+I", NoteFormat::Italic),
    (
        "strike",
        "",
        "取り消し線  Ctrl+Shift+X",
        NoteFormat::Strike,
    ),
    ("code", "", "コード  Ctrl+E", NoteFormat::Code),
    ("link", "", "リンク  Ctrl+K", NoteFormat::Link),
];

const BLOCK: [(&str, &str, &str, NoteFormat); 2] = [
    (
        "code-block",
        "",
        "コードのブロック  Ctrl+Alt+C",
        NoteFormat::CodeBlock,
    ),
    ("quote", "", "引用  Ctrl+Shift+B", NoteFormat::Prefix("> ")),
];

const LIST: [(&str, &str, &str, NoteFormat); 3] = [
    (
        "ordered",
        "",
        "番号付きリスト  Ctrl+Shift+7",
        NoteFormat::Prefix("1. "),
    ),
    (
        "list",
        "",
        "箇条書き  Ctrl+Shift+8",
        NoteFormat::Prefix("- "),
    ),
    (
        "task",
        "",
        "タスク  Ctrl+Shift+9",
        NoteFormat::Prefix("- [ ] "),
    ),
];

/// Side inset of the centred header title: the right cluster is the toolbar (3 × 28 buttons +
/// 2 × 2 gaps = 88), a 4 gap, the 28 close button and a 12 margin (132), plus 8 breathing room,
/// mirrored on the left so the title stays centred.
const HEADER_TITLE_INSET: f32 = 140.0;

/// Left edge shared by the note text and the character count.
const TEXT_INSET: f32 = 20.0;

/// Inset between the format bar's edge and its buttons.
const BAR_INSET: f32 = 4.0;
/// Outer radius of the format bar, concentric with its buttons.
const BAR_RADIUS: f32 = dim::RADIUS_ROW + BAR_INSET;
/// The find bar's 24 px buttons sit 5 px in from its edge.
const FIND_HEIGHT: f32 = 34.0;
const FIND_INSET: f32 = 5.0;
const FIND_RADIUS: f32 = dim::RADIUS_ROW + FIND_INSET;
/// Hover / press / selection fills spring quickly and without bounce (a pointer feels no lag).
const BUTTON_SPRING: Spring = Spring::new(0.18, 0.0);
/// The format bar opens and closes on a soft spring with a hint of bounce, so the glass bar
/// breathes open towards the left rather than snapping (`motion.md`: brief, cancellable).
const BAR_SPRING: Spring = Spring::new(0.42, 0.12);
/// How far a two-row format bar (2 × 28 buttons + 4 gap + 2 × 4 inset = 68) rises above the
/// footer's fixed 52 pt (it sits 8 pt off the bottom): 68 + 8 − 52.
const WRAPPED_BAR_RISE: f32 = 24.0;
/// Seconds between successive format buttons popping in or out.
const BUTTON_STAGGER: f32 = 0.018;

/// Thickness of the window's resize edges: thin enough to leave the text and the header drag
/// alone, and the corners a little larger because they are harder to hit.
const RESIZE_EDGE: f32 = 5.0;
const RESIZE_CORNER: f32 = 12.0;

const HEADINGS: [(u8, &str); 4] = [
    (1, "見出し 1"),
    (2, "見出し 2"),
    (3, "見出し 3"),
    (0, "本文"),
];

pub fn notes_view(s: &FridayUiState, t: &FridayTheme, cx: &mut Cx<FridayUiState>) -> El {
    let [width, height] = cx
        .layout_size("notes-root")
        .unwrap_or([s.note_window_width, s.note_window_height]);
    // Plain buttons: nothing scrolls under the header, so it needs no glass of its own.
    let toolbar = row()
        .key("notes-toolbar")
        .role("toolbar")
        .label("ノートの操作")
        .no_window_drag()
        .gap(2.0)
        .child(note_button(
            "note-new",
            glyphs::ADD,
            "新しいノート  Ctrl+N",
            t.text_secondary,
            28.0,
            t,
            |s, tx| {
                s.new_note();
                s.focus_note_editor(tx);
            },
        ))
        .child(note_button(
            "note-browse",
            glyphs::NOTES_BROWSE,
            "ノートを選ぶ  Ctrl+P",
            t.text_secondary,
            28.0,
            t,
            |s, tx| {
                if s.note_switcher_open {
                    s.close_note_switcher(tx)
                } else {
                    s.open_note_switcher(tx)
                }
            },
        ))
        .child(note_button(
            "note-folder",
            glyphs::FOLDER,
            "ノートのフォルダを開く  Ctrl+O",
            t.text_secondary,
            28.0,
            t,
            |s, _| s.open_notes_folder(),
        ));

    let title = s.active_note_display_title();
    let header = el()
        .key("notes-header")
        .w_full()
        .h(52.0)
        .window_drag()
        .child(
            row()
                .pin(
                    Some(HEADER_TITLE_INSET),
                    Some(0.0),
                    Some(HEADER_TITLE_INSET),
                    Some(0.0),
                )
                .center()
                .child(
                    text(title)
                        .key("notes-title")
                        .w_full()
                        .min_w(0.0)
                        .align(Align::Center)
                        .truncate()
                        // The note's own heading carries the weight; this only labels the window.
                        .font(row_text())
                        .color(t.text_secondary),
                ),
        )
        .child(
            row()
                .pin(None, Some(0.0), Some(12.0), Some(0.0))
                .gap(4.0)
                .center_y()
                .child(toolbar)
                .child(
                    note_button(
                        "note-close",
                        glyphs::DISMISS,
                        "ノートを閉じる  Esc",
                        t.text_tertiary,
                        28.0,
                        t,
                        |s, tx| {
                            s.close_notes();
                            tx.request_poll();
                        },
                    )
                    .focusable(false),
                ),
        );

    let mut content = col().key("notes-content").child(header);
    if s.has_active_note() {
        let wraps = format_bar_wraps(s, width);
        content = content
            .child(editor(s, wraps, t))
            .child(footer(s, wraps, t));
    } else {
        content = content.child(empty_editor(s.note_empty_eyes, t));
    }
    let mut root = surface_window("notes-root", "Notes", s, t, content);
    if s.note_find_open {
        root = root.child(find_bar(s, t));
    }
    if s.note_heading_open || s.note_switcher_open {
        root = root.child(
            el().key("note-dismiss-layer")
                .pin(Some(0.0), Some(52.0), Some(0.0), Some(0.0))
                .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
                    s.note_heading_open = false;
                    if s.note_switcher_open {
                        s.close_note_switcher(tx);
                    }
                }),
        );
    }
    if s.note_switcher_open {
        root = root.child(note_switcher(s, height, t));
    }
    if s.note_heading_open {
        root = root.child(heading_menu(s, format_bar_wraps(s, width), t));
    }
    if s.note_trash.is_some() {
        root = root.child(trash_dialog(s, t));
    }
    if let Some(h) = &s.hud {
        root = root.child(crate::palette::overlays::hud_toast_on(h, false, true, t));
    }
    root.children(resize_edges())
}

/// Grab areas along the window's edges and corners. The window is borderless, so Windows reports
/// its whole area as client and offers no sizing border of its own.
fn resize_edges() -> [El; 8] {
    const O: Option<f32> = Some(0.0);
    let grab = |key: &'static str, edge| {
        el().key(key)
            .window_resize(edge)
            // The wheel still scrolls the note under the edge.
            .wheel_passes_below()
    };
    let corner = |key, edge| grab(key, edge).size(RESIZE_CORNER, RESIZE_CORNER);
    [
        grab("notes-resize-n", ResizeEdge::North)
            .pin(O, O, O, None)
            .h(RESIZE_EDGE),
        grab("notes-resize-s", ResizeEdge::South)
            .pin(O, None, O, O)
            .h(RESIZE_EDGE),
        grab("notes-resize-w", ResizeEdge::West)
            .pin(O, O, None, O)
            .w(RESIZE_EDGE),
        grab("notes-resize-e", ResizeEdge::East)
            .pin(None, O, O, O)
            .w(RESIZE_EDGE),
        // After the sides, so a corner wins where they meet.
        corner("notes-resize-nw", ResizeEdge::NorthWest).pin(O, O, None, None),
        corner("notes-resize-ne", ResizeEdge::NorthEast).pin(None, O, O, None),
        corner("notes-resize-sw", ResizeEdge::SouthWest).pin(O, None, None, O),
        corner("notes-resize-se", ResizeEdge::SouthEast).pin(None, None, O, O),
    ]
}

/// Whether the open format bar is too wide for the window and wraps to two rows.
fn format_bar_wraps(s: &FridayUiState, width: f32) -> bool {
    let digits = s.note_utf16_len().to_string().len();
    s.note_toolbar_open && s.note_toolbar_available() && width < 463.0 + digits as f32 * 7.0
}

fn editor(s: &FridayUiState, wraps: bool, t: &FridayTheme) -> El {
    // A wrapped format bar floats this far over the editor's bottom edge (`footer`), so the last
    // line can scroll clear of it and the caret is revealed above it.
    let under_bar = if wraps { WRAPPED_BAR_RISE } else { 0.0 };
    let (spans, strikes, line_fills) = if s.backend.settings().notes_render_markdown {
        s.note_markdown_cached(
            (t.dark, t.text_tertiary, t.text_secondary),
            |source, range| markdown_spans(source, range, t),
        )
    } else {
        (Vec::new(), Vec::new(), Vec::new())
    };
    let (start, end) = s.note_editor.range();
    let highlight = (s.note_find_open && start < end)
        .then(|| TextHighlight::new(start..end, find_highlight(t)).key("note-find-hit"));
    col()
        .key("notes-body")
        .w_full()
        .min_h(0.0)
        .grow(1.0)
        .scroll(rune::ScrollSpec::default())
        .scroll_fade(ScrollFade::strength(14.0))
        .scroll_margin(6.0 + under_bar)
        .child(
            text_input(&s.note_editor, typo::note_body())
                .key("note-editor")
                .label("ノート本文")
                .w_full()
                .grow(1.0)
                .px(TEXT_INSET)
                .pt(6.0)
                .pb(under_bar)
                .color(note_text(t))
                .text_highlights(highlight)
                .spans(spans)
                .strikes(strikes)
                .line_fills(line_fills)
                .reveal_caret_on_focus(true)
                .on_edit(|s: &mut FridayUiState| &mut s.note_editor)
                .on_input_change(FridayUiState::note_source_changed)
                .on_input_paste(|s: &mut FridayUiState, content, tx| {
                    s.paste_into_note(content.text(), tx)
                })
                .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                    s.handle_key(ev, tx)
                }),
        )
}

type Strike = (usize, usize, Option<Color>);

const MD_OPTIONS: Options = Options::ENABLE_STRIKETHROUGH
    .union(Options::ENABLE_TASKLISTS)
    .union(Options::ENABLE_TABLES);

thread_local! {
    static CODE_HIGHLIGHTER: RefCell<Highlighter> = RefCell::new(Highlighter::new());
}

struct CodeBlockState {
    /// `None` for indented code blocks, `Some(None)` for fenced blocks without a recognized
    /// language, `Some(Some(lang))` for fenced blocks highlighted with `rune_highlights`.
    fenced_lang: Option<Option<Lang>>,
    range: Range<usize>,
    line_ranges: Vec<Range<usize>>,
}

struct LinkFrame {
    outer: Range<usize>,
    link_type: LinkType,
    inner_start: Option<usize>,
    inner_end: Option<usize>,
}

struct HeadingState {
    range: Range<usize>,
    size: f32,
}

fn markdown_spans(
    source: &str,
    selected: (usize, usize),
    t: &FridayTheme,
) -> (Vec<Span>, Vec<Strike>, Vec<LineFill>) {
    let mut spans = Vec::new();
    let mut marker_spans = Vec::new();
    let mut strikes = Vec::new();
    let mut line_fills = Vec::new();
    if source.is_empty() {
        return (spans, strikes, line_fills);
    }

    let bytes = source.as_bytes();
    let link_color = crate::tokens::rgba(59, 130, 246, 1.0);
    let mut code_block: Option<CodeBlockState> = None;
    let mut heading: Option<HeadingState> = None;
    let mut link_stack: Vec<LinkFrame> = Vec::new();
    let mut emphasis_stack: Vec<Range<usize>> = Vec::new();
    let mut strong_stack: Vec<Range<usize>> = Vec::new();
    let mut strike_stack: Vec<Range<usize>> = Vec::new();
    let mut quote_depth = 0usize;
    let mut table_range: Option<Range<usize>> = None;
    let mut table_head_end: Option<usize> = None;

    for (event, range) in Parser::new_ext(source, MD_OPTIONS).into_offset_iter() {
        let range = clamp_range(source, range);
        if let Some(frame) = link_stack.last_mut()
            && !matches!(
                &event,
                Event::Start(Tag::Link { .. }) | Event::End(TagEnd::Link)
            )
            && range.start >= frame.outer.start
            && range.end <= frame.outer.end
            && range.start < range.end
        {
            frame.inner_start = Some(
                frame
                    .inner_start
                    .map_or(range.start, |s| s.min(range.start)),
            );
            frame.inner_end = Some(frame.inner_end.map_or(range.end, |e| e.max(range.end)));
        }

        if let Some(cb) = code_block.as_mut() {
            match event {
                Event::Text(_) => {
                    if range.start < range.end {
                        cb.line_ranges.push(range);
                    }
                    continue;
                }
                Event::End(TagEnd::CodeBlock) => {
                    let cb = code_block.take().expect("code block state");
                    style_code_block(
                        source,
                        selected,
                        cb,
                        t,
                        &mut spans,
                        &mut marker_spans,
                        &mut line_fills,
                    );
                    continue;
                }
                _ => continue,
            }
        }

        match event {
            Event::Start(Tag::CodeBlock(kind)) => {
                let fenced_lang = match kind {
                    CodeBlockKind::Indented => None,
                    CodeBlockKind::Fenced(info) => {
                        let tag = info.split_whitespace().next().unwrap_or("");
                        let lang = (!tag.is_empty())
                            .then(|| Lang::from_name(tag))
                            .flatten()
                            .filter(|&l| l != Lang::PLAIN);
                        Some(lang)
                    }
                };
                code_block = Some(CodeBlockState {
                    fenced_lang,
                    range,
                    line_ranges: Vec::new(),
                });
            }
            Event::Start(Tag::Heading { level, .. }) => {
                let idx = (level as usize).saturating_sub(1).min(2);
                let size = [26.0, 22.0, 17.0][idx];
                heading = Some(HeadingState { range, size });
            }
            Event::End(TagEnd::Heading(_)) => {
                if let Some(h) = heading.take() {
                    style_heading(source, selected, h, t, &mut spans, &mut marker_spans);
                }
            }
            Event::Start(Tag::BlockQuote(_)) => {
                let fill_end = trim_trailing_eol(source, range.start, range.end);
                if quote_depth == 0 && range.start < fill_end {
                    line_fills
                        .push(LineFill::new(range.start, fill_end).left_bar(2.0, t.text_tertiary));
                    style_quote_markers(source, range.start, fill_end, t, &mut spans);
                }
                quote_depth += 1;
            }
            Event::End(TagEnd::BlockQuote(_)) => {
                quote_depth = quote_depth.saturating_sub(1);
            }
            Event::Start(Tag::Item) => {
                let (ls, le) = line_bounds(source, range.start);
                if ls < le {
                    let prefix_end = skip_quote_and_spaces(bytes, ls, le);
                    let marker_len = list_bullet_marker(&source[prefix_end..le]);
                    if marker_len > 0 {
                        spans.push(
                            Span::new(prefix_end, prefix_end + marker_len).color(t.text_tertiary),
                        );
                    }
                }
            }
            Event::TaskListMarker(checked) => {
                if range.start < range.end {
                    let ink = if checked { link_color } else { t.text_tertiary };
                    spans.push(Span::new(range.start, range.end).color(ink));
                }
            }
            Event::Rule => {
                let end = trim_trailing_eol(source, range.start, range.end);
                if range.start < end {
                    spans.push(Span::new(range.start, end).color(t.text_tertiary));
                }
            }
            Event::Start(Tag::Table(_)) => {
                table_range = Some(range);
                table_head_end = None;
            }
            Event::End(TagEnd::TableHead) => {
                let head_end = trim_trailing_eol(source, range.start, range.end);
                if range.start < head_end {
                    spans.push(Span::new(range.start, head_end).bold());
                    style_table_pipes(source, range.start, head_end, t, &mut spans);
                }
                table_head_end = Some(head_end);
            }
            Event::End(TagEnd::TableRow) => {
                let row_end = trim_trailing_eol(source, range.start, range.end);
                if range.start < row_end {
                    style_table_pipes(source, range.start, row_end, t, &mut spans);
                }
            }
            Event::End(TagEnd::Table) => {
                if let (Some(t_range), Some(head_end)) = (table_range.take(), table_head_end.take())
                {
                    let delim_start = advance_eol(bytes, head_end, t_range.end);
                    if delim_start < t_range.end {
                        let (_, delim_end) = line_bounds(source, delim_start);
                        let delim_end = delim_end.min(t_range.end);
                        if delim_start < delim_end {
                            spans.push(Span::new(delim_start, delim_end).color(t.text_tertiary));
                        }
                    }
                }
            }
            Event::Code(_) => {
                let active = is_active_range(source, selected, range.clone());
                let (open_run, close_run) = matching_edge_runs(&source[range.clone()], b'`');
                let (a, b) = if open_run > 0 && open_run == close_run {
                    let a = range.start + open_run;
                    let b = range.end.saturating_sub(close_run);
                    if a <= b {
                        (a, b)
                    } else {
                        (range.start, range.end)
                    }
                } else {
                    (range.start, range.end)
                };
                if a < b {
                    spans.push(Span::new(a, b).mono().bg(code_fill(t), 2.0));
                }
                push_marker(&mut marker_spans, range.start, a, active, None, t);
                push_marker(&mut marker_spans, b, range.end, active, None, t);
            }
            Event::Start(Tag::Emphasis) => emphasis_stack.push(range),
            Event::End(TagEnd::Emphasis) => {
                if let Some(outer) = emphasis_stack.pop() {
                    let active = is_active_range(source, selected, outer.clone());
                    let m = delim_width(&source[outer.clone()], b"*_", 1);
                    let a = outer.start + m;
                    let b = outer.end.saturating_sub(m);
                    if a < b {
                        spans.push(Span::new(a, b).italic());
                    }
                    push_marker(&mut marker_spans, outer.start, a, active, None, t);
                    push_marker(&mut marker_spans, b, outer.end, active, None, t);
                }
            }
            Event::Start(Tag::Strong) => strong_stack.push(range),
            Event::End(TagEnd::Strong) => {
                if let Some(outer) = strong_stack.pop() {
                    let active = is_active_range(source, selected, outer.clone());
                    let m = delim_width(&source[outer.clone()], b"*_", 2);
                    let a = outer.start + m;
                    let b = outer.end.saturating_sub(m);
                    if a < b {
                        spans.push(Span::new(a, b).bold());
                    }
                    push_marker(&mut marker_spans, outer.start, a, active, None, t);
                    push_marker(&mut marker_spans, b, outer.end, active, None, t);
                }
            }
            Event::Start(Tag::Strikethrough) => strike_stack.push(range),
            Event::End(TagEnd::Strikethrough) => {
                if let Some(outer) = strike_stack.pop() {
                    let active = is_active_range(source, selected, outer.clone());
                    let (open_run, close_run) = matching_edge_runs(&source[outer.clone()], b'~');
                    let m = if open_run > 0 && close_run > 0 {
                        open_run.min(close_run).min(2)
                    } else {
                        0
                    };
                    let a = outer.start + m;
                    let b = outer.end.saturating_sub(m);
                    if a < b {
                        strikes.push((a, b, Some(t.text_secondary)));
                    }
                    push_marker(&mut marker_spans, outer.start, a, active, None, t);
                    push_marker(&mut marker_spans, b, outer.end, active, None, t);
                }
            }
            Event::Start(Tag::Link { link_type, .. }) => {
                link_stack.push(LinkFrame {
                    outer: range,
                    link_type,
                    inner_start: None,
                    inner_end: None,
                });
            }
            Event::End(TagEnd::Link) => {
                if let Some(frame) = link_stack.pop() {
                    let active = is_active_range(source, selected, frame.outer.clone());
                    let (a, b) = match frame.link_type {
                        LinkType::Autolink | LinkType::Email => {
                            let is_angled = bytes.get(frame.outer.start) == Some(&b'<')
                                && frame.outer.end > frame.outer.start + 1
                                && bytes.get(frame.outer.end - 1) == Some(&b'>');
                            if is_angled {
                                (frame.outer.start + 1, frame.outer.end - 1)
                            } else {
                                (frame.outer.start, frame.outer.end)
                            }
                        }
                        _ => match (frame.inner_start, frame.inner_end) {
                            (Some(s), Some(e)) if s < e => (s, e),
                            _ => (frame.outer.start, frame.outer.end),
                        },
                    };
                    if a < b {
                        spans.push(Span::new(a, b).color(link_color).underline(link_color));
                    }
                    push_marker(&mut marker_spans, frame.outer.start, a, active, None, t);
                    push_marker(&mut marker_spans, b, frame.outer.end, active, None, t);
                }
            }
            _ => {}
        }
    }

    if let Some(cb) = code_block.take() {
        style_code_block(
            source,
            selected,
            cb,
            t,
            &mut spans,
            &mut marker_spans,
            &mut line_fills,
        );
    }

    // Marker spans are appended last so delimiter reveal/hide rules always win over outer
    // formatting spans (such as headings, bold, or links) when attributes are flattened.
    spans.extend(marker_spans);
    (spans, strikes, line_fills)
}

fn style_heading(
    source: &str,
    selected: (usize, usize),
    h: HeadingState,
    t: &FridayTheme,
    spans: &mut Vec<Span>,
    marker_spans: &mut Vec<Span>,
) {
    let bytes = source.as_bytes();
    let end = trim_trailing_eol(source, h.range.start, h.range.end);
    if h.range.start >= end {
        return;
    }
    let active = is_active_range(source, selected, h.range.start..end);
    let (first_ls, first_le) = line_bounds(source, h.range.start);
    let first_le = first_le.min(end);
    let prefix_end = skip_quote_and_spaces(bytes, first_ls, first_le);
    let hashes = bytes[prefix_end..first_le]
        .iter()
        .take_while(|&&b| b == b'#')
        .count();
    let is_atx = (1..=6).contains(&hashes)
        && bytes
            .get(prefix_end + hashes)
            .is_none_or(|&b| b == b' ' || b == b'\t' || prefix_end + hashes == first_le);

    if is_atx {
        spans.push(Span::new(h.range.start, end).size(h.size).bold());
        let mut marker_end = prefix_end + hashes;
        if marker_end < first_le && matches!(bytes[marker_end], b' ' | b'\t') {
            marker_end += 1;
        }
        push_marker(
            marker_spans,
            prefix_end,
            marker_end,
            active,
            Some(h.size),
            t,
        );
        // Optional ATX closing hash sequence (`## Title ##`).
        let mut close_end = first_le;
        while close_end > marker_end && matches!(bytes[close_end - 1], b' ' | b'\t') {
            close_end -= 1;
        }
        let mut hash_start = close_end;
        while hash_start > marker_end && bytes[hash_start - 1] == b'#' {
            hash_start -= 1;
        }
        if hash_start < close_end
            && hash_start > marker_end
            && matches!(bytes[hash_start - 1], b' ' | b'\t')
        {
            push_marker(
                marker_spans,
                hash_start - 1,
                first_le,
                active,
                Some(h.size),
                t,
            );
        }
    } else {
        // Setext heading: underline occupies the last line of the heading range.
        let (last_ls, _) = line_bounds(source, end.saturating_sub(1));
        if last_ls > h.range.start {
            let content_end = trim_trailing_eol(source, h.range.start, last_ls);
            if h.range.start < content_end {
                spans.push(Span::new(h.range.start, content_end).size(h.size).bold());
            }
            push_marker(marker_spans, last_ls, end, active, Some(h.size), t);
        } else {
            spans.push(Span::new(h.range.start, end).size(h.size).bold());
        }
    }
}

fn style_code_block(
    source: &str,
    selected: (usize, usize),
    cb: CodeBlockState,
    t: &FridayTheme,
    spans: &mut Vec<Span>,
    marker_spans: &mut Vec<Span>,
    line_fills: &mut Vec<LineFill>,
) {
    let bytes = source.as_bytes();
    let fill_end = trim_trailing_eol(source, cb.range.start, cb.range.end);
    if cb.range.start < fill_end {
        line_fills.push(LineFill::new(cb.range.start, fill_end).bg(code_fill(t)));
    }

    let Some(maybe_lang) = cb.fenced_lang else {
        // Indented code block: monospace body without fence lines.
        push_mono_lines(source, cb.range.start, fill_end, spans);
        return;
    };

    let (open_ls, open_le) = line_bounds(source, cb.range.start);
    let open_start = cb.range.start.max(open_ls);
    let open_end = open_le.min(fill_end);
    let open_prefix = skip_quote_and_spaces(bytes, open_start, open_end);
    let fence_char = bytes.get(open_prefix).copied().unwrap_or(b'`');
    let fence_run = bytes[open_prefix..open_end]
        .iter()
        .take_while(|&&b| b == fence_char)
        .count();

    let open_active = selected.0 <= open_end && selected.1 >= open_start;
    if open_start < open_end {
        marker_spans.push(
            Span::new(open_start, open_end)
                .color(t.text_tertiary)
                .mono()
                .size(if open_active { 14.0 } else { 8.0 }),
        );
    }

    let (close_ls, close_le) = if fill_end > open_end {
        line_bounds(source, fill_end.saturating_sub(1))
    } else {
        (fill_end, fill_end)
    };
    let has_close = if close_ls > open_end {
        let close_prefix = skip_quote_and_spaces(bytes, close_ls, close_le.min(fill_end));
        let close_run = bytes[close_prefix..close_le.min(fill_end)]
            .iter()
            .take_while(|&&b| b == fence_char)
            .count();
        matches!(fence_char, b'`' | b'~')
            && close_run >= fence_run.max(3)
            && bytes[close_prefix + close_run..close_le.min(fill_end)]
                .iter()
                .all(|&b| b == b' ' || b == b'\t')
    } else {
        false
    };

    let body_start = advance_eol(bytes, open_end, fill_end);
    let body_end = if has_close {
        let close_end = close_le.min(fill_end);
        let close_active = selected.0 <= close_end && selected.1 >= close_ls;
        marker_spans.push(
            Span::new(close_ls, close_end)
                .color(t.text_tertiary)
                .mono()
                .size(if close_active { 14.0 } else { 8.0 }),
        );
        trim_trailing_eol(source, body_start, close_ls)
    } else {
        fill_end
    };

    if body_start < body_end {
        push_mono_lines(source, body_start, body_end, spans);
    }

    if let Some(lang) = maybe_lang
        && !cb.line_ranges.is_empty()
    {
        highlight_code_ranges(source, lang, &cb.line_ranges, t, spans);
    }
}

fn push_mono_lines(source: &str, start: usize, end: usize, spans: &mut Vec<Span>) {
    let bytes = source.as_bytes();
    let mut pos = start;
    while pos < end {
        let mut line_end = pos;
        while line_end < end && bytes[line_end] != b'\n' && bytes[line_end] != b'\r' {
            line_end += 1;
        }
        if pos < line_end {
            spans.push(Span::new(pos, line_end).mono().size(14.0));
        }
        pos = advance_eol(bytes, line_end, end);
        if pos == line_end {
            break;
        }
    }
}

fn highlight_code_ranges(
    source: &str,
    lang: Lang,
    ranges: &[Range<usize>],
    t: &FridayTheme,
    spans: &mut Vec<Span>,
) {
    let bytes = source.as_bytes();
    let first = &ranges[0];
    let contiguous = ranges
        .windows(2)
        .all(|w| w[0].end <= w[1].start && bytes[w[0].end..w[1].start].iter().all(|&b| b == b'\r'));

    if contiguous {
        let base = first.start;
        let last_end = ranges[ranges.len() - 1].end;
        let code = &source[base..last_end];
        let tokens = CODE_HIGHLIGHTER.with(|h| h.borrow_mut().highlight(lang, code));
        for (tok_range, tok) in tokens {
            if let Some(color) = syntax_color(tok, t) {
                let a = base + tok_range.start;
                let b = base + tok_range.end;
                if a < b
                    && b <= source.len()
                    && source.is_char_boundary(a)
                    && source.is_char_boundary(b)
                {
                    spans.push(Span::new(a, b).color(color));
                }
            }
        }
        return;
    }

    // Non-contiguous lines (e.g. fenced code block nested inside a blockquote or indented list).
    let mut buf = String::new();
    let mut segs: Vec<(usize, usize, usize)> = Vec::with_capacity(ranges.len());
    for r in ranges {
        if r.start < r.end && r.end <= source.len() {
            let buf_start = buf.len();
            buf.push_str(&source[r.clone()]);
            segs.push((buf_start, buf.len(), r.start));
        }
    }
    let tokens = CODE_HIGHLIGHTER.with(|h| h.borrow_mut().highlight(lang, &buf));
    for (tok_range, tok) in tokens {
        let Some(color) = syntax_color(tok, t) else {
            continue;
        };
        for &(seg_start, seg_end, src_start) in &segs {
            if tok_range.end <= seg_start {
                break;
            }
            if tok_range.start >= seg_end {
                continue;
            }
            let s = tok_range.start.max(seg_start) - seg_start + src_start;
            let e = tok_range.end.min(seg_end) - seg_start + src_start;
            if s < e
                && e <= source.len()
                && source.is_char_boundary(s)
                && source.is_char_boundary(e)
            {
                spans.push(Span::new(s, e).color(color));
            }
        }
    }
}

/// Harmonized Light & Dark syntax token palette for fenced code blocks inside Notes.
fn syntax_color(token: Token, t: &FridayTheme) -> Option<Color> {
    use crate::tokens::rgba;
    let name = token.name();
    let parent = name.split_once('.').map_or(name, |(p, _)| p);
    if t.dark {
        match name {
            "string.escape" | "keyword.operator" => Some(rgba(0x67, 0xE8, 0xF9, 1.0)),
            "diff.plus" => Some(rgba(0x86, 0xEF, 0xAC, 1.0)),
            "diff.minus" => Some(rgba(0xF8, 0x71, 0x71, 1.0)),
            _ => match parent {
                "comment" => Some(rgba(0x9C, 0xA3, 0xAF, 0.88)),
                "keyword" | "preproc" | "tag" | "selector" => Some(rgba(0xC0, 0x84, 0xFC, 1.0)),
                "string" | "text" => Some(rgba(0x86, 0xEF, 0xAC, 1.0)),
                "number" | "boolean" | "constant" => Some(rgba(0xFD, 0xBA, 0x74, 1.0)),
                "type" | "constructor" | "enum" => Some(rgba(0xFC, 0xD3, 0x4D, 1.0)),
                "function" => Some(rgba(0x60, 0xA5, 0xFA, 1.0)),
                "operator" => Some(rgba(0x67, 0xE8, 0xF9, 1.0)),
                "property" | "attribute" | "label" | "variant" | "namespace" => {
                    Some(rgba(0x93, 0xC5, 0xFD, 1.0))
                }
                _ => None,
            },
        }
    } else {
        match name {
            "string.escape" | "keyword.operator" => Some(rgba(0x0E, 0x74, 0x90, 1.0)),
            "diff.plus" => Some(rgba(0x15, 0x80, 0x3D, 1.0)),
            "diff.minus" => Some(rgba(0xB9, 0x1C, 0x1C, 1.0)),
            _ => match parent {
                "comment" => Some(rgba(0x6B, 0x72, 0x80, 0.90)),
                "keyword" | "preproc" | "tag" | "selector" => Some(rgba(0x7C, 0x3A, 0xED, 1.0)),
                "string" | "text" => Some(rgba(0x15, 0x80, 0x3D, 1.0)),
                "number" | "boolean" | "constant" => Some(rgba(0xC2, 0x41, 0x0C, 1.0)),
                "type" | "constructor" | "enum" => Some(rgba(0xB4, 0x53, 0x09, 1.0)),
                "function" => Some(rgba(0x1D, 0x4E, 0xD8, 1.0)),
                "operator" => Some(rgba(0x0E, 0x74, 0x90, 1.0)),
                "property" | "attribute" | "label" | "variant" | "namespace" => {
                    Some(rgba(0x25, 0x63, 0xEB, 1.0))
                }
                _ => None,
            },
        }
    }
}

fn push_marker(
    marker_spans: &mut Vec<Span>,
    start: usize,
    end: usize,
    active: bool,
    reveal_size: Option<f32>,
    t: &FridayTheme,
) {
    if start < end {
        let ink = if active {
            t.text_tertiary
        } else {
            Color::TRANSPARENT
        };
        let mut span = Span::new(start, end).color(ink);
        if active {
            if let Some(size) = reveal_size {
                span = span.size(size);
            }
        } else {
            span = span.size(1.0);
        }
        marker_spans.push(span);
    }
}

fn style_quote_markers(
    source: &str,
    start: usize,
    end: usize,
    t: &FridayTheme,
    spans: &mut Vec<Span>,
) {
    let bytes = source.as_bytes();
    let mut pos = start;
    while pos < end {
        let mut line_end = pos;
        while line_end < end && bytes[line_end] != b'\n' && bytes[line_end] != b'\r' {
            line_end += 1;
        }
        let mut i = pos;
        while i < line_end {
            let mut spaces = 0usize;
            while i < line_end && bytes[i] == b' ' && spaces < 3 {
                i += 1;
                spaces += 1;
            }
            if i < line_end && bytes[i] == b'>' {
                spans.push(Span::new(i, i + 1).color(t.text_tertiary));
                i += 1;
                if i < line_end && matches!(bytes[i], b' ' | b'\t') {
                    i += 1;
                }
            } else {
                break;
            }
        }
        pos = advance_eol(bytes, line_end, end);
        if pos == line_end {
            break;
        }
    }
}

fn style_table_pipes(
    source: &str,
    start: usize,
    end: usize,
    t: &FridayTheme,
    spans: &mut Vec<Span>,
) {
    let bytes = source.as_bytes();
    let mut i = start;
    while i < end {
        if bytes[i] == b'\\' {
            i += 2;
            continue;
        }
        if bytes[i] == b'|' {
            spans.push(Span::new(i, i + 1).color(t.text_tertiary));
        }
        i += 1;
    }
}

fn clamp_range(source: &str, range: Range<usize>) -> Range<usize> {
    let len = source.len();
    let mut s = range.start.min(len);
    let mut e = range.end.min(len);
    while s > 0 && !source.is_char_boundary(s) {
        s -= 1;
    }
    while e < len && !source.is_char_boundary(e) {
        e += 1;
    }
    if s > e { e..e } else { s..e }
}

fn line_bounds(source: &str, pos: usize) -> (usize, usize) {
    let bytes = source.as_bytes();
    let p = pos.min(bytes.len());
    let mut start = p;
    while start > 0 && bytes[start - 1] != b'\n' && bytes[start - 1] != b'\r' {
        start -= 1;
    }
    let mut end = p;
    while end < bytes.len() && bytes[end] != b'\n' && bytes[end] != b'\r' {
        end += 1;
    }
    (start, end)
}

fn trim_trailing_eol(source: &str, start: usize, mut end: usize) -> usize {
    let bytes = source.as_bytes();
    while end > start && matches!(bytes[end - 1], b'\n' | b'\r') {
        end -= 1;
    }
    end
}

fn advance_eol(bytes: &[u8], pos: usize, limit: usize) -> usize {
    if pos >= limit {
        return limit;
    }
    match bytes[pos] {
        b'\r' if pos + 1 < limit && bytes[pos + 1] == b'\n' => pos + 2,
        b'\r' | b'\n' => pos + 1,
        _ => pos,
    }
}

fn is_active_range(source: &str, selected: (usize, usize), range: Range<usize>) -> bool {
    let trimmed_end = trim_trailing_eol(source, range.start, range.end);
    let (ls, _) = line_bounds(source, range.start);
    let end_probe = if trimmed_end > range.start {
        trimmed_end - 1
    } else {
        range.start
    };
    let (_, le) = line_bounds(source, end_probe);
    selected.0 <= le && selected.1 >= ls
}

fn skip_quote_and_spaces(bytes: &[u8], start: usize, end: usize) -> usize {
    let mut i = start;
    while i < end {
        let mut s = i;
        let mut spaces = 0usize;
        while s < end && bytes[s] == b' ' && spaces < 3 {
            s += 1;
            spaces += 1;
        }
        if s < end && bytes[s] == b'>' {
            i = s + 1;
            if i < end && matches!(bytes[i], b' ' | b'\t') {
                i += 1;
            }
        } else {
            return s;
        }
    }
    end
}

fn matching_edge_runs(slice: &str, ch: u8) -> (usize, usize) {
    let b = slice.as_bytes();
    let open = b.iter().take_while(|&&x| x == ch).count();
    let close = b.iter().rev().take_while(|&&x| x == ch).count();
    if open + close > b.len() {
        (0, 0)
    } else {
        (open, close)
    }
}

fn delim_width(slice: &str, allowed: &[u8], max_width: usize) -> usize {
    let b = slice.as_bytes();
    let Some(&first) = b.first() else {
        return 0;
    };
    if !allowed.contains(&first) || b.len() < max_width * 2 {
        return 0;
    }
    let last = b[b.len() - 1];
    if last != first {
        return 0;
    }
    let open = b.iter().take_while(|&&x| x == first).count();
    let close = b.iter().rev().take_while(|&&x| x == first).count();
    if open >= max_width && close >= max_width {
        max_width
    } else {
        0
    }
}

/// The three eye shapes in the brand's 44-point meh-blink motion.
fn meh_face(eyes: u8, ink: Color) -> El {
    let (first, second) = match eyes {
        1 => (
            "M24 88 L36 76 H72 V88 L60 100 H24 Z",
            "M24 160 L36 148 H72 V160 L60 172 H24 Z",
        ),
        2 => ("M24 84 H72 V100 H24 Z", "M24 156 H72 V172 H24 Z"),
        _ => (
            "M24 64 L36 52 H72 V88 L60 100 H24 Z",
            "M24 136 L36 124 H72 V160 L60 172 H24 Z",
        ),
    };
    let shape = Shape::new()
        .view_box(188.0, 224.0)
        .fill_svg(first, ink)
        .fill_svg(second, ink)
        .fill_svg("M124 24 H164 L136 200 H96 Z", ink);
    canvas(shape)
        .key("notes-empty-face")
        .size(44.0 * 188.0 / 224.0, 44.0)
}

fn empty_editor(eyes: u8, t: &FridayTheme) -> El {
    let action = settings_button("note-empty-create", "新しいノート", t, |_| {}).on_press(
        |s: &mut FridayUiState, tx: &mut Tx| {
            s.new_note();
            s.focus_note_editor(tx);
        },
    );
    col()
        .key("notes-empty")
        .w_full()
        .grow(1.0)
        .center()
        .gap(12.0)
        .child(meh_face(eyes, t.text_tertiary))
        .child(
            text("ノートはありません")
                .font(row_text())
                .color(t.text_secondary),
        )
        .child(action)
}

fn footer(s: &FridayUiState, wraps: bool, t: &FridayTheme) -> El {
    let count = s.note_utf16_len().to_string();
    let grouped = count
        .as_bytes()
        .rchunks(3)
        .rev()
        .map(|chunk| str::from_utf8(chunk).unwrap_or_default())
        .collect::<Vec<_>>()
        .join(",");
    let counter = text(format!("{grouped} 文字"))
        .key("note-count")
        .font(trailing())
        .color(t.text_tertiary);
    let footer = row().key("notes-footer").w_full().center_y();
    if !s.note_toolbar_available() {
        return footer.h(28.0).center().child(counter);
    }
    let mut tools_inner = row().padding(BAR_INSET).gap(6.0).center_y();
    if s.note_toolbar_open {
        let heading_open = s.note_heading_open;
        let mut first = row()
            .gap(4.0)
            .center_y()
            .child(pop_in(
                note_button(
                    "fmt-heading",
                    "",
                    "見出し",
                    t.text_secondary,
                    28.0,
                    t,
                    |s, tx| {
                        s.note_heading_open = !s.note_heading_open;
                        s.note_heading_selected = HEADINGS
                            .iter()
                            .position(|&(level, _)| level == s.note_heading_level())
                            .unwrap_or(3);
                        if s.note_heading_open {
                            tx.focus(format!("fmt-heading-{}", s.note_heading_selected), false);
                        }
                    },
                )
                .w(44.0)
                .fill(if heading_open || s.note_heading_level() != 0 {
                    t.selection
                } else {
                    Color::TRANSPARENT
                }),
                0,
            ))
            .child(format_group(&STYLE, 1, s, t));
        let second = row()
            .gap(4.0)
            .child(format_group(&BLOCK, 1 + STYLE.len(), s, t))
            .child(format_group(&LIST, 1 + STYLE.len() + BLOCK.len(), s, t));
        if wraps {
            tools_inner = tools_inner.child(col().gap(4.0).child(first).child(second));
        } else {
            first = first.child(second);
            tools_inner = tools_inner.child(first);
        }
    }
    tools_inner = tools_inner.child(
        note_button(
            "note-format",
            glyphs::FORMATTING,
            "書式  Ctrl+Alt+T",
            t.text_secondary,
            28.0,
            t,
            FridayUiState::toggle_note_toolbar,
        )
        .fill(if s.note_toolbar_open {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        // The toggle is the pivot the bar opens and closes around, so it keeps its place on
        // screen while the pill's edges travel (`motion.md`: feedback motion that doesn't make
        // sense can make people feel disoriented). Across, it rides the row's trailing edge, not
        // the leading one whose spring would carry it out and back. Down, it sits on the row's
        // bottom edge, which stays put while a wrapped bar grows upward, and its own frame moves
        // on the bar's spring so that travel cancels the bar's top edge exactly.
        .ride_trailing()
        .self_end()
        .frame_motion(BAR_SPRING),
    );
    // The window shell lands every change at once (`instant_changes`); the format bar opts back in
    // so its geometry (wrapper, glass slot and clip share one spring) opens and closes smoothly.
    // Only geometry and child presence animate here: the wrapper itself never fades, which would
    // isolate it into a layer with an empty backdrop (`glass.rs`).
    // Anchored at the footer's bottom-right corner, so it opens up and to the left from the toggle.
    let tools = glass_float(
        el().key("notes-format-bar")
            .role("toolbar")
            .label("書式")
            .self_end()
            .animated_changes()
            .motion(BAR_SPRING),
        "notes-format-bar-glass",
        Glass::Regular,
        BAR_RADIUS,
        t,
        tools_inner.ride_trailing(),
    );
    // The footer keeps one height: a wrapped (two-row) bar floats up over the editor's faded
    // bottom edge instead of growing the footer, whose height the window shell would land at
    // once, jumping the bar and its toggle before the spring catches up (`liquid-glass.md`:
    // content scrolls and peeks through the functional layer).
    footer
        .h(52.0)
        .py(8.0)
        .pl(TEXT_INSET)
        .pr(12.0)
        .child(counter)
        .child(spacer())
        .child(tools)
}

fn format_group(
    formats: &[(&str, &str, &str, NoteFormat)],
    first_index: usize,
    s: &FridayUiState,
    t: &FridayTheme,
) -> El {
    let mut group = row().gap(2.0);
    for (offset, &(id, icon, label, format)) in formats.iter().enumerate() {
        group = group.child(pop_in(
            note_button(
                format!("fmt-{id}"),
                icon,
                label,
                t.text_secondary,
                28.0,
                t,
                move |s, tx| {
                    if s.apply_note_format(format) {
                        s.mark_note_edited(tx);
                    }
                    s.focus_note_editor(tx);
                },
            )
            .preserve_focus_on_press(true)
            .fill(if s.note_format_active(format) {
                t.selection
            } else {
                Color::TRANSPARENT
            }),
            first_index + offset,
        ));
    }
    group
}

/// Format buttons grow in from 82 % and fade, one after another, as the bar opens (and leave the
/// same way). They are content-layer children, so the glass slot behind keeps its backdrop.
fn pop_in(button: El, index: usize) -> El {
    button
        .transition(Transition::scale(0.82).combined(Transition::opacity()))
        .enter_delay(BUTTON_STAGGER * index as f32)
}

fn heading_menu(s: &FridayUiState, wraps: bool, t: &FridayTheme) -> El {
    // 8 pt above the format bar, whose top edge rises when it wraps to two rows.
    let bottom = 52.0 + if wraps { WRAPPED_BAR_RISE + 8.0 } else { 0.0 };
    let mut items = col().w_full().padding(6.0).gap(2.0);
    for (index, &(level, label)) in HEADINGS.iter().enumerate() {
        items = items.child(
            row()
                .key(format!("fmt-heading-{index}"))
                .role("menuitemradio")
                .label(label)
                .checked(s.note_heading_level() == level)
                .focusable(true)
                .w_full()
                .h(36.0)
                .px(8.0)
                .gap(8.0)
                .center_y()
                .radius(dim::RADIUS_ROW)
                .hover(t.row_hover)
                .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
                    s.choose_note_heading(level, tx);
                })
                .child(glyph(
                    "",
                    16.0,
                    if s.note_heading_level() == level {
                        t.text_secondary
                    } else {
                        Color::TRANSPARENT
                    },
                ))
                .child(text(label).font(row_text()).color(t.text_primary))
                .child(spacer())
                .child(keycap("Ctrl", KeycapKind::Standard, t))
                .child(keycap("Alt", KeycapKind::Standard, t))
                .child(keycap(&level.to_string(), KeycapKind::Standard, t)),
        );
    }
    glass_float(
        el().key("note-heading-menu")
            .role("menu")
            .label("見出し")
            .w(220.0)
            .pin(None, None, Some(12.0), Some(bottom)),
        "note-heading-menu-glass",
        Glass::Menu,
        12.0,
        t,
        items,
    )
}

fn find_bar(s: &FridayUiState, t: &FridayTheme) -> El {
    let inner = row()
        .w_full()
        .h_full()
        .pl(10.0)
        .pr(FIND_INSET)
        .gap(6.0)
        .center_y()
        .child(glyph(glyphs::SEARCH, 16.0, t.text_secondary))
        .child(
            text_input(&s.note_find_query, row_text())
                .key("note-find-input")
                .label("ノートの中を検索")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(t.text_primary)
                .placeholder("ノートの中を検索…", t.text_secondary)
                .on_edit(|s: &mut FridayUiState| &mut s.note_find_query)
                .on_input_change(FridayUiState::note_find_query_changed)
                .on_input_key(|s: &mut FridayUiState, ev, tx| s.handle_key(ev, tx)),
        )
        .child(
            text(s.note_find_label())
                .font(trailing())
                .color(t.text_tertiary),
        )
        .child(
            note_button(
                "note-find-prev",
                "",
                "前を探す  Shift+Enter",
                t.text_secondary,
                24.0,
                t,
                |s, tx| s.step_note_find(false, tx),
            )
            .preserve_focus_on_press(true),
        )
        .child(
            note_button(
                "note-find-next",
                "",
                "次を探す  Enter",
                t.text_secondary,
                24.0,
                t,
                |s, tx| s.step_note_find(true, tx),
            )
            .preserve_focus_on_press(true),
        )
        .child(note_button(
            "note-find-close",
            "",
            "検索を閉じる  Esc",
            t.text_tertiary,
            24.0,
            t,
            FridayUiState::close_note_find,
        ));
    glass_float(
        el().key("note-find-bar")
            .role("search")
            .label("ノートの中を検索")
            .w(280.0)
            .h(FIND_HEIGHT)
            .pin(None, Some(52.0), Some(12.0), None),
        "note-find-bar-glass",
        Glass::Regular,
        FIND_RADIUS,
        t,
        inner,
    )
}

fn note_switcher(s: &FridayUiState, height: f32, t: &FridayTheme) -> El {
    let top = 108.0_f32.min((height - 132.0).max(52.0));
    let available = (height - top - 36.0).max(0.0);
    let mut search = row()
        .w_full()
        .h(34.0)
        .px(12.0)
        .gap(8.0)
        .center_y()
        .child(glyph(glyphs::SEARCH, 16.0, t.text_secondary))
        .child(
            text_input(&s.note_switcher_query, row_text())
                .key("note-switcher-input")
                .label("ノートを検索")
                .single_line()
                .min_w(0.0)
                .grow(1.0)
                .color(t.text_primary)
                .placeholder("ノートを検索…", t.text_secondary)
                .on_edit(|s: &mut FridayUiState| &mut s.note_switcher_query)
                .on_input_key(|s: &mut FridayUiState, ev, tx| s.handle_key(ev, tx))
                .on_input_change(FridayUiState::schedule_note_search),
        );
    if !s.note_switcher_query.text.is_empty() {
        search = search.child(note_button(
            "note-switcher-clear",
            "",
            "検索を消す",
            t.text_tertiary,
            22.0,
            t,
            |s, tx| {
                s.note_switcher_query.clear();
                s.schedule_note_search(tx);
                tx.focus("note-switcher-input", false);
            },
        ));
    }
    // Switcher radius 12 - list inset 6 = the 6 px row radius.
    let mut list = col().w_full().padding(6.0);
    let mut count = 0usize;
    while let Some(index) = s.note_row_index(count) {
        list = list.child(note_row(s, count, index, t));
        count += 1;
    }
    let body = if count == 0 {
        col()
            .w_full()
            .h(96.0_f32.min(available))
            .gap(8.0)
            .center()
            .child(glyph(glyphs::DOCUMENT, 16.0, t.text_secondary))
            .child(
                text(if s.note_switcher_query.text.trim().is_empty() {
                    "ノートはありません"
                } else {
                    "一致するノートはありません"
                })
                .font(row_text())
                .color(t.text_secondary),
            )
    } else {
        col()
            .key("note-switcher-scroll")
            .w_full()
            .h((12.0 + 36.0 * count as f32).min(206.0).min(available))
            .scroll(rune::ScrollSpec::default())
            .child(list)
    };
    row()
        .key("note-switcher-anchor")
        .pin(Some(0.0), Some(top), Some(0.0), None)
        .center()
        .child(glass_float(
            el().key("note-switcher")
                .role("dialog")
                .label("ノートを選ぶ")
                .w(300.0),
            "note-switcher-glass",
            Glass::Menu,
            12.0,
            t,
            col().w_full().child(search).child(hairline(t)).child(body),
        ))
}

fn note_row(s: &FridayUiState, row_index: usize, index: usize, t: &FridayTheme) -> El {
    let note = &s.backend.notes()[index];
    let selected = row_index == s.note_switcher_selected;
    let mut item = row()
        .key(format!("note-item-{row_index}"))
        .w_full()
        .h(36.0)
        .px(8.0)
        .gap(12.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .role("option")
        .checked(selected)
        .fill(if selected {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .child(glyph(glyphs::DOCUMENT, 16.0, t.text_secondary));
    if let Some((_, edit)) = &s.note_rename
        && s.note_rename.as_ref().is_some_and(|(id, _)| id == &note.id)
    {
        return item.child(
            text_input(edit, row_text())
                .key("note-rename-input")
                .label("名前を変える")
                .color(t.text_primary)
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .on_edit(|s: &mut FridayUiState| match &mut s.note_rename {
                    Some((_, edit)) => edit,
                    None => &mut s.note_switcher_query,
                })
                .on_input_key(|s: &mut FridayUiState, ev, tx| s.handle_key(ev, tx)),
        );
    }
    let title = if s.has_active_note() && index == s.active_note_idx {
        s.active_note_display_title()
    } else {
        note.display_title()
    };
    item = item
        .label(title.as_str())
        .preserve_focus_on_press(true)
        .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
            if let Some(index) = s.note_row_index(row_index) {
                s.switch_note(index);
            }
            if !s.note_switcher_open {
                s.focus_note_editor(tx);
            }
        })
        .on_hover_change(move |s: &mut FridayUiState, hovered, _| {
            if hovered || s.note_switcher_hovered == Some(row_index) {
                s.note_switcher_hovered = hovered.then_some(row_index);
            }
        })
        .child(
            text(title)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(row_text())
                .color(t.text_primary),
        );
    if selected || s.note_switcher_hovered == Some(row_index) {
        item = item.child(
            row()
                .gap(2.0)
                .child(note_button(
                    format!("note-rename-{row_index}"),
                    glyphs::EDIT,
                    "名前を変える  F2",
                    t.text_secondary,
                    24.0,
                    t,
                    move |s, tx| s.begin_note_rename(row_index, tx),
                ))
                .child(note_button(
                    format!("note-trash-{row_index}"),
                    glyphs::TRASH,
                    "ごみ箱へ移す  Shift+Delete",
                    // Red is kept for the confirmation, where the note actually goes.
                    t.text_secondary,
                    24.0,
                    t,
                    move |s, tx| s.confirm_note_trash(row_index, tx),
                )),
        );
    }
    item
}

fn trash_dialog(s: &FridayUiState, t: &FridayTheme) -> El {
    let title = s
        .backend
        .notes()
        .iter()
        .find(|note| Some(&note.id) == s.note_trash.as_ref())
        .map(|note| note.display_title())
        .unwrap_or_default();
    el().key("note-trash-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .fill(t.dialog_dimming)
        .center()
        .on_press(|_: &mut FridayUiState| {})
        .child(glass_float(
            el().key("note-trash-dialog")
                .role("alertdialog")
                .label("ごみ箱へ移す")
                .w(360.0),
            "note-trash-dialog-glass",
            Glass::Menu,
            dim::RADIUS_POPOVER,
            t,
            col()
                .w_full()
                .padding(18.0)
                .gap(12.0)
                .child(
                    row()
                        .w_full()
                        .gap(8.0)
                        .items_start()
                        .child(glyph(
                            glyphs::TRASH,
                            16.0,
                            crate::tokens::fixed::DESTRUCTIVE,
                        ))
                        .child(
                            text(format!("「{title}」をごみ箱へ移しますか？"))
                                .grow(1.0)
                                .min_w(0.0)
                                .wrap()
                                .font(typo::row_title_bold())
                                .color(t.text_primary),
                        ),
                )
                .child(
                    text("ごみ箱から元に戻せます。")
                        .w_full()
                        .wrap()
                        .font(row_text())
                        .color(t.text_secondary),
                )
                .child(
                    row()
                        .gap(8.0)
                        .child(spacer())
                        .child(
                            settings_button("note-trash-cancel", "キャンセル", t, |_| {}).on_press(
                                |s: &mut FridayUiState, tx: &mut Tx| s.finish_note_trash(false, tx),
                            ),
                        )
                        .child(
                            el().key("note-trash-confirm")
                                .role("button")
                                .label("ごみ箱へ移す")
                                .focusable(true)
                                .h(28.0)
                                .px(12.0)
                                .radius(dim::RADIUS_CONTROL_FIELD)
                                .continuous_corners()
                                .fill(crate::tokens::fixed::DESTRUCTIVE)
                                .center()
                                .no_window_drag()
                                .press_scale(0.97)
                                .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
                                    s.finish_note_trash(true, tx)
                                })
                                .child(
                                    text("ごみ箱へ移す")
                                        .font(TextStyle::new(13.0, 600.0).lh(17.0))
                                        .color(Color::WHITE),
                                ),
                        ),
                ),
        ))
}

/// Floating Liquid Glass surface for Notes functional controls (toolbars, find bar, menus,
/// switcher, dialog) per Apple Liquid Glass HIG (`liquid-glass.md › The two layers`).
fn glass_float(
    wrapper: El,
    glass_key: impl Into<String>,
    kind: Glass,
    radius: f32,
    t: &FridayTheme,
    content: El,
) -> El {
    glass_surface(
        wrapper.no_window_drag(),
        glass_key,
        kind,
        radius,
        t,
        0.0,
        content,
    )
}

fn note_button(
    key: impl Into<String>,
    icon: &str,
    label: &str,
    ink: Color,
    size: f32,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState, &mut Tx) + 'static,
) -> El {
    el().key(key.into())
        .role("button")
        .label(label)
        .help(label)
        .focusable(true)
        .size(size, size)
        // The palette's control radius; the bars around these buttons are concentric with it.
        .radius(dim::RADIUS_ROW)
        .continuous_corners()
        .hover(t.row_hover)
        .press_scale(0.92)
        .motion(BUTTON_SPRING)
        .center()
        .no_window_drag()
        .on_press(action)
        .child(glyph(icon, 16.0, ink))
}

/// `RowTitleFontSize` at the regular weight the WinUI rows and fields use.
fn row_text() -> TextStyle {
    TextStyle::new(14.0, 400.0).lh(18.0)
}

/// `RowTrailingFontSize` (the character count and the find count).
fn trailing() -> TextStyle {
    TextStyle::new(13.0, 400.0).lh(17.0)
}

/// `NoteTextBrush`.
fn note_text(t: &FridayTheme) -> Color {
    if t.dark {
        Color::WHITE.alpha(0.90)
    } else {
        Color::BLACK.alpha(0.95)
    }
}

/// `NoteInlineCodeFillBrush`.
fn code_fill(t: &FridayTheme) -> Color {
    if t.dark {
        Color::WHITE.alpha(0.18)
    } else {
        Color::BLACK.alpha(0.12)
    }
}

/// `NoteFindHighlightBrush`.
fn find_highlight(t: &FridayTheme) -> Color {
    crate::tokens::rgba(0x3B, 0x82, 0xF6, if t.dark { 0.40 } else { 0.30 })
}

/// Byte length of a leading bullet or ordered list marker (`-`, `*`, `+`, `1.`, `1)`), or 0.
fn list_bullet_marker(line: &str) -> usize {
    let b = line.as_bytes();
    let space = |i: usize| b.get(i).is_some_and(|c| *c == b' ' || *c == b'\t');
    match b.first() {
        Some(b'-' | b'*' | b'+') if space(1) => 1,
        _ => {
            let digits = b.iter().take_while(|c| c.is_ascii_digit()).count();
            if (1..=9).contains(&digits)
                && matches!(b.get(digits), Some(b'.' | b')'))
                && (b.len() == digits + 1 || space(digits + 1))
            {
                digits + 1
            } else {
                0
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use friday_core::settings::{DarkPalette, LightPalette};

    fn dark_theme() -> FridayTheme {
        FridayTheme::resolve(true, DarkPalette::default(), LightPalette::default())
    }

    fn light_theme() -> FridayTheme {
        FridayTheme::resolve(false, DarkPalette::default(), LightPalette::default())
    }

    fn span_covering<'a>(spans: &'a [Span], source: &str, needle: &str) -> Vec<&'a Span> {
        let start = source.find(needle).expect("needle present");
        let end = start + needle.len();
        spans
            .iter()
            .filter(|s| s.start as usize <= start && s.end as usize >= end)
            .collect()
    }

    #[test]
    fn commonmark_and_gfm_spans_style_headings_inlines_links_quotes_and_tasks() {
        let src = concat!(
            "# Heading 日本語\n",
            "**bold** *italic* ~~gone~~ `code` [link](https://example.com)\n",
            "> quoted line\n",
            "- [ ] todo\n",
            "- [x] done\n",
            "\n",
            "| Col A | Col B |\n",
            "| --- | --- |\n",
            "| 1 | 2 |\n",
        );
        let t = dark_theme();

        // Caret on line 0: heading marker revealed, inline markers hidden.
        let (spans, strikes, fills) = markdown_spans(src, (0, 0), &t);

        // Heading size & bold; `# ` marker revealed on active line.
        let h_start = src.find("# Heading 日本語").unwrap();
        assert!(spans.iter().any(|s| s.start as usize == h_start
            && s.size == Some(26.0)
            && s.weight == Some(600.0)));
        assert!(spans.iter().any(|s| s.start as usize == h_start
            && s.end as usize == h_start + 2
            && s.color == Some(t.text_tertiary)));

        // Bold & italic.
        assert!(
            span_covering(&spans, src, "bold")
                .iter()
                .any(|s| s.weight == Some(600.0))
        );
        assert!(
            span_covering(&spans, src, "italic")
                .iter()
                .any(|s| s.italic)
        );

        // Inline markers (`**`) are hidden when cursor is on another line.
        let bold_outer = src.find("**bold**").unwrap();
        assert!(spans.iter().any(|s| s.start as usize == bold_outer
            && s.end as usize == bold_outer + 2
            && s.color == Some(Color::TRANSPARENT)));

        // GFM strikethrough targets inner text only.
        let gone_start = src.find("gone").unwrap();
        let gone_end = gone_start + "gone".len();
        assert_eq!(
            strikes,
            vec![(gone_start, gone_end, Some(t.text_secondary))]
        );

        // Inline code.
        assert!(
            span_covering(&spans, src, "code")
                .iter()
                .any(|s| s.mono && s.bg.is_some())
        );

        // Link text is blue and underlined; `](https://example.com)` marker is hidden.
        let link_color = crate::tokens::rgba(59, 130, 246, 1.0);
        assert!(
            span_covering(&spans, src, "link")
                .iter()
                .any(|s| s.color == Some(link_color) && s.underline == Some(link_color))
        );
        let url_marker = src.find("](https://example.com)").unwrap();
        assert!(spans.iter().any(|s| {
            s.start as usize == url_marker
                && s.end as usize == url_marker + "](https://example.com)".len()
                && s.color == Some(Color::TRANSPARENT)
        }));

        // Blockquote left bar & `>` marker.
        let q_start = src.find("> quoted line").unwrap();
        assert!(
            fills
                .iter()
                .any(|f| f.start as usize == q_start && f.left_bar.is_some())
        );

        // Task list checkboxes (`[ ]` tertiary, `[x]` link blue).
        let todo_box = src.find("[ ]").unwrap();
        let done_box = src.find("[x]").unwrap();
        assert!(spans.iter().any(|s| {
            s.start as usize == todo_box
                && s.end as usize == todo_box + 3
                && s.color == Some(t.text_tertiary)
        }));
        assert!(spans.iter().any(|s| {
            s.start as usize == done_box
                && s.end as usize == done_box + 3
                && s.color == Some(link_color)
        }));

        // GFM table header bold and delimiter row dimmed.
        assert!(
            span_covering(&spans, src, "Col A")
                .iter()
                .any(|s| s.weight == Some(600.0))
        );
        let delim_start = src.find("| --- | --- |").unwrap();
        assert!(
            spans
                .iter()
                .any(|s| s.start as usize == delim_start && s.color == Some(t.text_tertiary))
        );

        // All emitted ranges respect UTF-8 character boundaries and source bounds.
        for s in &spans {
            let (a, b) = (s.start as usize, s.end as usize);
            assert!(a <= b && b <= src.len());
            assert!(src.is_char_boundary(a) && src.is_char_boundary(b));
        }
    }

    #[test]
    fn fenced_rust_code_block_applies_syntax_highlight_colors_for_dark_and_light() {
        let src =
            "```rust\n// 日本語コメント\nlet msg = \"hello\";\nfn answer() -> usize { 42 }\n```\n";
        for t in [dark_theme(), light_theme()] {
            let (spans, _, fills) = markdown_spans(src, (0, 0), &t);

            // Background fill covers the fenced block without leaking to a trailing line.
            assert_eq!(fills.len(), 1);
            assert!(fills[0].bg.is_some());
            assert_eq!(fills[0].start, 0);
            assert_eq!(fills[0].end as usize, src.len() - 1);

            let kw_color = span_covering(&spans, src, "let")
                .into_iter()
                .find_map(|s| s.color)
                .expect("`let` keyword colored");
            let str_color = span_covering(&spans, src, "\"hello\"")
                .into_iter()
                .find_map(|s| s.color)
                .expect("string literal colored");
            let cmt_color = span_covering(&spans, src, "// 日本語コメント")
                .into_iter()
                .find_map(|s| s.color)
                .expect("comment colored");
            let num_color = span_covering(&spans, src, "42")
                .into_iter()
                .find_map(|s| s.color)
                .expect("number literal colored");

            assert_ne!(kw_color, str_color);
            assert_ne!(kw_color, cmt_color);
            assert_ne!(str_color, cmt_color);
            assert_ne!(num_color, cmt_color);

            for s in &spans {
                let (a, b) = (s.start as usize, s.end as usize);
                assert!(a <= b && b <= src.len());
                assert!(src.is_char_boundary(a) && src.is_char_boundary(b));
            }
        }
    }

    #[test]
    fn unknown_language_and_unclosed_fences_fallback_gracefully() {
        let t = dark_theme();

        let unknown = "```not_a_real_lang\nlet x = 1;\n```\n";
        let (spans, _, fills) = markdown_spans(unknown, (100, 100), &t);
        assert_eq!(fills.len(), 1);
        assert!(
            span_covering(&spans, unknown, "let x = 1;")
                .iter()
                .all(|s| s.mono && s.color.is_none())
        );

        let unclosed = "```rust\nfn unfinished() {\n    let s = \"日本語";
        let (spans, _, fills) = markdown_spans(unclosed, (0, 0), &t);
        assert_eq!(fills.len(), 1);
        assert_eq!(fills[0].end as usize, unclosed.len());
        assert!(
            span_covering(&spans, unclosed, "fn")
                .iter()
                .any(|s| s.color.is_some())
        );
        for s in &spans {
            let (a, b) = (s.start as usize, s.end as usize);
            assert!(a <= b && b <= unclosed.len());
            assert!(unclosed.is_char_boundary(a) && unclosed.is_char_boundary(b));
        }

        // Bare unclosed fence at EOF with no newline must not panic.
        let bare = "```rust";
        let (spans, _, fills) = markdown_spans(bare, (0, 0), &t);
        assert_eq!(fills.len(), 1);
        assert!(!spans.is_empty());
    }

    #[test]
    fn quoted_fenced_code_block_maps_utf8_offsets_accurately() {
        let src = "> ```json\n> {\"key\": \"値\", \"n\": 123}\n> ```\n";
        let t = dark_theme();
        let (spans, _, fills) = markdown_spans(src, (0, 0), &t);
        assert!(!fills.is_empty());
        assert!(
            span_covering(&spans, src, "123")
                .iter()
                .any(|s| s.color.is_some())
        );
        for s in &spans {
            let (a, b) = (s.start as usize, s.end as usize);
            assert!(a <= b && b <= src.len());
            assert!(src.is_char_boundary(a) && src.is_char_boundary(b));
        }
    }
}
