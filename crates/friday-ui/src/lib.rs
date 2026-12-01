//! Friday UI — Rune-based Design System, Main Palette (6 modes + Compact/Expanded + Menus/Dialogs/HUD),
//! Settings Window (21 categories + live search + pickers), Notes, Tile Launcher, and Window Switcher.

#![forbid(unsafe_code)]

pub mod glass;
pub mod glyphs;
pub mod keycap;
pub mod keys;
pub mod motion;
pub mod palette;
pub mod settings_view;
pub mod state;
pub mod tokens;
pub mod widgets;
pub mod windows_view;

#[cfg(test)]
mod icon_tests;
#[cfg(test)]
mod idle_tests;
#[cfg(test)]
mod phase5_tests;
#[cfg(test)]
mod preview_tests;
#[cfg(test)]
mod scroll_tests;
#[cfg(test)]
mod tests;

pub use state::FridayUiState;

use friday_core::models::FridayWindowKind;
use rune::{Cx, El, WindowBackdrop};

/// Root Rune view dispatching the active Friday surface (Palette / Settings / Notes / Tiles / Switcher).
pub fn root_view(state: &FridayUiState, cx: &mut Cx<FridayUiState>) -> El {
    let st = state.backend.settings();
    cx.reduced_motion(st.reduced_motion);
    let dark = st.is_dark(cx.system_dark());
    let mut theme = tokens::FridayTheme::resolve(dark, st.dark_palette, st.light_palette);
    // Live Acrylic needs an eligible Windows 11 surface with Transparency effects on.
    theme.acrylic_live =
        cx.window_backdrop_supported(WindowBackdrop::Acrylic) && !cx.system_reduced_transparency();
    match state.active_window {
        FridayWindowKind::Palette => palette::view(state, &theme, cx),
        FridayWindowKind::Settings => settings_view::view(state, &theme, cx),
        FridayWindowKind::Notes => windows_view::notes_view(state, &theme, cx),
        FridayWindowKind::TileLauncher => windows_view::tiles_view(state, &theme, cx),
        FridayWindowKind::WindowSwitcher => windows_view::switcher_view(state, &theme, cx),
    }
}
