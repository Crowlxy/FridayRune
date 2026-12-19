//! The Notes editor, its searchable list, and its floating controls.

use friday_core::note_title::{NoteInlineKind, note_inlines};

use rune::{
    Align, Color, Cx, El, KeyEvent, LineFill, ScrollFade, Shape, Span, Spring, TextHighlight,
    TextStyle, Transition, Tx, canvas, col, el, row, spacer, text, text_input,
};

use super::surface_window;
use crate::glass::{Glass, glass_surface};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::{FridayUiState, NoteFormat};
use crate::tokens::{FridayTheme, dim, typo};
use crate::widgets::{glyph, text_button};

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

/// Side inset of the centred header title: the right cluster is the toolbar pill
/// (3 × 28 buttons + 2 × 2 gaps + 2 × 4 padding + 2 border = 98), a 4 gap, the 28 close button
/// and a 12 margin (142), plus 8 breathing room, mirrored on the left so the title stays centred.
const HEADER_TITLE_INSET: f32 = 150.0;

/// Outer radius of the floating Notes pills (toolbar, format bar, empty-state pill).
const PILL_RADIUS: f32 = 18.0;
/// Inset between a pill's edge and its buttons.
const PILL_INSET: f32 = 4.0;
/// The find bar is a capsule: its 24 px buttons sit 5 px in, so they are 24 / 2 = 12 round and
/// the bar is 12 + 5 = 17 round (outer = inner + inset).
const FIND_HEIGHT: f32 = 34.0;
const FIND_INSET: f32 = 5.0;
/// Hover / press / selection fills spring quickly and without bounce (a pointer feels no lag).
const BUTTON_SPRING: Spring = Spring::new(0.18, 0.0);
/// The format bar opens and closes on a soft spring with a hint of bounce, so the glass pill
/// breathes open towards the left rather than snapping (`motion.md`: brief, cancellable).
const BAR_SPRING: Spring = Spring::new(0.42, 0.12);
/// How far a two-row format bar (2 × 28 buttons + 4 gap + 2 × 4 inset = 68) rises above the
/// footer's fixed 52 pt (it sits 8 pt off the bottom): 68 + 8 − 52.
const WRAPPED_BAR_RISE: f32 = 24.0;
/// Seconds between successive format buttons popping in or out.
const BUTTON_STAGGER: f32 = 0.018;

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
    let toolbar = glass_float(
        el().key("notes-toolbar")
            .role("toolbar")
            .label("ノートの操作"),
        "notes-toolbar-glass",
        Glass::Regular,
        PILL_RADIUS,
        t,
        row()
            .gap(2.0)
            .padding(PILL_INSET)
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
            )),
    );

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
                        .font(typo::row_title_bold())
                        .color(t.text_primary),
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
        root = root.child(heading_menu(s, t));
    }
    if s.note_trash.is_some() {
        root = root.child(trash_dialog(s, t));
    }
    if let Some(h) = &s.hud {
        root = root.child(crate::palette::overlays::hud_toast_on(h, false, true, t));
    }
    root
}

/// Whether the open format bar is too wide for the window and wraps to two rows.
fn format_bar_wraps(s: &FridayUiState, width: f32) -> bool {
    let digits = s.note_utf16_len().to_string().len();
    s.note_toolbar_open && s.note_toolbar_available() && width < 455.0 + digits as f32 * 7.0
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
            text_input(&s.note_editor, TextStyle::new(15.0, 400.0).lh(18.0))
                .key("note-editor")
                .label("ノート本文")
                .w_full()
                .grow(1.0)
                .px(16.0)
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

fn markdown_spans(
    source: &str,
    selected: (usize, usize),
    t: &FridayTheme,
) -> (Vec<Span>, Vec<Strike>, Vec<LineFill>) {
    let mut spans = Vec::new();
    let mut strikes = Vec::new();
    let mut line_fills = Vec::new();
    let mut offset = 0;
    let mut fence: Option<(u8, usize, usize)> = None;
    for raw in source.split_inclusive('\n') {
        let line = raw.strip_suffix('\n').unwrap_or(raw);
        let start = offset;
        let end = start + line.len();
        offset += raw.len();
        let active = selected.0 <= end && selected.1 >= start;
        let line_trimmed = line.trim_start_matches(' ');
        let prefix = line.len() - line_trimmed.len();
        let first = line_trimmed.as_bytes().first().copied().unwrap_or_default();
        if prefix <= 3 && matches!(first, b'`' | b'~') {
            let run = line_trimmed
                .bytes()
                .take_while(|byte| *byte == first)
                .count();
            if (fence.is_none() && run >= 3)
                || fence.is_some_and(|(marker, width, _)| {
                    first == marker && run >= width && line_trimmed[run..].trim().is_empty()
                })
            {
                if let Some((_, _, from)) = fence.take() {
                    line_fills.push(LineFill::new(from, end).bg(code_fill(t)));
                } else {
                    fence = Some((first, run, start));
                }
                spans.push(
                    Span::new(start, end)
                        .color(t.text_tertiary)
                        .mono()
                        .size(if active { 14.0 } else { 8.0 }),
                );
                continue;
            }
        }
        if fence.is_some() {
            spans.push(Span::new(start, end).mono().size(14.0));
            continue;
        }
        let hashes = line_trimmed
            .bytes()
            .take_while(|byte| *byte == b'#')
            .count();
        let heading = (prefix <= 3
            && (1..=6).contains(&hashes)
            && line_trimmed.as_bytes().get(hashes) == Some(&b' '))
        .then_some([26.0, 22.0, 17.0][hashes.saturating_sub(1).min(2)]);
        // List, task and quote markers: WinUI hides them and draws a dot / checkbox / bar in a
        // 23 px slot. A text field cannot draw in place of characters, so the marker stays as
        // text in the tertiary ink the hidden markers use on the caret line.
        if heading.is_none() && prefix <= 3 {
            let marker = list_marker(line_trimmed);
            if first == b'>' {
                line_fills.push(LineFill::new(start, end).left_bar(2.0, t.text_tertiary));
            }
            if marker > 0 {
                spans.push(
                    Span::new(start + prefix, start + prefix + marker).color(t.text_tertiary),
                );
            }
        }
        let visible_prefix = heading.map_or(0, |_| prefix + hashes + 1);
        if let Some(size) = heading {
            spans.push(Span::new(start, end).size(size).bold());
            spans.push(
                Span::new(start, start + visible_prefix)
                    .color(if active {
                        t.text_tertiary
                    } else {
                        Color::TRANSPARENT
                    })
                    .size(if active { size } else { 1.0 }),
            );
        }
        for item in note_inlines(&line[visible_prefix..]) {
            let base = start + visible_prefix;
            let (a, b) = (base + item.content.start, base + item.content.end);
            let span = Span::new(a, b);
            match item.kind {
                NoteInlineKind::Code => spans.push(span.mono().bg(code_fill(t), 2.0)),
                NoteInlineKind::Bold => spans.push(span.bold()),
                NoteInlineKind::Italic => spans.push(span.italic()),
                NoteInlineKind::BoldItalic => spans.push(span.bold().italic()),
                NoteInlineKind::Link => {
                    let link = crate::tokens::rgba(59, 130, 246, 1.0);
                    spans.push(span.color(link).underline(link));
                }
                NoteInlineKind::Strike => strikes.push((a, b, Some(t.text_secondary))),
            }
            for (marker_start, marker_end) in
                [(base + item.outer.start, a), (b, base + item.outer.end)]
            {
                if marker_start < marker_end {
                    let ink = if active {
                        t.text_tertiary
                    } else {
                        Color::TRANSPARENT
                    };
                    let marker = Span::new(marker_start, marker_end).color(ink);
                    spans.push(if active { marker } else { marker.size(1.0) });
                }
            }
        }
    }
    if let Some((_, _, from)) = fence {
        line_fills.push(LineFill::new(from, source.len()).bg(code_fill(t)));
    }
    (spans, strikes, line_fills)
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
    let action = text_button("note-empty-create", "新しいノート", t, |s| {
        s.new_note()
    })
    .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
        s.new_note();
        s.focus_note_editor(tx);
    });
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
        .child(glass_float(
            el().key("note-empty-pill"),
            "note-empty-pill-glass",
            Glass::Regular,
            PILL_RADIUS,
            t,
            row().padding(PILL_INSET).child(
                // Concentric with the pill: 18 - 4 = 14, a full capsule at 28 high.
                action.radius(PILL_RADIUS - PILL_INSET).continuous_corners(),
            ),
        ))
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
    let mut tools_inner = row().padding(PILL_INSET).gap(6.0).center_y();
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
        PILL_RADIUS,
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
        .pl(16.0)
        .pr(8.0)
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

fn heading_menu(s: &FridayUiState, t: &FridayTheme) -> El {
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
            .pin(None, None, Some(20.0), Some(52.0)),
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
        FIND_HEIGHT / 2.0,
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
            col().w_full().child(search).child(body),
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
                    crate::tokens::fixed::DESTRUCTIVE,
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
            18.0,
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
                            text_button("note-trash-cancel", "キャンセル", t, |_| {}).on_press(
                                |s: &mut FridayUiState, tx: &mut Tx| {
                                    s.finish_note_trash(false, tx)
                                },
                            ),
                        )
                        .child(
                            el().key("note-trash-confirm")
                                .role("button")
                                .label("ごみ箱へ移す")
                                .focusable(true)
                                .h(28.0)
                                .px(12.0)
                                .radius(dim::RADIUS_CONTROL)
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
        // Round: inside a pill the button is concentric with it (outer - inset = size / 2) and a
        // list row's inline button is a circle, so hover and selection fills never show a boxy
        // corner against the curved surface around them.
        .radius(size / 2.0)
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

/// Byte length of a leading list / task / quote marker (`- `, `1. `, `- [ ] `, `> `), or 0.
fn list_marker(line: &str) -> usize {
    let b = line.as_bytes();
    let space = |i: usize| b.get(i).is_some_and(|c| *c == b' ' || *c == b'\t');
    match b.first() {
        Some(b'-' | b'*' | b'+') if space(1) => {
            let task = b.get(2) == Some(&b'[')
                && matches!(b.get(3), Some(b' ' | b'x' | b'X'))
                && b.get(4) == Some(&b']')
                && (b.len() == 5 || space(5));
            if task { 5.min(b.len()) } else { 1 }
        }
        Some(b'>') => 1,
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
