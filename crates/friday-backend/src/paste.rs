//! Sending Ctrl+V to the window the palette was opened over (C# `Shell/Paster.cs`).
//!
//! The caller writes the clipboard and moves the foreground to the target while Friday is still
//! in front (Windows only lets the foreground app hand it on), then returns so the UI thread can
//! hide the palette. The keys go from a worker thread: after [`ACTIVATION_DELAY_MS`] for the
//! palette to hide and the target to take focus, after Alt / Shift / Win are let go, and only
//! while the target is still in front and the clipboard still holds what was written.
//!
//! Everything here but the Win32 port (in `win32.rs`) is platform-neutral and unit-tested.

use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Instant;

/// Time for the palette to hide and the target to accept keys (C# `ActivationDelay`).
pub const ACTIVATION_DELAY_MS: u64 = 80;
/// Poll interval while waiting for modifiers (C# `Task.Delay(15)`).
pub const MODIFIER_POLL_MS: u64 = 15;
/// How long to wait for Alt / Shift / Win to be let go (C# `ModifierWait`).
pub const MODIFIER_WAIT_MS: u64 = 600;
/// Keys per `SendInput` when deleting many characters; some apps drop longer runs (C# `KeyBatch`).
pub const KEY_BATCH: usize = 16;
/// Pause between batches (C# `KeyBatchInterval`).
pub const KEY_BATCH_INTERVAL_MS: u64 = 10;

/// `VK_SHIFT`.
pub const VK_SHIFT: u16 = 0x10;
/// `VK_CONTROL`.
pub const VK_CONTROL: u16 = 0x11;
/// `VK_MENU` (Alt).
pub const VK_MENU: u16 = 0x12;
/// `VK_BACK`.
pub const VK_BACK: u16 = 0x08;
/// `VK_V`.
pub const VK_V: u16 = 0x56;
/// `VK_LWIN`.
pub const VK_LWIN: u16 = 0x5B;
/// `VK_RWIN`.
pub const VK_RWIN: u16 = 0x5C;
/// `VK_LSHIFT`.
pub const VK_LSHIFT: u16 = 0xA0;
/// `VK_RSHIFT`.
pub const VK_RSHIFT: u16 = 0xA1;
/// `VK_LMENU` (left Alt).
pub const VK_LMENU: u16 = 0xA4;
/// `VK_RMENU` (right Alt / AltGr).
pub const VK_RMENU: u16 = 0xA5;

/// Modifiers a paste waits for, and releases when they stay down: with them Ctrl+V becomes
/// another command (Ctrl+Alt+V, Ctrl+Shift+V). Ctrl is not here: the paste presses it anyway, and
/// the palette shortcuts that paste (Ctrl+1..0, Ctrl+Shift+Enter) are still holding it.
///
/// Left and right keys are separate entries: a synthetic release of the generic `VK_MENU` /
/// `VK_SHIFT` does not release a held right-hand key, so each side is queried and released on its own.
pub const PASTE_MODIFIERS: [u16; 6] = [VK_LMENU, VK_RMENU, VK_LSHIFT, VK_RSHIFT, VK_LWIN, VK_RWIN];

/// Keys that `SendInput` must flag `KEYEVENTF_EXTENDEDKEY` (`0x0001`) for the event to reach the
/// right-hand key: right Alt and the Windows keys.
pub const fn needs_extended_flag(vk: u16) -> bool {
    matches!(vk, VK_RMENU | VK_LWIN | VK_RWIN)
}

/// One synthetic key press or release.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Key {
    pub vk: u16,
    pub up: bool,
}

impl Key {
    pub const fn down(vk: u16) -> Self {
        Self { vk, up: false }
    }

    pub const fn up(vk: u16) -> Self {
        Self { vk, up: true }
    }
}

/// The `SendInput` calls for one paste, in order (C# `SendPasteAsync`):
/// releases of the still-held modifiers (and of Ctrl when deleting, so Backspace is not
/// Ctrl+Backspace), the Backspaces beyond the last [`KEY_BATCH`] in batches, then the last
/// Backspaces and Ctrl+V together in one call.
pub fn paste_batches(held: &[u16], backspaces: usize) -> Vec<Vec<Key>> {
    let mut prefix: Vec<Key> = held.iter().map(|&vk| Key::up(vk)).collect();
    if backspaces > 0 {
        prefix.push(Key::up(VK_CONTROL));
    }
    let mut batches = Vec::new();
    if backspaces > KEY_BATCH {
        batches.push(std::mem::take(&mut prefix));
        let mut left = backspaces - KEY_BATCH;
        while left > 0 {
            let n = left.min(KEY_BATCH);
            batches.push(backspace_presses(n));
            left -= n;
        }
    }
    let mut last = prefix;
    last.extend(backspace_presses(backspaces.min(KEY_BATCH)));
    last.extend([
        Key::down(VK_CONTROL),
        Key::down(VK_V),
        Key::up(VK_V),
        Key::up(VK_CONTROL),
    ]);
    batches.push(last);
    batches
}

fn backspace_presses(count: usize) -> Vec<Key> {
    (0..count)
        .flat_map(|_| [Key::down(VK_BACK), Key::up(VK_BACK)])
        .collect()
}

/// What a paste needs from the system; the Win32 one is in `win32.rs`, tests use a fake.
pub trait PastePort {
    fn sleep_ms(&mut self, ms: u64);
    /// The key is physically down now (`GetAsyncKeyState`).
    fn key_down(&mut self, vk: u16) -> bool;
    /// The target window still exists and is in front, and the clipboard is unchanged.
    fn can_send(&mut self) -> bool;
    /// Sends the keys in one `SendInput`; `false` when not all were sent (UIPI blocks an
    /// elevated target).
    fn send(&mut self, keys: &[Key]) -> bool;
}

/// Waits, then sends the paste (with `backspaces` deletions first), checking the target before
/// every `SendInput`. Never gives up because a modifier is held: it releases it instead.
pub fn run_paste(port: &mut impl PastePort, backspaces: usize) -> Result<(), String> {
    port.sleep_ms(ACTIVATION_DELAY_MS);
    let mut waited = 0;
    while waited < MODIFIER_WAIT_MS && PASTE_MODIFIERS.iter().any(|&vk| port.key_down(vk)) {
        port.sleep_ms(MODIFIER_POLL_MS);
        waited += MODIFIER_POLL_MS;
    }
    let held: Vec<u16> = PASTE_MODIFIERS
        .iter()
        .copied()
        .filter(|&vk| port.key_down(vk))
        .collect();
    send_batches(port, &paste_batches(&held, backspaces))
}

/// Sends `batches` with [`KEY_BATCH_INTERVAL_MS`] between them, stopping when the target or the
/// clipboard changed.
pub fn send_batches(port: &mut impl PastePort, batches: &[Vec<Key>]) -> Result<(), String> {
    for (i, batch) in batches.iter().enumerate() {
        if i > 0 {
            port.sleep_ms(KEY_BATCH_INTERVAL_MS);
        }
        if !port.can_send() {
            return Err(
                "貼り付け先が前面にないか、クリップボードが変わったため貼り付けを中止しました"
                    .to_owned(),
            );
        }
        if !batch.is_empty() && !port.send(batch) {
            // An elevated target makes UIPI drop the keys; the text stays on the clipboard.
            return Err(
                "貼り付けのキーを送れませんでした（管理者として動いているアプリかもしれません）"
                    .to_owned(),
            );
        }
    }
    Ok(())
}

static IN_FLIGHT: AtomicUsize = AtomicUsize::new(0);
static LAST_FINISHED: Mutex<Option<Instant>> = Mutex::new(None);

/// A paste worker is still waiting or sending keys.
pub fn in_flight() -> bool {
    IN_FLIGHT.load(Ordering::Acquire) > 0
}

/// When the last paste worker finished.
pub fn last_finished_at() -> Option<Instant> {
    LAST_FINISHED.lock().ok().and_then(|t| *t)
}

/// Counts one paste as in flight from creation (on the caller's thread, so a caller that asks
/// right after starting a paste sees it) until drop (on the worker, when it is done).
struct Flight;

impl Flight {
    fn start() -> Self {
        IN_FLIGHT.fetch_add(1, Ordering::AcqRel);
        Self
    }
}

impl Drop for Flight {
    fn drop(&mut self) {
        if let Ok(mut t) = LAST_FINISHED.lock() {
            *t = Some(Instant::now());
        }
        IN_FLIGHT.fetch_sub(1, Ordering::AcqRel);
    }
}

/// Runs `job` on a worker thread, counted by [`in_flight`] until it returns. The count is taken
/// before this returns.
pub fn spawn(job: impl FnOnce() + Send + 'static) {
    let flight = Flight::start();
    let spawned = std::thread::Builder::new()
        .name("friday-paste".to_owned())
        .spawn(move || {
            let _flight = flight;
            job();
        });
    if let Err(err) = spawned {
        // The closure (and with it the flight) was dropped.
        crate::log_warn!("貼り付けのスレッドを開始できませんでした: {err}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Fake {
        slept: u64,
        /// Modifiers released after this many ms (`None`: never).
        held: Vec<(u16, Option<u64>)>,
        /// `can_send` answers, in order; missing ones are `true`.
        can_send: Vec<bool>,
        checks: usize,
        sent: Vec<Vec<Key>>,
        refuse: bool,
    }

    impl PastePort for Fake {
        fn sleep_ms(&mut self, ms: u64) {
            self.slept += ms;
        }
        fn key_down(&mut self, vk: u16) -> bool {
            self.held.iter().any(|&(k, until)| {
                k == vk && until.is_none_or(|until| self.slept < ACTIVATION_DELAY_MS + until)
            })
        }
        fn can_send(&mut self) -> bool {
            let ok = self.can_send.get(self.checks).copied().unwrap_or(true);
            self.checks += 1;
            ok
        }
        fn send(&mut self, keys: &[Key]) -> bool {
            self.sent.push(keys.to_vec());
            !self.refuse
        }
    }

    const CTRL_V: [Key; 4] = [
        Key::down(VK_CONTROL),
        Key::down(VK_V),
        Key::up(VK_V),
        Key::up(VK_CONTROL),
    ];

    #[test]
    fn plain_paste_is_one_ctrl_v() {
        assert_eq!(paste_batches(&[], 0), vec![CTRL_V.to_vec()]);
    }

    #[test]
    fn held_modifiers_are_released_before_ctrl_v() {
        let batches = paste_batches(&[VK_LMENU, VK_LSHIFT], 0);
        assert_eq!(batches.len(), 1);
        assert_eq!(&batches[0][..2], &[Key::up(VK_LMENU), Key::up(VK_LSHIFT)]);
        assert_eq!(&batches[0][2..], &CTRL_V);
    }

    #[test]
    fn right_hand_modifiers_are_released_by_their_own_keys() {
        let mut port = Fake {
            held: vec![(VK_RMENU, None), (VK_RSHIFT, None), (VK_RWIN, None)],
            ..Fake::default()
        };
        run_paste(&mut port, 0).unwrap();
        assert_eq!(
            &port.sent[0][..3],
            &[Key::up(VK_RMENU), Key::up(VK_RSHIFT), Key::up(VK_RWIN)]
        );
        assert_eq!(&port.sent[0][3..], &CTRL_V);
        assert!(
            PASTE_MODIFIERS
                .iter()
                .all(|vk| ![VK_MENU, VK_SHIFT].contains(vk)),
            "the generic keys cannot release the right-hand ones"
        );
    }

    #[test]
    fn right_alt_and_windows_keys_are_released_as_extended_keys() {
        for vk in [VK_RMENU, VK_LWIN, VK_RWIN] {
            assert!(needs_extended_flag(vk), "{vk:#x}");
        }
        for vk in [VK_LMENU, VK_LSHIFT, VK_RSHIFT, VK_CONTROL, VK_V, VK_BACK] {
            assert!(!needs_extended_flag(vk), "{vk:#x}");
        }
    }

    #[test]
    fn backspaces_release_ctrl_first_and_share_the_ctrl_v_call() {
        let batches = paste_batches(&[], 3);
        assert_eq!(batches.len(), 1);
        let b = &batches[0];
        assert_eq!(b[0], Key::up(VK_CONTROL));
        assert_eq!(b[1..7].iter().filter(|k| k.vk == VK_BACK).count(), 6);
        assert_eq!(&b[7..], &CTRL_V);
    }

    #[test]
    fn many_backspaces_go_in_batches_of_16() {
        let batches = paste_batches(&[VK_SHIFT], 40);
        // prefix, 16, 8, then last 16 + Ctrl+V
        assert_eq!(batches.len(), 4);
        assert_eq!(batches[0], vec![Key::up(VK_SHIFT), Key::up(VK_CONTROL)]);
        assert_eq!(batches[1].len(), 32);
        assert_eq!(batches[2].len(), 16);
        assert_eq!(batches[3].len(), 32 + 4);
        let total: usize = batches
            .iter()
            .flatten()
            .filter(|k| k.vk == VK_BACK && !k.up)
            .count();
        assert_eq!(total, 40);
        assert_eq!(&batches[3][32..], &CTRL_V);
    }

    #[test]
    fn waits_for_released_modifiers_then_pastes() {
        let mut port = Fake {
            held: vec![(VK_LMENU, Some(100))],
            ..Fake::default()
        };
        run_paste(&mut port, 0).unwrap();
        assert_eq!(port.sent, vec![CTRL_V.to_vec()]);
        assert!(port.slept >= ACTIVATION_DELAY_MS + 100);
        assert!(port.slept < ACTIVATION_DELAY_MS + MODIFIER_WAIT_MS);
    }

    #[test]
    fn modifier_still_held_after_wait_is_released_not_an_error() {
        let mut port = Fake {
            held: vec![(VK_LMENU, None)],
            ..Fake::default()
        };
        run_paste(&mut port, 0).unwrap();
        assert_eq!(port.slept, ACTIVATION_DELAY_MS + MODIFIER_WAIT_MS);
        assert_eq!(port.sent.len(), 1);
        assert_eq!(port.sent[0][0], Key::up(VK_LMENU));
        assert_eq!(&port.sent[0][1..], &CTRL_V);
    }

    #[test]
    fn held_ctrl_does_not_delay_or_block_the_paste() {
        let mut port = Fake {
            held: vec![(VK_CONTROL, None)],
            ..Fake::default()
        };
        run_paste(&mut port, 0).unwrap();
        assert_eq!(port.slept, ACTIVATION_DELAY_MS);
        assert_eq!(port.sent, vec![CTRL_V.to_vec()]);
    }

    #[test]
    fn target_lost_mid_way_stops_sending() {
        let mut port = Fake {
            can_send: vec![true, false],
            ..Fake::default()
        };
        assert!(run_paste(&mut port, 20).is_err());
        assert_eq!(port.sent.len(), 1, "only the first batch went out");
        let mut port = Fake {
            can_send: vec![false],
            ..Fake::default()
        };
        assert!(run_paste(&mut port, 0).is_err());
        assert!(port.sent.is_empty());
    }

    #[test]
    fn refused_send_is_an_error() {
        let mut port = Fake {
            refuse: true,
            ..Fake::default()
        };
        assert!(run_paste(&mut port, 0).is_err());
    }

    #[test]
    fn spawned_paste_is_in_flight_until_it_finishes() {
        let (release_tx, release_rx) = std::sync::mpsc::channel::<()>();
        let (done_tx, done_rx) = std::sync::mpsc::channel::<()>();
        let before = Instant::now();
        spawn(move || {
            let _ = release_rx.recv();
            let _ = done_tx.send(());
        });
        // Counted before `spawn` returned, even if the worker has not started.
        assert!(in_flight());
        release_tx.send(()).unwrap();
        done_rx.recv().unwrap();
        let deadline = Instant::now() + std::time::Duration::from_secs(5);
        while in_flight() && Instant::now() < deadline {
            std::thread::yield_now();
        }
        assert!(!in_flight());
        assert!(last_finished_at().is_some_and(|t| t >= before));
    }
}
