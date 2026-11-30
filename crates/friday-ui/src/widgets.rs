//! Shared Friday components: toggle switch, glyph buttons, badges, popover glass shell,
//! checkerboard alpha backing, and hairlines (DESIGN §2–§7).

use friday_glass::MARK_POPOVER_GLASS;
use rune::{Color, El, Shape, canvas, col, effect, el, row, text};

use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim, fixed, hex, typo};

pub type Action = Box<dyn Fn(&mut FridayUiState) + 'static>;

/// Full-width 1px separator (`SeparatorBrush`).
pub fn hairline(t: &FridayTheme) -> El {
    el().w_full().h(1.0).fill(t.separator)
}

/// Vertical 1px divider spanning its parent.
pub fn vline(t: &FridayTheme) -> El {
    el().w(1.0).h_full().fill(t.separator)
}

/// Friday glyph rendered on its own grid size (12/16/20/24/32 — ADR-0024).
pub fn glyph(g: &str, px: f32, color: Color) -> El {
    text(g).font(typo::glyph(px)).color(color)
}

/// `Badge` (radius 6, text 11) — e.g. 「式」「答え」「準備中」「モック」.
pub fn badge(label: &str, t: &FridayTheme) -> El {
    el().h(18.0)
        .px(6.0)
        .radius(6.0)
        .fill(t.control_surface)
        .center()
        .child(text(label).font(typo::badge()).color(t.text_secondary))
}

/// Badge with a semantic tint (success / warning / destructive).
pub fn tinted_badge(label: &str, color: Color) -> El {
    el().h(18.0)
        .px(6.0)
        .radius(6.0)
        .fill(color.alpha(0.16))
        .center()
        .child(text(label).font(typo::badge()).color(color))
}

/// Borderless 28px glyph button (`GlyphBarButton`): hover = row hover, active = selection.
pub fn glyph_button(
    key: impl Into<String>,
    g: &str,
    label: &str,
    active: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    el().key(key.into())
        .role("button")
        .label(label)
        .focusable(true)
        .size(28.0, 28.0)
        .radius(dim::RADIUS_ROW)
        .fill(if active {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .hover(t.row_hover)
        .center()
        .no_window_drag()
        .on_press(action)
        .child(glyph(
            g,
            16.0,
            if active {
                t.text_primary
            } else {
                t.text_secondary
            },
        ))
}

/// Text button with hover fill (`FooterButton` / `BarButton`, height 28, radius 6).
pub fn text_button(
    key: impl Into<String>,
    label: &str,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    row()
        .key(key.into())
        .role("button")
        .label(label)
        .focusable(true)
        .h(28.0)
        .px(8.0)
        .gap(6.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .hover(t.row_hover)
        .no_window_drag()
        .on_press(action)
        .child(
            text(label)
                .font(typo::row_subtitle())
                .color(t.text_secondary),
        )
}

/// OS-standard toggle switch with Friday's neutral-accent "on" track (ADR-0149 — never blue).
pub fn toggle_switch(
    key: impl Into<String>,
    label: &str,
    on: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let knob = el().size(12.0, 12.0).radius(6.0).fill(if on {
        t.on_neutral_accent
    } else {
        t.text_secondary
    });
    let track = row()
        .size(40.0, 20.0)
        .radius(10.0)
        .px(4.0)
        .center_y()
        .fill(if on {
            t.neutral_accent
        } else {
            Color::TRANSPARENT
        })
        .border(1.0, if on { t.neutral_accent } else { t.outline });
    let track = if on {
        track.justify_end()
    } else {
        track.justify_start()
    };
    el().key(key.into())
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .no_window_drag()
        .on_press(action)
        .child(track.child(knob))
}

/// Square segmented control (`InterfaceSizeSegment` / theme picker): selected = selection fill + outline.
pub fn segment(
    key: impl Into<String>,
    content: El,
    label: &str,
    selected: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    el().key(key.into())
        .role("radio")
        .label(label)
        .checked(selected)
        .focusable(true)
        .h(32.0)
        .min_w(40.0)
        .px(8.0)
        .radius(dim::RADIUS_CONTROL)
        .fill(if selected {
            t.selection
        } else {
            Color::TRANSPARENT
        })
        .border(1.0, if selected { t.outline } else { t.card_stroke })
        .hover(t.row_hover)
        .center()
        .no_window_drag()
        .on_press(action)
        .child(content)
}

/// Settings-style combo pill (`SettingsCombo`, height 28) — shows a value and a chevron.
pub fn combo(
    key: impl Into<String>,
    value: &str,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    row()
        .key(key.into())
        .role("combobox")
        .label(value)
        .focusable(true)
        .h(28.0)
        .px(10.0)
        .gap(8.0)
        .center_y()
        .radius(dim::RADIUS_CONTROL)
        .fill(t.control_surface)
        .border(1.0, t.card_stroke)
        .hover(t.row_hover)
        .no_window_drag()
        .on_press(action)
        .child(text(value).font(typo::row_subtitle()).color(t.text_primary))
        .child(glyph(crate::glyphs::CHEVRON_DOWN, 12.0, t.text_secondary))
}

/// Elevated popover shell with `MARK_POPOVER_GLASS` (higher-opacity frosted glass, ADR-0143).
pub fn popover_glass(key: &str, width: f32, t: &FridayTheme, content: El) -> El {
    el().key(key.to_owned())
        .role("menu")
        .w(width)
        .radius(dim::RADIUS_MENU)
        .clip_rounded(dim::RADIUS_MENU)
        .border(1.0, t.card_stroke)
        .shadow(
            12.0,
            28.0,
            Color::BLACK.alpha(if t.dark { 0.40 } else { 0.18 }),
        )
        .no_window_drag()
        .child(
            effect(MARK_POPOVER_GLASS)
                .key(format!("{key}-backdrop"))
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(dim::RADIUS_MENU),
        )
        .child(
            col()
                .w_full()
                .fill(t.menu_surface.alpha(0.78))
                .child(content),
        )
}

/// Checkerboard backing for colors with alpha (6px cells, DESIGN §6 clipboard color swatch).
pub fn checkerboard(w: f32, h: f32, cell: f32) -> El {
    let light = hex(0xFFFFFF);
    let dark = hex(0xCBCBCB);
    let mut shape = Shape::new().view_box(w, h).rect([0.0, 0.0, w, h], light);
    let cols = (w / cell).ceil() as usize;
    let rows = (h / cell).ceil() as usize;
    for r in 0..rows {
        for c in 0..cols {
            if (r + c) % 2 == 1 {
                let x = c as f32 * cell;
                let y = r as f32 * cell;
                shape = shape.rect([x, y, cell.min(w - x), cell.min(h - y)], dark);
            }
        }
    }
    canvas(shape).size(w, h)
}

/// Color swatch with checkerboard under translucent colors and a card-stroke edge.
pub fn color_swatch(rgba: [u8; 4], w: f32, h: f32, radius: f32, t: &FridayTheme) -> El {
    let [r, g, b, a] = rgba;
    let fill = crate::tokens::rgba(r, g, b, f32::from(a) / 255.0);
    let mut sw = el()
        .size(w, h)
        .radius(radius)
        .clip_rounded(radius)
        .border(1.0, t.card_stroke);
    if a < 255 {
        sw = sw.child(checkerboard(w, h, 6.0).pin(Some(0.0), Some(0.0), None, None));
    }
    sw.child(
        el().pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
            .fill(fill),
    )
}

/// Section label inside settings / menus (12 semibold, secondary).
pub fn caption(label: &str, t: &FridayTheme) -> El {
    text(label)
        .font(typo::settings_section())
        .color(t.text_secondary)
}

/// Amber warning strip (share disconnected / missing permission).
pub fn warning_strip(key: &str, message: &str, t: &FridayTheme) -> El {
    let c = crate::tokens::warning_text(t);
    row()
        .key(key.to_owned())
        .role("alert")
        .label(message)
        .w_full()
        .px(10.0)
        .py(7.0)
        .gap(8.0)
        .center_y()
        .radius(dim::RADIUS_ROW)
        .fill(fixed::WARNING.alpha(if t.dark { 0.14 } else { 0.16 }))
        .child(glyph(crate::glyphs::DANGER, 16.0, c))
        .child(
            text(message)
                .grow(1.0)
                .min_w(0.0)
                .truncate()
                .font(typo::subtitle())
                .color(c),
        )
}

/// Boxed actions helper so callers can store a heterogeneous list of press handlers.
pub fn action(f: impl Fn(&mut FridayUiState) + 'static) -> Action {
    Box::new(f)
}
