//! Window Switcher (750×440, Alt+Tab): 3-column cards with a 40px title band (16px icon, title,
//! number keycap) over a thumbnail, a 3px neutral-accent ring offset outward on the selected card,
//! and a footer with the page indicator plus key hints (Tab / ←→ / ↵ / Esc).

use friday_core::models::{ItemKind, SwitcherWindowItem};
use rune::{Color, Cx, El, SurfaceFit, col, el, row, spacer, text};

use super::surface_window;
use crate::glyphs;
use crate::keycap::{KeycapKind, keycap};
use crate::keys::SWITCHER_COLUMNS;
use crate::palette::rows::os_icon;
use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, tile_tone_color, typo};
use crate::widgets::{glyph, hairline};

const PAGE_ROWS: usize = 2;
const PER_PAGE: usize = SWITCHER_COLUMNS * PAGE_ROWS;
const RING: f32 = 3.0;

pub fn switcher_view(s: &FridayUiState, t: &FridayTheme, _cx: &mut Cx<FridayUiState>) -> El {
    let wins = s.backend.switcher_windows();
    let n = wins.len();
    let sel = s.switcher_selected.min(n.saturating_sub(1));
    let page = sel / PER_PAGE;
    let pages = n.div_ceil(PER_PAGE).max(1);

    let mut grid = col()
        .key("switcher-grid")
        .role("listbox")
        .label("ウィンドウ")
        .w_full()
        .grow(1.0)
        .min_h(0.0)
        .px(20.0)
        .pt(18.0)
        .gap(16.0);
    if n == 0 {
        grid = grid.center().child(
            text("開いているウィンドウはありません")
                .key("switcher-empty")
                .font(typo::subtitle())
                .color(t.text_secondary),
        );
    }
    let start = page * PER_PAGE;
    for r in 0..PAGE_ROWS {
        let mut line = row().w_full().gap(16.0);
        let mut any = false;
        for c in 0..SWITCHER_COLUMNS {
            let idx = start + r * SWITCHER_COLUMNS + c;
            match wins.get(idx) {
                Some(w) => {
                    any = true;
                    line = line.child(card(s, idx, w, idx == sel, t));
                }
                None => line = line.child(el().grow(1.0).w(0.0)),
            }
        }
        if any {
            grid = grid.child(line);
        }
    }

    let footer = row()
        .key("switcher-footer")
        .w_full()
        .h(40.0)
        .px(16.0)
        .gap(14.0)
        .center_y()
        .child(
            text(format!("{} / {}", page + 1, pages))
                .key("switcher-page")
                .font(typo::row_trailing())
                .color(t.text_secondary),
        )
        .child(spacer())
        .child(hint(&["Tab"], "次へ", t))
        .child(hint(&["←", "→"], "移動", t))
        .child(hint(&["↵"], "切り替え", t))
        .child(hint(&["Esc"], "閉じる", t));

    let header = row()
        .key("switcher-header")
        .w_full()
        .h(36.0)
        .px(20.0)
        .center_y()
        .window_drag()
        .child(
            text("ウィンドウを切り替え")
                .font(typo::row_title_bold())
                .color(t.text_primary),
        )
        .child(spacer())
        .child(
            text(format!("{n} 個のウィンドウ"))
                .font(typo::subtitle())
                .color(t.text_tertiary),
        );

    let content = col()
        .key("switcher-content")
        .w_full()
        .h_full()
        .child(header)
        .child(grid)
        .child(hairline(t))
        .child(footer);
    let mut root = surface_window("switcher-root", "ウィンドウスイッチャー", s, t, content);
    if let Some(h) = &s.hud {
        root = root.child(crate::palette::overlays::hud_toast(h, false, t));
    }
    root
}

fn hint(keys: &[&str], label: &str, t: &FridayTheme) -> El {
    let mut r = row().gap(4.0).center_y();
    for k in keys {
        r = r.child(keycap(k, KeycapKind::Hint, t));
    }
    r.child(
        text(label.to_owned())
            .ml(2.0)
            .font(typo::subtitle())
            .color(t.text_secondary),
    )
}

fn card(
    s: &FridayUiState,
    idx: usize,
    w: &SwitcherWindowItem,
    selected: bool,
    t: &FridayTheme,
) -> El {
    let tone = tile_tone_color(w.tone);
    let app_icon_sized = |size: f32| match w
        .exe_path
        .as_deref()
        .and_then(|path| s.resolve_icon_pixels(ItemKind::Application, path, size))
    {
        Some(pixels) => os_icon(&pixels, size),
        None => el()
            .size(size, size)
            .radius(size / 4.0)
            .fill(tone)
            .center()
            .child(glyph(glyphs::APPLICATION, size * 0.75, fixed::TILE_GLYPH)),
    };
    let app_icon = app_icon_sized(16.0);
    let band = row()
        .w_full()
        .h(40.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .child(app_icon)
        .child(
            col()
                .grow(1.0)
                .min_w(0.0)
                .child(
                    text(w.title.as_str())
                        .w_full()
                        .truncate()
                        .font(typo::row_title())
                        .color(t.text_primary),
                )
                .child(
                    text(w.app_name.as_str())
                        .w_full()
                        .truncate()
                        .font(typo::preview_info())
                        .color(t.text_tertiary),
                ),
        )
        .child(keycap(&w.badge_key, KeycapKind::Standard, t));

    // Thumbnail frame keeps the window's aspect (at least 16:9) whether or not a capture exists,
    // so cards never jump when the live thumbnail lands.
    let ratio = (f32::from(w.aspect_ratio) / 100.0).clamp(1.0, 2.4);
    if let Some((pixels, _, _)) = s.window_thumbnail_pixels(&w.id) {
        let live = el()
            .key(format!("switch-thumb-{idx}"))
            .w_full()
            .aspect_ratio(ratio.max(16.0 / 9.0))
            .radius(dim::RADIUS_THUMB)
            .clip_rounded(dim::RADIUS_THUMB)
            .fill(Color::BLACK.alpha(if t.dark { 0.28 } else { 0.08 }))
            .child(
                el().trace_name(WINDOW_THUMB_TRACE)
                    .w_full()
                    .h_full()
                    .pixels_fit(&pixels, SurfaceFit::Fit),
            )
            .child(
                el().key(format!("switch-thumb-icon-{idx}"))
                    .pin(None, None, Some(6.0), Some(6.0))
                    .padding(3.0)
                    .radius(7.0)
                    .fill(t.menu_surface.alpha(0.85))
                    .child(app_icon_sized(20.0)),
            );
        return card_shell(idx, w, selected, t, band, live);
    }
    // No capture yet (or none available): tone-tinted mock window body.
    let mut mock = col()
        .w_full()
        .aspect_ratio(ratio.max(16.0 / 9.0))
        .radius(dim::RADIUS_THUMB)
        .clip_rounded(dim::RADIUS_THUMB)
        .linear_gradient(
            std::f32::consts::FRAC_PI_4,
            [(0.0, tone.alpha(0.55)), (1.0, tone.alpha(0.18))],
        )
        .padding(8.0)
        .gap(5.0)
        .child(
            el().w_full()
                .h(6.0)
                .radius(3.0)
                .fill(Color::WHITE.alpha(0.35)),
        );
    for frac in [0.8, 0.6, 0.7] {
        mock = mock.child(
            el().w_frac(frac)
                .h(4.0)
                .radius(2.0)
                .fill(Color::WHITE.alpha(0.22)),
        );
    }

    card_shell(idx, w, selected, t, band, mock)
}

/// `trace_name` of a live window thumbnail (lets tests find it in the element tree).
pub const WINDOW_THUMB_TRACE: &str = "window-thumbnail";

/// Card frame: title band over `thumb`, with the outward selection ring.
fn card_shell(
    idx: usize,
    w: &SwitcherWindowItem,
    selected: bool,
    t: &FridayTheme,
    band: El,
    thumb: El,
) -> El {
    let inner = col()
        .w_full()
        .radius(dim::RADIUS_CARD)
        .clip_rounded(dim::RADIUS_CARD)
        .fill(t.card_fill)
        .border(1.0, t.card_stroke)
        .child(band)
        .child(el().w_full().px(10.0).pb(10.0).child(thumb));

    // The ring sits RING px outside the card: the wrapper reserves the space so layout never shifts.
    el().key(format!("switch-card-{idx}"))
        .role("option")
        .label(format!("{}（{}）", w.title, w.app_name))
        .checked(selected)
        .focusable(true)
        .grow(1.0)
        .w(0.0)
        .padding(RING)
        .radius(dim::RADIUS_CARD + RING)
        .border(
            RING,
            if selected {
                t.neutral_accent
            } else {
                Color::TRANSPARENT
            },
        )
        .on_press(move |s: &mut FridayUiState| {
            s.activate_switcher_window(idx);
        })
        .child(inner)
}
