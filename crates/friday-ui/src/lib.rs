//! Friday UI — Rune-based Design System, Main Palette (6 modes + Compact/Expanded + Menus/Dialogs/HUD),
//! Settings Window (20 categories + live search + pickers), Notes, and Window Switcher.

#![forbid(unsafe_code)]

pub mod glass;
pub mod glyphs;
pub mod image_zoom;
pub mod keycap;
pub mod keys;
pub mod motion;
pub mod palette;
pub mod rune_compat;
pub mod settings_view;
pub mod state;
pub mod tokens;
pub mod widgets;
pub mod windows_view;

#[cfg(test)]
mod audit_ui_tests;
#[cfg(test)]
mod icon_tests;
#[cfg(test)]
mod idle_tests;
#[cfg(test)]
mod parity_tests;
#[cfg(test)]
mod phase5_tests;
#[cfg(test)]
mod preview_tests;
#[cfg(test)]
mod scroll_tests;
#[cfg(test)]
mod settings_tests;
#[cfg(test)]
mod tests;

pub use state::FridayUiState;

use friday_core::models::FridayWindowKind;
use rune::{Cx, El, WindowBackdrop};

/// Friday theme for the current settings and system appearance; also applies Reduce Motion to
/// the window (`cx.reduced_motion`). Every per-window view resolves it the same way.
pub fn window_theme(state: &FridayUiState, cx: &mut Cx<FridayUiState>) -> tokens::FridayTheme {
    state.system_reduced_motion.set(cx.system_reduced_motion());
    cx.reduced_motion(state.reduced_motion());
    let st = state.backend.settings();
    let dark = st.is_dark(cx.system_dark());
    let mut theme = tokens::FridayTheme::resolve(dark, st.dark_palette, st.light_palette);
    // Live Acrylic needs an eligible Windows 11 surface with Transparency effects on.
    theme.acrylic_live =
        cx.window_backdrop_supported(WindowBackdrop::Acrylic) && !cx.system_reduced_transparency();
    // In-UI glass follows the same accessibility preferences (reaches the shader via `effect_data`,
    // so a change repaints the glass slots).
    theme.reduce_transparency = cx.system_reduced_transparency();
    theme.increase_contrast = cx.system_increased_contrast() || cx.system_contrast().is_some();
    theme
}

/// Main palette window view (a native window hosting only the palette).
pub fn palette_view(state: &FridayUiState, cx: &mut Cx<FridayUiState>) -> El {
    let theme = window_theme(state, cx).with_legible_inks();
    palette::view(state, &theme, cx)
}

/// Settings window view.
pub fn settings_view(state: &FridayUiState, cx: &mut Cx<FridayUiState>) -> El {
    let theme = window_theme(state, cx);
    settings_view::view(state, &theme, cx)
}

/// Notes window view.
pub fn notes_view(state: &FridayUiState, cx: &mut Cx<FridayUiState>) -> El {
    let theme = window_theme(state, cx).with_legible_inks();
    windows_view::notes_view(state, &theme, cx)
}

/// Window Switcher window view.
pub fn switcher_view(state: &FridayUiState, cx: &mut Cx<FridayUiState>) -> El {
    let theme = window_theme(state, cx);
    windows_view::switcher_view(state, &theme, cx)
}

/// Root Rune view dispatching the active Friday surface (Palette / Settings / Notes /
/// Switcher) to its per-window view, so a single-window host and headless `--scene` snapshots
/// render exactly what an independent native window for that surface would.
pub fn root_view(state: &FridayUiState, cx: &mut Cx<FridayUiState>) -> El {
    match state.active_window {
        FridayWindowKind::Palette => palette_view(state, cx),
        FridayWindowKind::Settings => settings_view(state, cx),
        FridayWindowKind::Notes => notes_view(state, cx),
        FridayWindowKind::WindowSwitcher => switcher_view(state, cx),
    }
}
