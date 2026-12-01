//! Tile Launcher (DESIGN §10, ADR-0153…0177): a 46px titlebar (`:( Friday` lockup that swaps to
//! the hovered tile's name, the playful pin, a ⋯ overflow menu and close), browser-style tabs
//! (raised active tab with top-rounded corners, recessed inactive tabs with hairline separators,
//! overlaid ✕, `+` / `<` `>` paging), a borderless surface-contrast grid (registered tiles on the
//! control surface, 30 % empty slots that light up with `+`), in-window glass dialogs over a
//! scrim (add / edit, rename, move, grid size & density, destructive confirmations), a
//! bottom-anchored Ctrl+F search and a floating bottom status pill that never shifts the grid.

use friday_core::models::{FridayWindowKind, IconHint, ItemKind, TileSize, TileSlot};
use rune::{
    Color, Cx, El, KeyEvent, LineCap, ScrollSpec, Shape, TextStyle, Tx, canvas, col, el, row,
    spacer, text, text_input,
};

use super::surface_window;
use crate::glass::{Glass, glass_layer, glass_surface};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::palette::rows::{os_icon, render_icon_sized};
use crate::state::{FridayUiState, TILE_GRID_MAX, TileDialog, TileEditor, TileMenuItem};
use crate::tokens::{self, FridayTheme, dim, fixed, typo};
use crate::widgets::{
    badge, form_field, glyph, glyph_button, hairline, text_button, toggle_switch,
};

/// The tile window lays the core `TileSize::cell_dims` out at 1.2× so the grid fills the 720×560
/// window with a calm rhythm instead of floating in an empty void.
const CELL_SCALE: f32 = 1.2;
const GRID_GAP: f32 = 10.0;
const TILE_RADIUS: f32 = 10.0;
const TITLEBAR_HEIGHT: f32 = 46.0;
const TAB_STRIP_HEIGHT: f32 = 38.0;
const TAB_HEIGHT: f32 = 32.0;
/// Inactive tabs sit this much lower than the active one (`TileTabBackInset`).
const TAB_BACK_INSET: f32 = 4.0;
const TAB_WIDTH: f32 = 124.0;
const TAB_RADIUS: f32 = 8.0;
/// Tabs shown at once; more page with `<` / `>` (no scroll bar, DESIGN §10).
pub const TAB_PAGE: usize = 5;
const DIALOG_WIDTH: f32 = 380.0;
const DIALOG_RADIUS: f32 = 14.0;

pub fn tiles_view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let content = col()
        .key("tiles-content")
        .w_full()
        .h_full()
        .child(titlebar(s, t))
        .child(tab_strip(s, t))
        .child(hairline(t))
        .child(grid(s, t));
    let mut root = surface_window("tiles-root", "タイルランチャー", s, t, content);
    if s.tile_search_open {
        root = root.child(search_overlay(s, t));
    } else if let Some(pill) = status_pill(s, t) {
        root = root.child(pill);
    }
    if let Some((slot, at)) = s.tile_context {
        root = root.child(context_menu(s, slot, at, t));
    }
    if s.tile_menu_open {
        root = root.child(overflow_menu(s, t));
    }
    if let Some(ed) = &s.tile_editor {
        root = root.child(tile_editor_dialog(ed, t));
    } else if let Some((idx, edit)) = &s.tile_tab_rename {
        root = root.child(rename_dialog(*idx, edit, t));
    } else if let Some(dialog) = s.tile_dialog {
        root = root.child(match dialog {
            TileDialog::GridSize => grid_dialog(s, t),
            TileDialog::MoveTile { slot, tab, target } => move_dialog(s, slot, tab, target, t),
            TileDialog::ConfirmDeleteTile { slot } => confirm_delete_tile(s, slot, t),
            TileDialog::ConfirmCloseTab { tab } => confirm_close_tab(s, tab, t),
        });
    }
    root
}

// ── Titlebar ───────────────────────────────────────────────────────────────

fn titlebar(s: &FridayUiState, t: &FridayTheme) -> El {
    let hovered = s.tile_hovered_slot.and_then(|i| {
        s.current_tile_tab()
            .and_then(|tab| tab.slots.get(i).cloned().flatten())
    });
    // Left: the lockup, swapped for the hovered registered tile's name (ADR-0172).
    let lockup = match hovered {
        Some(slot) => row().key("tiles-lockup").min_w(0.0).child(
            text(slot.name)
                .truncate()
                .max_w(430.0)
                .font(TextStyle::new(15.0, 600.0).lh(20.0))
                .color(t.text_primary),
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
    let mut bar = row()
        .key("tiles-titlebar")
        .w_full()
        .h(TITLEBAR_HEIGHT)
        .pl(16.0)
        .pr(8.0)
        .gap(2.0)
        .center_y()
        .window_drag()
        .child(lockup)
        .child(spacer());
    // The pin only matters while 「マウスが窓から出たら隠す」 is on (ADR-0161).
    if s.backend.settings().tile_auto_hide {
        bar = bar.child(pin_button(s.tile_pinned, t));
    }
    bar.child(glyph_button(
        "tiles-menu",
        glyphs::OPTIONS,
        "メニュー",
        s.tile_menu_open,
        t,
        |s: &mut FridayUiState| s.toggle_tile_menu(),
    ))
    .child(glyph_button(
        "tiles-close",
        glyphs::DISMISS,
        "閉じる (Esc)",
        false,
        t,
        |s: &mut FridayUiState| {
            s.close_tile_overlays();
            s.open_window(FridayWindowKind::Palette);
        },
    ))
}

/// Upright push pin (pinned): a #D4645C head and collar over a 1px needle on the pixel grid.
fn upright_pin(needle: Color) -> El {
    const HEAD: &str = "M5 1.5 H11 Q11.8 1.5 11.8 2.3 Q11.8 3.1 11 3.1 H10.4 V6.6 L12.6 8.8 \
                        Q13.1 9.3 12.8 9.9 Q12.6 10.3 12.1 10.3 H3.9 Q3.4 10.3 3.2 9.9 \
                        Q2.9 9.3 3.4 8.8 L5.6 6.6 V3.1 H5 Q4.2 3.1 4.2 2.3 Q4.2 1.5 5 1.5 Z";
    let shape = Shape::new()
        .view_box(16.0, 16.0)
        .rect([7.5, 10.3, 1.0, 4.7], needle)
        .fill_svg(HEAD, fixed::PIN_RED)
        .stroke_svg(
            "M5.6 4.4 H10.4",
            0.8,
            LineCap::Round,
            Color::WHITE.alpha(0.35),
        );
    canvas(shape).size(16.0, 16.0)
}

/// Titlebar pin (`TilePinButton`): an angled monochrome pin while unpinned; pinned, it stands
/// upright with the red head on a faint warm tint. Static between presses (no idle frames).
fn pin_button(pinned: bool, t: &FridayTheme) -> El {
    el().key("tiles-pin")
        .role("switch")
        .label(if pinned {
            "固定中（クリックで固定を外す）"
        } else {
            "マウスが離れても隠さない"
        })
        .checked(pinned)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(dim::RADIUS_ROW)
        .fill(if pinned {
            fixed::PIN_RED.alpha(0.12)
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .press_scale(0.92)
        .center()
        .no_window_drag()
        .on_press(|s: &mut FridayUiState| s.toggle_tile_pin())
        .child(if pinned {
            upright_pin(t.text_primary)
        } else {
            glyph(glyphs::PIN, 16.0, t.text_secondary)
        })
}

// ── Tabs ───────────────────────────────────────────────────────────────────

fn tab_strip(s: &FridayUiState, t: &FridayTheme) -> El {
    let tabs = s.backend.tile_tabs();
    let n = tabs.len();
    let offset = s.tile_tab_offset.min(n.saturating_sub(TAB_PAGE));
    let end = (offset + TAB_PAGE).min(n);
    let active = s.active_tile_tab;
    let lit = |i: usize| i == active || s.tile_hovered_tab == Some(i);
    let mut strip = row()
        .key("tiles-tabs")
        .role("tablist")
        .w_full()
        .h(TAB_STRIP_HEIGHT)
        .px(10.0)
        .items_end()
        .window_drag();
    if offset > 0 {
        strip = strip.child(tab_nav_button(
            "tile-tab-prev",
            glyphs::BACK,
            "前のタブ",
            t,
            |s: &mut FridayUiState| s.page_tile_tabs(-1, TAB_PAGE),
        ));
    }
    for (i, tab) in tabs.iter().enumerate().take(end).skip(offset) {
        if i > offset {
            // Separators only between two resting tabs (hidden beside the active / hovered tab).
            let show = !lit(i) && !lit(i - 1);
            strip = strip.child(el().w(1.0).h(14.0).mb(9.0).fill(if show {
                t.separator
            } else {
                Color::TRANSPARENT
            }));
        }
        strip = strip.child(tab_el(s, i, &tab.name, t));
    }
    if end < n {
        strip = strip.child(tab_nav_button(
            "tile-tab-next",
            glyphs::FORWARD,
            "次のタブ",
            t,
            |s: &mut FridayUiState| s.page_tile_tabs(1, TAB_PAGE),
        ));
    } else {
        strip = strip.child(tab_nav_button(
            "tile-tab-add",
            glyphs::ADD,
            "新しいタブ (Ctrl+T)",
            t,
            |s: &mut FridayUiState| s.add_tile_tab(),
        ));
    }
    strip.child(spacer())
}

fn tab_nav_button(
    key: &str,
    g: &str,
    label: &str,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    el().key(key.to_owned())
        .role("button")
        .label(label)
        .size(28.0, 28.0)
        .mb(2.0)
        .ml(4.0)
        .radius(dim::RADIUS_ROW)
        .hover(t.row_hover)
        .press_scale(0.94)
        .center()
        .no_window_drag()
        .on_press(action)
        .child(glyph(g, 12.0, t.text_secondary))
}

/// One browser-style tab: the active one is raised (control surface, top corners rounded, full
/// height, primary text); the rest sit `TAB_BACK_INSET` lower with no face until hovered. The
/// name is always SemiBold and centred, and ✕ floats over the right edge only on the active or
/// hovered tab, so no tab ever changes width.
fn tab_el(s: &FridayUiState, i: usize, name: &str, t: &FridayTheme) -> El {
    let on = i == s.active_tile_tab;
    let hovered = s.tile_hovered_tab == Some(i);
    let h = if on {
        TAB_HEIGHT
    } else {
        TAB_HEIGHT - TAB_BACK_INSET
    };
    let face = t.control_surface;
    let mut tab = row()
        .key(format!("tile-tab-{i}"))
        .role("tab")
        .label(name)
        .help(name)
        .checked(on)
        .focusable(true)
        .w(TAB_WIDTH)
        .h(h)
        .px(24.0)
        .corners([TAB_RADIUS, TAB_RADIUS, 0.0, 0.0])
        .center()
        .no_window_drag()
        .fill(if on { face } else { Color::TRANSPARENT })
        .hover_fill(if on { face } else { face.alpha(face.a * 0.55) })
        .on_press(move |s: &mut FridayUiState| s.select_tile_tab(i))
        .on_double_press(move |s: &mut FridayUiState| s.begin_tile_tab_rename(i))
        .on_middle_press(move |s: &mut FridayUiState, _tx: &mut Tx| s.request_close_tile_tab(i))
        .on_hover_change(move |s: &mut FridayUiState, inside: bool, _tx: &mut Tx| {
            if inside {
                s.tile_hovered_tab = Some(i);
            } else if s.tile_hovered_tab == Some(i) {
                s.tile_hovered_tab = None;
            }
        });
    if on {
        tab = tab.child(glass_layer(
            "tile-tab-active-glass",
            Glass::Regular,
            TAB_RADIUS,
            t,
            0.0,
        ));
    }
    tab = tab.child(
        text(name)
            .truncate()
            .max_w(TAB_WIDTH - 48.0)
            .font(TextStyle::new(12.5, 600.0).lh(17.0))
            .color(if on || hovered {
                t.text_primary
            } else {
                t.text_secondary
            }),
    );
    if on || hovered {
        tab = tab.child(
            el().key(format!("tile-tab-close-{i}"))
                .role("button")
                .label(format!("{name} を削除"))
                .pin(None, Some((h - 18.0) / 2.0), Some(5.0), None)
                .size(18.0, 18.0)
                .radius(5.0)
                .hover(t.row_hover)
                .center()
                .on_press(move |s: &mut FridayUiState| s.request_close_tile_tab(i))
                .child(glyph(glyphs::DISMISS, 10.0, t.text_secondary)),
        );
    }
    tab
}

// ── Grid ───────────────────────────────────────────────────────────────────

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

/// Tile icon on a consistent optical size (32px on standard and large tiles, 24px on small
/// ones): the real OS icon when extracted, else the folder symbol or the item's glyph badge.
fn tile_icon(s: &FridayUiState, slot: &TileSlot, size: TileSize, t: &FridayTheme) -> El {
    let bx = match size {
        TileSize::Small => 24.0,
        TileSize::Standard | TileSize::Large => 32.0,
    };
    if let Some(pixels) = s.resolve_icon_pixels(tile_icon_kind(slot), &slot.path, bx) {
        return os_icon(&pixels, bx);
    }
    let icon = &slot.icon;
    match icon {
        IconHint::Folder => {
            el().size(bx, bx)
                .center()
                .child(glyph(glyphs::FOLDER, bx, fixed::FOLDER_YELLOW))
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

/// Small glyph button of the selected tile's quick-action bar.
fn quick_action(
    key: &str,
    g: &str,
    label: &str,
    color: Color,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    el().key(key.to_owned())
        .role("button")
        .label(label)
        .help(label)
        .size(20.0, 20.0)
        .radius(5.0)
        .hover(t.row_hover)
        .center()
        .on_press(action)
        .child(glyph(g, 12.0, color))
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
    let face = t.control_surface;
    let empty_fill = face.alpha(face.a * 0.30);
    let empty_hover = face.alpha(face.a * 0.65);
    let moving_any = s.tile_move_from.is_some();
    let mut g = col()
        .key("tile-grid")
        .role("grid")
        .label(tab.name.as_str())
        .gap(GRID_GAP);
    for r in 0..tab.rows {
        let mut line = row().gap(GRID_GAP);
        for c in 0..tab.columns {
            let idx = r * tab.columns + c;
            let slot = tab.slots.get(idx).cloned().flatten();
            let selected = idx == s.selected_tile_slot;
            let moving = s.tile_move_from == Some(idx);
            let ring = if selected || moving {
                t.neutral_accent
            } else {
                Color::TRANSPARENT
            };
            let mut cell = col()
                .key(format!("tile-{idx}"))
                .role("gridcell")
                .checked(selected)
                .focusable(true)
                .size(cw, ch)
                .radius(TILE_RADIUS)
                .continuous_corners()
                .border(if moving { 2.0 } else { 1.5 }, ring)
                .press_scale(0.96)
                .hover_group()
                .on_press(move |s: &mut FridayUiState| s.activate_tile(idx))
                .on_secondary_press(move |s: &mut FridayUiState, p, _tx: &mut Tx| {
                    s.open_tile_context(idx, [p.x, p.y]);
                })
                .on_hover_change(move |s: &mut FridayUiState, on: bool, _tx: &mut Tx| {
                    if on {
                        s.tile_hovered_slot = Some(idx);
                    } else if s.tile_hovered_slot == Some(idx) {
                        s.tile_hovered_slot = None;
                    }
                });
            cell = match slot {
                Some(slot) => {
                    // Borderless registered tile: the control surface alone sets it apart.
                    cell = cell
                        .label(slot.name.as_str())
                        .help(format!("{}\n{}", slot.name, slot.path))
                        .fill(face)
                        .hover(t.row_hover)
                        .press(t.row_hover)
                        .child(
                            col()
                                .w_full()
                                .grow(1.0)
                                .min_h(0.0)
                                .center()
                                .child(tile_icon(s, &slot, tab.size, t)),
                        )
                        .child(
                            text(slot.name.as_str())
                                .max_w(cw - 4.0)
                                .truncate()
                                .px(2.0)
                                .pb(6.0)
                                .font(typo::tile_name())
                                .color(t.text_primary),
                        );
                    if moving {
                        cell = cell.opacity(0.55);
                    }
                    if selected && !moving_any {
                        cell = cell.child(
                            row()
                                .key("tile-quick-actions")
                                .pin(None, Some(4.0), Some(4.0), None)
                                .gap(1.0)
                                .padding(1.0)
                                .radius(6.0)
                                .fill(tokens::raised_fill(t))
                                .border(1.0, tokens::raised_stroke(t))
                                .group_opacity(0.0, 1.0)
                                .child(quick_action(
                                    "tile-edit",
                                    glyphs::EDIT,
                                    "編集 (F2)",
                                    t.text_secondary,
                                    t,
                                    move |s: &mut FridayUiState| s.open_tile_editor(idx),
                                ))
                                .child(quick_action(
                                    "tile-move",
                                    glyphs::ARROW_RIGHT,
                                    "移動 (Ctrl+矢印)",
                                    t.text_secondary,
                                    t,
                                    move |s: &mut FridayUiState| s.start_tile_move(idx),
                                ))
                                .child(quick_action(
                                    "tile-delete",
                                    glyphs::TRASH,
                                    "登録を解除 (Delete)",
                                    fixed::DESTRUCTIVE,
                                    t,
                                    move |s: &mut FridayUiState| s.request_delete_tile(idx),
                                )),
                        );
                    }
                    cell
                }
                // Calm empty slot: 30 % of the surface; hover / selection brighten it with `+`.
                None => cell
                    .label("空きマス")
                    .help("クリックして登録")
                    .fill(if selected { empty_hover } else { empty_fill })
                    .hover_fill(empty_hover)
                    .center()
                    .child(
                        glyph(glyphs::ADD, 16.0, t.text_secondary)
                            .group_opacity(if selected { 0.9 } else { 0.0 }, 0.9),
                    ),
            };
            line = line.child(cell);
        }
        g = g.child(line);
    }
    let mut wrap = col()
        .key("tile-grid-wrap")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .padding(20.0)
        .gap(16.0)
        .center()
        .scroll(ScrollSpec::default())
        .child(g);
    if tab.slots.iter().all(Option::is_none) {
        wrap = wrap.child(
            text("「+」や空きマスをクリックしてアプリ・フォルダ・URLを登録")
                .key("tile-empty-prompt")
                .font(typo::subtitle())
                .color(t.text_tertiary),
        );
    }
    wrap
}

// ── Floating status / search ───────────────────────────────────────────────

/// Bottom-centred pill for errors and the move hint. It floats over the grid (never resizing
/// it) and a press dismisses an error; successful actions show no text (the grid is the result).
fn status_pill(s: &FridayUiState, t: &FridayTheme) -> Option<El> {
    let pill = |key: &str| {
        row()
            .key(key.to_owned())
            .role("status")
            .h(32.0)
            .px(12.0)
            .gap(8.0)
            .center_y()
            .radius(dim::RADIUS_HUD)
            .continuous_corners()
            .fill(t.surface_solid)
            .border(1.0, t.card_stroke)
            .shadow(
                4.0,
                14.0,
                Color::BLACK.alpha(if t.dark { 0.35 } else { 0.14 }),
            )
            .no_window_drag()
    };
    let body = if s.tile_move_from.is_some() {
        pill("tiles-move-hint")
            .label("移動先のマスを選んでください")
            .child(glyph(glyphs::ARROW_RIGHT, 14.0, t.text_secondary))
            .child(
                text("移動先のマスを選んでください")
                    .font(typo::subtitle())
                    .color(t.text_primary),
            )
            .child(keycap("Esc", KeycapKind::Standard, t))
            .child(
                text("で取り消し")
                    .font(typo::subtitle())
                    .color(t.text_tertiary),
            )
    } else {
        let hud = s.hud.as_ref().filter(|h| h.is_error)?;
        pill("tiles-status")
            .label(hud.message.as_str())
            .max_w(560.0)
            .on_press(|s: &mut FridayUiState| s.hud = None)
            .child(glyph(glyphs::DANGER, 14.0, fixed::DESTRUCTIVE))
            .child(
                text(hud.message.as_str())
                    .truncate()
                    .font(typo::subtitle())
                    .color(t.text_primary),
            )
    };
    Some(
        row()
            .key("tiles-status-layer")
            .pin(Some(0.0), None, Some(0.0), Some(16.0))
            .justify_center()
            .child(body),
    )
}

/// Registered tiles across every tab matching the Ctrl+F query (name or path), as
/// `(tab, slot)` in tab then reading order. An empty query lists every tile.
pub(crate) fn tile_search_hits(s: &FridayUiState) -> Vec<(usize, usize)> {
    let q = s.tile_search.text.trim().to_lowercase();
    let mut out = Vec::new();
    for (ti, tab) in s.backend.tile_tabs().iter().enumerate() {
        for (si, slot) in tab.slots.iter().enumerate() {
            let Some(slot) = slot else { continue };
            if q.is_empty()
                || slot.name.to_lowercase().contains(&q)
                || slot.path.to_lowercase().contains(&q)
            {
                out.push((ti, si));
            }
        }
    }
    out
}

/// Ctrl+F: a glass panel anchored to the window's bottom edge. The field is the last row and the
/// matches across all tabs grow upward above it; the grid behind dims and a press there closes.
fn search_overlay(s: &FridayUiState, t: &FridayTheme) -> El {
    let hits = tile_search_hits(s);
    let tabs = s.backend.tile_tabs();
    let mut list = col()
        .key("tile-search-results")
        .role("listbox")
        .w_full()
        .max_h(300.0)
        .px(6.0)
        .pt(6.0)
        .gap(1.0)
        .scroll(ScrollSpec::default())
        .scroll_edge_fade(14.0);
    for (n, (ti, si)) in hits.iter().copied().enumerate() {
        let (Some(tab), Some(Some(slot))) =
            (tabs.get(ti), tabs.get(ti).and_then(|t| t.slots.get(si)))
        else {
            continue;
        };
        list = list.child(
            row()
                .key(format!("tile-result-{n}"))
                .role("option")
                .label(slot.name.as_str())
                .w_full()
                .h(dim::ROW_HEIGHT + 2.0)
                .px(10.0)
                .gap(12.0)
                .center_y()
                .radius(8.0)
                .continuous_corners()
                .fill(if n == 0 {
                    t.selection
                } else {
                    Color::TRANSPARENT
                })
                .hover(t.row_hover)
                .on_press(move |s: &mut FridayUiState| {
                    s.select_tile_tab(ti);
                    s.tile_search_open = false;
                    s.tile_search.clear();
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
    }
    if hits.is_empty() {
        list = list.child(
            text("一致するタイルはありません")
                .key("tile-search-empty")
                .w_full()
                .py(14.0)
                .px(10.0)
                .font(typo::subtitle())
                .color(t.text_secondary),
        );
    }
    let field = row()
        .key("tile-search-field")
        .w_full()
        .h(40.0)
        .px(12.0)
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
        .child(keycap("Esc", KeycapKind::Standard, t));
    el().key("tile-search-scrim")
        .pin(Some(0.0), Some(TITLEBAR_HEIGHT), Some(0.0), Some(0.0))
        .fill(t.dialog_dimming.alpha(t.dialog_dimming.a * 0.5))
        .on_background_press(|s: &mut FridayUiState| {
            s.tile_search_open = false;
            s.tile_search.clear();
        })
        .child(
            col()
                .key("tile-search-anchor")
                .pin(Some(14.0), None, Some(14.0), Some(14.0))
                .child(glass_surface(
                    col()
                        .key("tile-search-bar")
                        .role("search")
                        .w_full()
                        .no_window_drag()
                        .on_background_press(|_: &mut FridayUiState| {}),
                    "tile-search-glass",
                    Glass::Thick,
                    DIALOG_RADIUS,
                    t,
                    0.0,
                    col().w_full().child(list).child(hairline(t)).child(field),
                )),
        )
}

// ── Menus ──────────────────────────────────────────────────────────────────

fn menu_item(
    key: String,
    label: &str,
    destructive: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    row()
        .key(key)
        .role("menuitem")
        .label(label)
        .w_full()
        .h(32.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(dim::RADIUS_POPOVER_ROW)
        .continuous_corners()
        .hover(t.row_hover)
        .on_press(action)
        .child(
            text(label)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(typo::row_subtitle())
                .color(if destructive {
                    fixed::DESTRUCTIVE
                } else {
                    t.text_primary
                }),
        )
}

fn menu_separator(t: &FridayTheme) -> El {
    el().w_full().h(1.0).my(4.0).fill(t.separator)
}

fn menu_card(key: &str, label: &str, t: &FridayTheme, items: El) -> El {
    glass_surface(
        col()
            .key(key.to_owned())
            .role("menu")
            .label(label)
            .w(232.0)
            .no_window_drag()
            // A press outside or Esc closes the menu; the window behind stays inert meanwhile.
            .modal(true, |s: &mut FridayUiState| {
                s.tile_menu_open = false;
                s.tile_context = None;
            }),
        format!("{key}-glass"),
        Glass::Thick,
        dim::RADIUS_POPOVER,
        t,
        0.0,
        items.w_full().padding(dim::POPOVER_INSET),
    )
}

/// ⋯ overflow menu under the titlebar's right edge.
fn overflow_menu(s: &FridayUiState, t: &FridayTheme) -> El {
    let mut items = col();
    let can_close = s.backend.tile_tabs().len() > 1;
    for item in TileMenuItem::ALL {
        if matches!(item, TileMenuItem::NewTab | TileMenuItem::Settings) {
            items = items.child(menu_separator(t));
        }
        if item == TileMenuItem::CloseTab && !can_close {
            continue;
        }
        let mut entry = menu_item(
            format!("tile-menu-{}", item.id()),
            item.label(),
            item == TileMenuItem::CloseTab,
            t,
            move |s: &mut FridayUiState| s.run_tile_menu(item),
        );
        let keys: &[&str] = match item {
            TileMenuItem::NewTab => &["Ctrl", "T"],
            TileMenuItem::Settings => &["Ctrl", ","],
            _ => &[],
        };
        for k in keys {
            entry = entry.child(keycap(k, KeycapKind::Standard, t));
        }
        items = items.child(entry);
    }
    el().key("tiles-menu-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(
            col()
                .pin(None, Some(TITLEBAR_HEIGHT - 4.0), Some(10.0), None)
                .child(menu_card(
                    "tiles-menu-popover",
                    "タイルランチャーのメニュー",
                    t,
                    items,
                )),
        )
}

/// Right-click menu on a tile: 変更 → 別のマスへ移動 → 別のタブへ移動, a separator, then
/// 登録を解除 (destructive last). An empty slot offers 登録… only.
fn context_menu(s: &FridayUiState, slot: usize, at: [f32; 2], t: &FridayTheme) -> El {
    let occupied = s
        .current_tile_tab()
        .and_then(|tab| tab.slots.get(slot))
        .is_some_and(Option::is_some);
    let mut items = col();
    if occupied {
        items = items
            .child(menu_item(
                "tile-ctx-edit".to_owned(),
                "変更…",
                false,
                t,
                move |s: &mut FridayUiState| s.open_tile_editor(slot),
            ))
            .child(menu_item(
                "tile-ctx-move".to_owned(),
                "別のマスへ移動…",
                false,
                t,
                move |s: &mut FridayUiState| s.open_tile_move_dialog(slot, false),
            ));
        if s.backend.tile_tabs().len() > 1 {
            items = items.child(menu_item(
                "tile-ctx-move-tab".to_owned(),
                "別のタブへ移動…",
                false,
                t,
                move |s: &mut FridayUiState| s.open_tile_move_dialog(slot, true),
            ));
        }
        items = items.child(menu_separator(t)).child(menu_item(
            "tile-ctx-delete".to_owned(),
            "登録を解除",
            true,
            t,
            move |s: &mut FridayUiState| s.request_delete_tile(slot),
        ));
    } else {
        items = items.child(menu_item(
            "tile-ctx-add".to_owned(),
            "登録…",
            false,
            t,
            move |s: &mut FridayUiState| s.open_tile_editor(slot),
        ));
    }
    // Keep the menu inside the window.
    let x = at[0].clamp(8.0, dim::TILE_WINDOW_WIDTH - 240.0);
    let y = at[1].clamp(8.0, dim::TILE_WINDOW_HEIGHT - 190.0);
    el().key("tile-context-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(col().pin(Some(x), Some(y), None, None).child(menu_card(
            "tile-context",
            "タイルのメニュー",
            t,
            items,
        )))
}

// ── Dialogs ────────────────────────────────────────────────────────────────

/// In-window dialog (ADR-0175): a dark scrim over the whole window and a centred THICK glass
/// card with the title (14 SemiBold), the body and the action row. Presses on the scrim are
/// swallowed so nothing behind reacts.
fn dialog_layer(key: &str, title: &str, body: El, actions: El, t: &FridayTheme) -> El {
    el().key(format!("{key}-scrim"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(dim::RADIUS_WINDOW)
        .continuous_corners()
        .fill(t.dialog_dimming)
        .center()
        .on_background_press(|_: &mut FridayUiState| {})
        // Modal (ADR-0177): focus moves into the dialog (its field, else キャンセル), Tab
        // cycles inside it, the tiles and tabs behind are inert, Esc cancels, and focus goes
        // back where it was on close.
        .modal(false, |s: &mut FridayUiState| s.dismiss_tile_modal())
        .child(glass_surface(
            el().key(key.to_owned())
                .role("dialog")
                .label(title)
                .w(DIALOG_WIDTH)
                .no_window_drag(),
            format!("{key}-glass"),
            Glass::Thick,
            DIALOG_RADIUS,
            t,
            0.0,
            col()
                .w_full()
                .padding(18.0)
                .gap(14.0)
                .child(
                    text(title.to_owned())
                        .w_full()
                        .font(TextStyle::new(14.0, 600.0).lh(19.0))
                        .color(t.text_primary),
                )
                .child(body)
                .child(actions),
        ))
}

/// Dialog action button: `primary` uses the neutral accent, `destructive` the red fill.
fn dialog_button(
    key: &str,
    label: &str,
    style: ButtonStyle,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let (fill, fg, border) = match style {
        ButtonStyle::Plain => (
            tokens::raised_fill(t),
            t.text_primary,
            tokens::raised_stroke(t),
        ),
        ButtonStyle::Primary => (t.neutral_accent, t.on_neutral_accent, t.neutral_accent),
        ButtonStyle::Destructive => (fixed::DESTRUCTIVE, Color::WHITE, fixed::DESTRUCTIVE),
    };
    el().key(key.to_owned())
        .role("button")
        .label(label)
        .focusable(true)
        .h(30.0)
        .min_w(84.0)
        .px(14.0)
        .radius(dim::RADIUS_CONTROL)
        .continuous_corners()
        .fill(fill)
        .border(1.0, border)
        .hover(t.row_hover)
        .press_scale(0.97)
        .center()
        .on_press(action)
        .child(
            text(label.to_owned())
                .font(TextStyle::new(13.0, 600.0).lh(17.0))
                .color(fg),
        )
}

#[derive(Clone, Copy)]
enum ButtonStyle {
    Plain,
    Primary,
    Destructive,
}

/// Field caption above an input (`SettingsSubtitle`).
fn field_caption(label: &str, t: &FridayTheme) -> El {
    text(label.to_owned())
        .font(typo::subtitle())
        .color(t.text_secondary)
}

fn dialog_error(s: &FridayUiState) -> Option<El> {
    s.tile_dialog_error.as_ref().map(|msg| {
        text(msg.as_str())
            .key("tile-dialog-error")
            .w_full()
            .wrap()
            .font(typo::subtitle())
            .color(fixed::DESTRUCTIVE)
    })
}

/// Add / edit one slot: 名前, パスまたは URL, フォルダとして開く; 解除 when editing.
fn tile_editor_dialog(ed: &TileEditor, t: &FridayTheme) -> El {
    let body = col()
        .w_full()
        .gap(10.0)
        .child(
            col()
                .w_full()
                .gap(5.0)
                .child(field_caption("名前", t))
                .child(form_field(
                    "tile-editor-name",
                    "タイルの名前",
                    "省略するとパスの末尾",
                    &ed.name,
                    t,
                    |s: &mut FridayUiState| match &mut s.tile_editor {
                        Some(e) => &mut e.name,
                        None => &mut s.scratch_edit,
                    },
                    |s: &mut FridayUiState| {
                        s.save_tile_editor();
                    },
                )),
        )
        .child(
            col()
                .w_full()
                .gap(5.0)
                .child(field_caption("パスまたは URL", t))
                .child(form_field(
                    "tile-editor-path",
                    "パスまたは URL",
                    "C:\\Users\\…  /  https://…",
                    &ed.path,
                    t,
                    |s: &mut FridayUiState| match &mut s.tile_editor {
                        Some(e) => &mut e.path,
                        None => &mut s.scratch_edit,
                    },
                    |s: &mut FridayUiState| {
                        s.save_tile_editor();
                    },
                )),
        )
        .child(
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text("フォルダとして開く")
                        .font(typo::row_subtitle())
                        .color(t.text_primary),
                )
                .child(spacer())
                .child(toggle_switch(
                    "tile-editor-folder",
                    "フォルダとして開く",
                    ed.folder,
                    t,
                    |s: &mut FridayUiState| {
                        if let Some(e) = &mut s.tile_editor {
                            e.folder = !e.folder;
                        }
                    },
                )),
        );
    let mut actions = row().w_full().gap(8.0).center_y();
    if !ed.is_new {
        let slot = ed.slot;
        actions = actions.child(text_button(
            "tile-editor-delete",
            "登録を解除",
            t,
            move |s: &mut FridayUiState| {
                s.tile_editor = None;
                s.request_delete_tile(slot);
            },
        ));
    }
    actions = actions
        .child(spacer())
        .child(dialog_button(
            "tile-editor-cancel",
            "キャンセル",
            ButtonStyle::Plain,
            t,
            |s: &mut FridayUiState| s.tile_editor = None,
        ))
        .child(dialog_button(
            "tile-editor-save",
            if ed.is_new { "登録" } else { "保存" },
            ButtonStyle::Primary,
            t,
            |s: &mut FridayUiState| {
                s.save_tile_editor();
            },
        ));
    dialog_layer(
        "tile-editor",
        if ed.is_new {
            "タイルを登録"
        } else {
            "タイルを変更"
        },
        body,
        actions,
        t,
    )
}

fn rename_dialog(_idx: usize, edit: &rune::TextEdit, t: &FridayTheme) -> El {
    let body = col()
        .w_full()
        .gap(5.0)
        .child(field_caption("タブ名", t))
        .child(form_field(
            "tile-tab-rename-input",
            "タブ名",
            "タブ名",
            edit,
            t,
            |s: &mut FridayUiState| match &mut s.tile_tab_rename {
                Some((_, e)) => e,
                None => &mut s.scratch_edit,
            },
            |s: &mut FridayUiState| {
                s.commit_tile_tab_rename();
            },
        ));
    let actions = row()
        .w_full()
        .gap(8.0)
        .child(spacer())
        .child(dialog_button(
            "tile-tab-rename-cancel",
            "キャンセル",
            ButtonStyle::Plain,
            t,
            |s: &mut FridayUiState| s.tile_tab_rename = None,
        ))
        .child(dialog_button(
            "tile-tab-rename-save",
            "変更",
            ButtonStyle::Primary,
            t,
            |s: &mut FridayUiState| {
                s.commit_tile_tab_rename();
            },
        ));
    dialog_layer("tile-tab-rename", "タブ名を変更", body, actions, t)
}

/// `−  n  +` number stepper (`Ui/NumberStepper`) whose buttons run `dec` / `inc`.
fn number_stepper(
    key: &str,
    label: &str,
    value: usize,
    (lo, hi): (usize, usize),
    t: &FridayTheme,
    dec: impl Fn(&mut FridayUiState) + 'static,
    inc: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let btn = |suffix: &str, g: &str, enabled: bool, action: Box<dyn Fn(&mut FridayUiState)>| {
        el().key(format!("{key}-{suffix}"))
            .role("button")
            .label(format!(
                "{label}を{}",
                if suffix == "dec" {
                    "減らす"
                } else {
                    "増やす"
                }
            ))
            .size(28.0, 28.0)
            .radius(dim::RADIUS_ROW)
            .fill(tokens::raised_fill(t))
            .border(1.0, tokens::raised_stroke(t))
            .hover(t.row_hover)
            .press_scale(0.94)
            .opacity(if enabled { 1.0 } else { 0.4 })
            .center()
            .on_press(move |s: &mut FridayUiState| action(s))
            .child(
                text(g.to_owned())
                    .font(TextStyle::new(14.0, 500.0).lh(16.0))
                    .color(t.text_primary),
            )
    };
    row()
        .key(key.to_owned())
        .role("spinbutton")
        .label(format!("{label}: {value}"))
        .w_full()
        .gap(8.0)
        .center_y()
        .child(
            text(label.to_owned())
                .font(typo::row_subtitle())
                .color(t.text_primary),
        )
        .child(spacer())
        .child(btn("dec", "−", value > lo, Box::new(dec)))
        .child(
            row().w(34.0).justify_center().child(
                text(value.to_string())
                    .key(format!("{key}-value"))
                    .font(TextStyle::new(14.0, 600.0).lh(18.0))
                    .color(t.text_primary),
            ),
        )
        .child(btn("inc", "+", value < hi, Box::new(inc)))
}

/// マスの数と大きさ: columns / rows (1…20) and the 小・標準・大 density, all applied live; a
/// shrink that would drop a registered tile is refused with a red note.
fn grid_dialog(s: &FridayUiState, t: &FridayTheme) -> El {
    let Some(tab) = s.current_tile_tab() else {
        return el();
    };
    let size = tab.size;
    let mut sizes = row()
        .key("tile-size")
        .role("radiogroup")
        .label("マスの大きさ")
        .w_full()
        .gap(2.0)
        .padding(3.0)
        .radius(9.0)
        .continuous_corners()
        .child(glass_layer("tile-size-glass", Glass::Regular, 9.0, t, 0.0));
    for sz in [TileSize::Small, TileSize::Standard, TileSize::Large] {
        let on = sz == size;
        let (w, h) = sz.cell_dims();
        let mut seg = col()
            .key(format!("tile-size-{sz:?}"))
            .role("radio")
            .label(sz.label())
            .checked(on)
            .focusable(true)
            .grow(1.0)
            .h(38.0)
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
            )
            .child(
                text(format!("{w:.0}×{h:.0}"))
                    .font(typo::preview_info())
                    .color(t.text_tertiary),
            ),
        );
    }
    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(number_stepper(
            "tile-grid-cols",
            "列",
            tab.columns,
            (1, TILE_GRID_MAX),
            t,
            |s: &mut FridayUiState| {
                s.step_tile_grid(-1, 0);
            },
            |s: &mut FridayUiState| {
                s.step_tile_grid(1, 0);
            },
        ))
        .child(number_stepper(
            "tile-grid-rows",
            "行",
            tab.rows,
            (1, TILE_GRID_MAX),
            t,
            |s: &mut FridayUiState| {
                s.step_tile_grid(0, -1);
            },
            |s: &mut FridayUiState| {
                s.step_tile_grid(0, 1);
            },
        ))
        .child(
            col()
                .w_full()
                .gap(6.0)
                .child(field_caption("マスの大きさ", t))
                .child(sizes),
        );
    if let Some(err) = dialog_error(s) {
        body = body.child(err);
    }
    let actions = row().w_full().child(spacer()).child(dialog_button(
        "tile-grid-done",
        "完了",
        ButtonStyle::Primary,
        t,
        |s: &mut FridayUiState| s.cancel_tile_dialog(),
    ));
    dialog_layer("tile-grid-dialog", "マスの数と大きさ", body, actions, t)
}

/// 別のマス・タブへ移動: destination tab (`<` name `>`), a mini map of its grid (occupied cells
/// filled, the destination ringed; press a cell to pick it) and row / column steppers.
fn move_dialog(s: &FridayUiState, slot: usize, tab: usize, target: usize, t: &FridayTheme) -> El {
    let tabs = s.backend.tile_tabs();
    let Some(dst) = tabs.get(tab) else {
        return el();
    };
    let name = s
        .current_tile_tab()
        .and_then(|cur| cur.slots.get(slot).cloned().flatten())
        .map(|x| x.name)
        .unwrap_or_default();
    let cols = dst.columns.max(1);
    let (tr, tc) = (target / cols, target % cols);
    let mut tab_pick = row()
        .key("tile-move-tab")
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            text("タブ")
                .font(typo::row_subtitle())
                .color(t.text_primary),
        )
        .child(spacer());
    if tabs.len() > 1 {
        tab_pick = tab_pick.child(tab_nav_button(
            "tile-move-tab-prev",
            glyphs::BACK,
            "前のタブ",
            t,
            |s: &mut FridayUiState| s.step_tile_move_tab(-1),
        ));
    }
    tab_pick = tab_pick.child(
        text(dst.name.as_str())
            .key("tile-move-tab-name")
            .truncate()
            .max_w(160.0)
            .font(TextStyle::new(13.0, 600.0).lh(17.0))
            .color(t.text_primary),
    );
    if tabs.len() > 1 {
        tab_pick = tab_pick.child(tab_nav_button(
            "tile-move-tab-next",
            glyphs::FORWARD,
            "次のタブ",
            t,
            |s: &mut FridayUiState| s.step_tile_move_tab(1),
        ));
    }
    // Mini map: 12px cells, wrapping long grids into the dialog width.
    let cell = (300.0 / cols as f32 - 3.0).clamp(6.0, 14.0);
    let mut map = col().key("tile-move-map").gap(3.0);
    for r in 0..dst.rows {
        let mut line = row().gap(3.0);
        for c in 0..cols {
            let i = r * cols + c;
            let occupied = dst.slots.get(i).is_some_and(Option::is_some);
            let is_source = tab == s.active_tile_tab && i == slot;
            let on = i == target;
            line = line.child(
                el().key(format!("tile-move-cell-{i}"))
                    .role("button")
                    .label(format!("{} 行 {} 列", r + 1, c + 1))
                    .size(cell, cell)
                    .radius(3.0)
                    .fill(if on {
                        t.neutral_accent
                    } else if occupied && !is_source {
                        t.text_secondary.alpha(0.45)
                    } else {
                        t.control_surface
                    })
                    .border(
                        1.0,
                        if is_source {
                            t.neutral_accent
                        } else {
                            Color::TRANSPARENT
                        },
                    )
                    .hover(t.row_hover)
                    .on_press(move |s: &mut FridayUiState| {
                        if let Some(TileDialog::MoveTile { slot, tab, .. }) = s.tile_dialog {
                            s.tile_dialog = Some(TileDialog::MoveTile {
                                slot,
                                tab,
                                target: i,
                            });
                            s.tile_dialog_error = None;
                        }
                    }),
            );
        }
        map = map.child(line);
    }
    let swap_with = dst
        .slots
        .get(target)
        .cloned()
        .flatten()
        .filter(|_| !(tab == s.active_tile_tab && target == slot))
        .map(|x| x.name);
    let summary = match swap_with {
        Some(other) => format!("{} 行 {} 列 ・ 「{other}」と入れ替え", tr + 1, tc + 1),
        None => format!("{} 行 {} 列 ・ 空き", tr + 1, tc + 1),
    };
    let mut body = col()
        .w_full()
        .gap(10.0)
        .child(
            text(format!("「{name}」の移動先"))
                .font(typo::subtitle())
                .color(t.text_secondary),
        )
        .child(tab_pick)
        .child(row().w_full().justify_center().child(map))
        .child(number_stepper(
            "tile-move-row",
            "行",
            tr + 1,
            (1, dst.rows),
            t,
            |s: &mut FridayUiState| s.step_tile_move_target(0, -1),
            |s: &mut FridayUiState| s.step_tile_move_target(0, 1),
        ))
        .child(number_stepper(
            "tile-move-col",
            "列",
            tc + 1,
            (1, cols),
            t,
            |s: &mut FridayUiState| s.step_tile_move_target(-1, 0),
            |s: &mut FridayUiState| s.step_tile_move_target(1, 0),
        ))
        .child(
            text(summary)
                .key("tile-move-summary")
                .font(typo::subtitle())
                .color(t.text_secondary),
        );
    if let Some(err) = dialog_error(s) {
        body = body.child(err);
    }
    let actions = row()
        .w_full()
        .gap(8.0)
        .child(spacer())
        .child(dialog_button(
            "tile-move-cancel",
            "キャンセル",
            ButtonStyle::Plain,
            t,
            |s: &mut FridayUiState| s.cancel_tile_dialog(),
        ))
        .child(dialog_button(
            "tile-move-apply",
            "移動",
            ButtonStyle::Primary,
            t,
            |s: &mut FridayUiState| {
                s.apply_tile_move();
            },
        ));
    dialog_layer("tile-move-dialog", "別のマス・タブへ移動", body, actions, t)
}

/// Destructive confirmation with キャンセル as the default (first, accent-ringed) button.
fn confirm_dialog(title: String, message: String, ok: &str, t: &FridayTheme) -> El {
    let body = text(message)
        .w_full()
        .wrap()
        .font(typo::row_subtitle())
        .color(t.text_secondary);
    let actions = row()
        .w_full()
        .gap(8.0)
        .child(spacer())
        .child(
            dialog_button(
                "tile-confirm-cancel",
                "キャンセル",
                ButtonStyle::Plain,
                t,
                |s: &mut FridayUiState| s.cancel_tile_dialog(),
            )
            .autofocus()
            .border(1.5, t.neutral_accent),
        )
        .child(dialog_button(
            "tile-confirm-ok",
            ok,
            ButtonStyle::Destructive,
            t,
            |s: &mut FridayUiState| s.confirm_tile_dialog(),
        ));
    dialog_layer("tile-confirm", &title, body, actions, t)
}

fn confirm_delete_tile(s: &FridayUiState, slot: usize, t: &FridayTheme) -> El {
    let name = s
        .current_tile_tab()
        .and_then(|tab| tab.slots.get(slot).cloned().flatten())
        .map(|x| x.name)
        .unwrap_or_default();
    confirm_dialog(
        format!("「{name}」の登録を解除しますか？"),
        "元のファイルやフォルダは削除されません。".to_owned(),
        "登録を解除",
        t,
    )
}

fn confirm_close_tab(s: &FridayUiState, tab: usize, t: &FridayTheme) -> El {
    let (name, n) = s
        .backend
        .tile_tabs()
        .get(tab)
        .map(|x| (x.name.clone(), x.slots.iter().flatten().count()))
        .unwrap_or_default();
    confirm_dialog(
        format!("タブ「{name}」を削除しますか？"),
        format!("このタブの {n} 個の登録も解除されます。元のファイルは削除されません。"),
        "削除",
        t,
    )
}
