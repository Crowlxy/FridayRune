//! Shared Friday components: toggle switch, glyph buttons, badges, window / popover surfaces
//! (Windows 11 Acrylic or opaque), checkerboard alpha backing, and hairlines (DESIGN §2–§7).

use friday_core::settings::SurfaceMaterial;
use rune::{
    Color, El, KeyEvent, MaterialParams, Shape, SystemMaterial, TextEdit, Tx, canvas, col, el, row,
    text, text_input,
};

use crate::state::FridayUiState;
use crate::tokens::{self, FridayTheme, dim, fixed, hex, typo};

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
        .press_scale(0.95)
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

/// Settings-row command button (C# Settings uses the WinUI `Button`: a filled, stroked face with
/// primary text, e.g. 「更新を確認」 / 「開く」 in the guide's 情報 page). Same face as [`combo`]
/// so a row's trailing controls read as one family.
pub fn settings_button(
    key: impl Into<String>,
    label: &str,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    settings_button_face(key, label, t)
        .focusable(true)
        .hover(t.row_hover)
        .press_scale(0.97)
        .on_press(action)
}

/// [`settings_button`], or its disabled face when `enabled` is false (C# `IsPrimaryButtonEnabled`
/// / `Button.IsEnabled`).
pub fn settings_button_enabled(
    key: impl Into<String>,
    label: &str,
    enabled: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    if enabled {
        settings_button(key, label, t, action)
    } else {
        settings_button_disabled(key, label, t)
    }
}

/// [`settings_button`] that can't be pressed now (C# `Button.IsEnabled = false`): the same face
/// dimmed, no hover or press, out of the focus order.
pub fn settings_button_disabled(key: impl Into<String>, label: &str, t: &FridayTheme) -> El {
    settings_button_face(key, label, t)
        .disabled(true)
        .opacity(0.45)
}

/// The [`settings_button`] face without behaviour, for buttons that add a trailing child
/// (e.g. an `Esc` keycap).
pub fn settings_button_face(key: impl Into<String>, label: &str, t: &FridayTheme) -> El {
    row()
        .key(key.into())
        .role("button")
        .label(label)
        .h(28.0)
        .px(12.0)
        .center_y()
        .radius(7.0)
        .continuous_corners()
        .fill(tokens::raised_fill(t))
        .border(1.0, tokens::raised_stroke(t))
        .shadow(
            1.0,
            2.0,
            Color::BLACK.alpha(if t.dark { 0.22 } else { 0.06 }),
        )
        .no_window_drag()
        .child(text(label).font(typo::row_subtitle()).color(t.text_primary))
}

/// Tactile 38×22 pill switch with Friday's neutral-accent "on" track (ADR-0149 — never blue):
/// a soft recessed track at rest, and a crisp 16px knob with a subtle drop shadow.
pub fn toggle_switch(
    key: impl Into<String>,
    label: &str,
    on: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let key = key.into();
    let knob = el()
        .key(format!("sw-knob-{key}"))
        .size(16.0, 16.0)
        .radius(8.0)
        .fill(Color::WHITE)
        .shadow(1.0, 3.0, Color::BLACK.alpha(0.28));
    let track = row()
        .size(38.0, 22.0)
        .radius(11.0)
        .px(3.0)
        .center_y()
        .fill(if on {
            t.neutral_accent
        } else {
            t.control_surface
        })
        .border(1.0, if on { t.neutral_accent } else { t.card_stroke });
    let track = if on {
        track.justify_end()
    } else {
        track.justify_start()
    };
    el().key(key)
        .role("switch")
        .label(label)
        .checked(on)
        .focusable(true)
        .no_window_drag()
        .animated_changes()
        .press_scale(0.95)
        .on_press(action)
        .child(track.child(knob))
}

/// Recessed track that holds concentric [`segment`]s (padding 3, radius 9 → segments radius 6).
pub fn segmented_track(key: impl Into<String>, label: &str, t: &FridayTheme) -> El {
    row()
        .key(key.into())
        .role("radiogroup")
        .label(label)
        .gap(2.0)
        .padding(3.0)
        .radius(9.0)
        .continuous_corners()
        .fill(tokens::recessed_fill(t))
        .border(1.0, t.card_stroke)
        .center_y()
}

/// One segment of a [`segmented_track`]: the active segment rises with a crisp raised face,
/// hairline edge and soft shadow; the rest stay flat with a gentle hover.
pub fn segment(
    key: impl Into<String>,
    content: El,
    label: &str,
    selected: bool,
    t: &FridayTheme,
    action: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    let mut s = el()
        .key(key.into())
        .role("radio")
        .label(label)
        .checked(selected)
        .focusable(true)
        .h(26.0)
        .min_w(40.0)
        .px(10.0)
        .radius(6.0)
        .continuous_corners()
        .center()
        .no_window_drag()
        .press_scale(0.97)
        .on_press(action)
        .child(content);
    s = if selected {
        s.fill(tokens::raised_fill(t))
            .border(1.0, tokens::raised_stroke(t))
            .shadow(
                1.0,
                2.0,
                Color::BLACK.alpha(if t.dark { 0.30 } else { 0.10 }),
            )
    } else {
        s.hover(t.row_hover)
    };
    s
}

pub(crate) fn window_command_icon(
    command: &friday_core::window_layout::WindowCommand,
    color: Color,
) -> El {
    let (x, y, w, h) = match command.short_id {
        "left-half" => (0.0, 0.0, 0.5, 1.0),
        "right-half" => (0.5, 0.0, 0.5, 1.0),
        "top-half" => (0.0, 0.0, 1.0, 0.5),
        "bottom-half" => (0.0, 0.5, 1.0, 0.5),
        "top-left-quarter" => (0.0, 0.0, 0.5, 0.5),
        "top-right-quarter" => (0.5, 0.0, 0.5, 0.5),
        "bottom-left-quarter" => (0.0, 0.5, 0.5, 0.5),
        "bottom-right-quarter" => (0.5, 0.5, 0.5, 0.5),
        "first-three-fourths" => (0.0, 0.0, 0.75, 1.0),
        "last-three-fourths" => (0.25, 0.0, 0.75, 1.0),
        "first-third" => (0.0, 0.0, 1.0 / 3.0, 1.0),
        "center-third" => (1.0 / 3.0, 0.0, 1.0 / 3.0, 1.0),
        "last-third" => (2.0 / 3.0, 0.0, 1.0 / 3.0, 1.0),
        "first-two-thirds" => (0.0, 0.0, 2.0 / 3.0, 1.0),
        "last-two-thirds" => (1.0 / 3.0, 0.0, 2.0 / 3.0, 1.0),
        "center-half" => (0.25, 0.0, 0.5, 1.0),
        "center-two-thirds" => (1.0 / 6.0, 0.0, 2.0 / 3.0, 1.0),
        "almost-maximize" => (0.05, 0.05, 0.9, 0.9),
        "reasonable-size" => (0.2, 0.2, 0.6, 0.6),
        "center" => (0.35, 0.25, 0.3, 0.5),
        _ => {
            return el().size(20.0, 20.0).center().child(glyph(
                window_command_glyph(command.glyph),
                20.0,
                color,
            ));
        }
    };
    el().size(20.0, 20.0)
        .child(
            el().size(16.0, 12.0)
                .pin(Some(2.0), Some(4.0), None, None)
                .radius(1.0)
                .border(1.0, color),
        )
        .child(
            el().size(12.0 * w, 8.0 * h)
                .pin(Some(4.0 + 12.0 * x), Some(6.0 + 8.0 * y), None, None)
                .fill(color),
        )
}

pub(crate) fn window_command_glyph(name: &str) -> &'static str {
    match name {
        "PanelLeft" => "\u{E8B1}",
        "PanelRight" => "\u{E8BE}",
        "SplitHorizontal" => "\u{EB5A}",
        "ArrowDown" => "\u{F149}",
        "ArrowUpLeft" => "\u{F1A1}",
        "ArrowUpRight" => "\u{F1A3}",
        "ArrowDownLeft" => "\u{F14B}",
        "ArrowDownRight" => "\u{F142}",
        "PanelLeftExpand" => "\u{E8BA}",
        "PanelRightContract" => "\u{E8C3}",
        "SplitVertical" => "\u{EB61}",
        "CenterHorizontal" => "\u{E2B9}",
        "FullScreenMaximize" => "\u{E685}",
        "ArrowMaximize" => "\u{F160}",
        "RectangleLandscape" => "\u{EA0A}",
        "AutofitHeight" => "\u{F8CD}",
        "AutofitWidth" => "\u{F8CE}",
        "ArrowMinimize" => "\u{F166}",
        "ArrowUndo" => "\u{F19A}",
        "FullScreenMinimize" => "\u{E688}",
        "ArrowLeft" => "\u{F15C}",
        "ArrowUp" => "\u{F19C}",
        "ArrowNext" => "\u{F16B}",
        "ArrowPrevious" => "\u{F16D}",
        "ArrowRight" => "\u{F182}",
        _ => "\u{EE5E}",
    }
}

/// Settings-style combo pill (`SettingsCombo`, height 28, radius 7) — a value and a crisp chevron.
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
        .pl(11.0)
        .pr(9.0)
        .gap(8.0)
        .center_y()
        .radius(7.0)
        .continuous_corners()
        .fill(tokens::raised_fill(t))
        .border(1.0, tokens::raised_stroke(t))
        .shadow(
            1.0,
            2.0,
            Color::BLACK.alpha(if t.dark { 0.22 } else { 0.06 }),
        )
        .hover(t.row_hover)
        .no_window_drag()
        .press_scale(0.97)
        .on_press(action)
        .child(text(value).font(typo::row_subtitle()).color(t.text_primary))
        .child(glyph(crate::glyphs::CHEVRON_DOWN, 12.0, t.text_secondary))
}

/// Upper bound for the Acrylic scrim alpha: at `alpha >= 1.0` Rune drops the material entirely.
const MAX_SCRIM_ALPHA: f32 = 0.96;

/// Scrim alpha over the live Acrylic blur, calibrated from `acrylic_opacity` (0…100).
/// Default 52 → 0.62 (dark) / 0.74 (light): calm and legible over bright and dark wallpapers.
pub fn acrylic_scrim_alpha(opacity: f32, dark: bool) -> f32 {
    let o = (opacity / 100.0).clamp(0.0, 1.0);
    let a = if dark {
        0.30 + 0.62 * o
    } else {
        0.45 + 0.56 * o
    };
    a.min(MAX_SCRIM_ALPHA)
}

/// Scrim alpha when no live blur sits under it (headless renders, Transparency effects off,
/// unsupported surfaces): dense enough to read as a calm matte panel, still `< 1.0`.
const FALLBACK_SCRIM_ALPHA: f32 = 0.94;

/// Window surface for translucent Friday windows (Palette / Notes / Tiles / Switcher).
///
/// - `Acrylic`: Windows 11 native Acrylic (`SystemMaterial::Popover`, HostBackdropBrush) tinted with
///   the palette's `acrylic_tint`, plus a translucent scrim (`alpha < 1.0`). Where the OS cannot
///   draw the blur (`FridayTheme::acrylic_live == false`) the scrim densifies to stay legible.
/// - `Opaque`: `surface_solid` at `alpha == 1.0` — no behind-window blur is requested.
///
/// Both keep the 1px `panel_border` and continuous corners.
pub fn window_surface(base: El, s: &FridayUiState, t: &FridayTheme) -> El {
    window_surface_with(base, s, t, SurfaceDensity::Standard)
}

/// How much scrim the window surface lays over the live Acrylic blur.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SurfaceDensity {
    /// Palette, Notes, Settings: the calibrated scrim (`acrylic_scrim_alpha`).
    Standard,
    /// Window Switcher and Tile Launcher: a thin veil so the desktop stays visible behind the
    /// board (`materials.md`: thinner materials keep more of the surrounding context visible).
    Airy,
}

impl SurfaceDensity {
    /// Share of the standard scrim and luminosity blend that stays on the surface.
    const fn scrim_scale(self) -> f32 {
        match self {
            Self::Standard => 1.0,
            Self::Airy => AIRY_SCRIM_SCALE,
        }
    }

    const fn luminosity_scale(self) -> f32 {
        match self {
            Self::Standard => 1.0,
            Self::Airy => AIRY_LUMINOSITY_SCALE,
        }
    }
}

/// `Airy` keeps ~55 % of the standard scrim (default 0.62 dark → 0.34, 0.74 light → 0.41) and
/// ~60 % of the luminosity blend, so the live blur carries the surface rather than a tint.
const AIRY_SCRIM_SCALE: f32 = 0.55;
const AIRY_LUMINOSITY_SCALE: f32 = 0.6;

/// [`window_surface`] with an explicit [`SurfaceDensity`]; `Opaque` ignores the density.
pub fn window_surface_with(
    base: El,
    s: &FridayUiState,
    t: &FridayTheme,
    density: SurfaceDensity,
) -> El {
    let st = s.backend.settings();
    let base = base.continuous_corners();
    match st.surface_material {
        SurfaceMaterial::Acrylic => {
            let o = (st.acrylic_opacity / 100.0).clamp(0.0, 1.0);
            let lum = (st.acrylic_luminosity / 100.0).clamp(0.0, 1.0) * density.luminosity_scale();
            let mut alpha = acrylic_scrim_alpha(st.acrylic_opacity, t.dark) * density.scrim_scale();
            if !t.acrylic_live {
                alpha = alpha.max(FALLBACK_SCRIM_ALPHA);
            }
            base.fill(t.acrylic_tint.alpha(alpha)).system_material_with(
                SystemMaterial::Popover,
                MaterialParams::new()
                    .tint(t.acrylic_tint)
                    .tint_opacity(o)
                    .luminosity_opacity(lum)
                    .saturation(1.1),
            )
        }
        SurfaceMaterial::Opaque => base.fill(t.surface_solid),
    }
}

/// Opaque colour of the window surface (the Acrylic tint or the matte fill), for veils that
/// imitate a fade over the surface without isolating a layer.
pub fn surface_color(s: &FridayUiState, t: &FridayTheme) -> Color {
    match s.backend.settings().surface_material {
        SurfaceMaterial::Acrylic => t.acrylic_tint.alpha(1.0),
        SurfaceMaterial::Opaque => t.surface_solid.alpha(1.0),
    }
}

/// Elevated popover shell (Ctrl+K actions, left menu, type filter, notes switcher): THICK Liquid
/// Glass over the live palette rows (refraction, blur, razor rim and the shader's own coloured
/// drop shadow), 14px outer radius with a 5px inset so rows built by callers use the concentric
/// 9px radius. The wrapper stays unclipped so the glass shadow can spill past its edge.
pub fn popover_shell(key: &str, width: f32, t: &FridayTheme, content: El) -> El {
    crate::glass::glass_surface(
        el().key(key.to_owned())
            .role("menu")
            .w(width)
            .no_window_drag(),
        format!("{key}-glass"),
        crate::glass::Glass::Menu,
        dim::RADIUS_POPOVER,
        t,
        0.0,
        col().w_full().child(content),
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

/// Recessed single-line field (28px, 7px continuous corners) bound to a `TextEdit` the state
/// hands out through `edit`; Enter runs `submit`, other keys reach the window's key router.
pub fn form_field(
    key: impl Into<String>,
    label: &str,
    placeholder: &str,
    value: &TextEdit,
    t: &FridayTheme,
    edit: impl for<'a> Fn(&'a mut FridayUiState) -> &'a mut TextEdit + 'static,
    submit: impl Fn(&mut FridayUiState) + 'static,
) -> El {
    form_field_tx(key, label, placeholder, value, t, edit, move |s, _| {
        submit(s)
    })
}

/// [`form_field`] whose Enter handler also gets the `Tx` (e.g. to move the focus on).
pub fn form_field_tx(
    key: impl Into<String>,
    label: &str,
    placeholder: &str,
    value: &TextEdit,
    t: &FridayTheme,
    edit: impl for<'a> Fn(&'a mut FridayUiState) -> &'a mut TextEdit + 'static,
    submit: impl Fn(&mut FridayUiState, &mut Tx) + 'static,
) -> El {
    let key = key.into();
    row()
        .key(format!("{key}-box"))
        .grow(1.0)
        .min_w(0.0)
        .h(28.0)
        .px(9.0)
        .center_y()
        .radius(7.0)
        .continuous_corners()
        .fill(tokens::recessed_fill(t))
        .border(
            1.0,
            if value.focused {
                t.neutral_accent
            } else {
                t.card_stroke
            },
        )
        .no_window_drag()
        .child(
            text_input(value, typo::row_subtitle())
                .key(key)
                .label(label)
                .single_line()
                .grow(1.0)
                .min_w(0.0)
                .color(t.text_primary)
                .placeholder(placeholder, t.text_tertiary)
                .on_edit(edit)
                .on_submit(move |s: &mut FridayUiState, tx: &mut Tx| submit(s, tx))
                .on_input_key(|s: &mut FridayUiState, ev: &KeyEvent, tx: &mut Tx| {
                    s.handle_key(ev, tx)
                }),
        )
}
