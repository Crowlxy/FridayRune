//! One reusable timer thread per overlay (audit M03). A notice or toast used to spawn a fresh
//! OS thread for every show just to sleep and hide it; now each overlay owns a single lazily
//! spawned thread that waits on a `Condvar` for an updatable deadline. Scheduling again replaces
//! the deadline (and its generation), so only the newest show fires.

use std::sync::{Condvar, Mutex, PoisonError};
use std::time::{Duration, Instant};

struct TimerState {
    /// When to fire, and the generation passed to the callback then.
    due: Option<(Instant, u64)>,
    /// The thread was spawned (it lives, idle on the `Condvar`, for the rest of the process).
    running: bool,
}

pub struct DeadlineTimer {
    name: &'static str,
    fire: fn(u64),
    state: Mutex<TimerState>,
    wake: Condvar,
}

impl DeadlineTimer {
    /// `fire` runs on the timer thread with the generation of the deadline that came due.
    pub const fn new(name: &'static str, fire: fn(u64)) -> Self {
        Self {
            name,
            fire,
            state: Mutex::new(TimerState {
                due: None,
                running: false,
            }),
            wake: Condvar::new(),
        }
    }

    /// Fires `generation` after `after`, replacing any deadline not yet due.
    pub fn schedule(&'static self, after: Duration, generation: u64) {
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.due = Some((Instant::now() + after, generation));
        self.ensure_thread(&mut state);
        drop(state);
        self.wake.notify_one();
    }

    /// Spawns the timer thread unless it is already running (called with the state locked).
    fn ensure_thread(&'static self, state: &mut TimerState) {
        if state.running {
            return;
        }
        let spawned = std::thread::Builder::new()
            .name(self.name.to_owned())
            .spawn(move || self.run());
        match spawned {
            Ok(_) => state.running = true,
            Err(error) => {
                friday_backend::log_warn!("{} のタイマーを開始できません: {error}", self.name);
            }
        }
    }

    fn run(&'static self) {
        // If the callback panics (or the loop ever ends), the thread is gone: mark the timer
        // stopped so the next `schedule` spawns a fresh thread instead of waiting forever.
        let _running = RunningGuard(self);
        let mut state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
        loop {
            match state.due {
                None => {
                    state = self
                        .wake
                        .wait(state)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                Some((at, generation)) => {
                    let now = Instant::now();
                    if now >= at {
                        state.due = None;
                        drop(state);
                        (self.fire)(generation);
                        state = self.state.lock().unwrap_or_else(PoisonError::into_inner);
                    } else {
                        // Woken early when the deadline moved: the loop reads it again.
                        state = self
                            .wake
                            .wait_timeout(state, at - now)
                            .unwrap_or_else(PoisonError::into_inner)
                            .0;
                    }
                }
            }
        }
    }
}

/// Resets [`TimerState::running`] when the timer thread exits, unwinding included.
struct RunningGuard(&'static DeadlineTimer);

impl Drop for RunningGuard {
    fn drop(&mut self) {
        let mut state = self.0.state.lock().unwrap_or_else(PoisonError::into_inner);
        state.running = false;
        // A deadline scheduled while this thread was going down would otherwise wait for the
        // next `schedule`: hand it to a fresh thread.
        if state.due.is_some() {
            self.0.ensure_thread(&mut state);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    static FIRED: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    static TIMER: DeadlineTimer = DeadlineTimer::new("friday-test-timer", |generation| {
        FIRED.lock().unwrap().push(generation);
    });

    #[test]
    fn a_new_deadline_replaces_the_pending_one_and_the_thread_is_reused() {
        TIMER.schedule(Duration::from_millis(400), 1);
        TIMER.schedule(Duration::from_millis(40), 2);
        std::thread::sleep(Duration::from_millis(800));
        assert_eq!(*FIRED.lock().unwrap(), vec![2]);

        // A later deadline pushed out before it is due fires once, with the newest generation.
        TIMER.schedule(Duration::from_millis(40), 3);
        TIMER.schedule(Duration::from_millis(200), 4);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(*FIRED.lock().unwrap(), vec![2]);
        std::thread::sleep(Duration::from_millis(600));
        assert_eq!(*FIRED.lock().unwrap(), vec![2, 4]);
        assert!(TIMER.state.lock().unwrap().running);
    }

    static PANICS: Mutex<Vec<u64>> = Mutex::new(Vec::new());
    static PANICKY: DeadlineTimer = DeadlineTimer::new("friday-test-panicky-timer", |generation| {
        PANICS.lock().unwrap().push(generation);
        assert!(generation != 1, "callback panics on the first deadline");
    });

    #[test]
    fn a_panicking_callback_does_not_wedge_the_timer() {
        PANICKY.schedule(Duration::from_millis(20), 1);
        std::thread::sleep(Duration::from_millis(300));
        assert!(!PANICKY.state.lock().unwrap().running);
        PANICKY.schedule(Duration::from_millis(20), 2);
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(*PANICS.lock().unwrap(), vec![1, 2]);
        assert!(PANICKY.state.lock().unwrap().running);
    }
}
