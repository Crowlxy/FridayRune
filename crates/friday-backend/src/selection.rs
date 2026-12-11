//! Selected text of another application through UI Automation (C# `Automation.Selection`,
//! audit H10): the focused element must belong to the target window's process and must not
//! be a password field; its TextPattern selection is read within a time budget.

use std::time::{Duration, Instant};

/// C# `SnippetSelection.QueryTimeout` × 2 (AI Actions waits twice the snippet budget).
pub const AI_ACTIONS_TIMEOUT: Duration = Duration::from_millis(400);

/// Argument that makes `friday.exe` print the selection of window `<hwnd>` and exit.
pub const CHILD_FLAG: &str = "--friday-read-selection";

/// Reads the selection of `hwnd`'s focused element, giving up after `budget`.
pub fn read(hwnd: isize, budget: Duration) -> Option<String> {
    #[cfg(windows)]
    {
        imp::read(hwnd, Instant::now(), budget)
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, budget, Instant::now());
        None
    }
}

/// Reads the selection in a child process (`friday.exe` with [`CHILD_FLAG`]), killed after
/// `budget`: UI Automation keeps its client threads and modules loaded for good, and a
/// provider that does not answer cannot stall the tray process.
pub fn read_isolated(hwnd: isize, budget: Duration) -> Option<String> {
    #[cfg(windows)]
    {
        use std::io::Read;
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let started = Instant::now();
        let exe = std::env::current_exe().ok()?;
        let mut child = Command::new(exe)
            .arg(CHILD_FLAG)
            .arg(hwnd.to_string())
            .arg(budget.as_millis().to_string())
            .env_remove("FRIDAY_BENCH_LOG")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .creation_flags(CREATE_NO_WINDOW)
            .spawn()
            .ok()?;
        const MAX_SELECTION_BYTES: u64 = 4 * 1024 * 1024;
        let stdout = child.stdout.take().expect("piped selection stdout");
        let (send, reader) = std::sync::mpsc::channel();
        if std::thread::Builder::new()
            .name("friday-selection-stdout".into())
            .spawn(move || {
                let mut bytes = Vec::new();
                let result = stdout.take(MAX_SELECTION_BYTES + 1).read_to_end(&mut bytes);
                let _ = send.send(result.map(|_| bytes));
            })
            .is_err()
        {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        }

        // The child's own budget is the same; this one also covers its start and stdout.
        let deadline = started + budget + Duration::from_millis(400);
        loop {
            match child.try_wait() {
                Ok(Some(status)) if status.success() => break,
                Ok(Some(_)) => return None,
                Ok(None) if Instant::now() < deadline => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Ok(None) | Err(_) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
        let bytes = reader
            .recv_timeout(deadline.saturating_duration_since(Instant::now()))
            .ok()?
            .ok()?;
        if bytes.len() as u64 > MAX_SELECTION_BYTES {
            return None;
        }
        let text = String::from_utf8(bytes).ok()?;
        (!text.is_empty()).then_some(text)
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, budget);
        None
    }
}

/// C# `SnippetSelection.QueryTimeout`: how long a snippet waits for the selection.
pub const SNIPPET_TIMEOUT: Duration = Duration::from_millis(200);

/// C# `SnippetSelection.ShowWait`: the head start the read gets before the palette shows (once
/// Friday is in front the focused element is Friday's).
pub const SHOW_HEAD_START: Duration = Duration::from_millis(15);

enum PrefetchState {
    Pending,
    Done(Option<String>),
    /// A snippet stopped waiting: later expansions use no selection right away.
    Abandoned,
}

/// The selection read in-process on a short-lived thread when the palette opens, for snippets
/// that use `{selection}` (C# `SelectionCapture`). Only users with such snippets start it, so
/// UI Automation is loaded only for them.
pub struct Prefetch {
    state: std::sync::Arc<(std::sync::Mutex<PrefetchState>, std::sync::Condvar)>,
}

impl Prefetch {
    /// Starts reading `hwnd`'s selection. `None` when no thread could start.
    pub fn start(hwnd: isize) -> Option<Self> {
        use std::sync::{Arc, Condvar, Mutex};

        let state = Arc::new((Mutex::new(PrefetchState::Pending), Condvar::new()));
        let shared = Arc::clone(&state);
        std::thread::Builder::new()
            .name("friday-snippet-selection".into())
            .spawn(move || {
                let text = read(hwnd, SNIPPET_TIMEOUT);
                let (lock, ready) = &*shared;
                if let Ok(mut state) = lock.lock()
                    && matches!(*state, PrefetchState::Pending)
                {
                    *state = PrefetchState::Done(text);
                }
                ready.notify_all();
            })
            .ok()?;
        Some(Self { state })
    }

    /// Waits up to `wait` for the read to finish (the head start before showing).
    pub fn head_start(&self, wait: Duration) {
        let (lock, ready) = &*self.state;
        if let Ok(state) = lock.lock() {
            let _ = ready.wait_timeout_while(state, wait, |s| matches!(s, PrefetchState::Pending));
        }
    }

    /// The selected text, waiting up to `timeout` the first time; empty when none was read.
    pub fn text(&self, timeout: Duration) -> String {
        let (lock, ready) = &*self.state;
        let Ok(state) = lock.lock() else {
            return String::new();
        };
        let Ok((mut state, _)) =
            ready.wait_timeout_while(state, timeout, |s| matches!(s, PrefetchState::Pending))
        else {
            return String::new();
        };
        match &*state {
            PrefetchState::Done(text) => text.clone().unwrap_or_default(),
            PrefetchState::Pending => {
                *state = PrefetchState::Abandoned;
                String::new()
            }
            PrefetchState::Abandoned => String::new(),
        }
    }
}

/// In the child started by [`read_isolated`]: prints the selection as UTF-8 and returns
/// `true` (the caller exits). Returns `false` for a normal start.
pub fn run_child_if_requested() -> bool {
    use std::io::Write;

    let mut args = std::env::args_os().skip(1);
    if args.next().as_deref() != Some(std::ffi::OsStr::new(CHILD_FLAG)) {
        return false;
    }
    let mut number = || {
        args.next()
            .and_then(|a| a.to_str().and_then(|s| s.parse::<i64>().ok()))
    };
    let hwnd = number().unwrap_or(0) as isize;
    let budget = Duration::from_millis(number().unwrap_or(400).clamp(1, 5_000) as u64);
    if hwnd != 0
        && let Some(text) = read(hwnd, budget)
    {
        let _ = std::io::stdout().write_all(text.as_bytes());
        let _ = std::io::stdout().flush();
    }
    true
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::ptr;
    use std::time::{Duration, Instant};

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);

    const CLSID_CUI_AUTOMATION: Guid = Guid(
        0xff48dba4,
        0x60ef,
        0x4201,
        0xaa8754103eef594e_u64.to_be_bytes(),
    );
    const IID_IUI_AUTOMATION: Guid = Guid(
        0x30cbe57d,
        0xd9d0,
        0x452a,
        0xab137ac5ac4825ee_u64.to_be_bytes(),
    );
    const IID_TEXT_PATTERN: Guid = Guid(
        0x32eba289,
        0x3583,
        0x42c9,
        0x9c593b6d9a1e9b6a_u64.to_be_bytes(),
    );
    const TEXT_PATTERN_ID: i32 = 10014;
    const COINIT_MULTITHREADED: u32 = 0;
    const CLSCTX_INPROC_SERVER: u32 = 1;
    // Slots (C# `Automation.Selection`).
    const GET_FOCUSED_ELEMENT: usize = 8;
    const GET_CURRENT_PATTERN_AS: usize = 14;
    const CURRENT_PROCESS_ID: usize = 20;
    const CURRENT_IS_PASSWORD: usize = 35;
    const TEXT_GET_SELECTION: usize = 5;
    const RANGE_ARRAY_LENGTH: usize = 3;
    const RANGE_ARRAY_GET_ELEMENT: usize = 4;
    const RANGE_GET_TEXT: usize = 12;

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> i32;
        fn CoUninitialize();
        fn CoCreateInstance(
            class: *const Guid,
            outer: *mut c_void,
            context: u32,
            interface: *const Guid,
            result: *mut *mut c_void,
        ) -> i32;
    }

    #[link(name = "oleaut32")]
    unsafe extern "system" {
        fn SysStringLen(bstr: *const u16) -> u32;
        fn SysFreeString(bstr: *const u16);
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn GetWindowThreadProcessId(hwnd: isize, pid: *mut u32) -> u32;
    }

    struct Apartment;

    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: Balances the successful CoInitializeEx in `read` on this thread.
            unsafe { CoUninitialize() };
        }
    }

    /// An owned COM interface pointer.
    struct Com(*mut c_void);

    impl Com {
        fn obtain(create: impl FnOnce(*mut *mut c_void) -> i32) -> Option<Self> {
            let mut out = ptr::null_mut();
            let status = create(&mut out);
            (status >= 0 && !out.is_null()).then(|| Self(out))
        }

        /// Entry `index` of the interface's vtable.
        fn slot(&self, index: usize) -> usize {
            // SAFETY: `self.0` is an owned, non-null COM interface; its first field is the
            // vtable pointer and every index used here is inside that interface's table.
            unsafe { *(*self.0.cast::<*const usize>()).add(index) }
        }
    }

    impl Drop for Com {
        fn drop(&mut self) {
            // SAFETY: Slot 2 is IUnknown::Release on every COM interface.
            unsafe {
                let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                    std::mem::transmute(self.slot(2));
                release(self.0);
            }
        }
    }

    fn get_i32(object: &Com, slot: usize) -> Option<i32> {
        let mut value = 0;
        // SAFETY: `slot` is a property getter `HRESULT(this, int*)` on this interface.
        let status = unsafe {
            let getter: unsafe extern "system" fn(*mut c_void, *mut i32) -> i32 =
                std::mem::transmute(object.slot(slot));
            getter(object.0, &mut value)
        };
        (status >= 0).then_some(value)
    }

    pub(super) fn read(hwnd: isize, started: Instant, budget: Duration) -> Option<String> {
        let in_time = || started.elapsed() < budget;
        let mut target_pid = 0u32;
        // SAFETY: `target_pid` is a writable u32; an invalid hwnd only returns 0.
        unsafe { GetWindowThreadProcessId(hwnd, &mut target_pid) };
        if target_pid == 0 {
            return None;
        }
        // SAFETY: Initializes COM (MTA) on this thread; balanced by `Apartment`.
        if unsafe { CoInitializeEx(ptr::null_mut(), COINIT_MULTITHREADED) } < 0 {
            return None;
        }
        let _apartment = Apartment;
        // SAFETY: The GUIDs request IUIAutomation; `out` is a writable pointer.
        let automation = Com::obtain(|out| unsafe {
            CoCreateInstance(
                &CLSID_CUI_AUTOMATION,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_IUI_AUTOMATION,
                out,
            )
        })?;
        // SAFETY: IUIAutomation slot 8 is GetFocusedElement(IUIAutomationElement**).
        let element = Com::obtain(|out| unsafe {
            let focused: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
                std::mem::transmute(automation.slot(GET_FOCUSED_ELEMENT));
            focused(automation.0, out)
        })?;
        // The element must be the target's (not Friday's) and not a password field.
        if !in_time()
            || get_i32(&element, CURRENT_PROCESS_ID)? as u32 != target_pid
            || get_i32(&element, CURRENT_IS_PASSWORD)? != 0
            || !in_time()
        {
            return None;
        }
        // SAFETY: IUIAutomationElement slot 14 is GetCurrentPatternAs(PATTERNID, REFIID, void**).
        let pattern = Com::obtain(|out| unsafe {
            let pattern_as: unsafe extern "system" fn(
                *mut c_void,
                i32,
                *const Guid,
                *mut *mut c_void,
            ) -> i32 = std::mem::transmute(element.slot(GET_CURRENT_PATTERN_AS));
            pattern_as(element.0, TEXT_PATTERN_ID, &IID_TEXT_PATTERN, out)
        })?;
        if !in_time() {
            return None;
        }
        // SAFETY: IUIAutomationTextPattern slot 5 is GetSelection(IUIAutomationTextRangeArray**).
        let ranges = Com::obtain(|out| unsafe {
            let selection: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
                std::mem::transmute(pattern.slot(TEXT_GET_SELECTION));
            selection(pattern.0, out)
        })?;
        let count = get_i32(&ranges, RANGE_ARRAY_LENGTH)?;
        let mut text: Vec<u16> = Vec::new();
        for index in 0..count.max(0) {
            if !in_time() {
                return None;
            }
            // SAFETY: IUIAutomationTextRangeArray slot 4 is GetElement(int, IUIAutomationTextRange**).
            let range = Com::obtain(|out| unsafe {
                let get: unsafe extern "system" fn(*mut c_void, i32, *mut *mut c_void) -> i32 =
                    std::mem::transmute(ranges.slot(RANGE_ARRAY_GET_ELEMENT));
                get(ranges.0, index, out)
            })?;
            let mut bstr: *mut u16 = ptr::null_mut();
            // SAFETY: IUIAutomationTextRange slot 12 is GetText(int maxLength, BSTR*); -1 = all.
            let status = unsafe {
                let get_text: unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> i32 =
                    std::mem::transmute(range.slot(RANGE_GET_TEXT));
                get_text(range.0, -1, &mut bstr)
            };
            if status < 0 {
                return None;
            }
            if !bstr.is_null() {
                // SAFETY: `bstr` is a BSTR the provider allocated; its length prefix gives the
                // number of UTF-16 units, and it is freed exactly once right after copying.
                unsafe {
                    let len = SysStringLen(bstr) as usize;
                    text.extend_from_slice(std::slice::from_raw_parts(bstr, len));
                    SysFreeString(bstr);
                }
            }
        }
        if !in_time() {
            return None;
        }
        let text = String::from_utf16_lossy(&text);
        (!text.is_empty()).then_some(text)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_read_of_no_window_gives_no_selection_without_waiting_twice() {
        let read = Prefetch::start(0).expect("thread");
        read.head_start(SHOW_HEAD_START);
        let started = Instant::now();
        assert_eq!(read.text(SNIPPET_TIMEOUT), "");
        assert_eq!(read.text(SNIPPET_TIMEOUT), "");
        assert!(started.elapsed() < SNIPPET_TIMEOUT * 2);
    }
}
