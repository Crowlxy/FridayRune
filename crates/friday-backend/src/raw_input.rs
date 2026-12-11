//! Opt-in keyboard and mouse Raw Input on a dedicated, blocking Win32 message queue.

use friday_core::tile_sizing::ControlDoubleTap;
use std::time::{Duration, Instant};

const KEYWORD_LIMIT: usize = 256;
const KEYWORD_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, PartialEq, Eq)]
struct Keyword {
    index: usize,
    lower: String,
    delete_count: usize,
}

impl Keyword {
    fn new(index: usize, text: &str) -> Option<Self> {
        let delete_count = text.chars().count();
        (1..=KEYWORD_LIMIT).contains(&delete_count).then(|| Self {
            index,
            lower: text.to_lowercase(),
            delete_count,
        })
    }
}

#[derive(Default)]
struct KeywordMatcher {
    buffer: String,
    last_input: Option<Instant>,
}

impl KeywordMatcher {
    fn clear(&mut self) {
        self.buffer.clear();
        self.last_input = None;
    }

    fn expire(&mut self, now: Instant) {
        if self
            .last_input
            .is_some_and(|last| now.duration_since(last) > KEYWORD_TIMEOUT)
        {
            self.clear();
        }
        self.last_input = Some(now);
    }

    fn backspace(&mut self, now: Instant) {
        self.expire(now);
        self.buffer.pop();
    }

    fn type_text(
        &mut self,
        text: &str,
        now: Instant,
        keywords: &[Keyword],
    ) -> Option<(usize, usize)> {
        self.expire(now);
        self.buffer.push_str(text);
        if let Some((cut, _)) = self.buffer.char_indices().rev().nth(KEYWORD_LIMIT) {
            self.buffer
                .drain(..cut + self.buffer[cut..].chars().next().unwrap().len_utf8());
        }
        let lower = self.buffer.to_lowercase();
        let hit = keywords
            .iter()
            .find(|keyword| lower.ends_with(&keyword.lower))?;
        self.clear();
        Some((hit.index, hit.delete_count))
    }
}

#[cfg(windows)]
pub(crate) use platform::{Binding, RawInput};

#[cfg(windows)]
mod desktop;

#[cfg(windows)]
mod platform {
    use super::{ControlDoubleTap, Keyword, KeywordMatcher, desktop};
    use crate::{Wake, clipboard, win32};
    use friday_core::placement::DesktopDoubleClick;
    use friday_core::template::{
        SnippetContext, SnippetRef, snippet_arguments, snippet_expand, snippet_uses_clipboard,
    };
    use std::collections::HashMap;
    use std::ffi::c_void;
    use std::io;
    use std::mem::size_of;
    use std::path::{Path, PathBuf};
    use std::ptr;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex, mpsc};
    use std::thread::{self, JoinHandle};
    use std::time::Instant;

    type Hwnd = isize;

    const WM_INPUT: u32 = 0x00FF;
    const WM_QUIT: u32 = 0x0012;
    const WM_TIMER: u32 = 0x0113;
    const RIDEV_REMOVE: u32 = 0x0001;
    const RIDEV_INPUTSINK: u32 = 0x0100;
    const RID_INPUT: u32 = 0x1000_0003;
    const MOUSE_USAGE: u16 = 2;
    const KEYBOARD_USAGE: u16 = 6;

    #[derive(Clone, Copy)]
    #[repr(C)]
    struct Device {
        page: u16,
        usage: u16,
        flags: u32,
        target: Hwnd,
    }

    #[repr(C)]
    struct RawHeader {
        kind: u32,
        size: u32,
        device: isize,
        parameter: usize,
    }

    #[repr(C)]
    struct RawKeyboard {
        make_code: u16,
        flags: u16,
        reserved: u16,
        vk: u16,
        message: u32,
        extra: u32,
    }

    #[repr(C)]
    struct KeyboardInput {
        header: RawHeader,
        keyboard: RawKeyboard,
    }

    #[repr(C)]
    struct RawMouse {
        flags: u16,
        buttons: u32,
        raw_buttons: u32,
        x: i32,
        y: i32,
        extra: u32,
    }

    #[repr(C)]
    struct MouseInput {
        header: RawHeader,
        mouse: RawMouse,
    }

    enum Input {
        Keyboard(RawKeyboard),
        Mouse(u16),
    }

    #[repr(C)]
    #[derive(Default)]
    struct Message {
        hwnd: Hwnd,
        message: u32,
        wparam: usize,
        lparam: isize,
        time: u32,
        point: [i32; 2],
    }

    #[repr(C)]
    #[derive(Default)]
    struct GuiThreadInfo {
        size: u32,
        flags: u32,
        active: Hwnd,
        focus: Hwnd,
        capture: Hwnd,
        menu_owner: Hwnd,
        move_size: Hwnd,
        caret: Hwnd,
        caret_rect: [i32; 4],
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetCurrentThreadId() -> u32;
        fn TrySubmitThreadpoolCallback(
            callback: extern "system" fn(*mut c_void, *mut c_void),
            context: *mut c_void,
            environment: *const c_void,
        ) -> i32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn CreateWindowExW(
            ex_style: u32,
            class: *const u16,
            title: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: Hwnd,
            menu: isize,
            instance: isize,
            param: *const c_void,
        ) -> Hwnd;
        fn DestroyWindow(hwnd: Hwnd) -> i32;
        fn RegisterRawInputDevices(devices: *const Device, count: u32, size: u32) -> i32;
        fn GetRegisteredRawInputDevices(devices: *mut Device, count: *mut u32, size: u32) -> u32;
        fn GetRawInputData(
            input: isize,
            command: u32,
            data: *mut c_void,
            bytes: *mut u32,
            header_size: u32,
        ) -> u32;
        fn GetMessageW(message: *mut Message, hwnd: Hwnd, min: u32, max: u32) -> i32;
        fn DispatchMessageW(message: *const Message) -> isize;
        fn DefWindowProcW(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> isize;
        fn PostThreadMessageW(thread: u32, message: u32, wparam: usize, lparam: isize) -> i32;
        fn SetTimer(hwnd: Hwnd, id: usize, interval: u32, callback: usize) -> usize;
        fn KillTimer(hwnd: Hwnd, id: usize) -> i32;
        fn GetForegroundWindow() -> Hwnd;
        fn GetWindowThreadProcessId(hwnd: Hwnd, process_id: *mut u32) -> u32;
        fn GetGUIThreadInfo(thread: u32, info: *mut GuiThreadInfo) -> i32;
        fn GetKeyboardLayout(thread: u32) -> isize;
        fn GetAsyncKeyState(vk: i32) -> i16;
        fn SendMessageTimeoutW(
            hwnd: Hwnd,
            message: u32,
            wparam: usize,
            lparam: isize,
            flags: u32,
            timeout: u32,
            result: *mut usize,
        ) -> isize;
        fn ToUnicodeEx(
            vk: u32,
            scan: u32,
            state: *const u8,
            buffer: *mut u16,
            size: i32,
            flags: u32,
            layout: isize,
        ) -> i32;
    }

    #[link(name = "imm32")]
    unsafe extern "system" {
        fn ImmGetDefaultIMEWnd(hwnd: Hwnd) -> Hwnd;
    }

    /// A keyword whose snippet asks for arguments (C# `PromptKeywordArguments`): the palette asks
    /// for them, then deletes the keyword in `target` before it pastes.
    #[derive(Clone, Debug, PartialEq, Eq)]
    pub(crate) struct KeywordPrompt {
        pub(crate) snippet_id: String,
        pub(crate) delete_count: usize,
        pub(crate) target: Hwnd,
    }

    #[derive(PartialEq, Eq)]
    pub(crate) struct Binding {
        double_ctrl: bool,
        desktop_double_click: bool,
        library: Vec<SnippetRef>,
        keywords: Vec<Keyword>,
        excluded_apps: Vec<String>,
        /// Clipboard history is on: `{clipboard offset=N}` may read it.
        clipboard_history: bool,
    }

    impl Binding {
        pub(crate) fn new(
            double_ctrl: bool,
            desktop_double_click: bool,
            library: Vec<SnippetRef>,
            excluded_apps: Vec<String>,
            clipboard_history: bool,
        ) -> Option<Self> {
            let mut keywords: Vec<_> = library
                .iter()
                .enumerate()
                .filter(|(_, snippet)| snippet.enabled)
                .filter_map(|(index, snippet)| Keyword::new(index, snippet.effective_keyword()?))
                .collect();
            keywords.sort_by(|a, b| {
                b.delete_count
                    .cmp(&a.delete_count)
                    .then_with(|| library[a.index].is_shared.cmp(&library[b.index].is_shared))
                    .then_with(|| library[a.index].id.cmp(&library[b.index].id))
            });
            (double_ctrl || desktop_double_click || !keywords.is_empty()).then_some(Self {
                double_ctrl,
                desktop_double_click,
                library,
                keywords,
                excluded_apps,
                clipboard_history,
            })
        }

        fn uses_mouse(&self) -> bool {
            self.desktop_double_click || self.double_ctrl
        }

        fn uses_keyboard(&self) -> bool {
            self.double_ctrl || !self.keywords.is_empty()
        }
    }

    struct BindingState {
        binding: Arc<Binding>,
        desktop_generation: u64,
        desktop_enabled_at: i64,
        desktop_click: Option<desktop::Press>,
        keyword_prompt: Option<KeywordPrompt>,
        keyword_confirmation: Option<String>,
    }

    struct Shared {
        state: Mutex<BindingState>,
        triggered: AtomicBool,
        stopping: AtomicBool,
        wake: Option<Wake>,
    }

    pub(crate) struct RawInput {
        shared: Arc<Shared>,
        thread_id: u32,
        thread: Option<JoinHandle<()>>,
        hwnd: Hwnd,
        mouse_registered: bool,
        keyboard_registered: bool,
        registration_error: Option<io::Error>,
    }

    impl RawInput {
        pub(crate) fn start(binding: Binding, db: PathBuf, wake: Option<Wake>) -> io::Result<Self> {
            let shared = Arc::new(Shared {
                state: Mutex::new(BindingState {
                    binding: Arc::new(binding),
                    desktop_generation: 0,
                    desktop_enabled_at: desktop::tick() as i64,
                    desktop_click: None,
                    keyword_prompt: None,
                    keyword_confirmation: None,
                }),
                triggered: AtomicBool::new(false),
                stopping: AtomicBool::new(false),
                wake,
            });
            let (tx, rx) = mpsc::sync_channel(1);
            let thread = {
                let shared = Arc::clone(&shared);
                thread::Builder::new()
                    .name("friday-raw-input".to_owned())
                    .spawn(move || {
                        let window = InputWindow::new();
                        match window {
                            Ok(window) => {
                                // SAFETY: Queries the ID of this thread after it creates its message queue.
                                let thread_id = unsafe { GetCurrentThreadId() };
                                if tx.send(Ok((thread_id, window.0))).is_ok() {
                                    run(&window, &shared, &db);
                                }
                            }
                            Err(error) => {
                                let _ = tx.send(Err(error));
                            }
                        }
                    })?
            };
            match rx
                .recv()
                .map_err(io::Error::other)
                .and_then(|result| result)
            {
                Ok((thread_id, hwnd)) => {
                    let mut service = Self {
                        shared,
                        thread_id,
                        thread: Some(thread),
                        hwnd,
                        mouse_registered: false,
                        keyboard_registered: false,
                        registration_error: None,
                    };
                    let binding = service.shared.state.lock().unwrap().binding.clone();
                    service.update_devices(binding.uses_mouse(), binding.uses_keyboard());
                    Ok(service)
                }
                Err(error) => {
                    let _ = thread.join();
                    Err(error)
                }
            }
        }

        pub(crate) fn rebind(&mut self, binding: Binding) {
            let mouse = binding.uses_mouse();
            let keyboard = binding.uses_keyboard();
            {
                let mut state = self.shared.state.lock().unwrap();
                if *state.binding != binding {
                    if !binding.double_ctrl {
                        self.shared.triggered.store(false, Ordering::Release);
                    }
                    if state.binding.desktop_double_click != binding.desktop_double_click {
                        state.desktop_generation = state.desktop_generation.wrapping_add(1);
                        state.desktop_enabled_at = desktop::tick() as i64;
                        state.desktop_click = None;
                    }
                    state.binding = Arc::new(binding);
                }
            }
            self.update_devices(mouse, keyboard);
        }

        pub(crate) fn repair_registration(&mut self) {
            let binding = self.shared.state.lock().unwrap().binding.clone();
            self.update_devices(binding.uses_mouse(), binding.uses_keyboard());
        }

        fn update_devices(&mut self, mouse: bool, keyboard: bool) {
            // Registrations belong to the process. winit can replace them when it starts.
            if let Ok(devices) = registered_devices() {
                let owns = |usage| {
                    devices.iter().any(|device| {
                        device.page == 1
                            && device.usage == usage
                            && device.target == self.hwnd
                            && device.flags == RIDEV_INPUTSINK
                    })
                };
                self.mouse_registered = owns(MOUSE_USAGE);
                self.keyboard_registered = owns(KEYBOARD_USAGE);
            } else {
                // Retry desired registrations if the system snapshot raced another registration.
                self.mouse_registered &= !mouse;
                self.keyboard_registered &= !keyboard;
            }
            let mouse_result =
                update_registration(self.hwnd, MOUSE_USAGE, &mut self.mouse_registered, mouse);
            let keyboard_result = update_registration(
                self.hwnd,
                KEYBOARD_USAGE,
                &mut self.keyboard_registered,
                keyboard,
            );
            self.registration_error = mouse_result.and(keyboard_result).err();
        }

        pub(crate) fn registration_error(&self) -> Option<&io::Error> {
            self.registration_error.as_ref()
        }

        pub(crate) fn take_trigger(&self) -> bool {
            self.shared.triggered.swap(false, Ordering::AcqRel)
        }

        pub(crate) fn take_keyword_prompt(&self) -> Option<KeywordPrompt> {
            let prompt = self.shared.state.lock().unwrap().keyword_prompt.take()?;
            // SAFETY: Read-only query of the current foreground window.
            (unsafe { GetForegroundWindow() } == prompt.target).then_some(prompt)
        }

        pub(crate) fn confirm_keyword(&self, name: String) {
            self.shared.state.lock().unwrap().keyword_confirmation = Some(name);
            if let Some(wake) = &self.shared.wake {
                wake();
            }
        }

        pub(crate) fn take_keyword_confirmation(&self) -> Option<String> {
            self.shared
                .state
                .lock()
                .unwrap()
                .keyword_confirmation
                .take()
        }

        pub(crate) fn take_desktop_click(&self) -> Option<(i32, i32)> {
            let press = self.shared.state.lock().unwrap().desktop_click.take()?;
            (press.is_confirmation_fresh(desktop::tick())
                && desktop::is_desktop_foreground()
                && desktop::is_desktop_list_at(press.point))
            .then_some((press.point.x, press.point.y))
        }
    }

    impl Drop for RawInput {
        fn drop(&mut self) {
            {
                let _state = self.shared.state.lock().unwrap();
                self.shared.stopping.store(true, Ordering::Release);
            }
            self.update_devices(false, false);
            if let Some(error) = self.registration_error() {
                crate::log_warn!("Friday Raw Input cleanup: {error}");
            }
            // SAFETY: The worker created a message queue, and WM_QUIT carries no pointers.
            unsafe {
                PostThreadMessageW(self.thread_id, WM_QUIT, 0, 0);
            }
            if let Some(thread) = self.thread.take() {
                let _ = thread.join();
            }
        }
    }

    struct InputWindow(Hwnd);

    impl InputWindow {
        fn new() -> io::Result<Self> {
            const HWND_MESSAGE: Hwnd = -3;
            let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
            // SAFETY: The system STATIC class name is NUL-terminated and the HWND_MESSAGE parent is a sentinel.
            let hwnd = unsafe {
                CreateWindowExW(
                    0,
                    class.as_ptr(),
                    ptr::null(),
                    0,
                    0,
                    0,
                    0,
                    0,
                    HWND_MESSAGE,
                    0,
                    0,
                    ptr::null(),
                )
            };
            if hwnd == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(Self(hwnd))
        }
    }

    impl Drop for InputWindow {
        fn drop(&mut self) {
            // SAFETY: Destroys the live window on its owner thread.
            unsafe { DestroyWindow(self.0) };
        }
    }

    fn registered_devices() -> io::Result<Vec<Device>> {
        let mut count = 0;
        let size = size_of::<Device>() as u32;
        // SAFETY: A null device pointer asks Win32 for the required count.
        if unsafe { GetRegisteredRawInputDevices(ptr::null_mut(), &mut count, size) } == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        if count == 0 {
            return Ok(Vec::new());
        }
        let mut devices = vec![
            Device {
                page: 0,
                usage: 0,
                flags: 0,
                target: 0
            };
            count as usize
        ];
        // SAFETY: The output buffer holds the count of initialized records passed to Win32.
        let read = unsafe { GetRegisteredRawInputDevices(devices.as_mut_ptr(), &mut count, size) };
        if read == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        devices.truncate(read as usize);
        Ok(devices)
    }

    fn update_registration(
        hwnd: Hwnd,
        usage: u16,
        registered: &mut bool,
        enable: bool,
    ) -> io::Result<()> {
        if *registered == enable {
            return Ok(());
        }
        let (flags, target) = if enable {
            (RIDEV_INPUTSINK, hwnd)
        } else {
            (RIDEV_REMOVE, 0)
        };
        let device = Device {
            page: 1,
            usage,
            flags,
            target,
        };
        // SAFETY: The record describes one HID usage. Its target is a live process-local HWND
        // for registration and null for removal.
        if unsafe { RegisterRawInputDevices(&device, 1, size_of::<Device>() as u32) } == 0 {
            return Err(io::Error::last_os_error());
        }
        *registered = enable;
        Ok(())
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct Focus {
        hwnd: Hwnd,
        control: Hwnd,
        thread: u32,
        process: u32,
    }

    impl Focus {
        fn current() -> Option<Self> {
            let mut process = 0;
            // SAFETY: Read-only focus query with a writable process ID.
            let (hwnd, thread) = unsafe {
                let hwnd = GetForegroundWindow();
                (hwnd, GetWindowThreadProcessId(hwnd, &mut process))
            };
            if hwnd == 0 || thread == 0 || process == std::process::id() {
                return None;
            }
            let mut info = GuiThreadInfo {
                size: size_of::<GuiThreadInfo>() as u32,
                ..Default::default()
            };
            // SAFETY: The Win32 structure is initialized and sized for this query.
            let control = if unsafe { GetGUIThreadInfo(thread, &mut info) } != 0 {
                info.focus
            } else {
                0
            };
            Some(Self {
                hwnd,
                control,
                thread,
                process,
            })
        }
    }

    #[derive(Default)]
    struct Modifiers(u8);

    impl Modifiers {
        const KEYS: [u16; 8] = [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C];

        fn current() -> Self {
            let mut modifiers = Self::default();
            for key in Self::KEYS {
                // SAFETY: Queries one supported left/right modifier virtual key.
                let down = unsafe { GetAsyncKeyState(i32::from(key)) < 0 };
                modifiers.update(key, down);
            }
            modifiers
        }

        fn update(&mut self, vk: u16, down: bool) {
            if let Some(index) = Self::KEYS.iter().position(|&key| key == vk) {
                let bit = 1 << index;
                if down {
                    self.0 |= bit;
                } else {
                    self.0 &= !bit;
                }
            }
        }

        fn shift(&self) -> bool {
            self.0 & 3 != 0
        }

        fn chord(&self) -> bool {
            self.0 & !3 != 0
        }
    }

    fn is_physically_down(key: u16) -> bool {
        // SAFETY: GetAsyncKeyState takes a scalar virtual key.
        unsafe { GetAsyncKeyState(i32::from(key)) < 0 }
    }

    fn own_window_is_foreground() -> bool {
        let mut pid = 0;
        // SAFETY: The foreground HWND is borrowed and pid is a writable DWORD.
        unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid) };
        pid == std::process::id()
    }

    fn run(window: &InputWindow, shared: &Arc<Shared>, db: &Path) {
        const EXPANSION_TIMER: usize = 1;
        let mut message = Message::default();
        let mut matcher = KeywordMatcher::default();
        let mut modifiers = Modifiers::current();
        let mut double_ctrl = ControlDoubleTap::default();
        let mut binding = shared.state.lock().unwrap().binding.clone();
        let mut desktop_click = DesktopDoubleClick::default();
        let mut desktop_generation = 0;
        let mut pending = None;
        let mut focus = None;
        let mut eligible = false;
        // SAFETY: Blocks on this worker's message queue and writes into the initialized MSG.
        while unsafe { GetMessageW(&mut message, 0, 0, 0) } > 0 {
            let key = if message.message == WM_INPUT {
                let input = read_input(message.lparam);
                // SAFETY: Passes the original WM_INPUT to Win32 for its required cleanup.
                unsafe {
                    DefWindowProcW(
                        message.hwnd,
                        message.message,
                        message.wparam,
                        message.lparam,
                    )
                };
                if shared.stopping.load(Ordering::Acquire) {
                    continue;
                }
                match input {
                    Some(Input::Mouse(flags)) => {
                        if binding.double_ctrl
                            && desktop::is_any_button_down(flags)
                            && own_window_is_foreground()
                        {
                            double_ctrl.interrupt();
                        }
                        if !desktop::is_button_down(flags) {
                            continue;
                        }
                        let (generation, enabled_at) = {
                            let state = shared.state.lock().unwrap();
                            if !state.binding.desktop_double_click {
                                continue;
                            }
                            (state.desktop_generation, state.desktop_enabled_at)
                        };
                        if generation != desktop_generation {
                            desktop_click.reset();
                            desktop_generation = generation;
                        }
                        if let Some(press) = desktop::detect(
                            &mut desktop_click,
                            flags,
                            desktop::swapped_buttons,
                            || desktop::probe_press().filter(|(press, _)| press.at >= enabled_at),
                            desktop::is_desktop_foreground,
                        ) && press.is_fresh(desktop::tick())
                        {
                            confirm_desktop_click(shared, generation, press);
                        }
                        continue;
                    }
                    Some(Input::Keyboard(key)) => Some(key),
                    None => continue,
                }
            } else {
                None
            };
            if shared.stopping.load(Ordering::Acquire) {
                continue;
            }
            let next = shared.state.lock().unwrap().binding.clone();
            if !Arc::ptr_eq(&next, &binding) {
                modifiers = Modifiers::current();
                double_ctrl = ControlDoubleTap::default();
                matcher.clear();
                focus = None;
                pending = None;
                binding = next;
            }
            match message.message {
                WM_TIMER if message.wparam == EXPANSION_TIMER => {
                    // SAFETY: Stops only the timer associated with this window.
                    unsafe {
                        KillTimer(window.0, EXPANSION_TIMER);
                    }
                    if let Some((expected, index, delete_count)) = pending.take() {
                        expand(&binding, shared, db, expected, index, delete_count);
                    }
                }
                WM_INPUT => {
                    let Some(key) = key else { continue };
                    let vk = normalized_key(&key);
                    let down = key.flags & 1 == 0;
                    modifiers.update(vk, down);
                    let now = Instant::now();
                    if binding.double_ctrl
                        && double_ctrl.key(
                            vk,
                            down,
                            desktop::message_tick(desktop::tick(), message.time),
                            Some(&is_physically_down),
                        )
                    {
                        let state = shared.state.lock().unwrap();
                        if Arc::ptr_eq(&state.binding, &binding)
                            && !shared.triggered.swap(true, Ordering::AcqRel)
                        {
                            drop(state);
                            if let Some(wake) = &shared.wake {
                                wake();
                            }
                        }
                    }
                    if !down || binding.keywords.is_empty() {
                        continue;
                    }
                    pending = None;
                    let observed = Focus::current();
                    if focus != observed {
                        matcher.clear();
                        focus = observed;
                        eligible = focus.is_some_and(|focus| {
                            win32::snippet_target_allowed(
                                focus.hwnd,
                                focus.control,
                                &binding.excluded_apps,
                            )
                        });
                    }
                    let Some(focus) = focus.filter(|_| eligible) else {
                        continue;
                    };
                    if modifiers.chord() {
                        matcher.clear();
                        continue;
                    }
                    if matches!(vk, 0xA0 | 0xA1) {
                        continue;
                    }
                    if vk == 8 {
                        matcher.backspace(now);
                    } else if let Some(text) = translate(&key, focus.thread, modifiers.shift()) {
                        if let Some((index, count)) =
                            matcher.type_text(&text, now, &binding.keywords)
                        {
                            // SAFETY: Arms a short one-shot settle timer on the worker window.
                            if unsafe { SetTimer(window.0, EXPANSION_TIMER, 35, 0) } != 0 {
                                pending = Some((focus, index, count));
                            }
                        }
                    } else {
                        matcher.clear();
                    }
                }
                _ => {
                    // SAFETY: Passes the live queued message to the system window procedure.
                    unsafe {
                        DispatchMessageW(&message);
                    }
                }
            }
        }
    }

    fn read_input(input: isize) -> Option<Input> {
        let mut data = [0u64; 8];
        let mut size = std::mem::size_of_val(&data) as u32;
        // SAFETY: GetRawInputData writes at most size bytes to this aligned stack buffer.
        let read = unsafe {
            GetRawInputData(
                input,
                RID_INPUT,
                data.as_mut_ptr().cast(),
                &mut size,
                size_of::<RawHeader>() as u32,
            )
        };
        decode_input(&data, read as usize)
    }

    fn decode_input(data: &[u64; 8], read: usize) -> Option<Input> {
        if !(size_of::<RawHeader>()..=std::mem::size_of_val(data)).contains(&read) {
            return None;
        }
        // SAFETY: The initialized stack buffer is aligned and the packet contains the C header.
        let header = unsafe { data.as_ptr().cast::<RawHeader>().read() };
        let size = header.size as usize;
        if size > read {
            return None;
        }
        match header.kind {
            0 if size >= size_of::<MouseInput>() => {
                // SAFETY: The aligned, initialized buffer contains both the header and RAWMOUSE.
                let input = unsafe { data.as_ptr().cast::<MouseInput>().read() };
                let flags = input.mouse.buttons as u16;
                // Mouse presses (all buttons) and wheel actions interrupt a Ctrl tap.
                (flags & 0x0D55 != 0).then_some(Input::Mouse(flags))
            }
            1 if size >= size_of::<KeyboardInput>() && header.device != 0 => {
                // SAFETY: The aligned, initialized buffer contains both the header and RAWKEYBOARD.
                let input = unsafe { data.as_ptr().cast::<KeyboardInput>().read() };
                (input.keyboard.vk != 0xFF).then_some(Input::Keyboard(input.keyboard))
            }
            _ => None,
        }
    }

    // The process-wide registration can restart while a previous instance is still in UIA.
    static DESKTOP_QUERY_RUNNING: AtomicBool = AtomicBool::new(false);

    struct DesktopQuery {
        shared: Arc<Shared>,
        generation: u64,
        press: desktop::Press,
    }

    impl Drop for DesktopQuery {
        fn drop(&mut self) {
            DESKTOP_QUERY_RUNNING.store(false, Ordering::Release);
        }
    }

    fn confirm_desktop_click(shared: &Arc<Shared>, generation: u64, press: desktop::Press) {
        let Some(query) = DesktopQuery::try_new(shared, generation, press) else {
            return;
        };
        let context = Box::into_raw(Box::new(query));
        // SAFETY: The callback owns the boxed context if submission succeeds.
        if unsafe {
            TrySubmitThreadpoolCallback(desktop_query_callback, context.cast(), ptr::null())
        } == 0
        {
            let error = io::Error::last_os_error();
            // SAFETY: Failed submission means the callback has not taken ownership.
            unsafe { drop(Box::from_raw(context)) };
            crate::log_warn!("Friday desktop click: {error}");
        }
    }

    extern "system" fn desktop_query_callback(_instance: *mut c_void, context: *mut c_void) {
        // SAFETY: A successful submission transfers exactly one boxed DesktopQuery to us.
        let query = unsafe { Box::from_raw(context.cast::<DesktopQuery>()) };
        let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| query.verify()));
    }

    impl DesktopQuery {
        fn try_new(shared: &Arc<Shared>, generation: u64, press: desktop::Press) -> Option<Self> {
            if DESKTOP_QUERY_RUNNING.swap(true, Ordering::AcqRel) {
                return None;
            }
            Some(Self {
                shared: Arc::clone(shared),
                generation,
                press,
            })
        }

        fn is_current(&self, state: &BindingState) -> bool {
            !self.shared.stopping.load(Ordering::Acquire)
                && state.binding.desktop_double_click
                && state.desktop_generation == self.generation
        }

        fn verify(&self) {
            if !self.is_current(&self.shared.state.lock().unwrap())
                || !self.press.is_fresh(desktop::tick())
            {
                return;
            }
            let control_type = desktop::control_type_at(self.press.point);
            if !self.press.is_confirmed(
                control_type,
                desktop::tick(),
                desktop::is_desktop_foreground,
                desktop::is_desktop_list_at,
            ) {
                return;
            }
            let mut state = self.shared.state.lock().unwrap();
            if !self.is_current(&state) || !self.press.is_confirmation_fresh(desktop::tick()) {
                return;
            }
            state.desktop_click = Some(self.press);
            drop(state);
            if let Some(wake) = &self.shared.wake {
                wake();
            }
        }
    }

    /// Whether the IME in the focused control is converting (C# `IsComposing`): open and in
    /// native (kana) mode. Unknown counts as not composing. The IME state is per thread, so the
    /// focused control is asked rather than the frame (Windows 11 Notepad uses two threads).
    fn ime_composing(focus: &Focus) -> bool {
        const WM_IME_CONTROL: u32 = 0x0283;
        const IMC_GETCONVERSIONMODE: usize = 0x0001;
        const IMC_GETOPENSTATUS: usize = 0x0005;
        const IME_CMODE_NATIVE: usize = 0x0001;
        const SMTO_ABORTIFHUNG: u32 = 0x0002;
        let target = if focus.control != 0 {
            focus.control
        } else {
            focus.hwnd
        };
        // SAFETY: Read-only IMM query for a window handle; 0 means no IME window.
        let ime = unsafe { ImmGetDefaultIMEWnd(target) };
        if ime == 0 {
            return false;
        }
        let query = |command: usize| {
            let mut result = 0usize;
            // SAFETY: The result pointer is a live local; the timeout bounds a hung target.
            let sent = unsafe {
                SendMessageTimeoutW(
                    ime,
                    WM_IME_CONTROL,
                    command,
                    0,
                    SMTO_ABORTIFHUNG,
                    100,
                    &mut result,
                )
            };
            (sent != 0).then_some(result)
        };
        query(IMC_GETOPENSTATUS).is_some_and(|open| open != 0)
            && query(IMC_GETCONVERSIONMODE).is_some_and(|mode| mode & IME_CMODE_NATIVE != 0)
    }

    fn normalized_key(key: &RawKeyboard) -> u16 {
        match key.vk {
            0x11 => {
                if key.flags & 2 == 0 {
                    0xA2
                } else {
                    0xA3
                }
            }
            0x12 => {
                if key.flags & 2 == 0 {
                    0xA4
                } else {
                    0xA5
                }
            }
            0x10 => {
                if key.make_code == 0x36 {
                    0xA1
                } else {
                    0xA0
                }
            }
            vk => vk,
        }
    }

    fn translate(key: &RawKeyboard, thread: u32, shift: bool) -> Option<String> {
        let mut state = [0u8; 256];
        let mut text = [0u16; 8];
        if shift {
            state[0x10] = 0x80;
        }
        // SAFETY: Buffers match the required keyboard state and output text sizes.
        let count = unsafe {
            ToUnicodeEx(
                u32::from(key.vk),
                u32::from(key.make_code),
                state.as_ptr(),
                text.as_mut_ptr(),
                text.len() as i32,
                4,
                GetKeyboardLayout(thread),
            )
        };
        if count <= 0 || count as usize > text.len() {
            return None;
        }
        let text = String::from_utf16(&text[..count as usize]).ok()?;
        (!text.chars().any(char::is_control)).then_some(text)
    }

    fn expand(
        binding: &Arc<Binding>,
        shared: &Shared,
        db: &Path,
        focus: Focus,
        index: usize,
        delete_count: usize,
    ) {
        let still_focused = || {
            !shared.stopping.load(Ordering::Acquire)
                && Focus::current() == Some(focus)
                && !win32::modifiers_pressed()
                && win32::snippet_target_allowed_style(focus.control)
        };
        // C# `IsComposing`: with the IME converting, the keys arrive as romaji and the screen
        // shows unconfirmed text, so the keyword is not expanded.
        if !still_focused() || ime_composing(&focus) {
            return;
        }
        let snippet = &binding.library[index];
        // C# `PromptKeywordArguments`: a snippet with any argument asks for it in the palette.
        if !snippet_arguments(snippet, &binding.library).is_empty() {
            let mut state = shared.state.lock().unwrap();
            if !Arc::ptr_eq(&state.binding, binding) || !still_focused() {
                return;
            }
            state.keyword_prompt = Some(KeywordPrompt {
                snippet_id: snippet.id.clone(),
                delete_count,
                target: focus.hwnd,
            });
            drop(state);
            if let Some(wake) = &shared.wake {
                wake();
            }
            return;
        }
        let context = SnippetContext {
            clipboard_history: if snippet_uses_clipboard(snippet, &binding.library) {
                clipboard::snippet_clipboard_texts(db, binding.clipboard_history)
            } else {
                Vec::new()
            },
            selection: String::new(),
            now: win32::local_date_time(),
            locale: "ja-JP".to_owned(),
            fixed_uuid: None,
        };
        let expanded = snippet_expand(snippet, &binding.library, &context, &HashMap::new());
        if expanded.text.is_empty() || !still_focused() {
            return;
        }
        // The state lock is only held for the binding check: writing the clipboard and sending the
        // Backspace + Ctrl+V batches sleep between batches, and the raw-input thread needs the lock.
        if !Arc::ptr_eq(&shared.state.lock().unwrap().binding, binding) {
            return;
        }
        let Ok(sequence) = win32::write_clipboard_text_private(&expanded.text) else {
            return;
        };
        if still_focused()
            && win32::replace_keyword_checked(delete_count, sequence).is_ok()
            && snippet.show_confirmation
        {
            let mut state = shared.state.lock().unwrap();
            if !Arc::ptr_eq(&state.binding, binding) {
                return;
            }
            state.keyword_confirmation = Some(snippet.name.clone());
            drop(state);
            if let Some(wake) = &shared.wake {
                wake();
            }
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use desktop::{Point, Press};

        fn press(at: i64, x: i32, y: i32) -> Press {
            Press {
                point: Point { x, y },
                at,
                interval: 500,
            }
        }

        fn tap(
            detector: &mut DesktopDoubleClick,
            flags: u16,
            swapped: bool,
            candidate: Press,
        ) -> Option<Press> {
            desktop::detect(
                detector,
                flags,
                || swapped,
                || Some((candidate, [3, 3])),
                || true,
            )
        }

        #[test]
        fn desktop_double_click_counts_two_presses_and_treats_the_third_as_a_new_first() {
            let mut detector = DesktopDoubleClick::default();
            let first = press(100, -120, -15);
            let second = press(600, -117, -18);
            assert_eq!(tap(&mut detector, 1, false, first), None);
            assert_eq!(tap(&mut detector, 1, false, second), Some(second));
            assert_eq!(tap(&mut detector, 1, false, press(610, -117, -18)), None);
        }

        #[test]
        fn desktop_double_click_rejects_distance_time_and_non_desktop_presses() {
            let mut detector = DesktopDoubleClick::default();
            assert_eq!(tap(&mut detector, 1, false, press(100, 10, 10)), None);
            assert_eq!(tap(&mut detector, 1, false, press(200, 14, 10)), None);
            assert_eq!(tap(&mut detector, 1, false, press(701, 14, 10)), None);
            assert_eq!(
                desktop::detect(&mut detector, 1, || false, || None, || panic!("foreground")),
                None
            );
            assert_eq!(tap(&mut detector, 1, false, press(710, 14, 10)), None);
        }

        #[test]
        fn first_press_precedes_foreground_change_and_second_requires_desktop_foreground() {
            let mut detector = DesktopDoubleClick::default();
            assert_eq!(
                desktop::detect(
                    &mut detector,
                    1,
                    || false,
                    || Some((press(100, 0, 0), [3, 3])),
                    || panic!("first press queried foreground")
                ),
                None
            );
            let second = press(105, 1, 0);
            assert_eq!(tap(&mut detector, 1, false, second), Some(second));
            assert_eq!(tap(&mut detector, 1, false, press(110, 0, 0)), None);
            assert_eq!(
                desktop::detect(
                    &mut detector,
                    1,
                    || false,
                    || Some((press(120, 0, 0), [3, 3])),
                    || false
                ),
                None
            );
        }

        #[test]
        fn swapped_primary_button_resets_on_a_secondary_press() {
            let mut detector = DesktopDoubleClick::default();
            assert_eq!(tap(&mut detector, 4, true, press(10, 0, 0)), None);
            assert_eq!(
                desktop::detect(
                    &mut detector,
                    1,
                    || true,
                    || panic!("secondary queried desktop"),
                    || panic!("secondary queried foreground")
                ),
                None
            );
            assert_eq!(tap(&mut detector, 4, true, press(30, 0, 0)), None);
            let second = press(50, 0, 1);
            assert_eq!(tap(&mut detector, 4, true, second), Some(second));
        }

        #[test]
        fn message_position_sign_extends_both_coordinates_and_ticks_span_wrap() {
            assert_eq!(
                desktop::message_point(0xff9c_fed4),
                Point { x: -300, y: -100 }
            );
            let wrap = 1u64 << 32;
            let first = desktop::message_tick(wrap + 3, u32::MAX - 10);
            let second = desktop::message_tick(wrap + 8, 3);
            assert_eq!(first, wrap as i64 - 11);
            assert_eq!(second, wrap as i64 + 3);
            let mut detector = DesktopDoubleClick::default();
            assert_eq!(tap(&mut detector, 1, false, press(first, -300, -100)), None);
            let second = press(second, -300, -100);
            assert_eq!(tap(&mut detector, 1, false, second), Some(second));
        }

        fn mouse_packet(flags: u16) -> [u64; 8] {
            let mut data = [0u64; 8];
            // SAFETY: The C-layout packet fits in the initialized, aligned stack buffer.
            unsafe {
                data.as_mut_ptr().cast::<MouseInput>().write(MouseInput {
                    header: RawHeader {
                        kind: 0,
                        size: size_of::<MouseInput>() as u32,
                        device: 0,
                        parameter: 0,
                    },
                    mouse: RawMouse {
                        flags: 0,
                        buttons: u32::from(flags),
                        raw_buttons: 0,
                        x: 20,
                        y: -10,
                        extra: 0,
                    },
                });
            }
            data
        }

        #[test]
        fn motion_and_releases_are_discarded_and_wheels_only_interrupt_ctrl() {
            let mut detector = DesktopDoubleClick::default();
            for flags in [0, 0x0400, 0x0800, 0x0002, 0x0008, 0x080a] {
                let data = mouse_packet(flags);
                for _ in 0..1000 {
                    assert_eq!(
                        decode_input(&data, size_of::<MouseInput>()).is_some(),
                        flags & 0x0C00 != 0
                    );
                    assert_eq!(
                        desktop::detect(
                            &mut detector,
                            flags,
                            || panic!("queried swaps"),
                            || panic!("queried desktop"),
                            || panic!("queried foreground")
                        ),
                        None
                    );
                }
            }
        }

        #[test]
        fn rejects_truncated_packet_and_accepts_touchpad_button_without_device_handle() {
            let data = mouse_packet(0x0004);
            assert!(decode_input(&data, size_of::<MouseInput>() - 1).is_none());
            assert!(decode_input(&data, u32::MAX as usize).is_none());
            assert!(matches!(
                decode_input(&data, size_of::<MouseInput>()),
                Some(Input::Mouse(4))
            ));
        }

        #[test]
        fn confirmation_rejects_icon_unknown_stale_and_inactive_desktop() {
            let candidate = press(100, -48, 15);
            for control_type in [Some(50007), None] {
                assert!(!candidate.is_confirmed(
                    control_type,
                    150,
                    || panic!("queried foreground"),
                    |_| panic!("queried desktop")
                ));
            }
            assert!(!candidate.is_confirmed(
                Some(50008),
                1601,
                || panic!("queried foreground"),
                |_| panic!("queried desktop")
            ));
            assert!(!candidate.is_confirmed(
                Some(50008),
                150,
                || false,
                |_| panic!("queried desktop")
            ));
            assert!(!candidate.is_confirmed(Some(50008), 150, || true, |_| false));
            assert!(candidate.is_confirmed(
                Some(50008),
                700,
                || true,
                |point| point == candidate.point
            ));
        }

        #[test]
        fn raw_input_registers_only_for_active_bindings_and_joins_on_drop() {
            // Registrations are process-wide; other backend tests can start their own service.
            const CHILD: &str = "FRIDAY_RAW_INPUT_LIFECYCLE_CHILD";
            if std::env::var_os(CHILD).is_none() {
                let result = std::process::Command::new(std::env::current_exe().unwrap())
                    .args(["--exact", "raw_input::platform::tests::raw_input_registers_only_for_active_bindings_and_joins_on_drop"])
                    .env(CHILD, "1")
                    .output()
                    .unwrap();
                assert!(
                    result.status.success(),
                    "{}\n{}",
                    String::from_utf8_lossy(&result.stdout),
                    String::from_utf8_lossy(&result.stderr)
                );
                assert!(String::from_utf8_lossy(&result.stdout).contains("1 passed"));
                return;
            }

            fn registrations() -> Vec<(u16, u32, Hwnd)> {
                let mut registered: Vec<_> = registered_devices()
                    .unwrap()
                    .into_iter()
                    .filter(|device| device.page == 1)
                    .map(|device| (device.usage, device.flags, device.target))
                    .collect();
                registered.sort_unstable();
                registered
            }

            let binding =
                |keyboard, mouse| Binding::new(keyboard, mouse, Vec::new(), Vec::new(), true);
            assert!(binding(false, false).is_none());
            let mut service =
                RawInput::start(binding(false, true).unwrap(), PathBuf::new(), None).unwrap();
            let keyboard = (KEYBOARD_USAGE, RIDEV_INPUTSINK, service.hwnd);
            let mouse = (MOUSE_USAGE, RIDEV_INPUTSINK, service.hwnd);
            assert_eq!(registrations(), [mouse]);

            service.rebind(binding(true, true).unwrap());
            assert_eq!(registrations(), [mouse, keyboard]);
            let other_window = InputWindow::new().unwrap();
            let mut mouse_registered = false;
            let mut keyboard_registered = false;
            update_registration(other_window.0, MOUSE_USAGE, &mut mouse_registered, true).unwrap();
            update_registration(
                other_window.0,
                KEYBOARD_USAGE,
                &mut keyboard_registered,
                true,
            )
            .unwrap();
            assert_ne!(registrations(), [mouse, keyboard]);
            service.repair_registration();
            assert_eq!(registrations(), [mouse, keyboard]);

            let shared = Arc::clone(&service.shared);
            let old_generation = shared.state.lock().unwrap().desktop_generation;
            let candidate = press(10, 0, 0);
            let query = DesktopQuery::try_new(&shared, old_generation, candidate).unwrap();
            assert!(query.is_current(&shared.state.lock().unwrap()));
            assert!(DesktopQuery::try_new(&shared, old_generation, candidate).is_none());
            shared.state.lock().unwrap().desktop_click = Some(candidate);
            service.rebind(binding(true, false).unwrap());
            assert_eq!(registrations(), [mouse, keyboard]);
            assert!(shared.state.lock().unwrap().desktop_click.is_none());
            service.rebind(binding(true, true).unwrap());
            assert_eq!(registrations(), [mouse, keyboard]);
            assert!(!query.is_current(&shared.state.lock().unwrap()));
            drop(query);
            let generation = shared.state.lock().unwrap().desktop_generation;
            let query = DesktopQuery::try_new(&shared, generation, candidate).unwrap();
            assert_ne!(
                shared.state.lock().unwrap().desktop_generation,
                old_generation
            );
            assert!(service.registration_error().is_none());
            assert!(!service.take_trigger());
            drop(service);
            assert!(shared.stopping.load(Ordering::Acquire));
            assert!(!query.is_current(&shared.state.lock().unwrap()));
            assert!(registrations().is_empty());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn double_ctrl_requires_two_clean_taps_within_the_interval() {
        let mut ctrl = ControlDoubleTap::default();
        for (key, down, ms, trigger) in [
            (0xA2, true, 0, false),
            (0xA2, false, 30, false),
            (0xA3, true, 410, false),
            (0xA3, false, 450, true),
            (0xA3, true, 500, false),
            (0x41, true, 540, false),
            (0xA3, false, 550, false),
            (0xA2, true, 580, false),
            (0xA2, false, 620, false),
            (0xA2, true, 800, false),
            (0xA2, false, 840, true),
        ] {
            assert_eq!(ctrl.key(key, down, ms, None), trigger);
        }
        assert!(!ctrl.key(0xA2, true, 900, None));
        ctrl.interrupt();
        assert!(!ctrl.key(0xA2, false, 950, None));
    }

    #[test]
    fn keyword_matcher_uses_a_bounded_case_insensitive_suffix_and_character_count() {
        let time = Instant::now();
        let mut matcher = KeywordMatcher::default();
        let keys = [Keyword::new(3, ";猫Ab").unwrap()];
        assert_eq!(matcher.type_text(&"猫".repeat(280), time, &keys), None);
        assert_eq!(matcher.buffer.chars().count(), 256);
        assert_eq!(matcher.type_text(";猫X", time, &keys), None);
        matcher.backspace(time);
        assert_eq!(matcher.type_text("aB", time, &keys), Some((3, 4)));
        assert_eq!(matcher.type_text(";猫", time, &keys), None);
        assert_eq!(
            matcher.type_text("ab", time + KEYWORD_TIMEOUT + Duration::from_secs(1), &keys),
            None
        );
        matcher.clear();
        assert!(matcher.buffer.is_empty());
    }
}
