//! Settings window (DESIGN §7): always OPAQUE `surface_solid` (ADR-0104 — no Acrylic / behind-window blur), 48px draggable
//! titlebar with Back / Forward history, 236px sidebar (search + 4 sections × 21 categories with
//! colored tiles and 「準備中」 badges), and data-driven pages from [`catalog`].

pub mod catalog;
pub mod controls;
pub mod pages;

use friday_core::models::FridayWindowKind;
use rune::{Color, Cx, El, KeyEvent, ScrollSpec, Tx, col, el, row, spacer, text, text_input};

use crate::glyphs;
use crate::state::{FridayUiState, SettingsCategory};
use crate::tokens::{FridayTheme, dim, fixed, tile_tone_color, typo};
use crate::widgets::{badge, glyph, hairline, vline};
use catalog::{SearchHit, info};

pub fn view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    col()
        .key("settings-root")
        .role("dialog")
        .label("Friday 設定")
        .w_full()
        .h_full()
        .radius(dim::RADIUS_WINDOW)
        .clip_rounded(dim::RADIUS_WINDOW)
        .fill(t.surface_solid)
        .border(1.0, t.window_border)
        .child(titlebar(s, t))
        .child(hairline(t))
        .child(
            row()
                .w_full()
                .grow(1.0)
                .min_h(0.0)
                .child(sidebar(s, t))
                .child(vline(t))
                .child(pages::page(s, t)),
        )
}

fn nav_button(
    key: &str,
    g: &str,
    label: &str,
    enabled: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let mut b = el()
        .key(key.to_owned())
        .role("button")
        .label(label)
        .focusable(enabled)
        .size(28.0, 28.0)
        .radius(dim::RADIUS_ROW)
        .center()
        .no_window_drag()
        .child(glyph(g, 16.0, t.text_secondary))
        .opacity(if enabled { 1.0 } else { 0.35 });
    if enabled {
        b = b.hover(t.row_hover).on_press(action);
    }
    b
}

fn titlebar(s: &FridayUiState, t: &FridayTheme) -> El {
    let can_back = s.settings_history_pos > 0;
    let can_fwd = s.settings_history_pos + 1 < s.settings_history.len();
    row()
        .key("settings-titlebar")
        .w_full()
        .h(dim::SETTINGS_TITLEBAR_HEIGHT)
        .px(10.0)
        .gap(4.0)
        .center_y()
        .window_drag()
        .child(nav_button(
            "settings-back",
            glyphs::BACK,
            "戻る",
            can_back,
            t,
            |s: &mut FridayUiState| s.settings_back(),
        ))
        .child(nav_button(
            "settings-forward",
            glyphs::FORWARD,
            "進む",
            can_fwd,
            t,
            |s: &mut FridayUiState| s.settings_forward(),
        ))
        .child(
            text(info(s.settings_tab).title)
                .ml(8.0)
                .font(typo::settings_title())
                .color(t.text_primary),
        )
        .child(spacer())
        .child(
            row()
                .key("settings-to-palette")
                .role("button")
                .label("パレットへ戻る")
                .focusable(true)
                .h(28.0)
                .px(10.0)
                .gap(6.0)
                .center_y()
                .radius(dim::RADIUS_ROW)
                .hover(t.row_hover)
                .no_window_drag()
                .on_press(|s: &mut FridayUiState| s.open_window(FridayWindowKind::Palette))
                .child(glyph(glyphs::BACK, 12.0, t.text_secondary))
                .child(
                    text("パレットへ戻る")
                        .font(typo::row_subtitle())
                        .color(t.text_secondary),
                ),
        )
}

pub fn sidebar_tile(cat: SettingsCategory, size: f32) -> El {
    let i = info(cat);
    el().size(size, size)
        .radius(6.0)
        .fill(tile_tone_color(i.tone))
        .center()
        .child(glyph(
            i.glyph,
            if size > 24.0 { 16.0 } else { 12.0 },
            fixed::TILE_GLYPH,
        ))
}

fn sidebar(s: &FridayUiState, t: &FridayTheme) -> El {
    let search = row()
        .key("settings-search-box")
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(dim::RADIUS_CONTROL)
        .fill(t.card_fill)
        .border(
            1.0,
            if s.settings_search.focused {
                t.neutral_accent
            } else {
                t.card_stroke
            },
        )
        .child(glyph(glyphs::SEARCH, 16.0, t.text_tertiary))
        .child(
            text_input(&s.settings_search, typo::row_subtitle())
                .key("settings-search")
                .label("設定を検索")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(t.text_primary)
                .placeholder("検索", t.text_tertiary)
                .on_edit(|s: &mut FridayUiState| &mut s.settings_search)
                .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                    s.handle_key(ev, tx)
                }),
        );

    let mut list = col()
        .key("settings-sidebar-list")
        .role("tree")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .gap(1.0)
        .scroll(ScrollSpec::default());
    let q = s.settings_search.text.trim();
    if q.is_empty() {
        for (gi, (group, cats)) in catalog::GROUPS.iter().enumerate() {
            list = list.child(
                text(*group)
                    .key(format!("settings-group-{gi}"))
                    .role("heading")
                    .px(8.0)
                    .pt(if gi == 0 { 6.0 } else { 14.0 })
                    .pb(4.0)
                    .font(typo::settings_section())
                    .color(t.text_tertiary),
            );
            for &cat in *cats {
                list = list.child(cat_item(s, cat, t));
            }
        }
    } else {
        let hits = catalog::search(q);
        list = list.child(
            text("結果")
                .px(8.0)
                .pt(6.0)
                .pb(4.0)
                .font(typo::settings_section())
                .color(t.text_tertiary),
        );
        if hits.is_empty() {
            list = list.child(
                text(format!("「{q}」に一致する設定はありません"))
                    .key("settings-search-empty")
                    .w_full()
                    .px(8.0)
                    .py(12.0)
                    .font(typo::subtitle())
                    .color(t.text_secondary),
            );
        }
        for (i, hit) in hits.into_iter().enumerate() {
            list = list.child(search_result(i, hit, s, t));
        }
    }

    col()
        .key("settings-sidebar")
        .role("navigation")
        .w(dim::SETTINGS_SIDEBAR_WIDTH)
        .h_full()
        .padding(10.0)
        .gap(8.0)
        .child(search)
        .child(list)
}

fn cat_item(s: &FridayUiState, cat: SettingsCategory, t: &FridayTheme) -> El {
    let selected = s.settings_tab == cat;
    let i = info(cat);
    let mut r = row()
        .key(format!("set-cat-{cat:?}"))
        .role("treeitem")
        .label(i.title)
        .checked(selected)
        .focusable(true)
        .w_full()
        .h(34.0)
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
        .on_press(move |s: &mut FridayUiState| s.navigate_settings(cat))
        .child(sidebar_tile(cat, 22.0))
        .child(
            text(i.title)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(typo::row_title())
                .color(t.text_primary),
        );
    if !i.available {
        r = r.child(badge("準備中", t));
    }
    r
}

fn search_result(i: usize, hit: SearchHit, s: &FridayUiState, t: &FridayTheme) -> El {
    let (cat, title, crumb) = match &hit {
        SearchHit::Category(cat) => (
            *cat,
            info(*cat).title.to_owned(),
            catalog::group_of(*cat).to_owned(),
        ),
        SearchHit::Row {
            cat,
            title,
            section,
        } => {
            let c = info(*cat).title;
            let crumb = if section.is_empty() {
                c.to_owned()
            } else {
                format!("{c} › {section}")
            };
            ((*cat), (*title).to_owned(), crumb)
        }
    };
    let selected = s.settings_tab == cat && matches!(hit, SearchHit::Category(_));
    let pulse = match hit {
        SearchHit::Row { title, .. } => Some(title),
        SearchHit::Category(_) => None,
    };
    row()
        .key(format!("settings-result-{i}"))
        .role("treeitem")
        .label(format!("{title}（{crumb}）"))
        .focusable(true)
        .w_full()
        .py(6.0)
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
        .on_press(move |s: &mut FridayUiState| {
            s.navigate_settings(cat);
            s.settings_pulse = pulse;
        })
        .child(sidebar_tile(cat, 22.0))
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .gap(1.0)
                .child(
                    text(title)
                        .w_full()
                        .truncate()
                        .font(typo::row_title())
                        .color(t.text_primary),
                )
                .child(
                    text(crumb)
                        .w_full()
                        .truncate()
                        .font(typo::preview_info())
                        .color(t.text_tertiary),
                ),
        )
}
