//! Foreground activation for an explicit shortcut or tray click.
#![allow(unsafe_code)]

use rune::{WindowHandle, raw_window_handle::RawWindowHandle};

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn SetForegroundWindow(hwnd: isize) -> i32;
    fn BringWindowToTop(hwnd: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn ShowWindow(hwnd: isize, cmd_show: i32) -> i32;
    fn SetWindowPos(
        hwnd: isize,
        hwnd_insert_after: isize,
        x: i32,
        y: i32,
        cx: i32,
        cy: i32,
        flags: u32,
    ) -> i32;
    fn GetWindowThreadProcessId(hwnd: isize, process: *mut u32) -> u32;
    fn AttachThreadInput(from: u32, to: u32, attach: i32) -> i32;
}

const HWND_TOPMOST: isize = -1;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOACTIVATE: u32 = 0x0010;
const SW_RESTORE: i32 = 9;

pub(super) fn is_visible(window: &WindowHandle) -> bool {
    window
        .with_raw_handle(|raw| {
            let RawWindowHandle::Win32(raw) = raw.as_raw() else {
                return false;
            };
            // SAFETY: Rune keeps the HWND alive for this call.
            unsafe { IsWindowVisible(raw.hwnd.get()) != 0 }
        })
        .unwrap_or(false)
}

pub(super) fn bring_to_front(window: &WindowHandle) {
    let _ = window.with_raw_handle(|raw| {
        let RawWindowHandle::Win32(raw) = raw.as_raw() else {
            return;
        };
        let hwnd = raw.hwnd.get();
        // SAFETY: This runs on the UI thread while Rune holds the HWND alive. A successful
        // attachment is detached before returning, including when foreground activation fails.
        unsafe {
            if IsIconic(hwnd) != 0 {
                ShowWindow(hwnd, SW_RESTORE);
            }
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            );
            SetForegroundWindow(hwnd);
            let previous = GetForegroundWindow();
            if previous == hwnd || previous == 0 {
                return;
            }
            let own = GetCurrentThreadId();
            let foreground = GetWindowThreadProcessId(previous, std::ptr::null_mut());
            if foreground != 0 && foreground != own && AttachThreadInput(own, foreground, 1) != 0 {
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
                AttachThreadInput(own, foreground, 0);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use rune::{PhysicalKeyCode, Shortcut};

    #[test]
    fn alt_space_uses_the_win32_space_virtual_key() {
        #[link(name = "user32")]
        unsafe extern "system" {
            fn MapVirtualKeyW(code: u32, map_type: u32) -> u32;
        }
        let shortcut: Shortcut = "Alt+Space".parse().unwrap();
        assert_eq!(shortcut.to_string(), "alt+space");
        assert_eq!(shortcut.physical_key(), PhysicalKeyCode::Space);
        const MOD_ALT: u32 = 0x0001;
        const VK_SPACE: u32 = 0x0020;
        // SAFETY: Fixed integer inputs for the Space scan code and MAPVK_VSC_TO_VK_EX.
        let vk = unsafe { MapVirtualKeyW(0x39, 3) };
        assert_eq!((MOD_ALT, vk), (0x0001, VK_SPACE));
    }
}
