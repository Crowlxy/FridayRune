//! A visible palette at rest asks Rune's runtime for no frames: no animation track, loop,
//! virtual fill or spring keeps running once input stops. This guards the UI side only; the
//! live window host's own redraw loop (swap-chain alpha switch on a transparent window) is
//! outside what a headless runtime can see.

use friday_core::models::{ItemId, PaletteMode, SearchStatus};
use rune::{Env, Runtime};

use crate::{FridayUiState, root_view};

/// Frames the runtime still reports as animating, and the wakes the palette spring asked for,
/// in the last second of three at 180 Hz, with the app's per-frame `step_animations` hook run
/// as `friday-app`'s `poll` runs it.
fn idle_frames(setup: impl FnOnce(&mut FridayUiState)) -> (usize, usize) {
    let mut rt = Runtime::new(
        FridayUiState::new(),
        root_view,
        (750.0, 475.0),
        Env::new(true, 1.0),
    );
    rt.frame(0.0);
    rt.window_focus(true);
    rt.update(|s, _| setup(s));
    let (mut animating, mut spring_moving) = (0, 0);
    let dt = 1.0 / 180.0;
    for i in 0..540 {
        let now = f64::from(i) * dt;
        let mut moved = false;
        rt.update(|s, tx| moved = s.step_animations(now, tx));
        let anim = rt.frame(dt);
        if i >= 360 {
            animating += usize::from(anim);
            spring_moving += usize::from(moved);
        }
    }
    (animating, spring_moving)
}

fn many_results(s: &mut FridayUiState, n: usize) {
    let base = s
        .search_page
        .items
        .first()
        .or(s.search_page.fallbacks.first())
        .cloned()
        .expect("mock results");
    s.search_page.items = (0..n)
        .map(|i| {
            let mut it = base.clone();
            it.id = ItemId(format!("idle-{i}"));
            it.title = format!("idle_{i}.rs");
            it.arguments.clear();
            it
        })
        .collect();
    s.search_page.status = SearchStatus::Ready;
    s.generation += 1;
}

#[test]
fn visible_idle_palette_requests_no_frames() {
    let cases: [(&str, PaletteMode, &str); 6] = [
        ("launcher-empty", PaletteMode::Launcher, ""),
        ("launcher-query", PaletteMode::Launcher, "見積"),
        ("files-empty", PaletteMode::FileSearch, ""),
        ("files-200", PaletteMode::FileSearch, "*"),
        ("launcher-200", PaletteMode::Launcher, "*"),
        ("clipboard", PaletteMode::Clipboard, ""),
    ];
    for (name, mode, q) in cases {
        let (animating, spring) = idle_frames(|s| {
            s.push_mode(mode);
            if q == "*" {
                s.set_query("a");
                s.refresh_results();
                if s.search_page.items.is_empty() && s.search_page.fallbacks.is_empty() {
                    s.set_query("");
                    s.refresh_results();
                }
                many_results(s, 200);
            } else {
                s.set_query(q);
                s.refresh_results();
            }
        });
        assert_eq!(animating, 0, "{name}: runtime kept animating while idle");
        assert_eq!(spring, 0, "{name}: palette spring kept moving while idle");
    }
}
