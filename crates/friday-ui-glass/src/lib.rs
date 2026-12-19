//! High-craft in-UI translucent Liquid Glass shader & Rune `Compositor` for Friday.
//!
//! Optical pipeline inspired by `MasterKPG/rust-glass` (MIT OR Apache-2.0):
//! - Continuous superellipse corner SDF (`sd_squircle`)
//! - Curved quarter-circle inner bevel + opposite outer refraction ring
//! - RGB chromatic dispersion along refractive shoulders
//! - Half-resolution tent-filter mip pyramid with hardware trilinear sampling (built on-GPU from Rune's
//!   in-window `EffectSite::backdrop` — zero DXGI capture, zero second GPU device, zero CPU readback)
//! - Vibrance boost, adaptive brightness range compression (`face_lo..face_hi`), ambient `light_spill`
//! - Razor-thin directional specular rim (`rim_width`), subtle `dark_edge` hairline, `inner_glow`,
//!   `inner_shadow`, and light-tinted colored drop shadow (`shadow_tint`)

#![deny(unsafe_code)]

pub mod compositor;

pub use compositor::{
    GlassFlags, GlassStateProvider, MARK_GLASS_CLEAR, MARK_GLASS_REGULAR, MARK_GLASS_THICK,
    UiGlassCompositor, pack_glass_data, pack_glass_data_flags,
};
