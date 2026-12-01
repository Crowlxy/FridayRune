use std::cell::Cell;
use std::ffi::c_void;
use std::io;
use std::marker::PhantomData;
use std::ptr;
use std::rc::Rc;

use crate::Wake;

type Hwnd = isize;
type Procedure = unsafe extern "system" fn(Hwnd, u32, usize, isize) -> isize;
const HWND_MESSAGE: Hwnd = -3;
const GWLP_USERDATA: i32 = -21;
const WM_TIMER: u32 = 0x0113;
const WM_CLIPBOARDUPDATE: u32 = 0x031d;
const ERROR_CLASS_ALREADY_EXISTS: i32 = 1410;
const TIMER: usize = 1;
const SETTLE_MS: u32 = 80;
const READ_ATTEMPTS: u8 = 4;

#[repr(C)]
struct WindowClass {
    style: u32,
    procedure: Option<Procedure>,
    class_extra: i32,
    window_extra: i32,
    instance: isize,
    icon: isize,
    cursor: isize,
    background: isize,
    menu: *const u16,
    name: *const u16,
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetModuleHandleW(name: *const u16) -> isize;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn RegisterClassW(class: *const WindowClass) -> u16;
    fn CreateWindowExW(
        ex_style: u32,
        class: *const u16,
        name: *const u16,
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
    fn DefWindowProcW(hwnd: Hwnd, message: u32, w: usize, l: isize) -> isize;
    #[cfg_attr(target_pointer_width = "32", link_name = "GetWindowLongW")]
    fn GetWindowLongPtrW(hwnd: Hwnd, index: i32) -> isize;
    #[cfg_attr(target_pointer_width = "32", link_name = "SetWindowLongW")]
    fn SetWindowLongPtrW(hwnd: Hwnd, index: i32, value: isize) -> isize;
    fn AddClipboardFormatListener(hwnd: Hwnd) -> i32;
    fn RemoveClipboardFormatListener(hwnd: Hwnd) -> i32;
    fn SetTimer(hwnd: Hwnd, id: usize, delay_ms: u32, callback: usize) -> usize;
    fn KillTimer(hwnd: Hwnd, id: usize) -> i32;
}

struct Context {
    wake: Wake,
    attempts_left: Cell<u8>,
    pending: Cell<bool>,
}

pub(super) struct Listener {
    hwnd: Hwnd,
    context: Box<Context>,
    _same_thread: PhantomData<Rc<()>>,
}

impl Listener {
    /// Creates a message-only window on the calling UI thread, which dispatches Win32 messages.
    pub(super) fn new(wake: Wake) -> io::Result<Self> {
        let name: Vec<u16> = "FridayRuneClipboard\0".encode_utf16().collect();
        let mut context = Box::new(Context {
            wake,
            attempts_left: Cell::new(0),
            pending: Cell::new(false),
        });
        // SAFETY: The class name is NUL-terminated and the window belongs to this thread.
        // The context's address remains stable until the window is destroyed in Drop.
        unsafe {
            let instance = GetModuleHandleW(ptr::null());
            let class = WindowClass {
                style: 0,
                procedure: Some(procedure),
                class_extra: 0,
                window_extra: 0,
                instance,
                icon: 0,
                cursor: 0,
                background: 0,
                menu: ptr::null(),
                name: name.as_ptr(),
            };
            if RegisterClassW(&class) == 0 {
                let error = io::Error::last_os_error();
                if error.raw_os_error() != Some(ERROR_CLASS_ALREADY_EXISTS) {
                    return Err(error);
                }
            }
            let hwnd = CreateWindowExW(
                0,
                name.as_ptr(),
                ptr::null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                0,
                instance,
                ptr::null(),
            );
            if hwnd == 0 {
                return Err(io::Error::last_os_error());
            }
            SetWindowLongPtrW(
                hwnd,
                GWLP_USERDATA,
                (&mut *context as *mut Context) as isize,
            );
            let listener = Self {
                hwnd,
                context,
                _same_thread: PhantomData,
            };
            if AddClipboardFormatListener(hwnd) == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(listener)
        }
    }

    pub(super) fn retry(&self) {
        if self.context.attempts_left.get() > 0 {
            // SAFETY: The live window and its timer are owned by this thread.
            unsafe { SetTimer(self.hwnd, TIMER, SETTLE_MS, 0) };
        }
    }

    pub(super) fn take_pending(&self) -> bool {
        self.context.pending.replace(false)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        // SAFETY: The window is destroyed on its owner thread before the context is released.
        unsafe {
            KillTimer(self.hwnd, TIMER);
            RemoveClipboardFormatListener(self.hwnd);
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            DestroyWindow(self.hwnd);
        }
    }
}

unsafe extern "system" fn procedure(hwnd: Hwnd, message: u32, w: usize, l: isize) -> isize {
    // SAFETY: Win32 supplies the arguments. The only userdata installed is a live Context
    // on this thread, and it is cleared before destruction.
    unsafe {
        if matches!(message, WM_CLIPBOARDUPDATE | WM_TIMER)
            && let Some(context) =
                (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Context).as_ref()
        {
            if message == WM_CLIPBOARDUPDATE {
                context.attempts_left.set(READ_ATTEMPTS);
                if SetTimer(hwnd, TIMER, SETTLE_MS, 0) != 0 {
                    return 0;
                }
            } else if w == TIMER {
                KillTimer(hwnd, TIMER);
            } else {
                return DefWindowProcW(hwnd, message, w, l);
            }
            let left = context.attempts_left.get();
            if left > 0 {
                context.attempts_left.set(left - 1);
                context.pending.set(true);
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| (context.wake)()));
            }
            return 0;
        }
        DefWindowProcW(hwnd, message, w, l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    };

    #[test]
    fn notification_only_wakes_for_a_new_change_or_a_bounded_retry() {
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        let listener = Listener::new(Arc::new(move || {
            counter.fetch_add(1, Ordering::Relaxed);
        }))
        .unwrap();
        let hwnd = listener.hwnd;
        // SAFETY: The test owns this message-only window. Dispatching its messages
        // directly exercises the settle/retry path without changing the system clipboard.
        unsafe {
            procedure(hwnd, WM_TIMER, TIMER, 0);
            assert!(!listener.take_pending());
            procedure(hwnd, WM_CLIPBOARDUPDATE, 0, 0);
            for _ in 0..READ_ATTEMPTS {
                procedure(hwnd, WM_TIMER, TIMER, 0);
                assert!(listener.take_pending());
                assert!(!listener.take_pending());
                listener.retry();
            }
            procedure(hwnd, WM_TIMER, TIMER, 0);
        }
        assert_eq!(
            wakes.load(Ordering::Relaxed),
            u32::from(READ_ATTEMPTS) as usize
        );
        assert!(!listener.take_pending());
    }
}
