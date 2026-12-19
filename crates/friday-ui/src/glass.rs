//! In-UI translucent Liquid Glass surfaces rendered by `friday-ui-glass` (rust-glass optics).
//!
//! A glass surface is an unclipped wrapper with two children:
//! 1. an `El::effect` slot pinned to the wrapper's edges (`effect_backdrop(true)`), which the
//!    `UiGlassCompositor` paints with refraction, blur, specular rim and its own soft
//!    coloured drop shadow, sampling the real palette rows already drawn behind it;
//! 2. the crisp content (text, icons, rows), clipped to the same continuous rounded rectangle.
//!
//! The wrapper carries no fill, border, shadow or opacity of its own: anything it paints would sit
//! under the glass, and a fade would isolate the subtree into a layer whose backdrop is empty.
//! Presence uses `Transition::none()` for the same reason; the slot fades itself
//! (`effect_applies_opacity`) so it keeps sampling the window throughout.

use friday_ui_glass::{
    GlassFlags, MARK_GLASS_CLEAR, MARK_GLASS_REGULAR, MARK_GLASS_THICK, pack_glass_data_flags,
};
use rune::{El, Transition, el};

use crate::tokens::FridayTheme;

/// Glass material, matched to `rust-glass`'s `Material` presets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Glass {
    /// Cards, pills, floating toolbars, preview stages, HUD toast.
    Regular,
    /// Elevated popovers and modals: Ctrl+K, left menu, filter, Quick Look, dialogs.
    Thick,
    /// Ultra-clear optical lens over vivid content (active segments, close pills).
    Clear,
    /// Menus, popovers, and confirm dialogs: THICK Liquid Glass optics with balanced
    /// frost so underlying rows/tiles subtly refract through without hurting text legibility
    /// (`liquid-glass.md › Which variant`, Regular/Thick over text-heavy surfaces).
    Menu,
}

impl Glass {
    pub const fn mark(self) -> u32 {
        match self {
            Self::Regular => MARK_GLASS_REGULAR,
            Self::Thick | Self::Menu => MARK_GLASS_THICK,
            Self::Clear => MARK_GLASS_CLEAR,
        }
    }

    /// Neutral tint strength: Regular/Thick stay light so optical refraction and bevel volume stay
    /// vivid, while `Menu` carries enough frost over busy list rows that menu labels and keycaps
    /// never compete with underlying text (`liquid-glass.md › Which variant`, ADR-0056/0175).
    /// Dark glass carries a little more body than light (`materials.md`: thicker materials give
    /// better contrast for fine detail) so it reads as a slab over dark content rather than a film,
    /// still well short of an opaque fill; Clear stays untinted (highly translucent by design).
    pub fn tint(self, dark: bool) -> f32 {
        match (self, dark) {
            (Self::Thick, true) => 0.11,
            (Self::Thick, false) => 0.05,
            (Self::Regular, true) => 0.04,
            (Self::Regular, false) => 0.02,
            (Self::Clear, _) => 0.0,
            (Self::Menu, true) => 0.42,
            (Self::Menu, false) => 0.34,
        }
    }
}

/// Points past the rect the shader may paint its drop shadow (THICK: 28 × 1.8 + 12 + 4 ≈ 66).
pub const GLASS_BLEED: f32 = 66.0;

/// The glass effect slot alone, pinned to its parent's edges. Put it first among the parent's
/// children so the content paints on top of it.
pub fn glass_layer(
    key: impl Into<String>,
    kind: Glass,
    radius: f32,
    t: &FridayTheme,
    brightness: f32,
) -> El {
    el().key(key.into())
        .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
        .radius(radius)
        .continuous_corners()
        .effect(kind.mark())
        .effect_backdrop(true)
        .effect_applies_opacity(true)
        .effect_bleed(GLASS_BLEED)
        .effect_data(pack_glass_data_flags(
            radius,
            GlassFlags {
                dark: t.dark,
                reduce_transparency: t.reduce_transparency,
                increase_contrast: t.increase_contrast,
            },
            kind.tint(t.dark),
            brightness,
        ))
}

/// Turns `wrapper` into a glass surface: glass slot behind, `content` clipped on top.
/// `wrapper` keeps its own size, position, role, key and handlers.
pub fn glass_surface(
    wrapper: El,
    glass_key: impl Into<String>,
    kind: Glass,
    radius: f32,
    t: &FridayTheme,
    brightness: f32,
    content: El,
) -> El {
    wrapper
        .transition(Transition::none())
        .child(glass_layer(glass_key, kind, radius, t, brightness))
        .child(
            content
                .radius(radius)
                .continuous_corners()
                .clip_rounded(radius),
        )
}
