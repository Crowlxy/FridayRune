//! Secondary Friday windows rendered inside Rune: Notes, Tile Launcher, and Window Switcher.
//! All three sit on `MARK_DESKTOP_GLASS` Liquid Glass with a 1px window border.

mod notes;
mod switcher;
mod tiles;

pub use notes::notes_view;
pub use switcher::switcher_view;
pub use tiles::tiles_view;

use friday_glass::MARK_DESKTOP_GLASS;
use rune::{El, effect, el};

use crate::tokens::{FridayTheme, dim};

/// Full-bleed Liquid Glass window shell: glass layer first, then `content`.
pub(crate) fn glass_window(key: &str, label: &str, t: &FridayTheme, content: El) -> El {
    el().key(key.to_owned())
        .role("dialog")
        .label(label)
        .w_full()
        .h_full()
        .radius(dim::RADIUS_WINDOW)
        .clip_rounded(dim::RADIUS_WINDOW)
        .child(
            effect(MARK_DESKTOP_GLASS)
                .key(format!("{key}-glass"))
                .pin(Some(0.0), Some(0.0), Some(0.0), Some(0.0))
                .radius(dim::RADIUS_WINDOW),
        )
        .child(
            content
                .w_full()
                .h_full()
                .radius(dim::RADIUS_WINDOW)
                .border(1.0, t.window_border),
        )
}
