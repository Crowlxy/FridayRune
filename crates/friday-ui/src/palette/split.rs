//! File Search / Clipboard / Snippets split pane (ADR-0019 / 0026 / 0029): 290px list, 1px divider,
//! right preview (16:9 stage + 「情報」 table), content-search skeleton, and rich preview variants.

use friday_core::models::{
    ClipboardTypeFilter, IconHint, ItemKind, MatchRange, PaletteMode, PreviewContent, PreviewData,
    SearchStatus,
};
use rune::{
    Color, El, GrowthSpec, LoopSpec, ScrollFade, ScrollSpec, Span, TextStyle, col, el, rich, row,
    spacer, text,
};

use super::rows::{
    self, ListRow, empty_row, list_row, render_icon, render_item_icon, section_header,
};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::state::{FridayUiState, clipboard_icon};
use crate::tokens::{FridayTheme, dim, fixed, hex, typo};
use crate::widgets::{badge, color_swatch, glyph, vline};

pub fn split_body(s: &FridayUiState, t: &FridayTheme) -> El {
    let loading =
        s.mode == PaletteMode::FileSearch && s.search_page.status == SearchStatus::LoadingContent;
    let row_count = s.selectable_count();
    // With no selectable rows the list spans the full width so the message never truncates (DESIGN §8);
    // the skeleton keeps the split so the columns don't jump when results land.
    if row_count == 0 && !loading {
        return rows::list_container("split-empty").child(empty_state(s, t));
    }

    let mut left = col()
        .key("split-left")
        .role("listbox")
        .w(dim::FILE_LIST_WIDTH)
        .h_full()
        .min_h(0.0)
        .px(8.0)
        .pb(6.0)
        .scroll(ScrollSpec::default())
        .scroll_fade(ScrollFade::strength(16.0))
        .scroll_margin(dim::LIST_SCROLL_MARGIN);

    match s.mode {
        PaletteMode::FileSearch if loading => left = skeleton_list(left, t),
        PaletteMode::FileSearch => left = file_list(left, s, t),
        PaletteMode::Clipboard => left = clipboard_list(left, s, t),
        PaletteMode::Snippets => left = snippet_list(left, s, t),
        _ => {}
    }

    let right = if loading {
        skeleton_preview(t)
    } else {
        preview_pane(&s.preview, s, t, false)
    };
    row()
        .key("split-body")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(left)
        .child(vline(t))
        .child(right)
}

fn empty_state(s: &FridayUiState, t: &FridayTheme) -> El {
    let q = s.query.text.trim();
    let what = match s.mode {
        PaletteMode::FileSearch => "ファイル",
        PaletteMode::Clipboard => "クリップボードの履歴",
        _ => "スニペット",
    };
    if q.is_empty() || q == "content:" {
        let hint = match s.mode {
            PaletteMode::FileSearch if q == "content:" => {
                "content: に続けて、本文に含まれる語を入力"
            }
            PaletteMode::FileSearch => "入力して、ファイルとフォルダを検索",
            _ => "",
        };
        if !hint.is_empty() {
            return rows::hint_row("files-hint", glyphs::FILE_SEARCH, hint, &[], t);
        }
        return empty_row(":/", &format!("{what}はありません"), t);
    }
    empty_row(":?", &format!("「{q}」に一致する項目はありません"), t)
}

fn file_list(mut left: El, s: &FridayUiState, t: &FridayTheme) -> El {
    let header = match (&s.folder_drilldown, s.query.text.trim()) {
        (Some(folder), _) => folder.clone(),
        (None, q) if q.starts_with("content:") => "本文の一致".to_owned(),
        (None, q) if !q.is_empty() => "検索結果".to_owned(),
        _ => "最近使った項目".to_owned(),
    };
    left = left.child(section_header(&header, true, t));
    let theme = *t;
    let count = s.search_page.items.len();
    let selected_key = (count > 0).then(|| format!("row-{}", s.selected));
    let vlist = col()
        .key("file-virtual-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            count,
            dim::ROW_HEIGHT,
            |_s: &FridayUiState, idx| format!("row-{idx}").into(),
            move |s: &FridayUiState, idx| {
                let item = &s.search_page.items[idx];
                // Folders are prefixed with their parent name (secondary) unless we're inside a folder.
                let prefix = (item.kind == ItemKind::Folder && s.folder_drilldown.is_none())
                    .then(|| item.location.as_deref().and_then(|l| l.rsplit('\\').next()))
                    .flatten();
                list_row(
                    ListRow {
                        title: &item.title,
                        prefix,
                        ranges: &item.match_ranges,
                        trailing: None,
                        icon: render_item_icon(
                            s,
                            item.kind,
                            &item.target_path,
                            &item.icon,
                            24.0,
                            &theme,
                        ),
                    },
                    idx == s.selected,
                    idx,
                    &theme,
                )
            },
        )
        .virtual_rows_version((s.generation, s.selected, t.dark))
        .virtual_selected_row(selected_key.as_deref());
    left.child(vlist)
}

fn clipboard_list(mut left: El, s: &FridayUiState, t: &FridayTheme) -> El {
    let mut last_group = String::new();
    for (idx, entry) in s.clipboard_items.iter().enumerate() {
        let group = if entry.pinned {
            "ピン留め".to_owned()
        } else {
            entry.date_group.clone()
        };
        if group != last_group {
            left = left.child(section_header(&group, last_group.is_empty(), t));
            last_group = group;
        }
        // Ctrl held: show Ctrl+1…0 instant-paste keycaps on the first ten rows.
        let trailing = (s.ctrl_held && idx < 10).then(|| {
            let digit = if idx == 9 {
                "0".to_owned()
            } else {
                (idx + 1).to_string()
            };
            row()
                .key(format!("clip-shortcut-{idx}"))
                .gap(3.0)
                .child(keycap("Ctrl", KeycapKind::Standard, t))
                .child(keycap(&digit, KeycapKind::Standard, t))
        });
        let trailing = trailing.or_else(|| {
            entry
                .pinned
                .then(|| glyph(glyphs::PIN, 12.0, t.text_tertiary))
        });
        left = left.child(list_row(
            ListRow {
                title: &entry.title,
                prefix: None,
                ranges: &[],
                trailing,
                icon: render_icon(&clipboard_icon(entry), t),
            },
            idx == s.selected,
            idx,
            t,
        ));
    }
    left
}

fn snippet_list(mut left: El, s: &FridayUiState, t: &FridayTheme) -> El {
    left = left.child(section_header("スニペット", true, t));
    for (idx, snip) in s.snippet_items.iter().enumerate() {
        let trailing = if snip.shared {
            Some(badge("共有", t))
        } else {
            snip.keyword.as_deref().map(|k| {
                text(k)
                    .max_w(90.0)
                    .truncate()
                    .font(typo::row_trailing())
                    .color(t.text_tertiary)
            })
        };
        let icon = IconHint::Glyph {
            codepoint: '\u{F2F0}',
            tone: None,
        };
        left = left.child(list_row(
            ListRow {
                title: &snip.name,
                prefix: None,
                ranges: &[],
                trailing,
                icon: render_icon(&icon, t),
            },
            idx == s.selected,
            idx,
            t,
        ));
    }
    left
}

/// Opacity wave for skeleton bars: 50–100 %, ~3.6 s sine, phase from (x + y) / 1600 (DESIGN §8).
/// Rune holds the calm first pose under Reduce Motion (`cx.reduced_motion`).
fn wave(x: f32, y: f32) -> LoopSpec {
    let period = 3.6;
    let phase = f64::from(((x + y) / 1600.0).fract()) * period;
    LoopSpec::opacity(period, phase, 0.5, 1.0)
}

fn skeleton_list(mut left: El, t: &FridayTheme) -> El {
    left = left.child(section_header("本文を検索しています…", true, t));
    for i in 0..9 {
        let frac = 0.40 + ((i * 23) % 50) as f32 / 100.0;
        let y = 40.0 + i as f32 * dim::ROW_HEIGHT;
        left = left.child(
            row()
                .key(format!("skel-{i}"))
                .role("presentation")
                .w_full()
                .h(dim::ROW_HEIGHT)
                .px(8.0)
                .gap(10.0)
                .center_y()
                .child(
                    el().key(format!("skel-icon-{i}"))
                        .size(24.0, 24.0)
                        .radius(6.0)
                        .fill(t.skeleton_bar)
                        .looping(wave(16.0, y)),
                )
                .child(
                    el().grow(1.0).h(12.0).child(
                        el().key(format!("skel-bar-{i}"))
                            .w_frac(frac)
                            .h(12.0)
                            .radius(4.0)
                            .fill(t.skeleton_bar)
                            .looping(wave(60.0, y)),
                    ),
                ),
        );
    }
    left
}

fn skeleton_preview(t: &FridayTheme) -> El {
    let mut pane = col()
        .key("preview-pane")
        .role("presentation")
        .label("プレビューを読み込み中")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .padding(14.0)
        .gap(10.0)
        .child(
            el().key("skel-stage")
                .w_full()
                .aspect_ratio(16.0 / 9.0)
                .radius(dim::RADIUS_CARD)
                .fill(t.skeleton_stage)
                .looping(wave(400.0, 60.0)),
        )
        .child(
            text("情報")
                .font(typo::preview_info())
                .color(t.text_tertiary),
        );
    for i in 0..5 {
        let y = 300.0 + i as f32 * 26.0;
        pane = pane.child(
            row()
                .key(format!("skel-info-{i}"))
                .w_full()
                .h(18.0)
                .center_y()
                .justify_between()
                .child(
                    el().w(56.0)
                        .h(9.0)
                        .radius(4.0)
                        .fill(t.skeleton_bar)
                        .looping(wave(320.0, y)),
                )
                .child(
                    el().w(96.0 + (i as f32 * 21.0) % 80.0)
                        .h(9.0)
                        .radius(4.0)
                        .fill(t.skeleton_bar)
                        .looping(wave(600.0, y)),
                ),
        );
    }
    pane
}

/// Right preview pane (also reused enlarged by Quick Look with `large = true`).
pub fn preview_pane(p: &PreviewData, s: &FridayUiState, t: &FridayTheme, large: bool) -> El {
    let mut pane = col()
        .key(if large {
            "quicklook-body"
        } else {
            "preview-pane"
        })
        .role("region")
        .label("プレビュー")
        .grow(1.0)
        .h_full()
        .min_h(0.0)
        .w_full()
        .padding(14.0)
        .gap(12.0)
        .scroll(ScrollSpec::default());

    pane = pane.child(preview_stage(&p.content, s, t, large));

    if s.mode == PaletteMode::Snippets
        && let PreviewContent::Text { content, .. } = &p.content
    {
        let vars = template_variables(content);
        if !vars.is_empty() {
            let mut chips = row().w_full().gap(6.0).flex_wrap();
            for v in vars {
                chips = chips.child(badge(&v, t));
            }
            pane = pane.child(
                col()
                    .w_full()
                    .gap(6.0)
                    .child(
                        text("差し込み")
                            .font(typo::preview_info())
                            .color(t.text_tertiary),
                    )
                    .child(chips),
            );
        }
    }

    if !p.info.is_empty() {
        let mut info = col().key("preview-info").w_full().gap(0.0).child(
            row()
                .w_full()
                .pb(6.0)
                .center_y()
                .child(
                    text("情報")
                        .font(typo::preview_info())
                        .color(t.text_tertiary),
                )
                .child(spacer())
                .child(match &p.content {
                    PreviewContent::Text {
                        matches,
                        active_match,
                        ..
                    } if !matches.is_empty() => {
                        badge(&format!("一致 {} / {}", active_match + 1, matches.len()), t)
                    }
                    _ => el(),
                }),
        );
        for (i, r) in p.info.iter().enumerate() {
            if i > 0 {
                info = info.child(el().w_full().h(1.0).fill(t.separator));
            }
            info = info.child(
                row()
                    .key(format!("info-{}", r.label))
                    .w_full()
                    .h(26.0)
                    .gap(12.0)
                    .center_y()
                    .child(
                        text(r.label.as_str())
                            .font(typo::preview_info())
                            .color(t.text_tertiary),
                    )
                    .child(spacer())
                    .child(
                        text(r.value.as_str())
                            .shrink()
                            .min_w(0.0)
                            .truncate()
                            .font(typo::preview_info())
                            .color(t.text_primary),
                    ),
            );
        }
        pane = pane.child(info);
    }
    pane
}

/// `{name}` / `{name:choice}` placeholders inside a snippet template.
fn template_variables(template: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        let after = &rest[open + 1..];
        let Some(close) = after.find('}') else { break };
        let name = &after[..close];
        if !name.is_empty() && name.len() < 40 && !out.iter().any(|v: &String| v == name) {
            out.push(name.to_owned());
        }
        rest = &after[close + 1..];
    }
    out
}

/// Stage frame behind image / chart previews. Per Apple Liquid Glass HIG and `rust-glass`,
/// inline content containers stay quiet and recessed (`card_fill` + hairline stroke) while
/// floating overlays (Quick Look, popovers, pills) carry refractive Liquid Glass.
/// Extensions whose OS icon lives in each file itself (the backend reads the real path for
/// these), so a synthetic `file.<ext>` would queue a bogus extraction: keep the badge instead.
const PER_FILE_ICON_EXTS: [&str; 14] = [
    "exe",
    "lnk",
    "ico",
    "cur",
    "ani",
    "url",
    "appref-ms",
    "msi",
    "scr",
    "cpl",
    "dll",
    "ocx",
    "pif",
    "msc",
];

/// Real OS icon for a folder-preview child, keyed only by kind / extension (no disk I/O).
pub(crate) fn folder_child_icon(
    s: &FridayUiState,
    is_dir: bool,
    ext: &str,
) -> Option<rune::Pixels> {
    if is_dir {
        return s.resolve_icon_pixels(ItemKind::Folder, "folder", 16.0);
    }
    if PER_FILE_ICON_EXTS
        .iter()
        .any(|e| e.eq_ignore_ascii_case(ext))
    {
        return None;
    }
    s.resolve_icon_pixels(ItemKind::File, &format!("file.{ext}"), 16.0)
}

fn stage_card(t: &FridayTheme, large: bool) -> El {
    let stage = el()
        .key("preview-stage")
        .w_full()
        .aspect_ratio(16.0 / 9.0)
        .radius(dim::RADIUS_CARD)
        .continuous_corners()
        .center();
    if large {
        stage
    } else {
        stage.fill(t.card_fill).border(1.0, t.card_stroke)
    }
}

fn preview_stage(content: &PreviewContent, s: &FridayUiState, t: &FridayTheme, large: bool) -> El {
    match content {
        PreviewContent::Text {
            content,
            matches,
            active_match,
        } => {
            let mono = if large {
                typo::mono13()
            } else {
                typo::mono_preview()
            };
            let win = text_window(content, matches, *active_match, large);
            let body = if win.matches.is_empty() {
                text(win.text).w_full().font(mono).color(t.text_primary)
            } else {
                rich(
                    win.text,
                    match_spans(win.text.len(), &win.matches, win.active, t),
                )
                .w_full()
                .font(mono)
                .color(t.text_primary)
            };
            let body = if win.cut_before || win.cut_after {
                let ellipsis = || text("…").font(mono).color(t.text_tertiary);
                let mut col_body = col().w_full();
                if win.cut_before {
                    col_body = col_body.child(ellipsis());
                }
                col_body = col_body.child(body);
                if win.cut_after {
                    col_body = col_body.child(ellipsis());
                }
                col_body
            } else {
                body
            };
            let mut card = el()
                .key("preview-text")
                .role("document")
                .w_full()
                .min_h(if large { 240.0 } else { 150.0 })
                .padding(12.0)
                .radius(dim::RADIUS_CARD)
                .continuous_corners();
            if !large {
                card = card.fill(t.card_fill).border(1.0, t.card_stroke);
            }
            card.child(body)
        }
        PreviewContent::ImageMock {
            caption,
            accent_bars,
            ..
        } => stage_card(t, large)
            .padding(12.0)
            .child(chart_image(caption, accent_bars, large)),
        PreviewContent::Color {
            rgba,
            hex: hx,
            rgb,
            hsl,
        } => {
            let readout = |k: &str, v: &str| {
                row()
                    .w_full()
                    .h(22.0)
                    .center_y()
                    .child(
                        text(k)
                            .w(40.0)
                            .font(typo::preview_info())
                            .color(t.text_tertiary),
                    )
                    .child(text(v).font(typo::mono_preview()).color(t.text_primary))
            };
            col()
                .key("preview-color")
                .w_full()
                .gap(8.0)
                .child(
                    el().w_full()
                        .h(120.0)
                        .child(color_swatch(*rgba, 430.0, 120.0, dim::RADIUS_CARD, t).w_full()),
                )
                .child(readout("HEX", hx))
                .child(readout("RGB", rgb))
                .child(readout("HSL", hsl))
        }
        PreviewContent::Folder {
            items,
            remaining_count,
        } => {
            let mut list = col()
                .key("preview-folder")
                .w_full()
                .padding(8.0)
                .gap(0.0)
                .radius(dim::RADIUS_CARD)
                .fill(t.card_fill)
                .border(1.0, t.card_stroke);
            for (i, child) in items.iter().take(8).enumerate() {
                let name = child.name.clone();
                let is_dir = child.is_dir;
                let icon = match folder_child_icon(s, is_dir, &child.ext) {
                    Some(pixels) => rows::os_icon(&pixels, 16.0),
                    None if is_dir => glyph(glyphs::FOLDER, 16.0, fixed::FOLDER_YELLOW),
                    None => rows::file_badge(&child.ext, 16.0),
                };
                list = list.child(
                    row()
                        .key(format!("folder-child-{i}"))
                        .role("button")
                        .label(child.name.as_str())
                        .w_full()
                        .h(20.0)
                        .px(4.0)
                        .gap(8.0)
                        .center_y()
                        .radius(dim::RADIUS_THUMB)
                        .hover(t.row_hover)
                        .on_press(move |s: &mut FridayUiState| {
                            if is_dir {
                                s.enter_folder(&name);
                            } else {
                                s.hud = Some(friday_core::models::HudNotice {
                                    message: format!("{name} を開きました（モック）"),
                                    is_error: false,
                                });
                            }
                        })
                        .child(icon)
                        .child(
                            text(child.name.as_str())
                                .grow(1.0)
                                .min_w(0.0)
                                .truncate()
                                .font(typo::subtitle())
                                .color(t.text_primary),
                        ),
                );
            }
            if *remaining_count > 0 {
                list = list.child(
                    text(format!("ほか {remaining_count} 件 ・ Tab で中を見る"))
                        .key("folder-more")
                        .mt(6.0)
                        .px(4.0)
                        .font(typo::preview_info())
                        .color(t.text_tertiary),
                );
            }
            list
        }
        PreviewContent::MissingFile { message } => stage_card(t, large).child(
            col()
                .gap(8.0)
                .center()
                .child(glyph(glyphs::DANGER, 24.0, t.text_tertiary))
                .child(
                    text(message.as_str())
                        .font(typo::row_subtitle())
                        .color(t.text_tertiary),
                ),
        ),
        PreviewContent::Loading => stage_card(t, true).fill(t.skeleton_stage),
        PreviewContent::None => {
            let label = if s.mode == PaletteMode::Clipboard
                && s.clipboard_filter != ClipboardTypeFilter::All
            {
                "この種類の項目はありません"
            } else {
                "プレビューはありません"
            };
            stage_card(t, large).child(
                text(label)
                    .font(typo::row_subtitle())
                    .color(t.text_tertiary),
            )
        }
    }
}

/// Lines / bytes of a text preview the split pane lays out (its card shows ~18 lines), and
/// the larger window Quick Look gets. A previewed source file can be 64 KB; shaping and
/// wrapping all of it on every selection cost File Search 10+ ms per frame for `*.rs`.
pub const PREVIEW_TEXT_LINES: usize = 80;
pub const PREVIEW_TEXT_BYTES: usize = 6 * 1024;
pub const QUICKLOOK_TEXT_LINES: usize = 400;
pub const QUICKLOOK_TEXT_BYTES: usize = 32 * 1024;
/// Lines kept above the active content match when the window has to start past the top.
const MATCH_CONTEXT_LINES: usize = 3;

/// The slice of a text preview that is laid out, with match ranges rebased onto it.
pub struct TextWindow<'a> {
    pub text: &'a str,
    pub matches: Vec<MatchRange>,
    pub active: usize,
    pub cut_before: bool,
    pub cut_after: bool,
}

/// Picks at most `lines` lines / `bytes` bytes of `content` (on char boundaries): from the
/// top, or — when the active content match lies past that — from a few lines above the match.
pub fn text_window<'a>(
    content: &'a str,
    matches: &[MatchRange],
    active: usize,
    large: bool,
) -> TextWindow<'a> {
    let (max_lines, max_bytes) = if large {
        (QUICKLOOK_TEXT_LINES, QUICKLOOK_TEXT_BYTES)
    } else {
        (PREVIEW_TEXT_LINES, PREVIEW_TEXT_BYTES)
    };
    let end_from = |start: usize| -> usize {
        let mut end = (start + max_bytes).min(content.len());
        while !content.is_char_boundary(end) {
            end -= 1;
        }
        content[start..end]
            .match_indices('\n')
            .nth(max_lines.saturating_sub(1))
            .map_or(end, |(i, _)| start + i)
    };
    let mut start = 0;
    let mut end = end_from(start);
    if let Some(m) = matches.get(active).filter(|m| m.end <= content.len())
        && m.end > end
        && content.is_char_boundary(m.start)
        && content.is_char_boundary(m.end)
    {
        start = content[..m.start]
            .rmatch_indices('\n')
            .nth(MATCH_CONTEXT_LINES)
            .map_or(0, |(i, _)| i + 1);
        end = end_from(start).max(m.end.min(content.len()));
    }
    let mut rebased = Vec::new();
    let mut new_active = 0;
    for (i, m) in matches.iter().enumerate() {
        if m.start >= start && m.end <= end && m.start < m.end {
            if i == active {
                new_active = rebased.len();
            }
            rebased.push(MatchRange {
                start: m.start - start,
                end: m.end - start,
            });
        }
    }
    TextWindow {
        text: &content[start..end],
        matches: rebased,
        active: new_active,
        cut_before: start > 0,
        cut_after: end < content.trim_end().len(),
    }
}

fn match_spans(len: usize, matches: &[MatchRange], active: usize, t: &FridayTheme) -> Vec<Span> {
    matches
        .iter()
        .enumerate()
        .filter(|(_, m)| m.end <= len && m.start < m.end)
        .map(|(i, m)| {
            let bg = if i == active {
                t.content_active_match
            } else {
                t.content_match
            };
            Span::new(m.start, m.end).bg(bg, 1.5).color(t.text_match)
        })
        .collect()
}

/// Mock "Sales 2026" bar chart image (white sheet, gridlines, rounded bars, month axis).
fn chart_image(caption: &str, bars: &[f32], large: bool) -> El {
    let ink = hex(0x1F4E79);
    let grid = Color::BLACK.alpha(0.07);
    let plot_h = if large { 200.0 } else { 120.0 };
    let bar_w = if large { 34.0 } else { 22.0 };
    let mut chart = row()
        .w_full()
        .h(plot_h)
        .gap(if large { 22.0 } else { 12.0 })
        .items_end()
        .justify_center();
    for (i, &h) in bars.iter().enumerate() {
        let c = if i + 1 == bars.len() {
            hex(0xED7D31)
        } else {
            hex(0x2E75B6)
        };
        chart = chart.child(
            el().key(format!("chart-bar-{i}"))
                .w(bar_w)
                .h((plot_h - 4.0) * h.clamp(0.0, 1.0))
                .radius(3.0)
                .fill(c),
        );
    }
    let mut lines = col()
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .justify_between();
    for _ in 0..5 {
        lines = lines.child(el().w_full().h(1.0).fill(grid));
    }
    let mut axis = row()
        .w_full()
        .gap(if large { 22.0 } else { 12.0 })
        .justify_center();
    for m in 4..4 + bars.len() {
        axis = axis.child(
            text(m.to_string())
                .w(bar_w)
                .font(TextStyle::new(9.0, 400.0).lh(11.0))
                .color(Color::BLACK.alpha(0.45))
                .center(),
        );
    }
    col()
        .key("preview-image")
        .role("img")
        .label(caption)
        .w_full()
        .h_full()
        .padding(if large { 18.0 } else { 12.0 })
        .gap(6.0)
        .radius(4.0)
        .fill(hex(0xF7F9FB))
        .child(
            text(caption)
                .font(TextStyle::new(if large { 14.0 } else { 11.0 }, 500.0).lh(16.0))
                .color(ink),
        )
        .child(spacer())
        .child(el().w_full().h(plot_h).child(lines).child(chart))
        .child(axis)
}
