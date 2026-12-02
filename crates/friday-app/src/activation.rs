//! Foreground activation, monitor work-area / DPI queries, and pixel-accurate window placement.
#![allow(unsafe_code)]

use friday_core::placement::{ScreenPoint, ScreenRect};
use rune::{WindowHandle, raw_window_handle::RawWindowHandle};

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Point {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Rect {
    left: i32,
    top: i32,
    right: i32,
    bottom: i32,
}

#[repr(C)]
struct MonitorInfoExW {
    cb_size: u32,
    rc_monitor: Rect,
    rc_work: Rect,
    dw_flags: u32,
    sz_device: [u16; 32],
}

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentThreadId() -> u32;
    fn OpenProcess(access: u32, inherit_handle: i32, process_id: u32) -> isize;
    fn WaitForSingleObject(handle: isize, milliseconds: u32) -> u32;
    fn CloseHandle(handle: isize) -> i32;
}

/// Run before taking the single-instance lock. A true result means this process should exit.
pub(super) fn handle_update_startup() -> bool {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if let Some(pid) = args.windows(2).find_map(|pair| {
        (pair[0] == friday_backend::AFTER_UPDATE_ARG)
            .then(|| pair[1].to_str()?.parse::<u32>().ok())
            .flatten()
    }) && pid != std::process::id()
    {
        const SYNCHRONIZE: u32 = 0x0010_0000;
        // SAFETY: OpenProcess takes scalar arguments. The private handle is closed after waiting.
        let process = unsafe { OpenProcess(SYNCHRONIZE, 0, pid) };
        if process != 0 {
            // SAFETY: This handle is live and has SYNCHRONIZE access.
            unsafe {
                WaitForSingleObject(process, 10_000);
                CloseHandle(process);
            }
        }
    }
    match friday_backend::try_handoff_to_newer(&args) {
        Ok(launched) => launched,
        Err(error) => {
            eprintln!("更新の引き継ぎに失敗しました: {error}");
            false
        }
    }
}

#[link(name = "user32")]
unsafe extern "system" {
    fn GetForegroundWindow() -> isize;
    fn SetForegroundWindow(hwnd: isize) -> i32;
    fn BringWindowToTop(hwnd: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn ShowWindow(hwnd: isize, cmd_show: i32) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn MonitorFromPoint(point: Point, flags: u32) -> isize;
    fn MonitorFromWindow(hwnd: isize, flags: u32) -> isize;
    fn GetMonitorInfoW(hmonitor: isize, info: *mut MonitorInfoExW) -> i32;
    fn GetDpiForWindow(hwnd: isize) -> u32;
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

#[link(name = "shcore")]
unsafe extern "system" {
    fn GetDpiForMonitor(hmonitor: isize, dpi_type: i32, dpi_x: *mut u32, dpi_y: *mut u32) -> i32;
}

const HWND_TOPMOST: isize = -1;
const SWP_NOSIZE: u32 = 0x0001;
const SWP_NOMOVE: u32 = 0x0002;
const SWP_NOZORDER: u32 = 0x0004;
const SWP_NOACTIVATE: u32 = 0x0010;
const SW_RESTORE: i32 = 9;
const MONITOR_DEFAULTTONEAREST: u32 = 2;
const MDT_EFFECTIVE_DPI: i32 = 0;

/// Physical monitor geometry and scale factor for pixel-accurate window placement.
#[derive(Debug, Clone)]
pub(super) struct MonitorContext {
    pub device_name: String,
    pub work_area: ScreenRect,
    pub scale: f64,
}

fn monitor_context_from_hmonitor(
    hmon: isize,
    fallback_hwnd: Option<isize>,
) -> Option<MonitorContext> {
    if hmon == 0 {
        return None;
    }
    let mut info = MonitorInfoExW {
        cb_size: size_of::<MonitorInfoExW>() as u32,
        rc_monitor: Rect::default(),
        rc_work: Rect::default(),
        dw_flags: 0,
        sz_device: [0u16; 32],
    };
    // SAFETY: `info.cb_size` matches `MONITORINFOEXW` and `hmon` is a valid HMONITOR.
    let ok = unsafe { GetMonitorInfoW(hmon, &mut info) };
    if ok == 0 {
        return None;
    }
    let nul = info
        .sz_device
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(info.sz_device.len());
    let device_name = String::from_utf16_lossy(&info.sz_device[..nul]);

    let mut dpi_x: u32 = 0;
    let mut dpi_y: u32 = 0;
    // SAFETY: Output pointers are valid writable u32s for `GetDpiForMonitor`.
    let hr = unsafe { GetDpiForMonitor(hmon, MDT_EFFECTIVE_DPI, &mut dpi_x, &mut dpi_y) };
    let dpi = if hr == 0 && dpi_x >= 96 {
        dpi_x
    } else if let Some(hwnd) = fallback_hwnd {
        // SAFETY: `hwnd` is a live Win32 window handle provided by Rune.
        let win_dpi = unsafe { GetDpiForWindow(hwnd) };
        if win_dpi >= 96 { win_dpi } else { 96 }
    } else {
        96
    };
    let work_area = ScreenRect::new(
        f64::from(info.rc_work.left),
        f64::from(info.rc_work.top),
        f64::from((info.rc_work.right - info.rc_work.left).max(1)),
        f64::from((info.rc_work.bottom - info.rc_work.top).max(1)),
    );
    Some(MonitorContext {
        device_name,
        work_area,
        scale: f64::from(dpi) / 96.0,
    })
}

pub(super) fn cursor_pos() -> Option<ScreenPoint> {
    let mut pt = Point::default();
    // SAFETY: `pt` is a writable `POINT`.
    if unsafe { GetCursorPos(&mut pt) } == 0 {
        return None;
    }
    Some(ScreenPoint::new(f64::from(pt.x), f64::from(pt.y)))
}

pub(super) fn monitor_at_point(x: i32, y: i32) -> Option<MonitorContext> {
    // SAFETY: `MonitorFromPoint` accepts any screen coordinate and returns nearest HMONITOR.
    let hmon = unsafe { MonitorFromPoint(Point { x, y }, MONITOR_DEFAULTTONEAREST) };
    monitor_context_from_hmonitor(hmon, None)
}

pub(super) fn monitor_at_cursor() -> Option<MonitorContext> {
    let pt = cursor_pos().unwrap_or(ScreenPoint::new(0.0, 0.0));
    monitor_at_point(pt.x as i32, pt.y as i32)
}

pub(super) fn monitor_for_window(window: &WindowHandle) -> Option<MonitorContext> {
    let hwnd = raw_hwnd(window)?;
    // SAFETY: `hwnd` is alive during the query; `MONITOR_DEFAULTTONEAREST` always succeeds.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    monitor_context_from_hmonitor(hmon, Some(hwnd))
}

pub(super) fn window_rect(window: &WindowHandle) -> Option<ScreenRect> {
    let hwnd = raw_hwnd(window)?;
    let mut rect = Rect::default();
    // SAFETY: `rect` is a writable `RECT` and `hwnd` is valid.
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return None;
    }
    Some(ScreenRect::new(
        f64::from(rect.left),
        f64::from(rect.top),
        f64::from((rect.right - rect.left).max(0)),
        f64::from((rect.bottom - rect.top).max(0)),
    ))
}

pub(super) fn set_window_origin(window: &WindowHandle, x: i32, y: i32) {
    let Some(hwnd) = raw_hwnd(window) else {
        return;
    };
    // SAFETY: `hwnd` is a live window owned by this UI thread; moving without resizing or
    // changing z-order / activation is safe.
    unsafe {
        SetWindowPos(
            hwnd,
            0,
            x,
            y,
            0,
            0,
            SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
}

pub(super) fn raw_hwnd(window: &WindowHandle) -> Option<isize> {
    window
        .with_raw_handle(|raw| {
            let RawWindowHandle::Win32(raw) = raw.as_raw() else {
                return None;
            };
            Some(raw.hwnd.get())
        })
        .ok()
        .flatten()
}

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
