//! Secondary Friday windows rendered inside Rune: Notes, Tile Launcher, and Window Switcher.
//! All three share the palette's window surface (Windows 11 Acrylic + blur, or opaque matte)
//! with a 1px window border.

mod notes;
mod switcher;
pub(crate) mod tiles;

pub use notes::notes_view;
pub use switcher::SwitcherSession;
pub use switcher::{WINDOW_THUMB_TRACE, switcher_view};
pub use tiles::tiles_view;

use rune::{El, Transition, el};

use crate::state::FridayUiState;
use crate::tokens::{FridayTheme, dim};
use crate::widgets::window_surface;

/// Full-bleed window shell: Acrylic / opaque surface (per `settings.surface_material`), then `content`.
pub(crate) fn surface_window(
    key: &str,
    label: &str,
    s: &FridayUiState,
    t: &FridayTheme,
    content: El,
) -> El {
    window_surface(
        el().key(key.to_owned())
            .role("dialog")
            .label(label)
            .w_full()
            .h_full()
            .radius(dim::RADIUS_WINDOW)
            .clip_rounded(dim::RADIUS_WINDOW)
            .transition(Transition::none())
            .instant_changes(),
        s,
        t,
    )
    .child(
        content
            .w_full()
            .h_full()
            .radius(dim::RADIUS_WINDOW)
            .continuous_corners()
            .border(1.0, t.panel_border),
    )
}
