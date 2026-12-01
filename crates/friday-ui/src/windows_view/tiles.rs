//! Tile Launcher (720×560): `:( Friday` lockup that swaps to the hovered tile name, pin button
//! (#D4645C when pinned), browser-style tabs with ✕ / +, 小・標準・大 glass size selector, a grid
//! of tactile rounded tile cards (neutral 1.5px focus ring, recessed empty slots that reveal
//! 「+ 追加」 on hover/selection), a palette-style status footer, and Ctrl+F search.

use friday_core::models::{FridayWindowKind, IconHint, ItemKind, TileSize, TileSlot};
use rune::{
    Color, Cx, El, KeyEvent, ScrollSpec, TextStyle, Tx, col, el, row, spacer, text, text_input,
};

use super::surface_window;
use crate::glass::{Glass, glass_layer};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::palette::rows::{os_icon, render_icon_sized};
use crate::state::FridayUiState;
use crate::tokens::{self, FridayTheme, dim, fixed, typo};
use crate::widgets::{badge, glyph, glyph_button, hairline};

/// The tile window lays the core `TileSize::cell_dims` out at 1.2× so the grid fills the 720×560
/// window with a calm rhythm instead of floating in an empty void.
const CELL_SCALE: f32 = 1.2;
const GRID_GAP: f32 = 12.0;
const TILE_RADIUS: f32 = 14.0;
const FOOTER_HEIGHT: f32 = 36.0;

pub fn tiles_view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let mut content = col()
        .key("tiles-content")
        .w_full()
        .h_full()
        .child(titlebar(s, t))
        .child(tab_strip(s, t))
        .child(hairline(t));
    if s.tile_search_open {
        content = content
            .child(search_bar(s, t))
            .child(hairline(t))
            .child(search_results(s, t));
    } else {
        content = content.child(grid(s, t));
    }
    content = content.child(hairline(t)).child(footer(s, t));
    let mut root = surface_window("tiles-root", "タイルランチャー", s, t, content);
    if let Some(h) = &s.hud {
        root = root.child(crate::palette::overlays::hud_toast(h, false, t));
    }
    root
}

/// The slot the footer and header describe: the hovered one, else the keyboard selection.
fn focus_slot(s: &FridayUiState) -> (usize, Option<TileSlot>) {
    let idx = s.tile_hovered_slot.unwrap_or(s.selected_tile_slot);
    let slot = s
        .current_tile_tab()
        .and_then(|tab| tab.slots.get(idx).cloned().flatten());
    (idx, slot)
}

fn titlebar(s: &FridayUiState, t: &FridayTheme) -> El {
    let hovered = s.tile_hovered_slot.and_then(|i| {
        s.current_tile_tab()
            .and_then(|tab| tab.slots.get(i).cloned().flatten())
    });
    let lockup = match hovered {
        Some(slot) => row()
            .key("tiles-lockup")
            .gap(8.0)
            .center_y()
            .min_w(0.0)
            .child(
                text(slot.name)
                    .truncate()
                    .max_w(360.0)
                    .font(TextStyle::new(15.0, 600.0).lh(20.0))
                    .color(t.text_primary),
            )
            .child(
                text(
                    s.current_tile_tab()
                        .map(|tab| tab.name.clone())
                        .unwrap_or_default(),
                )
                .truncate()
                .max_w(160.0)
                .font(typo::subtitle())
                .color(t.text_tertiary),
            ),
        None => row()
            .key("tiles-lockup")
            .gap(7.0)
            .items_end()
            .child(
                text(":(")
                    .font(TextStyle::new(17.0, 700.0).lh(22.0))
                    .color(t.text_primary),
            )
            .child(text("Friday").font(typo::brand(18.0)).color(t.text_primary)),
    };
    row()
        .key("tiles-titlebar")
        .w_full()
        .h(48.0)
        .pl(16.0)
        .pr(10.0)
        .gap(2.0)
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
                .fill(if s.tile_pinned {
                    fixed::PIN_RED.alpha(0.14)
                } else {
                    Color::TRANSPARENT
                })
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
        .gap(4.0)
        .center_y()
        .min_w(0.0);
    for (i, tab) in s.backend.tile_tabs().iter().enumerate() {
        let on = i == s.active_tile_tab;
        let mut tab_el = row()
            .key(format!("tile-tab-{i}"))
            .role("tab")
            .label(tab.name.as_str())
            .checked(on)
            .focusable(true)
            .h(30.0)
            .pl(12.0)
            .pr(5.0)
            .gap(6.0)
            .center_y()
            .radius(8.0)
            .continuous_corners()
            .no_window_drag()
            .on_press(move |s: &mut FridayUiState| s.select_tile_tab(i));
        // The active tab is a REGULAR glass lens; inactive tabs stay quiet with a gentle hover.
        tab_el = if on {
            tab_el.child(glass_layer(
                "tile-tab-active-glass",
                Glass::Regular,
                8.0,
                t,
                0.02,
            ))
        } else {
            tab_el.hover(t.row_hover)
        };
        tabs = tabs.child(
            tab_el
                .child(
                    text(tab.name.as_str())
                        .truncate()
                        .max_w(140.0)
                        .font(if on {
                            typo::row_title_bold().lh(18.0)
                        } else {
                            typo::row_title()
                        })
                        .color(if on { t.text_primary } else { t.text_secondary }),
                )
                .child(
                    el().key(format!("tile-tab-close-{i}"))
                        .role("button")
                        .label(format!("{} を閉じる", tab.name))
                        .size(18.0, 18.0)
                        .radius(5.0)
                        .hover(t.row_hover)
                        .center()
                        .opacity(if on { 0.9 } else { 0.5 })
                        .on_press(move |s: &mut FridayUiState| s.close_tile_tab(i))
                        .child(glyph(glyphs::DISMISS, 12.0, t.text_secondary)),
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

    // One recessed REGULAR glass capsule; only the active segment carries a CLEAR lens.
    let size = s.current_tile_tab().map(|tab| tab.size).unwrap_or_default();
    let mut sizes = row()
        .key("tile-size")
        .role("radiogroup")
        .label("タイルの大きさ")
        .gap(2.0)
        .padding(3.0)
        .radius(9.0)
        .continuous_corners()
        .child(glass_layer("tile-size-glass", Glass::Regular, 9.0, t, 0.0));
    for sz in [TileSize::Small, TileSize::Standard, TileSize::Large] {
        let on = sz == size;
        let mut seg = el()
            .key(format!("tile-size-{sz:?}"))
            .role("radio")
            .label(sz.label())
            .checked(on)
            .focusable(true)
            .h(24.0)
            .min_w(38.0)
            .px(10.0)
            .radius(6.0)
            .continuous_corners()
            .center()
            .no_window_drag()
            .press_scale(0.97)
            .on_press(move |s: &mut FridayUiState| s.set_tile_size(sz));
        seg = if on {
            seg.child(glass_layer(
                "tile-size-active-glass",
                Glass::Clear,
                6.0,
                t,
                0.10,
            ))
        } else {
            seg.hover(t.row_hover)
        };
        sizes = sizes.child(
            seg.child(
                text(sz.label())
                    .font(if on {
                        TextStyle::new(13.0, 600.0).lh(17.0)
                    } else {
                        typo::row_subtitle()
                    })
                    .color(if on { t.text_primary } else { t.text_secondary }),
            ),
        );
    }

    row()
        .w_full()
        .h(42.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .child(tabs)
        .child(spacer())
        .child(sizes)
}

/// Item kind for a tile's real OS icon, inferred in memory (no disk I/O). Web URLs resolve to
/// no OS icon in the backend and keep their glyph.
pub(crate) fn tile_icon_kind(slot: &TileSlot) -> ItemKind {
    if slot.folder == Some(true) || matches!(slot.icon, IconHint::Folder) {
        return ItemKind::Folder;
    }
    let path = slot.path.trim().to_ascii_lowercase();
    if [".lnk", ".exe", ".appref-ms"]
        .iter()
        .any(|ext| path.ends_with(ext))
    {
        ItemKind::Application
    } else {
        ItemKind::File
    }
}

/// Tile icon presented on a consistent optical size: the real OS icon when extracted (shaped,
/// unclipped), else folders use the 24/32 symbol grid, coloured app/web tiles get a rounder
/// continuous container, file badges keep their paper shape.
fn tile_icon(s: &FridayUiState, slot: &TileSlot, size: TileSize, t: &FridayTheme) -> El {
    let (bx, folder_px) = match size {
        TileSize::Small => (28.0, 24.0),
        TileSize::Standard => (36.0, 32.0),
        TileSize::Large => (44.0, 32.0),
    };
    if let Some(pixels) = s.resolve_icon_pixels(tile_icon_kind(slot), &slot.path, bx) {
        return os_icon(&pixels, bx);
    }
    let icon = &slot.icon;
    match icon {
        IconHint::Folder => {
            el().size(bx, bx)
                .center()
                .child(glyph(glyphs::FOLDER, folder_px, fixed::FOLDER_YELLOW))
        }
        IconHint::FileExt(_) | IconHint::ImageThumb => render_icon_sized(icon, bx, t),
        _ => {
            let r = (bx * 0.24).round();
            el().size(bx, bx)
                .radius(r)
                .continuous_corners()
                .clip_rounded(r)
                .child(render_icon_sized(icon, bx, t))
        }
    }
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
    let (cw, ch) = ((cw * CELL_SCALE).round(), (ch * CELL_SCALE).round());
    let mut g = col()
        .key("tile-grid")
        .role("grid")
        .label(tab.name.as_str())
        .gap(GRID_GAP);
    let (empty_fill, empty_stroke) = (
        t.card_fill.alpha(t.card_fill.a * 0.45),
        t.card_stroke.alpha(t.card_stroke.a * 0.55),
    );
    for r in 0..tab.rows {
        let mut line = row().gap(GRID_GAP);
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
                .px(6.0)
                .radius(TILE_RADIUS)
                .continuous_corners()
                .gap(7.0)
                .center()
                .press_scale(0.96)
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
                    let base = if selected {
                        // Focused tile: elevated surface + crisp 1.5px neutral ring.
                        cell.fill(tokens::raised_fill(t).alpha(if t.dark { 0.12 } else { 1.0 }))
                            .border(1.5, t.neutral_accent)
                            .shadow(
                                2.0,
                                8.0,
                                Color::BLACK.alpha(if t.dark { 0.28 } else { 0.10 }),
                            )
                    } else {
                        // Light: near-white sheets (System Settings style); Dark: calm lift.
                        cell.fill(if t.dark {
                            t.card_fill
                        } else {
                            Color::WHITE.alpha(0.66)
                        })
                        .border(1.0, t.card_stroke)
                        .hover(t.row_hover)
                        .hover_border(t.outline)
                    };
                    base.label(slot.name.as_str())
                        .child(tile_icon(s, &slot, tab.size, t))
                        .child(
                            text(slot.name.as_str())
                                .max_w(cw - 14.0)
                                .truncate()
                                .font(typo::tile_name())
                                .color(t.text_primary),
                        )
                }
                None => {
                    let show_add = selected || hovered;
                    let c = cell
                        .label("空きマス")
                        .fill(empty_fill)
                        .border(
                            if selected { 1.5 } else { 1.0 },
                            if selected {
                                t.neutral_accent
                            } else {
                                empty_stroke
                            },
                        )
                        .hover(t.row_hover)
                        .hover_border(t.outline);
                    if show_add {
                        c.child(
                            row()
                                .gap(4.0)
                                .center_y()
                                .child(glyph(glyphs::ADD, 12.0, t.text_secondary))
                                .child(
                                    text("追加").font(typo::tile_name()).color(t.text_secondary),
                                ),
                        )
                    } else {
                        c.child(glyph(
                            glyphs::ADD,
                            16.0,
                            t.text_tertiary.alpha(t.text_tertiary.a * 0.55),
                        ))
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
        .padding(20.0)
        .center()
        .scroll(ScrollSpec::default())
        .child(g)
}

/// Bottom status footer (36px, Palette DNA): focused tile name + path on the left, keycap hints
/// on the right.
fn footer(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut info = row()
        .key("tiles-footer-info")
        .grow(1.0)
        .min_w(0.0)
        .gap(8.0)
        .center_y();
    if s.tile_search_open {
        info = info.child(
            text("すべてのタブから検索")
                .truncate()
                .font(typo::subtitle())
                .color(t.text_tertiary),
        );
    } else {
        match focus_slot(s) {
            (_, Some(slot)) => {
                info = info
                    .child(
                        text(slot.name)
                            .truncate()
                            .max_w(200.0)
                            .font(TextStyle::new(12.0, 600.0).lh(16.0))
                            .color(t.text_secondary),
                    )
                    .child(
                        text(slot.path)
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                            .font(typo::subtitle())
                            .color(t.text_tertiary),
                    );
            }
            (_, None) => {
                info = info.child(
                    text("空きスロット — クリックして追加")
                        .truncate()
                        .font(typo::subtitle())
                        .color(t.text_tertiary),
                );
            }
        }
    }
    let hint = |label: &str| {
        text(label)
            .font(TextStyle::new(12.0, 500.0).lh(16.0))
            .color(t.text_secondary)
    };
    let (open_label, open_keys): (&str, &[&str]) = if s.tile_search_open {
        ("閉じる", &["Esc"])
    } else {
        ("開く", &["↵"])
    };
    let mut open = row().gap(6.0).center_y().child(hint(open_label));
    for k in open_keys {
        open = open.child(keycap(k, KeycapKind::Standard, t));
    }
    row()
        .key("tiles-footer")
        .w_full()
        .h(FOOTER_HEIGHT)
        .pl(16.0)
        .pr(14.0)
        .gap(10.0)
        .center_y()
        .window_drag()
        .child(info)
        .child(open)
        .child(el().w(1.0).h(14.0).fill(t.outline))
        .child(
            row().gap(6.0).center_y().child(hint("検索")).child(
                row()
                    .gap(3.0)
                    .center_y()
                    .child(keycap("Ctrl", KeycapKind::Standard, t))
                    .child(keycap("F", KeycapKind::Standard, t)),
            ),
        )
}

fn search_bar(s: &FridayUiState, t: &FridayTheme) -> El {
    row()
        .key("tile-search-bar")
        .role("search")
        .w_full()
        .px(14.0)
        .py(10.0)
        .child(
            row()
                .key("tile-search-field")
                .w_full()
                .h(36.0)
                .pl(12.0)
                .pr(8.0)
                .gap(10.0)
                .center_y()
                .radius(10.0)
                .continuous_corners()
                .fill(tokens::recessed_fill(t))
                .border(1.0, t.card_stroke)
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
                .child(keycap("Esc", KeycapKind::Standard, t)),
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
        .py(6.0)
        .gap(1.0)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(18.0);
    let mut n = 0;
    for (ti, tab) in s.backend.tile_tabs().iter().enumerate() {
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
                    .h(dim::ROW_HEIGHT + 4.0)
                    .px(10.0)
                    .gap(12.0)
                    .center_y()
                    .radius(8.0)
                    .continuous_corners()
                    .hover(t.row_hover)
                    .on_press(move |s: &mut FridayUiState| {
                        s.select_tile_tab(ti);
                        s.tile_search_open = false;
                        s.activate_tile(si);
                    })
                    .child(tile_icon(s, slot, TileSize::Small, t))
                    .child(
                        col()
                            .grow(1.0)
                            .min_w(0.0)
                            .gap(1.0)
                            .child(
                                text(slot.name.as_str())
                                    .w_full()
                                    .truncate()
                                    .font(typo::row_title())
                                    .color(t.text_primary),
                            )
                            .child(
                                text(slot.path.as_str())
                                    .w_full()
                                    .truncate()
                                    .font(typo::preview_info())
                                    .color(t.text_tertiary),
                            ),
                    )
                    .child(badge(tab.name.as_str(), t)),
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
