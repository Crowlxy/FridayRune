//! Tile Launcher (720×560): `:( Friday` lockup that swaps to the hovered tile name, pin button
//! (#D4645C when pinned), browser-style tabs with ✕ / +, 小・標準・大 size selector, tile grid with
//! a neutral selection ring and dim empty slots (「+ 追加」 on hover/selection), and Ctrl+F search.

use friday_core::models::{FridayWindowKind, TileSize};
use rune::{
    Color, Cx, El, KeyEvent, ScrollSpec, TextStyle, Tx, col, el, row, spacer, text, text_input,
};

use super::surface_window;
use crate::glass::{Glass, glass_layer};
use crate::glyphs;
use crate::palette::rows::render_icon_sized;
use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, typo};
use crate::widgets::{glyph, glyph_button, hairline};

pub fn tiles_view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let mut content = col()
        .key("tiles-content")
        .w_full()
        .h_full()
        .child(titlebar(s, t))
        .child(tab_strip(s, t))
        .child(hairline(t));
    if s.tile_search_open {
        content = content.child(search_bar(s, t)).child(search_results(s, t));
    } else {
        content = content.child(grid(s, t));
    }
    let mut root = surface_window("tiles-root", "タイルランチャー", s, t, content);
    if let Some(h) = &s.hud {
        root = root.child(crate::palette::overlays::hud_toast(h, false, t));
    }
    root
}

fn titlebar(s: &FridayUiState, t: &FridayTheme) -> El {
    let hovered = s
        .tile_hovered_slot
        .and_then(|i| {
            s.current_tile_tab()
                .and_then(|tab| tab.slots.get(i).cloned().flatten())
        })
        .map(|slot| slot.name);
    let lockup = match hovered {
        Some(name) => row().key("tiles-lockup").gap(8.0).center_y().child(
            text(name)
                .truncate()
                .max_w(360.0)
                .font(typo::brand(18.0))
                .color(t.text_primary),
        ),
        None => row()
            .key("tiles-lockup")
            .gap(8.0)
            .center_y()
            .child(
                text(":(")
                    .font(TextStyle::new(18.0, 700.0).lh(22.0))
                    .color(t.text_primary),
            )
            .child(text("Friday").font(typo::brand(18.0)).color(t.text_primary)),
    };
    row()
        .key("tiles-titlebar")
        .w_full()
        .h(48.0)
        .px(12.0)
        .gap(6.0)
        .center_y()
        .window_drag()
        .child(lockup)
        .child(spacer())
        .child(glyph_button(
            "tiles-search-btn",
            glyphs::SEARCH,
            "検索 (Ctrl+F)",
            s.tile_search_open,
            t,
            |s: &mut FridayUiState| {
                s.tile_search_open = !s.tile_search_open;
            },
        ))
        .child(
            el().key("tiles-pin")
                .role("switch")
                .label("最前面に固定")
                .checked(s.tile_pinned)
                .focusable(true)
                .size(28.0, 28.0)
                .radius(dim::RADIUS_ROW)
                .hover(t.row_hover)
                .center()
                .no_window_drag()
                .on_press(|s: &mut FridayUiState| s.tile_pinned = !s.tile_pinned)
                .child(glyph(
                    glyphs::PIN,
                    16.0,
                    if s.tile_pinned {
                        fixed::PIN_RED
                    } else {
                        t.text_secondary
                    },
                )),
        )
        .child(glyph_button(
            "tiles-close",
            glyphs::DISMISS,
            "閉じる (Esc)",
            false,
            t,
            |s: &mut FridayUiState| {
                s.open_window(FridayWindowKind::Palette);
            },
        ))
}

fn tab_strip(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut tabs = row()
        .key("tiles-tabs")
        .role("tablist")
        .gap(2.0)
        .center_y()
        .min_w(0.0);
    for (i, tab) in s.backend.tile_tabs.iter().enumerate() {
        let on = i == s.active_tile_tab;
        let mut tab_el = row()
            .key(format!("tile-tab-{i}"))
            .role("tab")
            .label(tab.name.as_str())
            .checked(on)
            .focusable(true)
            .h(30.0)
            .pl(12.0)
            .pr(4.0)
            .gap(6.0)
            .center_y()
            .radius(8.0)
            .hover(t.row_hover)
            .no_window_drag()
            .on_press(move |s: &mut FridayUiState| s.select_tile_tab(i));
        // The active tab is a REGULAR glass lens; inactive tabs stay flat.
        if on {
            tab_el = tab_el.child(glass_layer(
                "tile-tab-active-glass",
                Glass::Regular,
                8.0,
                t,
                0.02,
            ));
        }
        tabs = tabs.child(
            tab_el
                .child(
                    text(tab.name.as_str())
                        .truncate()
                        .max_w(140.0)
                        .font(if on {
                            typo::row_title_bold()
                        } else {
                            typo::row_title()
                        })
                        .color(if on { t.text_primary } else { t.text_secondary }),
                )
                .child(
                    el().key(format!("tile-tab-close-{i}"))
                        .role("button")
                        .label(format!("{} を閉じる", tab.name))
                        .size(20.0, 20.0)
                        .radius(4.0)
                        .hover(t.row_hover)
                        .center()
                        .opacity(if on { 1.0 } else { 0.6 })
                        .on_press(move |s: &mut FridayUiState| s.close_tile_tab(i))
                        .child(glyph(glyphs::DISMISS, 10.0, t.text_secondary)),
                ),
        );
    }
    tabs = tabs.child(glyph_button(
        "tile-tab-add",
        glyphs::ADD,
        "タブを追加",
        false,
        t,
        |s: &mut FridayUiState| s.add_tile_tab(),
    ));

    let size = s.current_tile_tab().map(|tab| tab.size).unwrap_or_default();
    let mut sizes = row()
        .key("tile-size")
        .role("radiogroup")
        .label("タイルの大きさ")
        .gap(2.0)
        .padding(2.0)
        .radius(8.0)
        .child(glass_layer("tile-size-glass", Glass::Regular, 8.0, t, 0.0));
    for sz in [TileSize::Small, TileSize::Standard, TileSize::Large] {
        let on = sz == size;
        sizes = sizes.child(
            el().key(format!("tile-size-{sz:?}"))
                .role("radio")
                .label(sz.label())
                .checked(on)
                .focusable(true)
                .h(24.0)
                .min_w(36.0)
                .px(8.0)
                .radius(6.0)
                .fill(if on { t.selection } else { Color::TRANSPARENT })
                .hover(t.row_hover)
                .center()
                .no_window_drag()
                .on_press(move |s: &mut FridayUiState| s.set_tile_size(sz))
                .child(if on {
                    glass_layer("tile-size-active-glass", Glass::Clear, 6.0, t, 0.04)
                } else {
                    el()
                })
                .child(text(sz.label()).font(typo::row_subtitle()).color(if on {
                    t.text_primary
                } else {
                    t.text_secondary
                })),
        );
    }

    row()
        .w_full()
        .h(40.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .child(tabs)
        .child(spacer())
        .child(sizes)
}

fn grid(s: &FridayUiState, t: &FridayTheme) -> El {
    let Some(tab) = s.current_tile_tab() else {
        return col().grow(1.0).w_full().center().child(
            text("タブがありません")
                .font(typo::subtitle())
                .color(t.text_secondary),
        );
    };
    let (cw, ch) = tab.size.cell_dims();
    let gap = 10.0;
    let mut g = col()
        .key("tile-grid")
        .role("grid")
        .label(tab.name.as_str())
        .gap(gap);
    for r in 0..tab.rows {
        let mut line = row().gap(gap);
        for c in 0..tab.columns {
            let idx = r * tab.columns + c;
            let slot = tab.slots.get(idx).cloned().flatten();
            let selected = idx == s.selected_tile_slot;
            let hovered = s.tile_hovered_slot == Some(idx);
            let mut cell = col()
                .key(format!("tile-{idx}"))
                .role("gridcell")
                .checked(selected)
                .focusable(true)
                .size(cw, ch)
                .radius(dim::RADIUS_CARD)
                .gap(6.0)
                .center()
                .hover(t.row_hover)
                .border(
                    if selected { 2.0 } else { 0.0 },
                    if selected {
                        t.neutral_accent
                    } else {
                        Color::TRANSPARENT
                    },
                )
                .on_press(move |s: &mut FridayUiState| s.activate_tile(idx))
                .on_hover_change(move |s: &mut FridayUiState, on: bool, _tx: &mut Tx| {
                    if on {
                        s.tile_hovered_slot = Some(idx);
                    } else if s.tile_hovered_slot == Some(idx) {
                        s.tile_hovered_slot = None;
                    }
                });
            cell = match slot {
                Some(slot) => {
                    let icon = (cw * 0.42).round();
                    cell.label(slot.name.as_str())
                        .child(render_icon_sized(&slot.icon, icon, t))
                        .child(
                            text(slot.name.as_str())
                                .max_w(cw - 8.0)
                                .truncate()
                                .font(typo::tile_name())
                                .color(t.text_primary),
                        )
                }
                None => {
                    let show_add = selected || hovered;
                    let c = cell
                        .label("空きマス")
                        .fill(t.card_fill)
                        .opacity(if show_add { 1.0 } else { 0.3 });
                    if show_add {
                        c.child(
                            text("+ 追加")
                                .font(typo::tile_name())
                                .color(t.text_secondary),
                        )
                    } else {
                        c
                    }
                }
            };
            line = line.child(cell);
        }
        g = g.child(line);
    }
    col()
        .key("tile-grid-wrap")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(16.0)
        .center()
        .scroll(ScrollSpec::default())
        .child(g)
}

fn search_bar(s: &FridayUiState, t: &FridayTheme) -> El {
    row()
        .key("tile-search-bar")
        .role("search")
        .w_full()
        .h(44.0)
        .px(16.0)
        .gap(10.0)
        .center_y()
        .child(glyph(glyphs::SEARCH, 16.0, t.text_tertiary))
        .child(
            text_input(&s.tile_search, typo::row_title())
                .key("tile-search-input")
                .label("タイルを検索")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(t.text_primary)
                .placeholder("すべてのタブのタイルを検索", t.text_tertiary)
                .on_edit(|s: &mut FridayUiState| &mut s.tile_search)
                .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                    s.handle_key(ev, tx)
                }),
        )
}

fn search_results(s: &FridayUiState, t: &FridayTheme) -> El {
    let q = s.tile_search.text.trim().to_lowercase();
    let mut list = col()
        .key("tile-search-results")
        .role("listbox")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(8.0)
        .pb(8.0)
        .gap(1.0)
        .scroll(ScrollSpec::default());
    let mut n = 0;
    for (ti, tab) in s.backend.tile_tabs.iter().enumerate() {
        for (si, slot) in tab.slots.iter().enumerate() {
            let Some(slot) = slot else { continue };
            if !q.is_empty()
                && !slot.name.to_lowercase().contains(&q)
                && !slot.path.to_lowercase().contains(&q)
            {
                continue;
            }
            list = list.child(
                row()
                    .key(format!("tile-result-{n}"))
                    .role("option")
                    .label(slot.name.as_str())
                    .w_full()
                    .h(dim::ROW_HEIGHT)
                    .px(10.0)
                    .gap(10.0)
                    .center_y()
                    .radius(dim::RADIUS_ROW)
                    .hover(t.row_hover)
                    .on_press(move |s: &mut FridayUiState| {
                        s.select_tile_tab(ti);
                        s.tile_search_open = false;
                        s.activate_tile(si);
                    })
                    .child(render_icon_sized(&slot.icon, 20.0, t))
                    .child(
                        text(slot.name.as_str())
                            .truncate()
                            .font(typo::row_title())
                            .color(t.text_primary),
                    )
                    .child(
                        text(slot.path.as_str())
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                            .font(typo::row_subtitle())
                            .color(t.text_tertiary),
                    )
                    .child(
                        text(tab.name.as_str())
                            .font(typo::row_trailing())
                            .color(t.text_secondary),
                    ),
            );
            n += 1;
        }
    }
    if n == 0 {
        list = list.child(
            text("一致するタイルはありません")
                .key("tile-search-empty")
                .w_full()
                .py(16.0)
                .font(typo::subtitle())
                .color(t.text_secondary),
        );
    }
    list
}
