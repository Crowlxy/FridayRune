//! Closes the Window Switcher once it has been hidden for a while.
//!
//! A hidden Switcher keeps its native window, swap chain and renderer so the next Alt+Tab is
//! instant. When it is the only thing that has drawn on the GPU (Alt+Tab-only sessions, the
//! Palette never opened) it also keeps the D3D12 device alive, which is the largest resident cost
//! the app has. Reopening within the grace period stays as fast as before; after it the window is
//! created again like on first use.

use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use friday_core::models::FridayWindowKind;

use crate::deadline_timer::DeadlineTimer;
use crate::{UI_WINDOWS, WINDOW_BRIDGE, sync_secondary_count};

/// How long a hidden Window Switcher is kept for the next Alt+Tab.
pub const SWITCHER_GRACE: Duration = Duration::from_secs(60);

/// Bumped on every show and hide: a deadline only counts while it is still the newest.
static GENERATION: AtomicU64 = AtomicU64::new(0);

static TIMER: DeadlineTimer = DeadlineTimer::new("friday-switcher-idle", fire);

/// The Switcher was just hidden: close it if it is still hidden after its grace period.
pub fn arm() {
    let next = GENERATION.fetch_add(1, Ordering::AcqRel) + 1;
    TIMER.schedule(SWITCHER_GRACE, next);
}

/// The Switcher is shown again: a deadline that has not fired yet no longer applies.
pub fn disarm() {
    GENERATION.fetch_add(1, Ordering::AcqRel);
}

/// Timer thread: hands the close to the UI thread, where the window registry lives.
fn fire(due: u64) {
    if GENERATION.load(Ordering::Acquire) != due {
        return;
    }
    let Some(handle) = WINDOW_BRIDGE
        .get()
        .and_then(|bridge| bridge.app_handle.lock().ok()?.clone())
    else {
        return;
    };
    handle.update_if(move |_, _| {
        // Shown again between the timer and this turn: keep it.
        if GENERATION.load(Ordering::Acquire) == due {
            close_hidden_switcher();
        }
        false
    });
}

/// UI thread: closes the hidden Switcher's window. Unlike a hide this destroys its native window,
/// swap chain and renderer; the next Alt+Tab opens a new one. A late close hook from this instance
/// finds the registry slot empty (or taken by the new window) and leaves it alone (M3).
fn close_hidden_switcher() {
    UI_WINDOWS.with(|cell| {
        let Ok(mut reg) = cell.try_borrow_mut() else {
            return;
        };
        if reg.switcher_visible {
            return;
        }
        let Some((app, _)) = reg.switcher.take() else {
            return;
        };
        reg.switcher_seq = 0;
        reg.release_switcher_glass = None;
        if let Some(hub) = reg.hub.as_ref() {
            hub.remove_waker(FridayWindowKind::WindowSwitcher);
        }
        sync_secondary_count(&reg);
        app.close();
    });
}
