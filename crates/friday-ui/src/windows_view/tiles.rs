//! Tile Launcher (DESIGN §10, ADR-0153…0177): exact parity with C# Friday `TileWindow.xaml` &
//! `Theme.xaml`:
//! - 32px titlebar (`:( Friday` lockup that swaps to the hovered tile's name, pin when
//!   `hideOnMouseLeave` is on, close)
//! - 30px browser-style tab row (raised active tab with top-rounded corners, recessed inactive tabs
//!   with 1×16 separators, overlaid ✕ only when >1 tab, `+` / `<` `>` paging) + `⋯` menu on the
//!   right end of the tab row
//! - Exact `TileSize::cell_dims()` (64×60 / 80×72 / 96×88), 4px gap, 8px board padding, 8px
//!   control radius, borderless control-surface tiles, calm 30% empty slots (no `+` glyph at rest)
//!   with centered non-shifting empty-tab onboarding hint
//! - In-window glass dialogs over a scrim (max 320px wide, scrollable body so every control stays
//!   reachable even at minimum 4×2 grid), compact bottom-anchored Ctrl+F search (200px max results,
//!   hidden until something is typed), full context menu (`場所を開く`, `パス/URL をコピー`,
//!   `変更…`, move, delete), tab right-click menu (ADR-0198), and a full-width bottom status bar.

use friday_core::models::{IconHint, ItemId, ItemKind, TileSize, TileSlot};
use friday_core::tile_sizing::{is_web_target, tile_window_dip_size};
use rune::{
    Align, Beat, Color, Curve, Cx, Drag, Easing, El, KeyEvent, LineCap, Phase, ScrollSpec,
    Sequence, Shape, TextStyle, Tx, WheelEvent, canvas, col, el, row, spacer, text, text_input,
};

use super::surface_window;
use crate::glass::{Glass, glass_layer, glass_surface};
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::palette::rows::{os_icon, render_icon_sized};
use crate::state::{FridayUiState, TILE_GRID_MAX, TileDialog, TileDrag, TileEditor, TileMenuItem};
use crate::tokens::{self, FridayTheme, dim, fixed, typo};
use crate::widgets::{combo, form_field, form_field_tx, glyph, glyph_button};

const GRID_GAP: f32 = dim::TILE_BOARD_GAP;
const BOARD_PAD: f32 = dim::TILE_BOARD_PADDING;
const TILE_RADIUS: f32 = dim::RADIUS_CONTROL;
const TITLEBAR_HEIGHT: f32 = dim::TILE_TITLEBAR_HEIGHT;
const TAB_HEIGHT: f32 = dim::TILE_TAB_HEIGHT;
/// Inactive tabs sit this much lower than the active one (`TileTabBackInset`).
const TAB_BACK_INSET: f32 = dim::TILE_TAB_BACK_INSET;
const TAB_RADIUS: f32 = dim::RADIUS_CONTROL;
const DIALOG_RADIUS: f32 = 12.0;

/// Current tab's grid-fitted logical DIP window size (matches `TileWindow.Sizing`).
fn current_window_dip(s: &FridayUiState) -> (f32, f32) {
    s.current_tile_tab()
        .map_or((dim::TILE_WINDOW_WIDTH, dim::TILE_WINDOW_HEIGHT), |tab| {
            tile_window_dip_size(tab.columns, tab.rows, tab.size)
        })
}

pub fn tiles_view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let board = col()
        .key("tiles-board")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .pl(BOARD_PAD)
        .pr(BOARD_PAD)
        .pb(BOARD_PAD)
        .gap(GRID_GAP)
        .child(tab_bar_row(s, t))
        .child(grid(s, t));
    let content = col()
        .key("tiles-content")
        .w_full()
        .h_full()
        // C# `Root_PointerWheelChanged`: the wheel switches tabs, Ctrl + wheel steps the size.
        .on_wheel(|s: &mut FridayUiState, e: WheelEvent, _tx: &mut Tx| {
            let over_grid = e.y >= TITLEBAR_HEIGHT + TAB_HEIGHT + GRID_GAP;
            s.wheel_tiles(e.dy, e.mods.ctrl, e.precise && !e.notch, over_grid)
        })
        .child(titlebar(s, t))
        .child(board);
    let mut root = surface_window("tiles-root", "タイルランチャー", s, t, content);
    if s.tile_search_open {
        root = root.child(search_overlay(s, t));
    } else if let Some(pill) = status_pill(s, t) {
        root = root.child(pill);
    }
    if let Some(ghost) = drag_ghost(s, t) {
        root = root.child(ghost);
    }
    if let Some((slot, at)) = s.tile_context {
        root = root.child(context_menu(s, slot, at, t));
    }
    if let Some((tab, at)) = s.tile_tab_context {
        root = root.child(tab_context_menu(s, tab, at, t));
    }
    if s.tile_menu_open {
        root = root.child(overflow_menu(s, t));
    }
    if let Some(ed) = &s.tile_editor {
        root = root.child(tile_editor_dialog(s, ed, t));
    } else if let Some((idx, edit)) = &s.tile_tab_rename {
        root = root.child(rename_dialog(s, *idx, edit, t));
    } else if let Some(dialog) = s.tile_dialog {
        root = root.child(match dialog {
            TileDialog::GridSize => grid_dialog(s, t),
            TileDialog::MoveTile { slot, target, open } => move_dialog(s, slot, target, open, t),
            TileDialog::ConfirmDeleteTile { slot } => confirm_delete_tile(s, slot, t),
            TileDialog::ConfirmCloseTab { tab } => confirm_close_tab(s, tab, t),
        });
    }
    root
}

// ── Titlebar (32px, Theme.xaml TileTitlebarHeight) ─────────────────────────

fn titlebar(s: &FridayUiState, t: &FridayTheme) -> El {
    let (win_w, _) = current_window_dip(s);
    let hovered = s.tile_hovered_slot.and_then(|i| {
        s.current_tile_tab()
            .and_then(|tab| tab.slots.get(i).cloned().flatten())
    });
    // Left: compact `:( Friday` lockup, swapped for the hovered registered tile's name (ADR-0172).
    let lockup = match hovered {
        Some(slot) => row().key("tiles-lockup").min_w(0.0).child(
            text(slot.name)
                .truncate()
                .max_w((win_w - 88.0).max(120.0))
                .font(TextStyle::new(12.0, 700.0).lh(16.0))
                .color(t.text_primary),
        ),
        None => row()
            .key("tiles-lockup")
            .gap(5.0)
            .items_end()
            .child(
                text(":(")
                    .font(TextStyle::new(14.0, 700.0).lh(18.0))
                    .color(t.text_primary),
            )
            .child(text("Friday").font(typo::brand(15.0)).color(t.text_primary)),
    };
    let mut bar = row()
        .key("tiles-titlebar")
        .w_full()
        .h(TITLEBAR_HEIGHT)
        // `TileTitleBarInset` (16,0,…): the lockup / hovered name starts 16 from the edge.
        .pl(16.0)
        .pr(4.0)
        .gap(2.0)
        .center_y()
        .window_drag()
        .child(lockup)
        .child(spacer());
    // The pin only matters while 「マウスが窓から出たら隠す」 is on (ADR-0161).
    if s.backend.settings().tile_auto_hide {
        bar = bar.child(pin_button(s, t));
    }
    bar.child(glyph_button(
        "tiles-close",
        glyphs::DISMISS,
        "閉じる (Esc)",
        false,
        t,
        // C# `AppWindow.Closing` -> `Hide()`: the window just hides.
        |s: &mut FridayUiState| {
            s.close_tile_overlays();
            s.hide_requested = true;
        },
    ))
}

/// Upright push pin (pinned): #D4645C head and collar over a crisp 1px needle (Theme.xaml).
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
    canvas(shape).size(15.0, 15.0)
}

// C# Theme.xaml `TilePinButton` storyboards (CubicEase / BackEase as cubic Béziers).
const EASE_OUT_CUBIC: Easing = Easing::cubic(0.33, 1.0, 0.68, 1.0);
const EASE_IN_CUBIC: Easing = Easing::cubic(0.32, 0.0, 0.67, 0.0);
const EASE_IN_OUT_CUBIC: Easing = Easing::cubic(0.65, 0.0, 0.35, 1.0);
/// `BackEase EaseOut Amplitude=0.6`: a slight overshoot.
const BACK_OUT: Easing = Easing::cubic(0.34, 1.25, 0.64, 1.0);
const DEG45: f32 = std::f32::consts::FRAC_PI_4;
/// Discrete key frames become a near-instant linear step.
const STEP: f64 = 0.001;

/// `Pinned`: the angled glyph turns upright (-45°) in 0.1 s and vanishes; the upright pin appears
/// 3 up, is driven in (+1.5 at 0.17 s) and settles (0 at 0.26 s); sparks flash at 0.17 s.
const PIN_GLYPH_PINNED: &[Beat] = &[
    Beat::new(0.0),
    Beat::new(0.1).rotate(-DEG45).easing(EASE_OUT_CUBIC),
    Beat::new(0.1 + STEP)
        .rotate(-DEG45)
        .opacity(0.0)
        .easing(Easing::LINEAR),
];
const PIN_UPRIGHT_PINNED: &[Beat] = &[
    Beat::new(0.0).opacity(0.0),
    Beat::new(0.1).opacity(0.0).easing(Easing::LINEAR),
    Beat::new(0.1 + STEP)
        .translate(0.0, -3.0)
        .easing(Easing::LINEAR),
    Beat::new(0.17).translate(0.0, 1.5).easing(EASE_IN_CUBIC),
    Beat::new(0.26).easing(BACK_OUT),
];
const PIN_BURST_PINNED: &[Beat] = &[
    Beat::new(0.0).opacity(0.0),
    Beat::new(0.16).opacity(0.0).easing(Easing::LINEAR),
    Beat::new(0.17).easing(Easing::LINEAR),
    Beat::new(0.4).opacity(0.0).easing(Easing::LINEAR),
];
/// `Unpinned`: the upright pin pops up 3 and vanishes at 0.07 s; the angled glyph returns from
/// -45° past +8° (0.17 s) to 0 (0.26 s), visible from 0.07 s.
const PIN_GLYPH_UNPINNED: &[Beat] = &[
    Beat::new(0.0).rotate(-DEG45).opacity(0.0),
    Beat::new(0.07)
        .rotate(-0.048)
        .opacity(0.0)
        .easing(EASE_OUT_CUBIC),
    Beat::new(0.07 + STEP).rotate(-0.048).easing(Easing::LINEAR),
    Beat::new(0.17).rotate(0.14).easing(EASE_OUT_CUBIC),
    Beat::new(0.26).easing(EASE_IN_OUT_CUBIC),
];
const PIN_UPRIGHT_UNPINNED: &[Beat] = &[
    Beat::new(0.0),
    Beat::new(0.07).translate(0.0, -3.0).easing(EASE_OUT_CUBIC),
    Beat::new(0.07 + STEP)
        .translate(0.0, -3.0)
        .opacity(0.0)
        .easing(Easing::LINEAR),
    Beat::new(0.08).opacity(0.0).easing(Easing::LINEAR),
];

/// Sparks at the pin head's upper corners (`Burst`: `M3.5,3 L2,1.5 M13.5,3 L15,1.5`).
fn pin_burst() -> El {
    let shape = Shape::new().view_box(16.0, 16.0).stroke_svg(
        "M3.5 3 L2 1.5 M13.5 3 L15 1.5",
        1.0,
        LineCap::Round,
        fixed::PIN_RED,
    );
    canvas(shape).size(16.0, 16.0)
}

/// Titlebar pin (`TilePinButton`): angled monochrome pin while unpinned, upright red pin while
/// pinned. A press plays C#'s `Pinned` / `Unpinned` storyboard once (Reduce Motion lands on the
/// end pose); opening the window shows the resting pose. Hover grows the pin 1.15× in 0.12 s.
fn pin_button(s: &FridayUiState, t: &FridayTheme) -> El {
    let pinned = s.tile_pinned;
    let anim = s.tile_pin_anim;
    let layer = |key: &str| {
        el().key(format!("{key}-{anim}"))
            .pin(Some(0.0), Some(0.0), None, None)
            .size(16.0, 16.0)
            .center()
    };
    let mut glyph_layer = layer("tiles-pin-glyph").child(glyph(
        glyphs::PIN,
        16.0,
        if pinned {
            t.text_primary
        } else {
            t.text_secondary
        },
    ));
    let mut upright_layer = layer("tiles-pin-upright").child(upright_pin(t.text_primary));
    let mut burst_layer = layer("tiles-pin-burst").child(pin_burst());
    if anim == 0 {
        // Resting pose without a storyboard.
        glyph_layer = glyph_layer.opacity(if pinned { 0.0 } else { 1.0 });
        upright_layer = upright_layer.opacity(if pinned { 1.0 } else { 0.0 });
        burst_layer = burst_layer.opacity(0.0);
    } else if pinned {
        glyph_layer = glyph_layer.sequence(Sequence::new(PIN_GLYPH_PINNED));
        upright_layer = upright_layer.sequence(Sequence::new(PIN_UPRIGHT_PINNED));
        burst_layer = burst_layer.sequence(Sequence::new(PIN_BURST_PINNED));
    } else {
        glyph_layer = glyph_layer.sequence(Sequence::new(PIN_GLYPH_UNPINNED));
        upright_layer = upright_layer.sequence(Sequence::new(PIN_UPRIGHT_UNPINNED));
        burst_layer = burst_layer.opacity(0.0);
    }
    let wrap = el()
        .key("tiles-pin-wrap")
        .size(16.0, 16.0)
        .scale(if s.tile_pin_hovered { 1.15 } else { 1.0 })
        .scale_motion(Curve::tween(0.12, EASE_OUT_CUBIC))
        .child(burst_layer)
        .child(glyph_layer)
        .child(upright_layer);
    el().key("tiles-pin")
        .role("switch")
        // C# `UpdatePinVisual`: 「ピン留め」 / 「ピン留めを解除」 (name and tooltip).
        .label(if pinned {
            "ピン留めを解除"
        } else {
            "ピン留め"
        })
        .help(if pinned {
            "ピン留めを解除"
        } else {
            "ピン留め"
        })
        .checked(pinned)
        .focusable(true)
        .size(28.0, 28.0)
        // `TilePinButton`: transparent 28×28 chrome, radius 8; hover RowHover, pressed Selection.
        .radius(dim::RADIUS_CONTROL)
        .hover(t.row_hover)
        .press(t.selection)
        .center()
        .no_window_drag()
        .on_hover_change(|s: &mut FridayUiState, on: bool, _tx: &mut Tx| {
            s.tile_pin_hovered = on;
        })
        .on_press(|s: &mut FridayUiState| s.toggle_tile_pin())
        .child(wrap)
}

// ── Tabs + Right-edge Overflow Menu (TileWindow.xaml) ──────────────────────

fn tab_bar_row(s: &FridayUiState, t: &FridayTheme) -> El {
    row()
        .key("tiles-tab-row")
        .w_full()
        .h(TAB_HEIGHT)
        .gap(4.0)
        .items_end()
        .window_drag()
        .child(tab_strip(s, t))
        // C# `MenuButton`: named 「タイルのメニュー」, tooltip 「メニュー」.
        .child(
            glyph_button(
                "tiles-menu",
                glyphs::OPTIONS,
                "タイルのメニュー",
                s.tile_menu_open,
                t,
                |s: &mut FridayUiState| s.toggle_tile_menu(),
            )
            .help("メニュー"),
        )
}

fn tab_strip(s: &FridayUiState, t: &FridayTheme) -> El {
    let tabs = s.backend.tile_tabs();
    let n = tabs.len();
    let active = s.active_tile_tab;
    let lit = |i: usize| i == active || s.tile_hovered_tab == Some(i);
    let (overflow, can_left, can_right) = s.tile_tab_overflow();
    // `TileTabMaxWidth` caps the name; the insets on both sides come on top (C# `CreatePageTab`).
    let tab_max_w = dim::TILE_TAB_MAX_WIDTH + dim::TILE_TAB_TEXT_INSET * 2.0;

    // The tabs scroll sideways inside their own viewport (C# `Pages` ListView, no scroll bar); the
    // viewport shrinks first when the window is narrow.
    let mut content = row()
        .key("tiles-tab-content")
        .h(TAB_HEIGHT)
        // The `ListViewItem` margin (0,0,2,0) between tabs.
        .gap(2.0)
        .items_end()
        .on_layout(|s: &mut FridayUiState, r: [f32; 4]| s.tile_tab_content = r);
    for (i, tab) in tabs.iter().enumerate() {
        // C# `CreatePageTab.Apply`: the ✕ exists only with 2+ tabs and while editable.
        let can_close = n > 1 && !s.tiles_read_only();
        // The 1×16 line at a tab's right edge shows only between two resting tabs.
        let separator = i + 1 < n && !lit(i) && !lit(i + 1);
        content = content.child(tab_el(s, i, &tab.name, can_close, separator, tab_max_w, t));
    }
    let scroller = row()
        .key("tiles-tab-scroll")
        // C# `Pages.MaxWidth`: the list gives way to the `<` / `>` / `＋` buttons.
        .shrink()
        .min_w(0.0)
        .h(TAB_HEIGHT)
        .scroll_x()
        .on_layout(|s: &mut FridayUiState, r: [f32; 4]| s.tile_tab_view = r)
        .child(content);

    let mut strip = row()
        .key("tiles-tabs")
        .role("tablist")
        .grow(1.0)
        .min_w(0.0)
        .h(TAB_HEIGHT)
        .items_end()
        .window_drag();
    if overflow {
        // The `<` keeps its width the whole time the tabs overflow (the strip must not shift as it
        // comes and goes); it is just not there to press at the left end.
        strip = strip.child(if can_left {
            tab_nav_button(
                "tile-tab-prev",
                glyphs::BACK,
                "左のタブへ",
                t,
                |s: &mut FridayUiState, tx: &mut Tx| scroll_tabs(s, tx, -1.0),
            )
        } else {
            el().size(28.0, 28.0).mb(1.0)
        });
    }
    strip = strip.child(scroller);
    if can_right {
        strip = strip.child(tab_nav_button(
            "tile-tab-next",
            glyphs::FORWARD,
            "右のタブへ",
            t,
            |s: &mut FridayUiState, tx: &mut Tx| scroll_tabs(s, tx, 1.0),
        ));
    } else if !s.tiles_read_only() {
        // C# `AddPageTabButton` 「タブを追加」 → the name dialog (`PageNameAsync`); read-only
        // hides it unless it pages the tabs.
        strip = strip.child(tab_nav_button(
            "tile-tab-add",
            glyphs::ADD,
            "タブを追加",
            t,
            |s: &mut FridayUiState, _: &mut Tx| s.begin_tile_tab_add(),
        ));
    }
    strip.child(spacer())
}

/// C# `ScrollTabs`: a `<` / `>` press moves the tab list by 80% of its width.
fn scroll_tabs(s: &FridayUiState, tx: &mut Tx, direction: f32) {
    let (offset, max, viewport) = s.tile_tab_scroll();
    tx.scroll_to_x(
        "tiles-tab-scroll",
        (offset + direction * viewport * 0.8).clamp(0.0, max),
    );
}

fn tab_nav_button(
    key: &str,
    g: &str,
    label: &str,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState, &mut Tx) + 'static,
) -> El {
    el().key(key.to_owned())
        .role("button")
        .label(label)
        // C# `ToolTipService.ToolTip` = the name (「左のタブへ」「右のタブへ」「タブを追加」).
        .help(label)
        // `ToolbarNavButton`: borderless 28×28, radius 8, 16px glyph; hover RowHover,
        // pressed Selection.
        .size(28.0, 28.0)
        .mb(1.0)
        .radius(dim::RADIUS_CONTROL)
        .hover(t.row_hover)
        .press(t.selection)
        .center()
        .no_window_drag()
        .on_press_tx(action)
        .child(glyph(g, 16.0, t.text_secondary))
}

/// One browser-style tab (Theme.xaml `TileTab*`): active tab is raised (`TAB_HEIGHT`, top corners
/// rounded, control surface, primary text); inactive tabs sit `TAB_BACK_INSET` (3px) lower.
/// The close `✕` button is shown only when more than one tab exists and this tab is active/hovered.
fn tab_el(
    s: &FridayUiState,
    i: usize,
    name: &str,
    can_close: bool,
    separator: bool,
    tab_max_w: f32,
    t: &FridayTheme,
) -> El {
    let on = i == s.active_tile_tab;
    let hovered = s.tile_hovered_tab == Some(i);
    let h = if on {
        TAB_HEIGHT
    } else {
        TAB_HEIGHT - TAB_BACK_INSET
    };
    let text_inset = dim::TILE_TAB_TEXT_INSET;
    let face = t.control_surface;
    let mut tab = row()
        .key(format!("tile-tab-{i}"))
        .role("tab")
        .label(name)
        .checked(on)
        .focusable(true)
        .min_w(tab_max_w.min(64.0))
        .max_w(tab_max_w)
        .h(h)
        .px(text_inset)
        // Fully rounded like the selected tab's glass (DEC-0006), so a hovered tab's face matches
        // its shape.
        .radius(TAB_RADIUS)
        .continuous_corners()
        .center()
        .no_window_drag()
        // The selected tab's face is its glass alone: an opaque fill under it would show as square
        // corners below the glass's rounded ones.
        .fill(Color::TRANSPARENT)
        // `TileTabBackHoverOpacity` 0.5: a resting tab's face shows at half strength on hover.
        .hover_fill(if on {
            Color::TRANSPARENT
        } else {
            face.alpha(face.a * 0.5)
        })
        .on_press(move |s: &mut FridayUiState| {
            s.tile_keyboard_focus = false;
            s.select_tile_tab(i);
        })
        .on_double_press(move |s: &mut FridayUiState| s.begin_tile_tab_rename(i))
        .on_secondary_press(move |s: &mut FridayUiState, p, _tx: &mut Tx| {
            s.open_tile_tab_context(i, [p.x, p.y]);
        })
        .on_hover_change(move |s: &mut FridayUiState, inside: bool, _tx: &mut Tx| {
            if inside {
                s.tile_hovered_tab = Some(i);
            } else if s.tile_hovered_tab == Some(i) {
                s.tile_hovered_tab = None;
            }
        });
    if on {
        // DEC-0006: the selected tab is regular glass (user-approved over C#'s flat face). The
        // glass alone is its face; in the dark theme a slight lift keeps it reading as raised
        // above the window rather than as a recess.
        tab = tab.child(glass_layer(
            "tile-tab-active-glass",
            Glass::Regular,
            TAB_RADIUS,
            t,
            if t.dark { 0.07 } else { 0.0 },
        ));
    }
    tab = tab.child(
        text(name)
            .truncate()
            .max_w((tab_max_w - text_inset * 2.0).max(20.0))
            // WinUI's default 14px in `UiFontSemiBold` (C# `CreatePageTab` sets no size).
            .font(TextStyle::new(14.0, 600.0).lh(18.0))
            .color(if on || hovered {
                t.text_primary
            } else {
                t.text_secondary
            }),
    );
    if separator {
        // `TileTabSeparatorBrush` (#24FFFFFF / #24000000), right-aligned and centred in the
        // resting tab's height.
        let ink = if t.dark { Color::WHITE } else { Color::BLACK };
        tab = tab.child(
            el().pin(
                None,
                Some((h - dim::TILE_TAB_SEPARATOR_HEIGHT) / 2.0),
                Some(0.0),
                None,
            )
            .size(1.0, dim::TILE_TAB_SEPARATOR_HEIGHT)
            .fill(ink.alpha(36.0 / 255.0)),
        );
    }
    if can_close && (on || hovered) {
        let close_sz = dim::TILE_TAB_CLOSE_SIZE;
        tab = tab.child(
            el().key(format!("tile-tab-close-{i}"))
                .role("button")
                .label(format!("タブ「{name}」を閉じる"))
                // Centred in the right inset: (TileTabTextInset − TileTabCloseSize) / 2.
                .pin(
                    None,
                    Some((h - close_sz) / 2.0),
                    Some((dim::TILE_TAB_TEXT_INSET - close_sz) / 2.0),
                    None,
                )
                .size(close_sz, close_sz)
                .radius(4.0)
                // `TileTabCloseButton`: hover Selection, pressed ControlSurface.
                .hover(t.selection)
                .press(t.control_surface)
                .center()
                .on_press(move |s: &mut FridayUiState| s.request_close_tile_tab(i))
                .child(glyph(glyphs::DISMISS, 9.0, t.text_secondary)),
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

/// Tile icon (`TileIconSize = 32px` on Standard/Large, `24px` on Small): real OS icon when
/// extracted, else folder symbol or crisp glyph badge.
fn tile_icon(s: &FridayUiState, slot: &TileSlot, size: TileSize, t: &FridayTheme) -> El {
    let _ = size;
    let bx = dim::TILE_ICON_SIZE;
    // C# `LoadIconAsync`: a web tile shows the icon of the browser it opens with
    // (`BrowserIcon`); the rest their own shell icon. The glyph stands in until it loads.
    let pixels = if is_web_target(&slot.path) {
        s.backend
            .tile_browser_executable()
            .and_then(|exe| s.resolve_icon_pixels(ItemKind::Application, &exe, bx))
    } else {
        s.resolve_icon_pixels(tile_icon_kind(slot), &slot.path, bx)
    };
    if let Some(pixels) = pixels {
        return os_icon(&pixels, bx);
    }
    let icon = if is_web_target(&slot.path) {
        &IconHint::Browser
    } else {
        &slot.icon
    };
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

/// Enter / a click on a Ctrl+F result (C# `OpenFromSearchAsync` -> `OpenAsync(hit.Entry)`): the
/// entry opens without changing the tab; a launch that works hides the window.
pub(crate) fn open_tile_from_search(s: &mut FridayUiState, tab: usize, slot: usize) {
    if s.open_tile_entry_at(tab, slot) {
        s.hide_requested = true;
    }
}

/// Launches an occupied tile or opens the add dialog on an empty cell.
/// Launching an occupied tile hides the window unless Ctrl is held or execution failed.
pub(crate) fn activate_tile_and_maybe_hide(s: &mut FridayUiState, idx: usize) {
    if s.activate_tile(idx) && !s.ctrl_held {
        s.hide_requested = true;
    }
}

/// Overlay painted over the cell a dragged tile is over (C# `PointerOver`: `RowHoverBrush`).
fn drop_face(t: &FridayTheme) -> El {
    el().key("tile-drop-face")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(TILE_RADIUS)
        .continuous_corners()
        .fill(t.row_hover)
}

/// C# `TileDragThreshold`: the pointer must travel this far (either axis) before the drag starts.
const TILE_DRAG_THRESHOLD: f32 = dim::TILE_DRAG_THRESHOLD;

/// What the pointer is over while dragging: a cell of the active tab, or a tab.
fn drag_pick_target(key: &str) -> (Option<usize>, Option<usize>) {
    if let Some(rest) = key
        .strip_prefix("tile-tab-close-")
        .or_else(|| key.strip_prefix("tile-tab-"))
    {
        return (None, rest.parse().ok());
    }
    (key.strip_prefix("tile-").and_then(|n| n.parse().ok()), None)
}

/// Looks under the dragged tile's pointer for the drop cell and the tab being hovered (C#
/// `DragOver` + `TabIndexAtScreenPoint`). The answer arrives on the next frame.
fn probe_tile_drag(tx: &mut Tx, point: [f32; 2]) {
    tx.element_at_in_with(
        "tiles-root",
        point[0],
        point[1],
        rune::Pick::default().interactive(true),
        |s: &mut FridayUiState, picked, _| {
            let Some(drag) = s.tile_drag.as_mut() else {
                return;
            };
            let (slot, tab) = picked
                .and_then(|p| p.key().map(drag_pick_target))
                .unwrap_or((None, None));
            drag.over_slot = slot;
            match tab {
                Some(i) if drag.over_tab.map(|(t, _)| t) != Some(i) => {
                    drag.over_tab = Some((i, std::time::Instant::now()));
                }
                Some(_) => {}
                None => drag.over_tab = None,
            }
        },
    );
}

/// `on_drag` of a registered tile: press -> (after `TileDragThreshold`) drag -> drop swaps the two
/// cells (C# `DragStarting` / `Drop` -> `MoveTileAsync` -> `TileBoard.Swap`). A drop outside the
/// window carries nothing (C# puts only the `FridayTile` marker on the data), so nothing happens;
/// Esc / a lost pointer cancels.
fn tile_drag_event(s: &mut FridayUiState, idx: usize, d: &mut Drag, tx: &mut Tx) {
    match d.phase {
        Phase::Down => {
            // C# starts a drag unless busy (a dialog) or read-only; the search bar does not stop it.
            let can_drag = !s.tile_modal_open() && !s.tiles_read_only();
            s.tile_drag = can_drag.then_some(TileDrag {
                tab: s.active_tile_tab,
                slot: idx,
                pointer: d.window_point(),
                grab: [d.x, d.y],
                started: false,
                over_slot: None,
                over_tab: None,
            });
        }
        Phase::Move => {
            let Some(drag) = s.tile_drag.as_mut() else {
                return;
            };
            drag.pointer = d.window_point();
            if !drag.started {
                if d.dx.abs() < TILE_DRAG_THRESHOLD && d.dy.abs() < TILE_DRAG_THRESHOLD {
                    return;
                }
                drag.started = true;
                s.tile_context = None;
                s.tile_context_sub = false;
            }
            probe_tile_drag(tx, d.window_point());
        }
        Phase::Up => {
            let Some(drag) = s.tile_drag.take() else {
                return;
            };
            if !drag.started || d.cancelled() {
                return;
            }
            if let Some(target) = drag.over_slot {
                let to = (s.active_tile_tab, target);
                if s.swap_tiles((drag.tab, drag.slot), to) {
                    s.selected_tile_slot = target;
                }
            }
        }
    }
}

impl FridayUiState {
    /// Run by the window's poll while a tile is dragged (C# `DragWatchTick`, every 100 ms): the
    /// pointer resting on another tab for 500 ms (`TabHoverMilliseconds`) switches to it, then the
    /// drop cell is looked up again in that tab's grid.
    pub fn tile_drag_tick(&mut self, tx: &mut Tx) -> bool {
        const TAB_HOVER: std::time::Duration = std::time::Duration::from_millis(500);
        let Some(drag) = self.tile_drag.filter(|d| d.started) else {
            return false;
        };
        if let Some((tab, since)) = drag.over_tab
            && tab != self.active_tile_tab
            && since.elapsed() >= TAB_HOVER
        {
            self.select_tile_tab(tab);
            if let Some(d) = self.tile_drag.as_mut() {
                d.over_tab = Some((tab, std::time::Instant::now()));
                d.over_slot = None;
            }
        }
        probe_tile_drag(tx, drag.pointer);
        tx.wake_after(std::time::Duration::from_millis(100));
        true
    }
}

/// The image dragged along with the pointer (C# shows the system drag visual: a translucent
/// snapshot of the tile).
fn drag_ghost(s: &FridayUiState, t: &FridayTheme) -> Option<El> {
    let drag = s.tile_drag.filter(|d| d.started)?;
    let slot = s
        .backend
        .tile_tabs()
        .get(drag.tab)?
        .slots
        .get(drag.slot)
        .cloned()
        .flatten()?;
    let size = s.backend.tile_tabs().get(drag.tab)?.size;
    let (cw, ch) = size.cell_dims();
    let x = drag.pointer[0] - drag.grab[0];
    let y = drag.pointer[1] - drag.grab[1];
    Some(
        col()
            .key("tile-drag-ghost")
            .pin(Some(x), Some(y), None, None)
            .size(cw, ch)
            .radius(TILE_RADIUS)
            .continuous_corners()
            .fill(t.control_surface)
            .px(2.0)
            .py(4.0)
            .opacity(0.8)
            .child(
                col()
                    .w_full()
                    .grow(1.0)
                    .min_h(0.0)
                    .center()
                    .child(tile_icon(s, &slot, size, t)),
            )
            .child(
                row().w_full().justify_center().child(
                    text(slot.name.as_str())
                        .max_w(cw - 6.0)
                        .truncate()
                        .font(typo::tile_name())
                        .color(t.text_primary),
                ),
            ),
    )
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
    let face = t.control_surface;
    let empty_fill = face.alpha(face.a * 0.30);
    let empty_hover = face;
    let drag = s.tile_drag.filter(|d| d.started);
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
            // The focus ring is a keyboard-focus visual (C# `FocusState.Keyboard`, system focus
            // visual with `FocusVisualMargin` -2).
            let ring_visible = selected && s.tile_keyboard_focus;
            let ring = if ring_visible {
                t.neutral_accent.alpha(0.75)
            } else {
                Color::TRANSPARENT
            };
            // While a tile is dragged, the cell under it takes the PointerOver face (C#
            // `DragEnter` → `GoToState("PointerOver")`).
            let drop_target = drag.is_some_and(|d| d.over_slot == Some(idx));
            let mut cell = col()
                .key(format!("tile-{idx}"))
                .role("gridcell")
                .checked(selected)
                .focusable(true)
                .size(cw, ch)
                .radius(TILE_RADIUS)
                .continuous_corners()
                .border(1.5, ring)
                .hover_group()
                // `TileButton` / `TileEmptyButton`: the face cross-fades over `InteractionDuration`
                // (`BrushTransition`, 0.1 s).
                .hover_motion(
                    Curve::tween(0.1, Easing::LINEAR),
                    Curve::tween(0.1, Easing::LINEAR),
                )
                .on_press(move |s: &mut FridayUiState| {
                    s.tile_keyboard_focus = false;
                    activate_tile_and_maybe_hide(s, idx);
                })
                .on_secondary_press(move |s: &mut FridayUiState, p, _tx: &mut Tx| {
                    s.tile_keyboard_focus = false;
                    s.open_tile_context(idx, [p.x, p.y]);
                })
                .on_hover_change(move |s: &mut FridayUiState, on: bool, _tx: &mut Tx| {
                    if on {
                        s.tile_hovered_slot = Some(idx);
                    } else if s.tile_hovered_slot == Some(idx) {
                        s.tile_hovered_slot = None;
                    }
                });
            if slot.is_some() {
                // C# `CreateTileButton`: a pointer that travels 6 DIP with the primary button
                // down starts the drag of a registered tile.
                cell = cell.on_drag(move |s: &mut FridayUiState, d: &mut Drag, tx: &mut Tx| {
                    tile_drag_event(s, idx, d, tx);
                });
            }
            cell = match slot {
                Some(slot) => {
                    // Borderless registered tile: control surface, 32px icon, 11px label (Theme.xaml).
                    cell = cell
                        .label(slot.name.as_str())
                        .help(format!(
                            "{}
{}",
                            slot.name, slot.path
                        ))
                        .fill(face)
                        // `TileButton`: hover RowHover, pressed SelectionBrush.
                        .hover(t.row_hover)
                        .press(t.selection)
                        .px(2.0)
                        .py(4.0)
                        .child(
                            col()
                                .w_full()
                                .grow(1.0)
                                .min_h(0.0)
                                .center()
                                .child(tile_icon(s, &slot, tab.size, t)),
                        )
                        .child(
                            row().w_full().justify_center().child(
                                text(slot.name.as_str())
                                    .max_w(cw - 6.0)
                                    .truncate()
                                    .font(typo::tile_name())
                                    .color(t.text_primary),
                            ),
                        );
                    if drop_target {
                        cell = cell.child(drop_face(t));
                    }
                    cell
                }
                None => cell
                    .label(format!("空きマス {} に登録", idx + 1))
                    .help("ドラッグして登録、またはクリックして選ぶ")
                    .fill(if ring_visible {
                        face.alpha(face.a * 0.55)
                    } else {
                        empty_fill
                    })
                    .hover_fill(empty_hover)
                    .press(t.selection),
            };
            if drop_target && tab.slots.get(idx).is_none_or(Option::is_none) {
                cell = cell.fill(empty_hover).child(drop_face(t));
            }
            line = line.child(cell);
        }
        g = g.child(line);
    }

    let content_h = tab.rows as f32 * ch + tab.rows.saturating_sub(1) as f32 * GRID_GAP;
    let scroll = col()
        .w_full()
        .h_full()
        .scroll(ScrollSpec::default())
        .on_layout(move |s: &mut FridayUiState, r: [f32; 4]| {
            let overflow = content_h > r[3] + 0.5;
            if s.tile_grid_overflow != overflow {
                s.tile_grid_overflow = overflow;
            }
        })
        .child(g);

    let mut wrap = el()
        .key("tile-grid-wrap")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .child(scroll);

    // C# `EmptyHint`: only on an empty, editable tab.
    if tab.slots.iter().all(Option::is_none) && !s.tiles_read_only() {
        // A narrow grid (4-column Small) cannot hold the second line: break it at the comma
        // rather than leave one character on a line of its own or run past the edge.
        let board_w = current_window_dip(s).0 - BOARD_PAD * 2.0;
        let prompt = if board_w < 360.0 {
            "ファイル・フォルダ・Web のリンクを
ここへドラッグするか、
空きマスをクリックして登録します"
        } else {
            "ファイル・フォルダ・Web のリンクを
ここへドラッグするか、空きマスをクリックして登録します"
        };
        // Centered overlay over the empty grid (TileWindow.xaml EmptyTabHint) — never shifts cells.
        wrap = wrap.child(
            col()
                .pin(Some(12.0), Some(0.0), Some(12.0), Some(0.0))
                .center()
                .child(
                    text(prompt)
                        .key("tile-empty-prompt")
                        // Japanese has no spaces: a still narrower board may break anywhere.
                        .max_w((board_w - 24.0).max(120.0))
                        .wrap_anywhere()
                        // `SettingsSubtitle`, centred lines (C# `EmptyHint`).
                        .align(Align::Center)
                        .font(typo::subtitle())
                        .color(t.text_secondary),
                ),
        );
    }
    wrap
}

// ── Floating status / search ───────────────────────────────────────────────

/// Bottom status bar for errors and the move hint (`TileWindow.xaml` `StatusBar`): spans the
/// board's width over the grid without ever resizing it, `TileStatusPadding` (10,6),
/// `SurfaceSolid` + `CardStroke`, 8px radius, `SettingsSubtitle` text wrapped to at most three
/// lines (`MaxLines="3"`), and a press dismisses an error.
fn status_pill(s: &FridayUiState, t: &FridayTheme) -> Option<El> {
    let bar = |key: &str| {
        row()
            .key(key.to_owned())
            .role("status")
            .w_full()
            .px(10.0)
            .py(6.0)
            .gap(6.0)
            .center_y()
            .radius(dim::RADIUS_CONTROL)
            .continuous_corners()
            .fill(t.surface_solid)
            .border(1.0, t.card_stroke)
            .no_window_drag()
    };
    let body = {
        let hud = s.hud.as_ref().filter(|h| h.is_error)?;
        bar("tiles-status")
            .label(hud.message.as_str())
            .help("クリックで閉じる")
            .on_press(|s: &mut FridayUiState| s.hud = None)
            .child(
                text(hud.message.as_str())
                    .key("tiles-status-text")
                    .grow(1.0)
                    .min_w(0.0)
                    .max_lines(3)
                    .font(typo::subtitle())
                    .color(t.text_secondary),
            )
    };
    Some(
        col()
            .key("tiles-status-layer")
            .pin(Some(BOARD_PAD), None, Some(BOARD_PAD), Some(BOARD_PAD))
            .child(body),
    )
}

/// Most Ctrl+F hits listed at once (C# `UpdateSearch`: `Take(50)`; more words narrow it down).
pub const TILE_SEARCH_LIMIT: usize = 50;

/// Registered tiles across every tab matching the Ctrl+F query (name or path), as
/// `(tab, slot)`: the current tab first, then the following ones around the ring, each in reading
/// order, at most [`TILE_SEARCH_LIMIT`] (C# `TileTarget.Find`). Case, width and kana are not told
/// apart (`TextMatch`, ADR-0099: the search core's `normalize`). An empty query lists nothing.
pub(crate) fn tile_search_hits(s: &FridayUiState) -> Vec<(usize, usize)> {
    let query = friday_search::relevance::normalize(s.tile_search.text.trim());
    let mut out = Vec::new();
    if query.is_empty() {
        return out;
    }
    let tabs = s.backend.tile_tabs();
    let count = tabs.len();
    for step in 0..count {
        let ti = (s.active_tile_tab + step) % count;
        for (si, slot) in tabs[ti].slots.iter().enumerate() {
            let Some(slot) = slot else { continue };
            if friday_search::relevance::normalize(&slot.name).contains(&query)
                || friday_search::relevance::normalize(&slot.path).contains(&query)
            {
                out.push((ti, si));
                if out.len() == TILE_SEARCH_LIMIT {
                    return out;
                }
            }
        }
    }
    out
}

/// Ctrl+F: bottom-anchored search bar (`TileWindow.xaml` `SearchPanel`): `SurfaceSolid` +
/// `CardStroke`, 8px radius, `TileStatusPadding` (10,6), 4px spacing, the field on the bottom
/// line and the results (max `TileSearchResultsMaxHeight` = 200) growing above it only once
/// something is typed. Rows read like the settings sidebar (selection = face fill only).
fn search_overlay(s: &FridayUiState, t: &FridayTheme) -> El {
    let hits = tile_search_hits(s);
    let selected = s.tile_search_selection(hits.len());
    let tabs = s.backend.tile_tabs();
    let typed = !s.tile_search.text.trim().is_empty();
    let mut panel = col()
        .key("tile-search-bar")
        .role("search")
        .label("登録を探す")
        .w_full()
        .px(10.0)
        .py(6.0)
        .gap(GRID_GAP)
        .radius(dim::RADIUS_CONTROL)
        .continuous_corners()
        .fill(t.surface_solid)
        .border(1.0, t.card_stroke)
        .no_window_drag()
        .on_background_press(|_: &mut FridayUiState| {});
    if typed {
        let mut list = col()
            .key("tile-search-results")
            .role("listbox")
            .label("探した結果")
            .w_full()
            .max_h(dim::TILE_SEARCH_RESULTS_MAX_HEIGHT)
            .gap(1.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(12.0);
        for (n, (ti, si)) in hits.iter().copied().enumerate() {
            let (Some(tab), Some(Some(slot))) =
                (tabs.get(ti), tabs.get(ti).and_then(|t| t.slots.get(si)))
            else {
                continue;
            };
            let on = n == selected;
            list = list.child(
                row()
                    .key(format!("tile-result-{n}"))
                    .role("option")
                    .label(format!("{}　·　{}", slot.name, tab.name))
                    .checked(on)
                    .w_full()
                    .h(28.0)
                    .px(8.0)
                    .gap(8.0)
                    .center_y()
                    .radius(dim::RADIUS_POPOVER_ROW)
                    .continuous_corners()
                    .fill(if on { t.selection } else { Color::TRANSPARENT })
                    .hover(t.row_hover)
                    .on_press(move |s: &mut FridayUiState| {
                        s.close_tile_search();
                        open_tile_from_search(s, ti, si);
                    })
                    .child(
                        text(format!("{}\u{3000}·\u{3000}{}", slot.name, tab.name))
                            .grow(1.0)
                            .min_w(0.0)
                            .truncate()
                            .font(typo::row_subtitle())
                            .color(t.text_primary),
                    ),
            );
        }
        if hits.is_empty() {
            list = list.child(
                text("一致する登録はありません")
                    .key("tile-search-empty")
                    .w_full()
                    .py(4.0)
                    .px(8.0)
                    .font(typo::row_subtitle())
                    .color(t.text_secondary),
            );
        }
        panel = panel.child(list);
    }
    let mut field = row()
        .key("tile-search-field")
        .w_full()
        .h(dim::TILE_FIELD_HEIGHT)
        .px(dim::TILE_FIELD_INSET)
        .gap(8.0)
        .center_y()
        .radius(dim::RADIUS_CONTROL)
        .continuous_corners()
        // C# `Ui/TextField` (TextField.cs:128-130): focused → SelectionBrush face with a
        // NeutralAccent border; otherwise CardFill + CardStroke, RowHover on hover.
        .fill(if s.tile_search.focused {
            t.selection
        } else {
            t.card_fill
        })
        .border(
            1.0,
            if s.tile_search.focused {
                t.neutral_accent
            } else {
                t.card_stroke
            },
        )
        .child(glyph(glyphs::SEARCH, 12.0, t.text_tertiary))
        .child(
            text_input(&s.tile_search, TextStyle::new(13.0, 400.0).lh(18.0))
                .key("tile-search-input")
                .label("登録を探す")
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(t.text_primary)
                .placeholder(
                    "名前や場所で探す（Enter で開く・Esc で閉じる）",
                    t.text_tertiary,
                )
                .on_edit(|s: &mut FridayUiState| &mut s.tile_search)
                .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                    s.handle_key(ev, tx)
                }),
        );
    if !s.tile_search.focused {
        field = field.hover(t.row_hover);
    }
    panel = panel.child(field);
    // C# `SearchPanel` lies over the bottom of the board only: the tiles above stay usable (a
    // click opens a tile, the wheel switches tabs) and the bar closes only by Esc, opening a
    // result or hiding the window.
    col()
        .key("tile-search-anchor")
        .pin(Some(BOARD_PAD), None, Some(BOARD_PAD), Some(BOARD_PAD))
        .child(panel)
}

// ── Menus ──────────────────────────────────────────────────────────────────

fn menu_item(
    key: String,
    label: &str,
    destructive: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    menu_item_state(key, label, destructive, true, false, t, action)
}

/// A `MenuFlyoutItem`: `enabled = false` greys it out and drops the hover / press (C# disabled
/// items stay in the menu), `submenu` ends it with the chevron of a `MenuFlyoutSubItem`.
fn menu_item_state(
    key: String,
    label: &str,
    destructive: bool,
    enabled: bool,
    submenu: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let mut item = row()
        .key(key)
        .role("menuitem")
        .label(label)
        .w_full()
        .h(28.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(dim::RADIUS_POPOVER_ROW)
        .continuous_corners()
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
        );
    if submenu {
        item = item.child(glyph(glyphs::FORWARD, 12.0, t.text_secondary));
    }
    if enabled {
        item.hover(t.row_hover).on_press(action)
    } else {
        item.opacity(0.4)
    }
}

fn menu_separator(t: &FridayTheme) -> El {
    el().w_full().h(1.0).my(3.0).fill(t.separator)
}

fn menu_card(key: &str, label: &str, width: f32, t: &FridayTheme, items: El) -> El {
    menu_stack(key, vec![menu_panel(key, label, width, t, items)], false)
}

/// One glass menu panel (no modal scope of its own).
fn menu_panel(key: &str, label: &str, width: f32, t: &FridayTheme, items: El) -> El {
    glass_surface(
        col()
            .key(key.to_owned())
            .role("menu")
            .label(label)
            .w(width)
            .no_window_drag(),
        format!("{key}-glass"),
        Glass::Menu,
        dim::RADIUS_POPOVER,
        t,
        0.0,
        items.w_full().padding(dim::POPOVER_INSET),
    )
}

/// The menu panel(s) side by side under one modal scope: a press outside or Esc closes the
/// menu; the window behind stays inert meanwhile. A submenu panel sits beside its parent
/// (`MenuFlyoutSubItem`), top-aligned with the item that opened it via the `dy` of its wrapper.
fn menu_stack(key: &str, panels: Vec<El>, _left: bool) -> El {
    row()
        .key(format!("{key}-stack"))
        .items_start()
        .gap(2.0)
        .no_window_drag()
        .modal(true, |s: &mut FridayUiState| {
            s.tile_menu_open = false;
            s.tile_context = None;
            s.tile_tab_context = None;
            s.tile_context_sub = false;
        })
        .children(panels)
}

/// Vertical offset of the n-th row (28 px) and `seps` separators (7 px) inside a menu panel.
fn menu_row_offset(rows: usize, seps: usize) -> f32 {
    dim::POPOVER_INSET + rows as f32 * 28.0 + seps as f32 * 7.0
}

/// ⋯ overflow menu anchored below the tab-row menu button (C# `MenuButton.Flyout`): 空きマスに登録
/// ▸ (submenu), 登録を探す… (Ctrl F), マスの数と大きさ…, ─, タブを追加… / タブ名を変更… / タブを削除…
/// (disabled at the limits, never hidden), ─, 設定 (Ctrl ,).
fn overflow_menu(s: &FridayUiState, t: &FridayTheme) -> El {
    let tabs = s.backend.tile_tabs().len();
    let read_only = s.tiles_read_only();
    let first_empty = s.first_empty_slot(s.active_tile_tab);
    let mut items = col();
    for item in TileMenuItem::ALL {
        if matches!(item, TileMenuItem::NewTab | TileMenuItem::Settings) {
            items = items.child(menu_separator(t));
        }
        let key = format!("tile-menu-{}", item.id());
        let mut entry = match item {
            // Like Ctrl+F, the field takes the focus (C# `SearchBox.Focus`).
            TileMenuItem::Search => {
                menu_item(key, item.label(), false, t, |_: &mut FridayUiState| {}).on_press_tx(
                    |s: &mut FridayUiState, tx: &mut Tx| {
                        s.run_tile_menu(TileMenuItem::Search);
                        tx.focus("tile-search-input", false);
                    },
                )
            }
            TileMenuItem::AddToEmpty => menu_item_state(
                key,
                item.label(),
                false,
                !read_only && first_empty.is_some(),
                true,
                t,
                |s: &mut FridayUiState| s.tile_context_sub = !s.tile_context_sub,
            ),
            TileMenuItem::NewTab => menu_item_state(
                key,
                item.label(),
                false,
                !read_only && tabs < crate::state::TILE_MAX_TABS,
                false,
                t,
                move |s: &mut FridayUiState| s.run_tile_menu(item),
            ),
            TileMenuItem::CloseTab => menu_item_state(
                key,
                item.label(),
                false,
                !read_only && tabs > 1,
                false,
                t,
                move |s: &mut FridayUiState| s.run_tile_menu(item),
            ),
            TileMenuItem::RenameTab => menu_item_state(
                key,
                item.label(),
                false,
                !read_only,
                false,
                t,
                move |s: &mut FridayUiState| s.run_tile_menu(item),
            ),
            _ => menu_item(key, item.label(), false, t, move |s: &mut FridayUiState| {
                s.run_tile_menu(item);
            }),
        };
        let keys: &[&str] = match item {
            TileMenuItem::Search => &["Ctrl", "F"],
            TileMenuItem::Settings => &["Ctrl", ","],
            _ => &[],
        };
        for k in keys {
            entry = entry.child(keycap(k, KeycapKind::Standard, t));
        }
        items = items.child(entry);
    }
    let mut panels = Vec::new();
    // `RegisterButton` submenu: the first empty slot gets ファイル / フォルダ / URL・パス.
    if s.tile_context_sub
        && !read_only
        && let Some(slot) = first_empty
    {
        panels.push(
            col().mt(menu_row_offset(0, 0)).child(menu_panel(
                "tiles-menu-sub",
                "空きマスに登録",
                200.0,
                t,
                col()
                    .child(menu_item(
                        "tile-menu-sub-file".to_owned(),
                        "ファイルを選ぶ…",
                        false,
                        t,
                        move |s: &mut FridayUiState| s.begin_tile_pick(slot, false),
                    ))
                    .child(menu_item(
                        "tile-menu-sub-folder".to_owned(),
                        "フォルダを選ぶ…",
                        false,
                        t,
                        move |s: &mut FridayUiState| s.begin_tile_pick(slot, true),
                    ))
                    .child(menu_item(
                        "tile-menu-sub-text".to_owned(),
                        "URL・パスを入力…",
                        false,
                        t,
                        move |s: &mut FridayUiState| s.open_tile_editor(slot),
                    )),
            )),
        );
    }
    // C# `MenuButton.Flyout` may extend past the window; a Rune panel cannot, so on short tile
    // windows (e.g. 4×2 small, 198 px) the rows scroll instead of being cut off at the bottom.
    let (_, win_h) = current_window_dip(s);
    let rows_h = menu_row_offset(TileMenuItem::ALL.len(), 2) - dim::POPOVER_INSET;
    let room = win_h - (TITLEBAR_HEIGHT + TAB_HEIGHT) - 6.0 - 2.0 * dim::POPOVER_INSET;
    if rows_h > room {
        items = col()
            .key("tiles-menu-scroll")
            .w_full()
            .h(room.max(56.0))
            .scroll(ScrollSpec::default())
            .child(items.w_full());
    }
    panels.push(menu_panel(
        "tiles-menu-popover",
        "タイルランチャーのメニュー",
        216.0,
        t,
        items,
    ));
    el().key("tiles-menu-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(
            col()
                .pin(
                    None,
                    Some(TITLEBAR_HEIGHT + TAB_HEIGHT),
                    Some(BOARD_PAD),
                    None,
                )
                .child(menu_stack("tiles-menu", panels, true)),
        )
}

/// Right-click menu on a tab (C# `Pages_ContextRequested`, ADR-0198): 「タブ名を変更…」, and
/// 「タブを削除…」 after a separator only while more than one tab exists. The tab is selected
/// first, as the ✕ only ever removes the selected tab.
fn tab_context_menu(s: &FridayUiState, tab: usize, at: [f32; 2], t: &FridayTheme) -> El {
    let mut items = col().child(menu_item(
        "tile-tab-ctx-rename".to_owned(),
        "タブ名を変更…",
        false,
        t,
        move |s: &mut FridayUiState| {
            s.tile_tab_context = None;
            s.begin_tile_tab_rename(tab);
        },
    ));
    let mut menu_est_h = 28.0 + 2.0 * dim::POPOVER_INSET;
    if s.backend.tile_tabs().len() > 1 {
        items = items.child(menu_separator(t)).child(menu_item(
            "tile-tab-ctx-delete".to_owned(),
            "タブを削除…",
            true,
            t,
            move |s: &mut FridayUiState| s.request_close_tile_tab_confirmed(tab),
        ));
        menu_est_h += 28.0 + 7.0;
    }
    let (win_w, win_h) = current_window_dip(s);
    let menu_w = 176.0;
    let x = at[0].clamp(8.0, (win_w - menu_w - 8.0).max(8.0));
    let y = at[1].clamp(8.0, (win_h - menu_est_h - 8.0).max(8.0));
    el().key("tile-tab-context-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(col().pin(Some(x), Some(y), None, None).child(menu_card(
            "tile-tab-context",
            "タブのメニュー",
            menu_w,
            t,
            items,
        )))
}

/// Right-click menu on a tile (`TileWindow.xaml.cs` `TileMenu` / `ShowRegisterChoices`):
/// - Occupied: `場所を開く` (local/UNC only) → `URL をコピー` / `パスをコピー` → sep →
///   `名前・登録先を変更…` → `別のマスへ移動…` → `別のタブへ移動` ▸ (tab names, only with 2+ tabs)
///   → sep → `登録を解除…`
/// - Empty: `ファイルを選ぶ…` → `フォルダを選ぶ…`, plus `URL・パスを入力…` on right-click and ⋯
///   (not on a plain click).
fn context_menu(s: &FridayUiState, slot: usize, at: [f32; 2], t: &FridayTheme) -> El {
    let entry = s
        .current_tile_tab()
        .and_then(|tab| tab.slots.get(slot))
        .cloned()
        .flatten();
    let mut items = col();
    let mut panels = Vec::new();
    let menu_est_h = if let Some(tile) = entry {
        let web = is_web_target(&tile.path);
        let path_reveal = tile.path.clone();
        let path_copy = tile.path;
        let mut count = 0usize;
        if !web {
            // C# `RevealAsync` leaves the window up; it hides only when the pointer leaves.
            items = items.child(menu_item(
                "tile-ctx-reveal".to_owned(),
                "場所を開く",
                false,
                t,
                move |s: &mut FridayUiState| {
                    s.tile_context = None;
                    s.run_action("reveal", &ItemId(path_reveal.clone()), false);
                },
            ));
            count += 1;
        }
        items = items
            .child(menu_item(
                "tile-ctx-copy-path".to_owned(),
                if web {
                    "URL をコピー"
                } else {
                    "パスをコピー"
                },
                false,
                t,
                move |s: &mut FridayUiState| {
                    s.tile_context = None;
                    s.run_action("copy-path", &ItemId(path_copy.clone()), false);
                },
            ))
            .child(menu_separator(t))
            .child(menu_item(
                "tile-ctx-edit".to_owned(),
                "名前・登録先を変更…",
                false,
                t,
                move |s: &mut FridayUiState| s.open_tile_editor(slot),
            ))
            .child(menu_item(
                "tile-ctx-move".to_owned(),
                "別のマスへ移動…",
                false,
                t,
                move |s: &mut FridayUiState| s.open_tile_move_dialog(slot),
            ));
        count += 3;
        let tab_names: Vec<(usize, String)> = s
            .backend
            .tile_tabs()
            .iter()
            .enumerate()
            .filter(|(i, _)| *i != s.active_tile_tab)
            .map(|(i, tab)| (i, tab.name.clone()))
            .collect();
        if s.backend.tile_tabs().len() > 1 {
            // `MenuFlyoutSubItem`: the other tabs; choosing one moves into its first empty slot.
            let sub_y = menu_row_offset(count, 1);
            items = items.child(menu_item_state(
                "tile-ctx-move-tab".to_owned(),
                "別のタブへ移動",
                false,
                true,
                true,
                t,
                |s: &mut FridayUiState| s.tile_context_sub = !s.tile_context_sub,
            ));
            count += 1;
            if s.tile_context_sub {
                let mut sub = col();
                for (dest, name) in tab_names {
                    sub = sub.child(menu_item(
                        format!("tile-ctx-move-tab-{dest}"),
                        &name,
                        false,
                        t,
                        move |s: &mut FridayUiState| {
                            s.move_tile_to_tab(slot, dest);
                        },
                    ));
                }
                panels.push(col().mt(sub_y).child(menu_panel(
                    "tile-ctx-sub",
                    "別のタブへ移動",
                    200.0,
                    t,
                    sub,
                )));
            }
        }
        items = items.child(menu_separator(t)).child(menu_item(
            "tile-ctx-delete".to_owned(),
            "登録を解除…",
            false,
            t,
            move |s: &mut FridayUiState| s.request_delete_tile(slot),
        ));
        count += 1;
        count as f32 * 28.0 + 24.0
    } else {
        items = items
            .child(menu_item(
                "tile-ctx-pick-file".to_owned(),
                "ファイルを選ぶ…",
                false,
                t,
                move |s: &mut FridayUiState| s.begin_tile_pick(slot, false),
            ))
            .child(menu_item(
                "tile-ctx-pick-folder".to_owned(),
                "フォルダを選ぶ…",
                false,
                t,
                move |s: &mut FridayUiState| s.begin_tile_pick(slot, true),
            ));
        let mut count = 2.0;
        if s.tile_context_text {
            items = items.child(menu_item(
                "tile-ctx-add".to_owned(),
                "URL・パスを入力…",
                false,
                t,
                move |s: &mut FridayUiState| s.open_tile_editor(slot),
            ));
            count += 1.0;
        }
        count * 28.0 + 12.0
    };
    let (win_w, win_h) = current_window_dip(s);
    let menu_w = 216.0;
    let total_w = menu_w + if panels.is_empty() { 0.0 } else { 202.0 };
    let x = at[0].clamp(8.0, (win_w - total_w - 8.0).max(8.0));
    let y = at[1].clamp(8.0, (win_h - menu_est_h - 8.0).max(8.0));
    panels.insert(
        0,
        menu_panel("tile-context", "タイルのメニュー", menu_w, t, items),
    );
    el().key("tile-context-layer")
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .child(col().pin(Some(x), Some(y), None, None).child(menu_stack(
            "tile-context",
            panels,
            false,
        )))
}

// ── Dialogs (TileWindow.xaml InWindowDialog, max 320px, scrollable body) ───

/// In-window dialog (ADR-0175): dark scrim over the whole window and a centred THICK glass card
/// bounded to `TILE_DIALOG_MAX_WIDTH` (320px) and the window height so buttons stay reachable even
/// on small (4×2) windows.
fn dialog_layer(
    s: &FridayUiState,
    key: &str,
    title: &str,
    body: El,
    actions: El,
    t: &FridayTheme,
) -> El {
    let (win_w, win_h) = current_window_dip(s);
    let card_w = (win_w - dim::TILE_DIALOG_MARGIN * 2.0).clamp(220.0, dim::TILE_DIALOG_MAX_WIDTH);
    // Reserve space for dialog padding (24), title (18) + actions (28) + two gaps (16).
    let max_body_h = (win_h - dim::TILE_DIALOG_MARGIN * 2.0 - 92.0).max(60.0);
    el().key(format!("{key}-scrim"))
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .padding(dim::TILE_DIALOG_MARGIN)
        .radius(dim::RADIUS_WINDOW)
        .continuous_corners()
        .fill(t.dialog_dimming)
        .center()
        .on_background_press(|_: &mut FridayUiState| {})
        // Modal (ADR-0177): focus moves into the dialog, Tab cycles inside, Esc cancels.
        .modal(false, |s: &mut FridayUiState| s.dismiss_tile_modal())
        .child(glass_surface(
            el().key(key.to_owned())
                .role("dialog")
                .label(title)
                .w(card_w)
                .no_window_drag(),
            format!("{key}-glass"),
            Glass::Menu,
            DIALOG_RADIUS,
            t,
            0.0,
            col()
                .w_full()
                .padding(dim::TILE_DIALOG_PADDING)
                .gap(dim::TILE_DIALOG_GAP)
                .child(
                    text(title.to_owned())
                        .w_full()
                        .font(TextStyle::new(13.5, 600.0).lh(18.0))
                        .color(t.text_primary),
                )
                .child(
                    col()
                        .w_full()
                        .max_h(max_body_h)
                        .scroll(ScrollSpec::default())
                        .child(body),
                )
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
        .h(28.0)
        .min_w(72.0)
        .px(12.0)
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
                .font(TextStyle::new(12.5, 600.0).lh(16.0))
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

/// Add / edit one slot (C# `TileWindow.EditAsync`): 表示名, the path / URL field, ファイルを選ぶ… /
/// フォルダを選ぶ… side by side, キャンセル / 保存. The kind (file / folder) is kept only for a path
/// the picker or the entry vouched for (`knownPath`); there is no unregister button here.
fn tile_editor_dialog(s: &FridayUiState, ed: &TileEditor, t: &FridayTheme) -> El {
    let body = col()
        .w_full()
        .gap(8.0)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(field_caption("表示名", t))
                // C# `name.Submitted += () => path.FocusAndSelect()`: Enter moves on to the path.
                .child(form_field_tx(
                    "tile-editor-name",
                    "表示名",
                    "空なら自動",
                    &ed.name,
                    t,
                    |s: &mut FridayUiState| match &mut s.tile_editor {
                        Some(e) => &mut e.name,
                        None => &mut s.scratch_edit,
                    },
                    |_: &mut FridayUiState, tx: &mut Tx| {
                        tx.focus("tile-editor-path", true);
                    },
                )),
        )
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(field_caption(
                    "ファイル・フォルダ・アプリのパス、または Web の URL",
                    t,
                ))
                .child(form_field(
                    "tile-editor-path",
                    "パスまたは URL",
                    "C:\\… / \\\\サーバー\\共有\\… / https://…",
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
        // C# `PickerButton` pair: two equal columns, `TileBoardGap` apart, field height.
        .child(
            row()
                .w_full()
                .gap(GRID_GAP)
                .child(
                    dialog_button(
                        "tile-editor-pick-file",
                        "ファイルを選ぶ…",
                        ButtonStyle::Plain,
                        t,
                        |s: &mut FridayUiState| s.begin_tile_editor_pick(false),
                    )
                    .grow(1.0)
                    .min_w(0.0),
                )
                .child(
                    dialog_button(
                        "tile-editor-pick-folder",
                        "フォルダを選ぶ…",
                        ButtonStyle::Plain,
                        t,
                        |s: &mut FridayUiState| s.begin_tile_editor_pick(true),
                    )
                    .grow(1.0)
                    .min_w(0.0),
                ),
        );
    let body = match dialog_error(s) {
        Some(err) => body.child(err),
        None => body,
    };
    let actions = row()
        .w_full()
        .gap(6.0)
        .center_y()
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
            "保存",
            ButtonStyle::Primary,
            t,
            |s: &mut FridayUiState| {
                s.save_tile_editor();
            },
        ));
    dialog_layer(
        s,
        "tile-editor",
        if ed.is_new {
            "登録"
        } else {
            "登録を編集"
        },
        body,
        actions,
        t,
    )
}

/// Tab-name dialog shared by 「タブを追加…」 and 「タブ名を変更…」 (C# `PageNameAsync`): title per
/// mode, one 「タブ名」 field, キャンセル / 保存, and the validation line under the field.
fn rename_dialog(s: &FridayUiState, idx: usize, edit: &rune::TextEdit, t: &FridayTheme) -> El {
    let create = idx >= s.backend.tile_tabs().len();
    let mut body = col()
        .w_full()
        .gap(4.0)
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
    if let Some(err) = dialog_error(s) {
        body = body.child(err);
    }
    let actions = row()
        .w_full()
        .gap(6.0)
        .child(spacer())
        .child(dialog_button(
            "tile-tab-rename-cancel",
            "キャンセル",
            ButtonStyle::Plain,
            t,
            |s: &mut FridayUiState| s.cancel_tile_tab_rename(),
        ))
        .child(dialog_button(
            "tile-tab-rename-save",
            "保存",
            ButtonStyle::Primary,
            t,
            |s: &mut FridayUiState| {
                s.commit_tile_tab_rename();
            },
        ));
    dialog_layer(
        s,
        "tile-tab-rename",
        if create {
            "タブを追加"
        } else {
            "タブ名を変更"
        },
        body,
        actions,
        t,
    )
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
            .size(26.0, 26.0)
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
                    .font(TextStyle::new(13.0, 500.0).lh(15.0))
                    .color(t.text_primary),
            )
    };
    row()
        .key(key.to_owned())
        .role("spinbutton")
        .label(format!("{label}: {value}"))
        .w_full()
        .gap(6.0)
        .center_y()
        .child(
            text(label.to_owned())
                .font(typo::row_subtitle())
                .color(t.text_primary),
        )
        .child(spacer())
        .child(btn("dec", "−", value > lo, Box::new(dec)))
        .child(
            row().w(30.0).justify_center().child(
                text(value.to_string())
                    .key(format!("{key}-value"))
                    .font(TextStyle::new(13.0, 600.0).lh(17.0))
                    .color(t.text_primary),
            ),
        )
        .child(btn("inc", "+", value < hi, Box::new(inc)))
}

/// マスの数と大きさ (C# `Layout_Click`): マスの大きさ (小 / 標準 / 大), 列数, 行数 (1…20) edit a
/// draft; 適用 commits it, and a shrink that would push a registered tile out of range is refused
/// with the message under the fields.
fn grid_dialog(s: &FridayUiState, t: &FridayTheme) -> El {
    let Some((cols, rows, size)) = s.tile_grid_draft else {
        return el();
    };
    let mut sizes = row()
        .key("tile-size")
        .role("radiogroup")
        .label("マスの大きさ")
        .w_full()
        .gap(2.0)
        .padding(3.0)
        .radius(8.0)
        .continuous_corners()
        .child(glass_layer("tile-size-glass", Glass::Regular, 8.0, t, 0.0));
    for sz in [TileSize::Small, TileSize::Standard, TileSize::Large] {
        let on = sz == size;
        let mut seg = col()
            .key(format!("tile-size-{sz:?}"))
            .role("radio")
            .label(sz.label())
            .checked(on)
            .focusable(true)
            .grow(1.0)
            .h(dim::TILE_FIELD_HEIGHT - 6.0)
            .radius(6.0)
            .continuous_corners()
            .center()
            .no_window_drag()
            .on_press(move |s: &mut FridayUiState| s.set_tile_grid_draft_size(sz));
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
                        TextStyle::new(12.5, 600.0).lh(16.0)
                    } else {
                        typo::row_subtitle()
                    })
                    .color(if on { t.text_primary } else { t.text_secondary }),
            ),
        );
    }
    let mut body = col()
        .w_full()
        .gap(dim::TILE_DIALOG_GAP)
        .child(
            col()
                .w_full()
                .gap(4.0)
                .child(field_caption("マスの大きさ", t))
                .child(sizes),
        )
        .child(number_stepper(
            "tile-grid-cols",
            "列数",
            cols,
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
            "行数",
            rows,
            (1, TILE_GRID_MAX),
            t,
            |s: &mut FridayUiState| {
                s.step_tile_grid(0, -1);
            },
            |s: &mut FridayUiState| {
                s.step_tile_grid(0, 1);
            },
        ));
    if let Some(err) = dialog_error(s) {
        body = body.child(err);
    }
    let actions = row()
        .w_full()
        .gap(6.0)
        .child(spacer())
        .child(dialog_button(
            "tile-grid-cancel",
            "キャンセル",
            ButtonStyle::Plain,
            t,
            |s: &mut FridayUiState| s.cancel_tile_dialog(),
        ))
        .child(dialog_button(
            "tile-grid-done",
            "適用",
            ButtonStyle::Primary,
            t,
            |s: &mut FridayUiState| {
                s.apply_tile_grid();
            },
        ));
    dialog_layer(s, "tile-grid-dialog", "マスの数と大きさ", body, actions, t)
}

/// 別のマスへ移動 (C# `MoveAsync`): 「移動先のマス」 is a ComboBox of every slot of the tab, listed
/// as `N 行 M 列 · 名前` (or 空き), preset to the tile's own slot; 移動 swaps the two slots.
fn move_dialog(s: &FridayUiState, slot: usize, target: usize, open: bool, t: &FridayTheme) -> El {
    let Some(tab) = s.current_tile_tab() else {
        return el();
    };
    let cols = tab.columns.max(1);
    let label_of = |i: usize| {
        format!(
            "{} 行 {} 列 · {}",
            i / cols + 1,
            i % cols + 1,
            tab.slots
                .get(i)
                .and_then(|x| x.as_ref())
                .map_or("空き", |x| x.name.as_str())
        )
    };
    let cells = (tab.columns * tab.rows).max(tab.slots.len());
    let mut picker = col().w_full().gap(2.0).child(
        combo(
            "tile-move-combo",
            &label_of(target),
            t,
            move |s: &mut FridayUiState| {
                if let Some(TileDialog::MoveTile { slot, target, open }) = s.tile_dialog {
                    s.tile_dialog = Some(TileDialog::MoveTile {
                        slot,
                        target,
                        open: !open,
                    });
                }
            },
        )
        .w_full(),
    );
    if open {
        let mut list = col()
            .key("tile-move-list")
            .role("listbox")
            .label("移動先のマス")
            .w_full()
            .max_h(160.0)
            .scroll(ScrollSpec::default())
            .scroll_edge_fade(12.0);
        for i in 0..cells {
            let on = i == target;
            list = list.child(
                row()
                    .key(format!("tile-move-item-{i}"))
                    .role("option")
                    .label(label_of(i))
                    .checked(on)
                    .w_full()
                    .h(28.0)
                    .px(8.0)
                    .center_y()
                    .radius(dim::RADIUS_POPOVER_ROW)
                    .continuous_corners()
                    .fill(if on { t.selection } else { Color::TRANSPARENT })
                    .hover(t.row_hover)
                    .on_press(move |s: &mut FridayUiState| {
                        if let Some(TileDialog::MoveTile { slot, .. }) = s.tile_dialog {
                            s.tile_dialog = Some(TileDialog::MoveTile {
                                slot,
                                target: i,
                                open: false,
                            });
                        }
                    })
                    .child(
                        text(label_of(i))
                            .truncate()
                            .font(typo::row_subtitle())
                            .color(t.text_primary),
                    ),
            );
        }
        picker = picker.child(list);
    }
    let _ = slot;
    let body = col()
        .w_full()
        .gap(4.0)
        .child(field_caption("移動先のマス", t))
        .child(picker);
    let actions = row()
        .w_full()
        .gap(6.0)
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
    dialog_layer(s, "tile-move-dialog", "別のマスへ移動", body, actions, t)
}

/// Destructive confirmation with キャンセル as the default (first, accent-ringed) button.
fn confirm_dialog(
    s: &FridayUiState,
    title: String,
    message: String,
    ok: &str,
    t: &FridayTheme,
) -> El {
    let body = text(message)
        .w_full()
        .wrap()
        .font(typo::row_subtitle())
        .color(t.text_secondary);
    let actions = row()
        .w_full()
        .gap(6.0)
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
    dialog_layer(s, "tile-confirm", &title, body, actions, t)
}

fn confirm_delete_tile(s: &FridayUiState, slot: usize, t: &FridayTheme) -> El {
    let name = s
        .current_tile_tab()
        .and_then(|tab| tab.slots.get(slot).cloned().flatten())
        .map(|x| x.name)
        .unwrap_or_default();
    confirm_dialog(
        s,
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
        .map(|tab| {
            (
                tab.name.clone(),
                tab.slots.iter().filter(|x| x.is_some()).count(),
            )
        })
        .unwrap_or_default();
    // C# `RemovePageAsync` (TileWindow.xaml.cs:1318).
    let detail = if n == 0 {
        "このタブは空です。".to_owned()
    } else {
        format!("このタブの登録 {n} 件を解除します。元のファイルやフォルダは削除しません。")
    };
    confirm_dialog(
        s,
        format!("タブ「{name}」を削除しますか？"),
        detail,
        "タブを削除",
        t,
    )
}

#[cfg(test)]
mod tile_parity_tests {
    use super::*;
    use crate::root_view;
    use friday_core::models::FridayWindowKind;
    use rune::{Env, Runtime};

    fn render_tiles(s: FridayUiState) -> Runtime<FridayUiState> {
        let size = current_window_dip(&s);
        let mut rt = Runtime::new(s, root_view, size, Env::new(true, 1.0));
        rt.frame(0.0);
        rt
    }

    #[test]
    fn grid_uses_exact_cell_dims_and_tab_row_menu() {
        let mut s = FridayUiState::new();
        s.open_window(FridayWindowKind::TileLauncher);
        let rt = render_tiles(s);

        let elems = rt.elements();
        let cell0 = elems
            .iter()
            .find(|e| e.key.as_deref() == Some("tile-0") && !e.exiting)
            .expect("tile-0");
        let cell1 = elems
            .iter()
            .find(|e| e.key.as_deref() == Some("tile-1") && !e.exiting)
            .expect("tile-1");
        let (cw, ch) = TileSize::Standard.cell_dims();
        assert_eq!((cell0.rect[2].round(), cell0.rect[3].round()), (cw, ch));
        assert_eq!(
            (cell1.rect[0] - (cell0.rect[0] + cell0.rect[2])).round(),
            dim::TILE_BOARD_GAP
        );

        let titlebar = elems
            .iter()
            .find(|e| e.key.as_deref() == Some("tiles-titlebar") && !e.exiting)
            .expect("tiles-titlebar");
        let menu = elems
            .iter()
            .find(|e| e.key.as_deref() == Some("tiles-menu") && !e.exiting)
            .expect("tiles-menu");
        assert_eq!(titlebar.rect[3].round(), dim::TILE_TITLEBAR_HEIGHT);
        assert!(
            menu.rect[1] >= titlebar.rect[1] + titlebar.rect[3] - 1.0,
            "tiles-menu sits in the tab row below the titlebar: menu={:?} titlebar={:?}",
            menu.rect,
            titlebar.rect
        );
    }

    #[test]
    fn single_tab_hides_tab_close_and_context_menu_reflects_target_type() {
        let mut s = FridayUiState::new();
        s.open_window(FridayWindowKind::TileLauncher);
        s.backend.tile_tabs_mut().truncate(1);
        s.select_tile_tab(0);
        // Slot 0 = local file, slot 1 = web URL.
        s.backend.tile_tabs_mut()[0].slots[0] = Some(TileSlot {
            name: "Doc".to_owned(),
            path: r"C:\Work\doc.txt".to_owned(),
            icon: IconHint::FileExt("txt".to_owned()),
            folder: Some(false),
        });
        s.backend.tile_tabs_mut()[0].slots[1] = Some(TileSlot {
            name: "GitHub".to_owned(),
            path: "https://github.com".to_owned(),
            icon: IconHint::Browser,
            folder: Some(false),
        });
        s.open_tile_context(0, [80.0, 80.0]);
        let rt = render_tiles(s);
        let elems = rt.elements();
        assert!(
            !elems
                .iter()
                .any(|e| e.key.as_deref() == Some("tile-tab-close-0") && !e.exiting),
            "single tab must not show a close button"
        );
        assert!(
            elems
                .iter()
                .any(|e| e.key.as_deref() == Some("tile-ctx-reveal") && !e.exiting)
        );
        assert!(
            elems
                .iter()
                .any(|e| e.key.as_deref() == Some("tile-ctx-copy-path") && !e.exiting)
        );

        let mut s2 = rt.state;
        s2.open_tile_context(1, [160.0, 80.0]);
        let rt2 = render_tiles(s2);
        let elems2 = rt2.elements();
        assert!(
            !elems2
                .iter()
                .any(|e| e.key.as_deref() == Some("tile-ctx-reveal") && !e.exiting),
            "web URL tile omits 場所を開く"
        );
        let copy = elems2
            .iter()
            .find(|e| e.key.as_deref() == Some("tile-ctx-copy-path") && !e.exiting)
            .expect("copy url");
        assert_eq!(copy.label.as_deref(), Some("URL をコピー"));
    }

    fn center_of(rt: &Runtime<FridayUiState>, key: &str) -> (f32, f32) {
        let r = rt
            .elements()
            .iter()
            .find(|e| e.key.as_deref() == Some(key) && !e.exiting)
            .unwrap_or_else(|| panic!("{key}"))
            .rect;
        (r[0] + r[2] / 2.0, r[1] + r[3] / 2.0)
    }

    /// C# `CreateTileButton` drag: past `TileDragThreshold` a press on a registered tile drags it,
    /// the release over an empty cell moves it there (`TileBoard.Swap`), and the press is not
    /// also a click (nothing launches, the window stays).
    #[test]
    fn dragging_a_tile_onto_an_empty_cell_moves_it_without_launching() {
        let mut s = FridayUiState::new();
        s.open_window(FridayWindowKind::TileLauncher);
        let tab = s.current_tile_tab().expect("tab");
        let from = tab.slots.iter().position(Option::is_some).expect("filled");
        let to = tab.slots.iter().position(Option::is_none).expect("empty");
        let moved = tab.slots[from].clone();
        let mut rt = render_tiles(s);
        let (fx, fy) = center_of(&rt, &format!("tile-{from}"));
        let (tx, ty) = center_of(&rt, &format!("tile-{to}"));
        rt.pointer_move(fx, fy);
        rt.pointer_down(fx, fy);
        rt.frame(0.016);
        for step in 1..=10 {
            let k = step as f32 / 10.0;
            rt.pointer_move(fx + (tx - fx) * k, fy + (ty - fy) * k);
            rt.frame(0.016 * (step + 1) as f64);
        }
        rt.frame(0.25);
        rt.frame(0.30);
        rt.pointer_up(tx, ty);
        rt.frame(0.35);
        let tab = rt.state.current_tile_tab().expect("tab");
        assert_eq!(
            tab.slots[to], moved,
            "the dragged tile lands in the empty cell"
        );
        assert!(tab.slots[from].is_none(), "its old cell is left empty");
        assert!(
            !rt.state.hide_requested,
            "a drag is not a click: nothing launches"
        );
        assert!(rt.state.tile_drag.is_none());
    }

    /// C# `DragWatchTick`: a dragged tile resting on another tab for 500 ms switches to that tab,
    /// and the drop lands in that tab's cell (`TileBoard.Swap` across tabs).
    #[test]
    fn dragging_a_tile_onto_another_tab_switches_and_moves_it_there() {
        let mut s = FridayUiState::new();
        s.open_window(FridayWindowKind::TileLauncher);
        assert!(s.backend.tile_tabs().len() > 1, "the mock has a second tab");
        let tab = s.current_tile_tab().expect("tab");
        let from = tab.slots.iter().position(Option::is_some).expect("filled");
        let moved = tab.slots[from].clone();
        let mut rt = render_tiles(s);
        let (fx, fy) = center_of(&rt, &format!("tile-{from}"));
        let (bx, by) = center_of(&rt, "tile-tab-1");
        rt.pointer_move(fx, fy);
        rt.pointer_down(fx, fy);
        rt.frame(0.016);
        for step in 1..=10 {
            let k = step as f32 / 10.0;
            rt.pointer_move(fx + (bx - fx) * k, fy + (by - fy) * k);
            rt.frame(0.016 * (step + 1) as f64);
        }
        rt.frame(0.2);
        let over = |rt: &Runtime<FridayUiState>| rt.state.tile_drag.and_then(|d| d.over_tab);
        assert_eq!(over(&rt).map(|(t, _)| t), Some(1), "the drag is over tab 2");
        // Real time decides the 500 ms, so set the start of the wait instead of sleeping.
        let now = std::time::Instant::now();
        rt.update(move |s, tx| {
            s.tile_drag.as_mut().unwrap().over_tab = Some((1, now));
            s.tile_drag_tick(tx);
        });
        rt.frame(0.25);
        assert_eq!(rt.state.active_tile_tab, 0, "not before 500 ms");
        let earlier = now - std::time::Duration::from_millis(600);
        rt.update(move |s, tx| {
            s.tile_drag.as_mut().unwrap().over_tab = Some((1, earlier));
            s.tile_drag_tick(tx);
        });
        rt.frame(0.3);
        assert_eq!(rt.state.active_tile_tab, 1, "the hovered tab is shown");
        let to = rt
            .state
            .current_tile_tab()
            .and_then(|t| {
                (0..t.columns * t.rows).find(|i| t.slots.get(*i).is_none_or(Option::is_none))
            })
            .expect("an empty cell on tab 2");
        let (tx, ty) = center_of(&rt, &format!("tile-{to}"));
        for step in 1..=5 {
            let k = step as f32 / 5.0;
            rt.pointer_move(bx + (tx - bx) * k, by + (ty - by) * k);
            rt.frame(0.3 + 0.016 * step as f64);
        }
        rt.frame(0.5);
        rt.pointer_up(tx, ty);
        rt.frame(0.6);
        let tabs = rt.state.backend.tile_tabs();
        assert_eq!(tabs[1].slots[to], moved, "the tile moved to the other tab");
        assert!(tabs[0].slots[from].is_none(), "its old cell is left empty");
        assert!(!rt.state.hide_requested);
    }

    /// C# `_readOnly`: a tiles.json that cannot be read shows the status line, hides the ✕ / ＋
    /// and the empty-tab hint, and turns every edit into a no-op.
    #[test]
    fn read_only_tiles_ignore_edits() {
        let backend = friday_core::mock::MockBackend {
            simulate_tiles_read_only: true,
            ..friday_core::mock::MockBackend::new()
        };
        let mut s = FridayUiState::with_backend(Box::new(backend));
        s.open_window(FridayWindowKind::TileLauncher);
        s.add_tile_tab();
        assert_eq!(
            s.hud.as_ref().map(|h| h.message.as_str()),
            Some(crate::state::TILE_READ_ONLY_MESSAGE)
        );
        let before = s.backend.tile_tabs().to_vec();
        let filled = before[0]
            .slots
            .iter()
            .position(Option::is_some)
            .expect("filled");
        let empty = before[0]
            .slots
            .iter()
            .position(Option::is_none)
            .expect("empty");
        s.request_delete_tile(filled);
        s.open_tile_editor(empty);
        s.open_tile_grid_dialog();
        s.begin_tile_tab_add();
        s.activate_tile(empty);
        s.open_tile_context(empty, [10.0, 10.0]);
        assert!(!s.swap_tiles((0, filled), (0, empty)));
        assert!(s.tile_dialog.is_none() && s.tile_editor.is_none());
        assert!(s.tile_tab_rename.is_none() && s.tile_context.is_none());
        assert_eq!(s.backend.tile_tabs(), before.as_slice());
        let rt = render_tiles(s);
        let has = |key: &str| {
            rt.elements()
                .iter()
                .any(|e| e.key.as_deref().is_some_and(|k| k.starts_with(key)) && !e.exiting)
        };
        assert!(!has("tile-tab-close-") && !has("tile-tab-add"));
        assert!(has("tiles-status"));
    }

    /// C# `ChangeAsync`: a failed save keeps the old board and says why on the status bar.
    #[test]
    fn failed_tile_save_keeps_board_and_reports() {
        let saved = friday_core::mock::MockBackend::new().tile_tabs;
        let backend = friday_core::mock::MockBackend {
            simulate_tiles_save_error: Some("アクセスが拒否されました。".to_owned()),
            tiles_saved: Some(saved.clone()),
            ..friday_core::mock::MockBackend::new()
        };
        let mut s = FridayUiState::with_backend(Box::new(backend));
        s.open_window(FridayWindowKind::TileLauncher);
        let filled = saved[0].slots.iter().position(Option::is_some).unwrap();
        let empty = saved[0].slots.iter().position(Option::is_none).unwrap();
        assert!(!s.swap_tiles((0, filled), (0, empty)));
        assert_eq!(s.backend.tile_tabs(), saved.as_slice());
        assert_eq!(
            s.hud.as_ref().map(|h| (h.message.as_str(), h.is_error)),
            Some((
                "保存できません。変更は反映していません: アクセスが拒否されました。",
                true
            ))
        );
    }

    /// C# `ChangeAsync` ends with `SetStatus("")` and `OpenAsync` reports only failures: a saved
    /// change or a launch clears / leaves the status bar without a notice of its own.
    #[test]
    fn saved_changes_and_launches_show_no_notice() {
        let mut s = FridayUiState::new();
        s.open_window(FridayWindowKind::TileLauncher);
        let filled = s
            .current_tile_tab()
            .and_then(|t| t.slots.iter().position(Option::is_some))
            .expect("occupied tile");
        s.ctrl_held = true;
        activate_tile_and_maybe_hide(&mut s, filled);
        assert!(s.hud.is_none(), "a launch that works shows nothing");
        s.set_hud("前の通知", true);
        assert!(s.delete_tile(filled));
        assert!(s.hud.is_none(), "removing a tile clears the status bar");
    }

    #[test]
    fn occupied_tile_click_hides_unless_ctrl_held() {
        let mut s = FridayUiState::new();
        s.open_window(FridayWindowKind::TileLauncher);
        let filled = s
            .current_tile_tab()
            .and_then(|t| t.slots.iter().position(Option::is_some))
            .expect("occupied tile");

        s.ctrl_held = true;
        activate_tile_and_maybe_hide(&mut s, filled);
        assert!(!s.hide_requested, "Ctrl+click keeps Tile Launcher open");

        s.ctrl_held = false;
        activate_tile_and_maybe_hide(&mut s, filled);
        assert!(s.hide_requested, "plain click hides Tile Launcher");
    }
}
