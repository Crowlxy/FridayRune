//! Friday Liquid Glass GPU rendering & Desktop-aware backdrop subsystem.
//!
//! Renders physically-based Liquid Glass (Snell refraction, bevel lens distortion,
//! Cauchy chromatic dispersion, 13-tap Jimenez blur pyramid, Fresnel specular rim,
//! and luminance-adaptive contrast tinting) inside Rune's `Compositor<S>` pipeline.

pub mod backdrop;
pub mod compositor;
#[cfg(target_os = "windows")]
pub mod desktop_win32;
pub mod params;

pub use backdrop::{BackdropFrame, BackdropStatus, DesktopBackdropManager, ScreenRect};
pub use compositor::{LiquidGlassCompositor, MARK_DESKTOP_GLASS, MARK_POPOVER_GLASS};
pub use params::{GlassRenderConfig, GlassUniforms};
