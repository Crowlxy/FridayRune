//! Launcher list, item rows, icons, section headers, empty states, and calculator / color cards.

use friday_core::calculator::{CalcCard, ColorCard};
use friday_core::models::{IconHint, ItemKind, MatchRange, SearchItem, SearchStatus, TileTone};
use friday_core::palette::{AiAsk, ai_ask_title};
use rune::tok::motion;
use rune::{
    Color, El, GrowthSpec, Pixels, ScrollFade, ScrollSpec, Span, SurfaceFit, TextStyle, Tx, col,
    el, rich, row, spacer, text,
};

use crate::glyphs;
use crate::keycap::{KeycapKind, keycap_row};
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
    let list = list_container("launcher-list");

    if s.search_page.status == SearchStatus::LoadingContent
        || (s.search_page.items.is_empty()
            && s.calc_card.is_none()
            && s.color_card.is_none()
            && s.backend.index_status_hint().is_some())
    {
        return launcher_skeleton_list(list, s.backend.index_status_hint().as_deref(), t);
    }

    if s.search_page.status == SearchStatus::EmptyGettingStarted {
        return list
            .child(section_header("はじめに", true, t))
            .child(hint_row(
                "hint-search",
                glyphs::SEARCH,
                "名前を打って、アプリやファイルを検索",
                &[],
                t,
            ))
            .child(hint_row(
                "hint-calc",
                glyphs::CALCULATOR,
                "式を打って計算",
                &["例: 1980*1.1".into()],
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

    // Only the rows in the mounted window are built (Rune `virtual_rows`): a keypress or scroll
    // frame costs one key check per row plus the ~20 visible rows, never 200 row subtrees.
    let (fingerprint, descs) = s.launcher_row_descs();
    let theme = *t;
    let key_descs = descs.clone();
    let selected_key = s.selected_row_key().map(|(_, k)| k);
    let rows = col()
        .key("launcher-rows")
        .w_full()
        .growth(GrowthSpec::default())
        .virtual_rows(
            descs.len(),
            dim::ROW_HEIGHT,
            move |s: &FridayUiState, i| launcher_row_key(s, key_descs.get(i).copied(), i).into(),
            move |s: &FridayUiState, i| match descs.get(i) {
                Some(d) => launcher_row_el(s, *d, &theme),
                None => el(),
            },
        )
        .virtual_rows_version(fingerprint)
        .virtual_overscan(0.5, 0.25)
        .virtual_selected_row(selected_key.as_deref());
    list.child(rows)
}

/// One entry of the flat Launcher list (index-only, so building it never clones a title).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum LauncherRowDesc {
    /// Section header naming `search_page.items[item].section`.
    Section {
        item: usize,
        first: bool,
    },
    /// Launcher AI prefix row (`ai ...`, `@claude ...`, etc. — ADR-0080).
    AiAsk,
    /// 「計算」 header and the calculator card (selection row 0).
    CalcHeader,
    Calc,
    /// 「色」 header and the color card.
    ColorHeader {
        first: bool,
    },
    Color {
        sel: usize,
    },
    /// 「…に一致する項目はありません」.
    Empty,
    /// `search_page.items[item]` at selection row `sel`.
    Item {
        item: usize,
        sel: usize,
    },
    /// 「「…」を次で使う」 header above the fallbacks.
    FallbackHeader {
        first: bool,
    },
    /// `search_page.fallbacks[item]` at selection row `sel`.
    Fallback {
        item: usize,
        sel: usize,
    },
}

/// Flat rows for the current Launcher results (headers, cards, items, fallbacks).
pub fn build_launcher_rows(s: &FridayUiState) -> Vec<LauncherRowDesc> {
    if s.ai_ask.is_some() {
        return vec![LauncherRowDesc::AiAsk];
    }
    let items = &s.search_page.items;
    let mut out = Vec::with_capacity(items.len() + s.search_page.fallbacks.len() + 8);
    let mut sel = 0usize;
    let mut first = true;
    if s.calc_card.is_some() {
        out.push(LauncherRowDesc::CalcHeader);
        out.push(LauncherRowDesc::Calc);
        first = false;
        sel += 1;
    }
    if s.color_card.is_some() {
        out.push(LauncherRowDesc::ColorHeader { first });
        out.push(LauncherRowDesc::Color { sel });
        first = false;
        sel += 1;
    }
    if s.search_page.status == SearchStatus::EmptyNoResults
        && s.calc_card.is_none()
        && s.color_card.is_none()
    {
        out.push(LauncherRowDesc::Empty);
        first = false;
    }
    let mut last_section: Option<&str> = None;
    for (i, item) in items.iter().enumerate() {
        if last_section != Some(item.section.as_str()) {
            out.push(LauncherRowDesc::Section { item: i, first });
            first = false;
            last_section = Some(item.section.as_str());
        }
        out.push(LauncherRowDesc::Item { item: i, sel });
        sel += 1;
    }
    if !s.search_page.fallbacks.is_empty() {
        out.push(LauncherRowDesc::FallbackHeader { first });
        for i in 0..s.search_page.fallbacks.len() {
            out.push(LauncherRowDesc::Fallback { item: i, sel });
            sel += 1;
        }
    }
    out
}

/// Row key of a Launcher entry: selectable rows use the keys `selected_row_key` scrolls to
/// (`calc-card`, `color-card`, `item-{sel}-{id}`); headers carry their flat index so a repeated
/// title never collides.
fn launcher_row_key(s: &FridayUiState, d: Option<LauncherRowDesc>, flat: usize) -> String {
    let id = |item: Option<&SearchItem>| item.map_or("", |i| i.id.0.as_str()).to_owned();
    match d {
        Some(LauncherRowDesc::AiAsk) => "ai-ask-row".to_owned(),
        Some(LauncherRowDesc::Calc) => "calc-card".to_owned(),
        Some(LauncherRowDesc::Color { .. }) => "color-card".to_owned(),
        Some(LauncherRowDesc::Empty) => "empty-notice".to_owned(),
        Some(LauncherRowDesc::Item { item, sel }) => {
            format!("item-{sel}-{}", id(s.search_page.items.get(item)))
        }
        Some(LauncherRowDesc::Fallback { item, sel }) => {
            format!("item-{sel}-{}", id(s.search_page.fallbacks.get(item)))
        }
        Some(LauncherRowDesc::FallbackHeader { .. }) => "fallback-section".to_owned(),
        _ => format!("section-{flat}"),
    }
}

fn launcher_row_el(s: &FridayUiState, d: LauncherRowDesc, t: &FridayTheme) -> El {
    match d {
        LauncherRowDesc::AiAsk => match &s.ai_ask {
            Some(ask) => ai_ask_row(s, ask, s.selected == 0, t),
            None => el(),
        },
        LauncherRowDesc::Section { item, first } => match s.search_page.items.get(item) {
            Some(it) => section_header(&it.section, first, t),
            None => el(),
        },
        LauncherRowDesc::CalcHeader => section_header("計算", true, t),
        LauncherRowDesc::Calc => match &s.calc_card {
            Some(calc) => calc_card_el(calc, s.selected == 0, t),
            None => el(),
        },
        LauncherRowDesc::ColorHeader { first } => section_header("色", first, t),
        LauncherRowDesc::Color { sel } => match &s.color_card {
            Some(color) => color_card_el(color, s.selected == sel, t),
            None => el(),
        },
        LauncherRowDesc::Empty => empty_row(
            ":?",
            &format!("「{}」に一致する項目はありません", s.query.text.trim()),
            t,
        ),
        LauncherRowDesc::Item { item, sel } => match s.search_page.items.get(item) {
            Some(it) => item_row(s, it, s.selected == sel, sel, t),
            None => el(),
        },
        LauncherRowDesc::FallbackHeader { first } => match s.search_page.fallbacks.first() {
            Some(fb) => fallback_header(&fb.section, first, t),
            None => el(),
        },
        LauncherRowDesc::Fallback { item, sel } => match s.search_page.fallbacks.get(item) {
            Some(fb) => item_row(s, fb, s.selected == sel, sel, t),
            None => el(),
        },
    }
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
                .font(typo::list_section())
                .color(t.text_tertiary),
        )
}

/// Fallback section 「「…」を次で使う」 with its trailing settings gear (`SectionHeaderButton`, 22×22).
fn fallback_header(title: &str, first: bool, t: &FridayTheme) -> El {
    section_header(title, first, t).child(spacer()).child(
        el().key("fallback-settings")
            .role("button")
            .label("検索アクションの設定")
            .size(22.0, 22.0)
            // Centred on the 16 px heading line, not on its bottom edge.
            .offset(0.0, 3.0)
            .radius(dim::RADIUS_ROW)
            .hover(t.row_hover)
            .center()
            .on_press(|s: &mut FridayUiState| {
                s.open_settings_tab(SettingsCategory::Fallbacks);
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
                .child(glyph(g, 16.0, t.text_secondary)),
        )
        .child(
            text(label)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(typo::list_title())
                .color(t.text_secondary),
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

/// Title with bold match ranges (regular title, matches semibold + full contrast).
pub fn highlighted_title(title: &str, ranges: &[MatchRange], t: &FridayTheme) -> El {
    if ranges.is_empty() {
        return text(title)
            .font(typo::list_title())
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
    rich(title, spans).font(typo::list_title()).truncate()
}

/// Split-pane list row shell: single click selects (so preview updates), double click executes,
/// right click selects and opens the Ctrl+K action menu (C# `PressFileRow` / `Row_PointerPressed`).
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
        .on_secondary_press(move |s: &mut FridayUiState, _p, _tx: &mut rune::Tx| {
            s.select(idx);
            s.open_popover();
        })
}

/// Launcher row shell: single left click IMMEDIATELY executes (Ctrl+click = alternate/reveal),
/// right click selects and opens the action menu (C# `MainWindow.Palette.cs:600-625`).
fn launcher_row_shell(key: String, label: &str, selected: bool, idx: usize, t: &FridayTheme) -> El {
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
        .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
            s.select(idx);
            if tx.mods().ctrl || tx.mods().cmd {
                s.activate_alternate_tx(tx);
            } else {
                s.activate_selected_tx(tx);
            }
        })
        .on_secondary_press(move |s: &mut FridayUiState, _p, _tx: &mut rune::Tx| {
            s.select(idx);
            s.open_popover();
        })
}

/// Launcher AI prefix row (`ai ...`, `@claude ...`, etc. — C# `AiAskRowTemplate`, `MainWindow.xaml:442-481`).
pub fn ai_ask_row(s: &FridayUiState, ask: &AiAsk, selected: bool, t: &FridayTheme) -> El {
    let title = ai_ask_title(ask, &s.backend.settings().ai_default_provider);
    let has_prompt = !ask.prompt.trim().is_empty();
    let prompt_text = if has_prompt {
        ask.prompt.as_str()
    } else {
        "質問を入力してください"
    };
    row()
        .key("ai-ask-row")
        .role("option")
        .label(&title)
        .checked(selected)
        .w_full()
        .px(8.0)
        .py(8.0)
        .mt(4.0)
        .gap(10.0)
        .items_start()
        .radius(dim::RADIUS_ROW)
        .fill(if selected {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
            s.select(0);
            s.activate_selected_tx(tx);
        })
        .on_secondary_press(|s: &mut FridayUiState, _p, _tx: &mut rune::Tx| {
            s.select(0);
            s.open_popover();
        })
        .child(el().size(24.0, 24.0).pt(2.0).center().child(glyph(
            glyphs::AI,
            20.0,
            t.text_secondary,
        )))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(2.0)
                .child(
                    text(title)
                        .truncate()
                        .font(typo::list_title())
                        .color(t.text_primary),
                )
                .child(
                    text(prompt_text)
                        .w_full()
                        .wrap()
                        .font(typo::row_trailing())
                        .color(if has_prompt {
                            t.text_secondary
                        } else {
                            t.text_tertiary
                        }),
                ),
        )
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
    launcher_row_shell(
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
            .font(typo::list_meta())
            .color(t.text_tertiary),
    )
}

/// Split-pane list row: [24 icon] [prefix] title … trailing (+ optional Ctrl+N keycaps).
pub struct ListRow<'a> {
    /// Stable item id: the row key, so hover state follows the item when the list reorders.
    pub id: &'a str,
    pub title: &'a str,
    pub prefix: Option<&'a str>,
    pub ranges: &'a [MatchRange],
    pub trailing: Option<El>,
    pub icon: El,
}

/// Element key of a split-pane row, from the item's stable id.
pub fn split_row_key(id: &str) -> String {
    format!("split-row-{id}")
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
    let mut el_row = row_shell(split_row_key(r.id), r.title, selected, idx, t)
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
        IconHint::ImageThumb => image_thumb(size, t),
        IconHint::WindowLayout(id) => tile(tile_tone_color(TileTone::Ink)).child(glyph(
            friday_core::window_layout::find_window_command(id)
                .map_or(glyphs::WINDOW_MGMT, |command| {
                    crate::widgets::window_command_glyph(command.glyph)
                }),
            16.0,
            fixed::TILE_GLYPH,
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

/// Placeholder of an image clip while its thumbnail is decoding or when the image cannot be read:
/// a neutral tile with the image glyph (radius 6 = `ThumbnailRadius`).
pub fn image_thumb(size: f32, t: &FridayTheme) -> El {
    el().size(size, size)
        .radius(dim::RADIUS_THUMB)
        .fill(t.control_surface)
        .center()
        .child(glyph(glyphs::IMAGE, 14.0, t.text_secondary))
}

/// `trace_name` of a Clipboard row's real image thumbnail (lets tests find it in the tree).
pub const CLIP_THUMB_TRACE: &str = "clipboard-thumb-pixels";

/// A Clipboard row's real image thumbnail: the square, centre-cropped picture inside a rounded
/// `size`×`size` frame.
pub fn clip_thumb(pixels: &Pixels, size: f32) -> El {
    el().size(size, size)
        .radius(dim::RADIUS_THUMB)
        .clip_rounded(dim::RADIUS_THUMB)
        .border(1.0, Color::BLACK.alpha(0.1))
        .child(
            el().w_full()
                .h_full()
                .trace_name(CLIP_THUMB_TRACE)
                .pixels_fit(pixels, SurfaceFit::Fit),
        )
}

/// Fill of a calculator / color card: list content, so it takes the same flat selection as the rows
/// around it (glass stays on the controls that float above the list).
fn card_fill(selected: bool, t: &FridayTheme) -> Color {
    if selected { t.selection } else { t.card_fill }
}

/// Answers up to this many characters are set large; longer ones step down before truncating.
const LARGE_ANSWER_CHARS: usize = 14;

/// Calculator / unit conversion card (式 → 答え, C# `CalculatorRowTemplate`, `MainWindow.xaml:198-230`).
pub fn calc_card_el(card: &CalcCard, selected: bool, t: &FridayTheme) -> El {
    let side = |value: &str, b: &str, emphasize: bool| {
        col()
            .grow(1.0)
            .w(0.0)
            .min_w(0.0)
            .px(8.0)
            .center()
            .gap(8.0)
            .child(
                text(value)
                    .font(if !emphasize {
                        TextStyle::new(20.0, 400.0).lh(32.0)
                    } else if value.chars().count() <= LARGE_ANSWER_CHARS {
                        TextStyle::new(26.0, 600.0).lh(32.0)
                    } else {
                        typo::calc_value().lh(32.0)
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
        .mb(4.0)
        .radius(dim::RADIUS_CARD)
        .fill(card_fill(selected, t))
        .hover(t.row_hover)
        .on_press(|s: &mut FridayUiState, tx: &mut Tx| {
            s.select(0);
            if tx.mods().ctrl || tx.mods().cmd {
                s.activate_alternate_tx(tx);
            } else {
                s.activate_selected_tx(tx);
            }
        })
        .on_secondary_press(|s: &mut FridayUiState, _p, _tx: &mut rune::Tx| {
            s.select(0);
            s.open_popover();
        })
        .child(
            row()
                .w_full()
                .px(12.0)
                .py(22.0)
                .center_y()
                .child(side(&card.expression, &card.left_badge, false))
                .child(glyph(glyphs::ARROW_RIGHT, 16.0, t.text_tertiary))
                .child(side(&card.answer, &card.right_badge, true)),
        )
}

/// Color card: 64-wide swatch (checkerboard for alpha), the value with its RGB / HSL readings under
/// it, and the recognised format as a trailing badge.
pub fn color_card_el(card: &ColorCard, selected: bool, t: &FridayTheme) -> El {
    let idx_self = |s: &FridayUiState| usize::from(s.calc_card.is_some());
    row()
        .key("color-card")
        .role("option")
        .label(format!("色 {}", card.hex))
        .checked(selected)
        .w_full()
        .mt(2.0)
        .mb(4.0)
        .px(12.0)
        .py(12.0)
        .gap(16.0)
        .center_y()
        .radius(dim::RADIUS_CARD)
        .fill(card_fill(selected, t))
        .hover(t.row_hover)
        .on_press(move |s: &mut FridayUiState, tx: &mut Tx| {
            let i = idx_self(s);
            s.select(i);
            s.activate_selected_tx(tx);
        })
        .on_secondary_press(move |s: &mut FridayUiState, _p, _tx: &mut rune::Tx| {
            let i = idx_self(s);
            s.select(i);
            s.open_popover();
        })
        .child(color_swatch(card.rgba, 64.0, 56.0, dim::RADIUS_THUMB, t))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(4.0)
                .child(
                    text(card.hex.as_str())
                        .font(typo::calc_value())
                        .color(t.text_primary)
                        .truncate(),
                )
                .child(
                    text(format!("{}   {}", card.rgb, card.hsl))
                        .font(typo::list_meta())
                        .color(t.text_secondary)
                        .truncate(),
                ),
        )
        .child(badge(&card.format_label, t))
}

/// Realistic Launcher skeleton matching exact row geometry (24×24 icon, title + location bars,
/// trailing type tag pill) while the initial search index is loading.
fn launcher_skeleton_list(mut list: El, hint: Option<&str>, t: &FridayTheme) -> El {
    let heading = hint.unwrap_or("インデックスを読み込んでいます…");
    list = list.child(section_header(heading, true, t));
    const TITLE_W: [f32; 6] = [0.46, 0.58, 0.40, 0.64, 0.50, 0.44];
    const SUB_W: [f32; 6] = [0.28, 0.36, 0.24, 0.42, 0.32, 0.26];
    for i in 0..6 {
        let y = 36.0 + i as f32 * dim::ROW_HEIGHT;
        let mut r = row()
            .key(format!("launcher-skel-{i}"))
            .role("presentation")
            .w_full()
            .h(dim::ROW_HEIGHT)
            .px(10.0)
            .gap(12.0)
            .radius(dim::RADIUS_ROW)
            .center_y();
        if i == 0 {
            r = r.fill(t.selection.alpha(t.selection.a * 0.6));
        }
        list = list.child(
            r.child(
                el().size(24.0, 24.0)
                    .radius(6.0)
                    .fill(t.skeleton_bar)
                    .looping(crate::palette::split::skeleton_wave(16.0, y)),
            )
            .child(
                col()
                    .grow(1.0)
                    .min_w(0.0)
                    .gap(5.0)
                    .justify_center()
                    .child(
                        el().w_frac(TITLE_W[i])
                            .h(11.0)
                            .radius(4.0)
                            .fill(t.skeleton_bar)
                            .looping(crate::palette::split::skeleton_wave(64.0, y)),
                    )
                    .child(
                        el().w_frac(SUB_W[i])
                            .h(8.0)
                            .radius(3.0)
                            .fill(t.skeleton_bar.alpha(t.skeleton_bar.a * 0.65))
                            .looping(crate::palette::split::skeleton_wave(110.0, y + 10.0)),
                    ),
            )
            .child(
                el().w(54.0)
                    .h(16.0)
                    .radius(4.0)
                    .fill(t.skeleton_bar.alpha(t.skeleton_bar.a * 0.55))
                    .looping(crate::palette::split::skeleton_wave(620.0, y)),
            ),
        );
    }
    list
}
