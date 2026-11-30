//! Friday UI — Rune-based Design System, Main Palette (6 modes + Compact/Expanded + Menus/Dialogs/HUD),
//! Settings Window (21 categories + live search + pickers), Notes, Tile Launcher, and Window Switcher.

#![forbid(unsafe_code)]

pub mod glyphs;
pub mod keycap;
pub mod keys;
pub mod palette;
pub mod settings_view;
pub mod state;
pub mod tokens;
pub mod widgets;
pub mod windows_view;

#[cfg(test)]
mod tests;

pub use state::FridayUiState;

use friday_core::models::FridayWindowKind;
use rune::{Cx, El};

/// Root Rune view dispatching the active Friday surface (Palette / Settings / Notes / Tiles / Switcher).
pub fn root_view(state: &FridayUiState, cx: &mut Cx<FridayUiState>) -> El {
    cx.reduced_motion(state.backend.settings.reduced_motion);
    let dark = state.backend.settings.is_dark(cx.system_dark());
    let theme = tokens::FridayTheme::resolve(
        dark,
        state.backend.settings.dark_palette,
        state.backend.settings.light_palette,
    );
    match state.active_window {
        FridayWindowKind::Palette => palette::view(state, &theme, cx),
        FridayWindowKind::Settings => settings_view::view(state, &theme, cx),
        FridayWindowKind::Notes => windows_view::notes_view(state, &theme, cx),
        FridayWindowKind::TileLauncher => windows_view::tiles_view(state, &theme, cx),
        FridayWindowKind::WindowSwitcher => windows_view::switcher_view(state, &theme, cx),
    }
}
