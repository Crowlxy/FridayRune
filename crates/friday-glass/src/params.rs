//! GPU uniform layout and high-level Liquid Glass parameters driven by Friday's theme & settings.

use bytemuck::{Pod, Zeroable};
use friday_core::settings::{DarkPalette, FridaySettings, LightPalette, LiquidGlassQuality};

/// High-level state extracted from the application state each frame for `LiquidGlassCompositor`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GlassRenderConfig {
    pub enabled: bool,
    pub desktop_refraction: bool,
    pub dark: bool,
    pub tint_rgb: [f32; 3],
    pub solid_rgb: [f32; 3],
    /// 0.0..=1.0 overall density (Friday `glass_density / 100.0`).
    pub density: f32,
    /// 0.0..=1.0 refraction / bevel lens strength.
    pub refraction: f32,
    /// 0.0..=1.0 Cauchy chromatic dispersion strength.
    pub dispersion: f32,
    /// Logical corner radius in points (Friday panel = 8.0 or continuous 10.0).
    pub corner_radius: f32,
    pub quality: LiquidGlassQuality,
    /// Window currently visible on screen (when false, desktop capture MUST pause).
    pub window_visible: bool,
    /// Animation clock in seconds (subtle light response).
    pub time: f32,
    /// Optional pointer position in device pixels for subtle interactive rim sheen.
    pub pointer_px: [f32; 2],
    pub pointer_active: bool,
}

impl Default for GlassRenderConfig {
    fn default() -> Self {
        Self::from_settings(&FridaySettings::default(), true, true, 0.0, None)
    }
}

impl GlassRenderConfig {
    pub fn from_settings(
        settings: &FridaySettings,
        system_dark: bool,
        window_visible: bool,
        time: f32,
        pointer_px: Option<[f32; 2]>,
    ) -> Self {
        let dark = settings.is_dark(system_dark);
        let (tint_rgb, solid_rgb) = if dark {
            match settings.dark_palette {
                DarkPalette::Default => ([0.125, 0.125, 0.135], [0.125, 0.125, 0.125]),
                DarkPalette::Midnight => ([0.055, 0.102, 0.180], [0.063, 0.110, 0.188]),
                DarkPalette::Forest => ([0.059, 0.125, 0.098], [0.067, 0.129, 0.102]),
                DarkPalette::Plum => ([0.133, 0.075, 0.169], [0.141, 0.082, 0.188]),
            }
        } else {
            match settings.light_palette {
                LightPalette::Default => ([0.955, 0.960, 0.970], [0.953, 0.953, 0.953]),
                LightPalette::Mist => ([0.855, 0.905, 0.960], [0.922, 0.945, 0.973]),
                LightPalette::Sage => ([0.860, 0.920, 0.870], [0.918, 0.953, 0.918]),
                LightPalette::Lavender => ([0.900, 0.880, 0.960], [0.941, 0.929, 0.973]),
            }
        };
        Self {
            enabled: settings.liquid_glass_enabled,
            desktop_refraction: settings.desktop_refraction_enabled,
            dark,
            tint_rgb,
            solid_rgb,
            density: (settings.glass_density / 100.0).clamp(0.0, 1.0),
            refraction: (settings.glass_refraction / 100.0).clamp(0.0, 1.0),
            dispersion: (settings.glass_dispersion / 100.0).clamp(0.0, 1.0),
            corner_radius: 10.0,
            quality: settings.glass_quality,
            window_visible,
            time,
            pointer_px: pointer_px.unwrap_or([-1000.0, -1000.0]),
            pointer_active: pointer_px.is_some(),
        }
    }
}

/// Packed GPU uniform block matching `shader.wgsl`'s `struct Uniforms` (16-byte aligned).
#[repr(C)]
#[derive(Clone, Copy, Debug, Pod, Zeroable)]
pub struct GlassUniforms {
    /// `[rect.x, rect.y, rect.w, rect.h]` in device pixels.
    pub rect: [f32; 4],
    /// `[viewport_w, viewport_h, scale, corner_radius_px]`.
    pub viewport: [f32; 4],
    /// `[thickness_px, bevel_px, ior, dispersion]`.
    pub optics: [f32; 4],
    /// `[frost_amount, density, dark_mode (0/1), srgb_blend (0/1)]`.
    pub material: [f32; 4],
    /// `[tint_r, tint_g, tint_b, rim_strength]`.
    pub tint: [f32; 4],
    /// `[solid_r, solid_g, solid_b, glass_enabled (0/1)]`.
    pub solid: [f32; 4],
    /// `[pointer_x, pointer_y, pointer_active (0/1), quality (0=High, 1=Balanced, 2=Reduced)]`.
    pub interact: [f32; 4],
    /// `[pyramid_levels, opacity, time, is_popover (0/1)]`.
    pub extra: [f32; 4],
    /// `[pass_origin_x, pass_origin_y, 0.0, 0.0]` in window device pixels (non-zero inside isolated layers).
    pub origin: [f32; 4],
}
