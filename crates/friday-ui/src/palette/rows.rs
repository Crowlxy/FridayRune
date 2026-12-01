//! Launcher list, item rows, icons, section headers, empty states, and calculator / color cards.

use friday_core::calculator::{CalcCard, ColorCard};
use friday_core::models::{
    FridayWindowKind, IconHint, ItemKind, MatchRange, SearchItem, SearchStatus, TileTone,
};
use rune::tok::motion;
use rune::{
    Color, El, Pixels, ScrollFade, ScrollSpec, Span, SurfaceFit, TextStyle, col, el, rich, row,
    spacer, text,
};

use crate::glass::{Glass, glass_layer};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap, keycap_row};
use crate::state::{FridayUiState, SettingsCategory};
use crate::tokens::{FridayTheme, dim, fixed, hex, tile_tone_color, typo};
use crate::widgets::{badge, color_swatch, glyph};

pub fn list_container(key: &str) -> El {
    col()
        .key(key.to_owned())
        .role("listbox")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(8.0)
        .pb(6.0)
        .scroll(ScrollSpec::default())
        // Rows dissolve into the header / footer hairlines instead of clipping hard.
        .scroll_fade(ScrollFade::strength(16.0))
        // A row revealed by ↑↓ stops clear of that fade.
        .scroll_margin(dim::LIST_SCROLL_MARGIN)
}

pub fn launcher_list(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut list = list_container("launcher-list");

    if s.search_page.status == SearchStatus::EmptyGettingStarted {
        return list
            .child(section_header("はじめに", true, t))
            .child(hint_row(
                "hint-search",
                glyphs::SEARCH,
                "名前を入力して、アプリ・ファイル・設定を探す",
                &[],
                t,
            ))
            .child(hint_row(
                "hint-calc",
                glyphs::CALCULATOR,
                "式を入力してそのまま計算",
                &["1980*1.1".into()],
                t,
            ))
            .child(hint_row(
                "hint-actions",
                glyphs::COMMAND,
                "選んだ項目のアクションを開く",
                &["Ctrl".into(), "K".into()],
                t,
            ));
    }

    let mut row_idx = 0usize;
    let mut first_section = true;
    if let Some(calc) = &s.calc_card {
        list = list
            .child(section_header("計算", true, t))
            .child(calc_card_el(calc, s.selected == row_idx, t));
        first_section = false;
        row_idx += 1;
    }
    if let Some(color) = &s.color_card {
        list = list
            .child(section_header("色", first_section, t))
            .child(color_card_el(color, s.selected == row_idx, t));
        first_section = false;
        row_idx += 1;
    }

    if s.search_page.status == SearchStatus::EmptyNoResults
        && s.calc_card.is_none()
        && s.color_card.is_none()
    {
        list = list.child(empty_row(
            ":?",
            &format!("「{}」に一致する項目はありません", s.query.text.trim()),
            t,
        ));
        first_section = false;
    }

    let mut last_section = String::new();
    for item in &s.search_page.items {
        if item.section != last_section {
            list = list.child(section_header(&item.section, first_section, t));
            first_section = false;
            last_section = item.section.clone();
        }
        list = list.child(item_row(s, item, s.selected == row_idx, row_idx, t));
        row_idx += 1;
    }

    if let Some(first) = s.search_page.fallbacks.first() {
        list = list.child(fallback_header(&first.section, first_section, t));
        for fb in &s.search_page.fallbacks {
            list = list.child(item_row(s, fb, s.selected == row_idx, row_idx, t));
            row_idx += 1;
        }
    }
    list
}

/// Section header (height 32, text 12 — first: top 10 / bottom 6, later: top 12 / bottom 4).
pub fn section_header(title: &str, first: bool, t: &FridayTheme) -> El {
    row()
        .key(format!("section-{title}"))
        .role("heading")
        .label(title)
        .w_full()
        .h(32.0)
        .px(8.0)
        .pt(if first { 10.0 } else { 12.0 })
        .pb(if first { 6.0 } else { 4.0 })
        .items_end()
        .child(
            text(title)
                .font(typo::section_header())
                .color(t.text_secondary),
        )
}

/// Fallback section 「「…」を次で使う」 with its trailing settings gear (`SectionHeaderButton`, 22×22).
fn fallback_header(title: &str, first: bool, t: &FridayTheme) -> El {
    section_header(title, first, t).child(spacer()).child(
        el().key("fallback-settings")
            .role("button")
            .label("検索アクションの設定")
            .size(22.0, 22.0)
            .radius(dim::RADIUS_ROW)
            .hover(t.row_hover)
            .center()
            .on_press(|s: &mut FridayUiState| {
                s.open_window(FridayWindowKind::Settings);
                s.navigate_settings(SettingsCategory::Fallbacks);
            })
            .child(glyph(glyphs::SETTINGS, 16.0, t.text_tertiary)),
    )
}

/// 「使い方」 hint row (glyph tile on control surface, tertiary text, keycaps).
pub fn hint_row(key: &str, g: &str, label: &str, keys: &[String], t: &FridayTheme) -> El {
    let mut r = row()
        .key(key.to_owned())
        .w_full()
        .h(dim::ROW_HEIGHT)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .child(
            el().size(24.0, 24.0)
                .radius(dim::RADIUS_THUMB)
                .fill(t.control_surface)
                .center()
                .child(glyph(g, 12.0, t.text_secondary)),
        )
        .child(
            text(label)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(typo::row_title())
                .color(t.text_tertiary),
        );
    if keys.len() == 1 && !keys[0].chars().all(|c| c.is_ascii_alphabetic()) {
        // An example expression rather than a key: subtitle size, no keycap (DESIGN §8).
        r = r.child(
            text(keys[0].as_str())
                .font(typo::subtitle())
                .color(t.text_tertiary),
        );
    } else if !keys.is_empty() {
        r = r.child(keycap_row(keys, KeycapKind::Standard, t));
    }
    r
}

/// Empty-state row: brand face (`:?` not-found / `:/` meh) at row-icon column + message (DESIGN §8).
pub fn empty_row(face: &str, message: &str, t: &FridayTheme) -> El {
    row()
        .key("empty-notice")
        .role("status")
        .label(message)
        .w_full()
        .h(32.0)
        .my(4.0)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .child(
            el().size(24.0, 24.0).center().child(
                text(face)
                    .font(TextStyle::new(15.0, 700.0).lh(18.0))
                    .color(t.text_tertiary),
            ),
        )
        .child(
            text(message)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(typo::row_trailing())
                .color(t.text_secondary),
        )
}

/// Title with bold match ranges (ADR-0151: Medium title, matches SemiBold + full contrast).
pub fn highlighted_title(title: &str, ranges: &[MatchRange], t: &FridayTheme) -> El {
    if ranges.is_empty() {
        return text(title)
            .font(typo::row_title())
            .color(t.text_primary)
            .truncate();
    }
    let len = title.len();
    let mut spans = Vec::new();
    let mut cursor = 0usize;
    for r in ranges {
        if r.start < cursor || r.end > len || r.start >= r.end {
            continue;
        }
        if r.start > cursor {
            spans.push(Span::new(cursor, r.start).color(t.text_match_rest));
        }
        spans.push(Span::new(r.start, r.end).color(t.text_match).weight(600.0));
        cursor = r.end;
    }
    if cursor < len {
        spans.push(Span::new(cursor, len).color(t.text_match_rest));
    }
    rich(title, spans).font(typo::row_title()).truncate()
}

fn row_shell(key: String, label: &str, selected: bool, idx: usize, t: &FridayTheme) -> El {
    row()
        .key(key)
        .role("option")
        .label(label)
        .checked(selected)
        .w_full()
        .h(dim::ROW_HEIGHT)
        .px(8.0)
        .gap(10.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .fill(if selected {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .motion(motion::SNAPPY)
        .on_press(move |s: &mut FridayUiState| s.select(idx))
        .on_double_press(move |s: &mut FridayUiState| {
            s.select(idx);
            s.activate_selected();
        })
}

/// Launcher row: [24 icon] title [location] … kind.
pub fn item_row(
    s: &FridayUiState,
    item: &SearchItem,
    selected: bool,
    idx: usize,
    t: &FridayTheme,
) -> El {
    let mut main = row()
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .center_y()
        .child(highlighted_title(&item.title, &item.match_ranges, t));
    if let Some(loc) = &item.location {
        main = main.child(
            text(loc.as_str())
                .shrink()
                .min_w(0.0)
                .truncate()
                .font(typo::row_trailing())
                .color(t.text_secondary),
        );
    }
    row_shell(
        format!("item-{idx}-{}", item.id.0),
        &item.title,
        selected,
        idx,
        t,
    )
    .child(render_item_icon(
        s,
        item.kind,
        &item.target_path,
        &item.icon,
        24.0,
        t,
    ))
    .child(main)
    .child(
        text(item.kind.label())
            .font(typo::row_trailing())
            .color(t.text_secondary),
    )
}

/// Split-pane list row: [24 icon] [prefix] title … trailing (+ optional Ctrl+N keycaps).
pub struct ListRow<'a> {
    pub title: &'a str,
    pub prefix: Option<&'a str>,
    pub ranges: &'a [MatchRange],
    pub trailing: Option<El>,
    pub icon: El,
}

pub fn list_row(r: ListRow<'_>, selected: bool, idx: usize, t: &FridayTheme) -> El {
    let mut main = row().grow(1.0).min_w(0.0).gap(6.0).center_y();
    if let Some(p) = r.prefix {
        main = main.child(
            text(p)
                .shrink()
                .min_w(0.0)
                .truncate()
                .font(typo::row_trailing())
                .color(t.text_secondary),
        );
    }
    main = main.child(highlighted_title(r.title, r.ranges, t));
    let mut el_row = row_shell(format!("split-row-{idx}"), r.title, selected, idx, t)
        .child(r.icon)
        .child(main);
    if let Some(tr) = r.trailing {
        el_row = el_row.child(tr);
    }
    el_row
}

/// `trace_name` of every real OS icon element (lets tests find them in the element tree).
pub const OS_ICON_TRACE: &str = "os-icon";

/// A real OS icon at `size` points: drawn at its own proportions with no tile fill or clip, so
/// shaped Windows 11 app / folder icons keep their silhouette.
pub fn os_icon(pixels: &Pixels, size: f32) -> El {
    el().size(size, size)
        .trace_name(OS_ICON_TRACE)
        .pixels_fit(pixels, SurfaceFit::Fit)
}

/// The item's real OS icon when the backend has it, else the vector `fallback` (instantly, while
/// extraction runs in the background or for items that have no OS icon).
pub fn render_item_icon(
    s: &FridayUiState,
    kind: ItemKind,
    target_path: &str,
    fallback: &IconHint,
    size: f32,
    t: &FridayTheme,
) -> El {
    match s.resolve_icon_pixels(kind, target_path, size) {
        Some(pixels) => os_icon(&pixels, size),
        None => render_icon_sized(fallback, size, t),
    }
}

pub fn render_icon(hint: &IconHint, t: &FridayTheme) -> El {
    render_icon_sized(hint, 24.0, t)
}

/// Row icon at `size` (24 in rows, 26 beside inline arguments).
pub fn render_icon_sized(hint: &IconHint, size: f32, t: &FridayTheme) -> El {
    let tile = |fill: Color| {
        el().size(size, size)
            .radius(dim::RADIUS_THUMB)
            .fill(fill)
            .center()
    };
    match hint {
        IconHint::Glyph { codepoint, tone } => {
            let g = codepoint.to_string();
            match tone {
                Some(tone) => {
                    tile(tile_tone_color(*tone)).child(glyph(&g, 16.0, fixed::TILE_GLYPH))
                }
                None => tile(t.control_surface).child(glyph(&g, 12.0, t.text_secondary)),
            }
        }
        IconHint::Folder => {
            el().size(size, size)
                .center()
                .child(glyph(glyphs::FOLDER, 20.0, fixed::FOLDER_YELLOW))
        }
        IconHint::FileExt(ext) => file_badge(ext, size),
        IconHint::AppBadge { monogram, tone } => tile(tile_tone_color(*tone)).child(
            text(monogram.as_str())
                .font(TextStyle::new(10.0, 600.0).lh(12.0))
                .color(Color::WHITE),
        ),
        IconHint::Browser => {
            tile(hex(0x0078D4)).child(glyph(glyphs::WEB_SEARCH, 16.0, Color::WHITE))
        }
        IconHint::ColorSwatch(packed) => {
            color_swatch(packed.to_be_bytes(), size, size, dim::RADIUS_THUMB, t)
        }
        IconHint::ImageThumb => image_thumb(size),
        IconHint::WindowLayout(_) => tile(tile_tone_color(TileTone::Blue)).child(glyph(
            glyphs::WINDOW_MGMT,
            16.0,
            Color::WHITE,
        )),
    }
}

/// Document-style file icon: white sheet with a colored extension band.
pub fn file_badge(ext: &str, size: f32) -> El {
    let band = match ext {
        "xlsx" | "csv" => hex(0x1E7E46),
        "pdf" => hex(0xD93A3A),
        "png" | "jpg" | "jpeg" => hex(0x2F6FED),
        "md" | "txt" => hex(0x4A5568),
        "docx" => hex(0x2B579A),
        _ => hex(0x5F6B7A),
    };
    let label: String = ext.chars().take(4).collect::<String>().to_uppercase();
    el().size(size, size).center().child(
        col()
            .size(size * 0.78, size * 0.92)
            .radius(3.0)
            .clip_rounded(3.0)
            .fill(hex(0xF4F5F7))
            .border(1.0, Color::BLACK.alpha(0.12))
            .justify_end()
            .child(
                el().w_full().h(size * 0.4).fill(band).center().child(
                    text(label)
                        .font(TextStyle::new(size * 0.3, 700.0).lh(size * 0.36))
                        .color(Color::WHITE),
                ),
            ),
    )
}

/// Image thumbnail: miniature of the mock "Sales 2026" chart (radius 6 = `ThumbnailRadius`).
pub fn image_thumb(size: f32) -> El {
    let bars = [0.45, 0.55, 0.5, 0.62, 0.68, 0.9];
    let mut chart = row()
        .w_full()
        .grow(1.0)
        .gap(1.5)
        .items_end()
        .px(3.0)
        .pb(3.0);
    for (i, h) in bars.iter().enumerate() {
        let c = if i + 1 == bars.len() {
            hex(0xED7D31)
        } else {
            hex(0x2E75B6)
        };
        chart = chart.child(el().grow(1.0).h(size * 0.62 * h).fill(c));
    }
    col()
        .size(size, size)
        .radius(dim::RADIUS_THUMB)
        .clip_rounded(dim::RADIUS_THUMB)
        .fill(hex(0xF5F8FB))
        .border(1.0, Color::BLACK.alpha(0.1))
        .child(chart)
}

/// REGULAR glass behind a calculator / color card; the selected card lifts with a brighter face.
fn card_glass(key: &str, selected: bool, t: &FridayTheme) -> El {
    glass_layer(
        key,
        Glass::Regular,
        dim::RADIUS_CARD,
        t,
        if selected { 0.03 } else { 0.0 },
    )
}

/// Calculator / unit conversion card (式 → 答え, DESIGN §6 / ADR-0069 / ADR-0118).
pub fn calc_card_el(card: &CalcCard, selected: bool, t: &FridayTheme) -> El {
    let side = |value: &str, b: &str, emphasize: bool| {
        col()
            .grow(1.0)
            .w(0.0)
            .min_w(0.0)
            .center()
            .gap(8.0)
            .child(
                text(value)
                    .font(if emphasize {
                        typo::calc_value()
                    } else {
                        TextStyle::new(22.0, 400.0).lh(28.0)
                    })
                    .color(if emphasize {
                        t.text_primary
                    } else {
                        t.text_secondary
                    })
                    .truncate(),
            )
            .child(badge(b, t))
    };
    col()
        .key("calc-card")
        .role("option")
        .label(format!("{} = {}", card.expression, card.answer))
        .checked(selected)
        .w_full()
        .mt(2.0)
        .mb(6.0)
        .radius(dim::RADIUS_CARD)
        .hover(t.row_hover)
        .on_press(|s: &mut FridayUiState| s.select(0))
        .on_double_press(|s: &mut FridayUiState| s.activate_selected())
        .child(card_glass("calc-card-glass", selected, t))
        .child(
            row()
                .w_full()
                .pt(20.0)
                .pb(10.0)
                .px(12.0)
                .center_y()
                .child(side(&card.expression, &card.left_badge, false))
                .child(glyph(glyphs::ARROW_RIGHT, 16.0, t.text_tertiary))
                .child(side(&card.answer, &card.right_badge, true)),
        )
        .child(
            row()
                .w_full()
                .px(12.0)
                .pb(8.0)
                .gap(6.0)
                .center_y()
                .child(spacer())
                .child(
                    text("コピー")
                        .font(typo::preview_info())
                        .color(t.text_tertiary),
                )
                .child(keycap("↵", KeycapKind::Standard, t)),
        )
}

/// Color card: 64-wide swatch (checkerboard for alpha) + HEX in 22 + format badge + readouts.
pub fn color_card_el(card: &ColorCard, selected: bool, t: &FridayTheme) -> El {
    let readout = |k: &str, v: &str| {
        row()
            .gap(8.0)
            .center_y()
            .child(
                text(k)
                    .w(34.0)
                    .font(typo::preview_info())
                    .color(t.text_tertiary),
            )
            .child(text(v).font(typo::mono_preview()).color(t.text_secondary))
    };
    let idx_self = |s: &FridayUiState| usize::from(s.calc_card.is_some());
    row()
        .key("color-card")
        .role("option")
        .label(format!("色 {}", card.hex))
        .checked(selected)
        .w_full()
        .mt(2.0)
        .mb(6.0)
        .padding(12.0)
        .gap(14.0)
        .radius(dim::RADIUS_CARD)
        .hover(t.row_hover)
        .on_press(move |s: &mut FridayUiState| {
            let i = idx_self(s);
            s.select(i);
        })
        .on_double_press(|s: &mut FridayUiState| s.activate_selected())
        .child(card_glass("color-card-glass", selected, t))
        .child(color_swatch(card.rgba, 64.0, 84.0, dim::RADIUS_THUMB, t))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(6.0)
                .child(
                    row()
                        .gap(8.0)
                        .center_y()
                        .child(
                            text(card.hex.as_str())
                                .font(typo::calc_value())
                                .color(t.text_primary),
                        )
                        .child(badge(&card.format_label, t)),
                )
                .child(readout("RGB", &card.rgb))
                .child(readout("HSL", &card.hsl)),
        )
        .child(
            col().h_full().justify_end().child(
                row()
                    .gap(6.0)
                    .center_y()
                    .child(
                        text("HEX をコピー")
                            .font(typo::preview_info())
                            .color(t.text_tertiary),
                    )
                    .child(keycap("↵", KeycapKind::Standard, t)),
            ),
        )
}
