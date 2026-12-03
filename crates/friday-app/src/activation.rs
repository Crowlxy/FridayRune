//! Foreground activation, monitor work-area / DPI queries, and pixel-accurate window placement.
#![allow(unsafe_code)]

use friday_core::placement::{ScreenPoint, ScreenRect};
use rune::{WindowHandle, raw_window_handle::RawWindowHandle};
use std::cell::Cell;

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

type SubclassProc = unsafe extern "system" fn(isize, u32, usize, isize, usize, usize) -> isize;

#[link(name = "comctl32")]
unsafe extern "system" {
    fn SetWindowSubclass(hwnd: isize, callback: SubclassProc, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(hwnd: isize, callback: SubclassProc, id: usize) -> i32;
    fn DefSubclassProc(hwnd: isize, message: u32, wparam: usize, lparam: isize) -> isize;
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
                WaitForSingleObject(process, 15_000);
                CloseHandle(process);
            }
        }
    }
    match friday_backend::try_handoff_to_newer(&args) {
        Ok(launched) => launched,
        Err(error) => {
            friday_backend::log_warn!("更新の引き継ぎに失敗しました: {error}");
            false
        }
    }
}

/// Started from a distribution folder (C# `AppInstaller.NeedsSetup`, audit M22): asks whether to
/// install, copies `friday.exe` into the installation root, writes the shortcuts and starts the
/// installed version. Returns true when this process should exit (always, once asked).
pub(super) fn handle_setup() -> bool {
    if !friday_backend::needs_setup() {
        return false;
    }
    const MB_YESNO: u32 = 0x4;
    const MB_OK: u32 = 0x0;
    const MB_ICONQUESTION: u32 = 0x20;
    const MB_ICONERROR: u32 = 0x10;
    const MB_SETFOREGROUND: u32 = 0x1_0000;
    const IDYES: i32 = 6;
    let ask = |text: &str, flags: u32| -> i32 {
        let text: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
        let title: Vec<u16> = "Friday のセットアップ"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        // SAFETY: Owner-less modal message box with NUL-terminated strings that outlive the call.
        unsafe { MessageBoxW(0, text.as_ptr(), title.as_ptr(), flags | MB_SETFOREGROUND) }
    };
    if ask(
        "Friday をこの PC にインストールしますか？\n\nスタートメニューに追加し、以後はインストールした Friday が起動します。",
        MB_YESNO | MB_ICONQUESTION,
    ) != IDYES
    {
        return true;
    }
    let desktop = ask(
        "デスクトップにショートカットを置きますか？",
        MB_YESNO | MB_ICONQUESTION,
    ) == IDYES;
    if let Err(error) = friday_backend::setup::install_and_launch(desktop) {
        ask(
            &format!("インストールできませんでした。\n\n{error}"),
            MB_OK | MB_ICONERROR,
        );
    }
    true
}

#[link(name = "user32")]
unsafe extern "system" {
    fn MessageBoxW(hwnd: isize, text: *const u16, caption: *const u16, flags: u32) -> i32;
    fn GetForegroundWindow() -> isize;
    fn GetAsyncKeyState(key: i32) -> i16;
    fn SetForegroundWindow(hwnd: isize) -> i32;
    fn BringWindowToTop(hwnd: isize) -> i32;
    fn IsWindowVisible(hwnd: isize) -> i32;
    fn IsIconic(hwnd: isize) -> i32;
    fn ShowWindow(hwnd: isize, cmd_show: i32) -> i32;
    fn GetWindowRect(hwnd: isize, rect: *mut Rect) -> i32;
    fn SetWindowTextW(hwnd: isize, text: *const u16) -> i32;
    fn GetCursorPos(point: *mut Point) -> i32;
    fn MonitorFromPoint(point: Point, flags: u32) -> isize;
    fn MonitorFromRect(rect: *const Rect, flags: u32) -> isize;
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
const SWP_FRAMECHANGED: u32 = 0x0020;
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

pub(super) fn mouse_button_down() -> bool {
    // SAFETY: These constants are the left and right mouse button virtual keys.
    unsafe { GetAsyncKeyState(1) < 0 || GetAsyncKeyState(2) < 0 }
}

pub(super) fn is_foreground(window: &WindowHandle) -> bool {
    // SAFETY: GetForegroundWindow takes no arguments and returns a borrowed HWND.
    raw_hwnd(window).is_some_and(|hwnd| hwnd == unsafe { GetForegroundWindow() })
}

pub(super) fn foreground_hwnd() -> isize {
    // SAFETY: GetForegroundWindow takes no arguments and returns a borrowed HWND.
    unsafe { GetForegroundWindow() }
}

pub(super) fn restore_notes_foreground(window: &WindowHandle, previous: isize) {
    // SAFETY: The visibility query accepts a borrowed HWND and fails safely when it has closed.
    if previous != 0 && is_foreground(window) && unsafe { IsWindowVisible(previous) != 0 } {
        // SAFETY: This borrowed HWND was visible at the time of the preceding check.
        unsafe { SetForegroundWindow(previous) };
    }
}

pub(super) fn set_notes_title(window: &WindowHandle, title: &str) {
    if let Some(hwnd) = raw_hwnd(window) {
        let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
        // SAFETY: Rune owns hwnd and title is live and NUL-terminated for the call.
        unsafe {
            SetWindowTextW(hwnd, title.as_ptr());
        }
    }
}

pub(super) fn monitor_at_point(x: i32, y: i32) -> Option<MonitorContext> {
    // SAFETY: `MonitorFromPoint` accepts any screen coordinate and returns nearest HMONITOR.
    let hmon = unsafe { MonitorFromPoint(Point { x, y }, MONITOR_DEFAULTTONEAREST) };
    monitor_context_from_hmonitor(hmon, None)
}

pub(super) fn monitor_overlapping_rect(
    x: i32,
    y: i32,
    width: i32,
    height: i32,
) -> Option<MonitorContext> {
    let rect = Rect {
        left: x,
        top: y,
        right: x.saturating_add(width),
        bottom: y.saturating_add(height),
    };
    // SAFETY: The rectangle is live and 0 requests no fallback monitor.
    monitor_context_from_hmonitor(unsafe { MonitorFromRect(&rect, 0) }, None)
}

pub(super) fn monitor_at_cursor() -> Option<MonitorContext> {
    let pt = cursor_pos().unwrap_or(ScreenPoint::new(0.0, 0.0));
    monitor_at_point(pt.x as i32, pt.y as i32)
}

pub(super) fn monitor_for_window(window: &WindowHandle) -> Option<MonitorContext> {
    monitor_for_hwnd(raw_hwnd(window)?)
}

fn monitor_for_hwnd(hwnd: isize) -> Option<MonitorContext> {
    // SAFETY: `hwnd` is alive during the query; `MONITOR_DEFAULTTONEAREST` always succeeds.
    let hmon = unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) };
    monitor_context_from_hmonitor(hmon, Some(hwnd))
}

type SnapSize<S> = fn(i32, i32, MonitorContext) -> Option<(i32, i32, S)>;

struct GridResize<S, F> {
    pending: Cell<Option<(i32, i32, S)>>,
    /// A resize edge was dragged in the current move/size loop. A plain titlebar move must not
    /// re-fit (and re-center) the window when it ends.
    sized: Cell<bool>,
    callback: F,
    snap: SnapSize<S>,
}

pub(super) fn on_grid_resize<S: Copy + 'static, F: Fn(Option<S>) + 'static>(
    window: &WindowHandle,
    snap: SnapSize<S>,
    callback: F,
) {
    let Some(hwnd) = raw_hwnd(window) else { return };
    let state = Box::into_raw(Box::new(GridResize {
        pending: Cell::new(None),
        sized: Cell::new(false),
        callback,
        snap,
    }));
    // SAFETY: The HWND belongs to this thread. The boxed reference data lives until WM_NCDESTROY.
    if unsafe { SetWindowSubclass(hwnd, grid_resize_proc::<S, F>, 1, state as usize) } == 0 {
        // SAFETY: Registration failed and did not retain the allocation.
        drop(unsafe { Box::from_raw(state) });
    }
}

unsafe extern "system" fn grid_resize_proc<S: Copy, F: Fn(Option<S>)>(
    hwnd: isize,
    message: u32,
    edge: usize,
    data: isize,
    id: usize,
    state: usize,
) -> isize {
    const WM_NCDESTROY: u32 = 0x0082;
    const WM_SIZING: u32 = 0x0214;
    const WM_ENTERSIZEMOVE: u32 = 0x0231;
    const WM_EXITSIZEMOVE: u32 = 0x0232;
    const WM_DPICHANGED: u32 = 0x02E0;
    let state = state as *mut GridResize<S, F>;
    if message == WM_NCDESTROY {
        // SAFETY: This removes only our subclass and releases its exclusively owned allocation.
        unsafe {
            RemoveWindowSubclass(hwnd, grid_resize_proc::<S, F>, id);
            drop(Box::from_raw(state));
        }
    } else if message == WM_ENTERSIZEMOVE {
        // SAFETY: The reference data belongs to the live subclass on this thread.
        unsafe { &*state }.sized.set(false);
    } else if message == WM_SIZING && data != 0 {
        // SAFETY: WM_SIZING supplies a writable RECT for the duration of this callback.
        let rect = unsafe { &mut *(data as *mut Rect) };
        // SAFETY: The reference data belongs to the live subclass on this thread.
        let state = unsafe { &*state };
        state.sized.set(true);
        if let Some(mon) = monitor_for_hwnd(hwnd)
            && let Some((width, height, grid)) =
                (state.snap)(rect.right - rect.left, rect.bottom - rect.top, mon)
        {
            if matches!(edge, 1 | 4 | 7) {
                rect.left = rect.right - width;
            } else {
                rect.right = rect.left + width;
            }
            if matches!(edge, 3..=5) {
                rect.top = rect.bottom - height;
            } else {
                rect.bottom = rect.top + height;
            }
            state.pending.set(Some((width, height, grid)));
            return 1;
        }
    } else if message == WM_EXITSIZEMOVE || message == WM_DPICHANGED {
        // SAFETY: The reference data is live. The callback queues its update on the event loop.
        let state = unsafe { &*state };
        if message == WM_EXITSIZEMOVE && !state.sized.replace(false) {
            // Moved by the titlebar only: keep the size and the spot the user dropped it at.
            // SAFETY: Forward the original parameters to the next subclass in the active chain.
            return unsafe { DefSubclassProc(hwnd, message, edge, data) };
        }
        let finished = if message == WM_EXITSIZEMOVE {
            state.pending.take().and_then(|(width, height, grid)| {
                let mut rect = Rect::default();
                // SAFETY: The HWND is live and rect is a writable RECT for this call.
                (unsafe { GetWindowRect(hwnd, &mut rect) } != 0
                    && (rect.right - rect.left).abs_diff(width) <= 1
                    && (rect.bottom - rect.top).abs_diff(height) <= 1)
                    .then_some(grid)
            })
        } else {
            None
        };
        (state.callback)(finished);
    }
    // SAFETY: Forward the original parameters to the next subclass in the active chain.
    unsafe { DefSubclassProc(hwnd, message, edge, data) }
}

/// One step of an OS move loop (titlebar / `.window_drag()` drag) seen by [`on_window_move`].
#[derive(Debug, Clone, Copy)]
pub(super) enum WindowMove {
    /// `WM_ENTERSIZEMOVE`: a move or size loop starts.
    Begin,
    /// `WM_MOVING`: the window rect the OS proposes (outer bounds, physical pixels).
    Moving { left: i32, top: i32, height: i32 },
    /// `WM_EXITSIZEMOVE`: the loop ended.
    End,
}

struct WindowMoveHook<F> {
    callback: F,
}

/// Watches the window's OS move loop. For [`WindowMove::Moving`] the callback may return a new
/// top-left to replace the proposed one (the size is kept). The OS derives each proposed rect
/// from the rect at the start plus the cursor travel, so replacing it never accumulates drift.
pub(super) fn on_window_move<F: Fn(WindowMove) -> Option<(i32, i32)> + 'static>(
    window: &WindowHandle,
    callback: F,
) {
    let Some(hwnd) = raw_hwnd(window) else { return };
    let state = Box::into_raw(Box::new(WindowMoveHook { callback }));
    // SAFETY: The HWND belongs to this thread. The boxed reference data lives until WM_NCDESTROY.
    if unsafe { SetWindowSubclass(hwnd, window_move_proc::<F>, 2, state as usize) } == 0 {
        // SAFETY: Registration failed and did not retain the allocation.
        drop(unsafe { Box::from_raw(state) });
    }
}

unsafe extern "system" fn window_move_proc<F: Fn(WindowMove) -> Option<(i32, i32)>>(
    hwnd: isize,
    message: u32,
    wparam: usize,
    lparam: isize,
    id: usize,
    state: usize,
) -> isize {
    const WM_NCDESTROY: u32 = 0x0082;
    const WM_MOVING: u32 = 0x0216;
    const WM_ENTERSIZEMOVE: u32 = 0x0231;
    const WM_EXITSIZEMOVE: u32 = 0x0232;
    let state = state as *mut WindowMoveHook<F>;
    match message {
        WM_NCDESTROY => {
            // SAFETY: This removes only our subclass and releases its exclusively owned allocation.
            unsafe {
                RemoveWindowSubclass(hwnd, window_move_proc::<F>, id);
                drop(Box::from_raw(state));
            }
        }
        WM_ENTERSIZEMOVE => {
            // SAFETY: The reference data belongs to the live subclass on this thread.
            let _ = (unsafe { &*state }.callback)(WindowMove::Begin);
        }
        WM_EXITSIZEMOVE => {
            // SAFETY: The reference data belongs to the live subclass on this thread.
            let _ = (unsafe { &*state }.callback)(WindowMove::End);
        }
        WM_MOVING if lparam != 0 => {
            // SAFETY: WM_MOVING supplies a writable RECT for the duration of this callback.
            let rect = unsafe { &mut *(lparam as *mut Rect) };
            let (width, height) = (rect.right - rect.left, rect.bottom - rect.top);
            // SAFETY: The reference data belongs to the live subclass on this thread.
            let moved = (unsafe { &*state }.callback)(WindowMove::Moving {
                left: rect.left,
                top: rect.top,
                height,
            });
            if let Some((left, top)) = moved {
                rect.left = left;
                rect.top = top;
                rect.right = left + width;
                rect.bottom = top + height;
                return 1;
            }
        }
        _ => {}
    }
    // SAFETY: Forward the original parameters to the next subclass in the active chain.
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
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

/// Moves and sizes the window's outer bounds in physical pixels. The tile launcher is borderless,
/// so its outer bounds are its client area (Rune's `resize` would add a standard frame on top).
pub(super) fn set_window_bounds(window: &WindowHandle, x: i32, y: i32, width: i32, height: i32) {
    let Some(hwnd) = raw_hwnd(window) else {
        return;
    };
    // SAFETY: `hwnd` is a live window owned by this UI thread; moving and resizing without
    // changing z-order / activation is safe.
    unsafe {
        SetWindowPos(hwnd, 0, x, y, width, height, SWP_NOZORDER | SWP_NOACTIVATE);
    }
}

/// Makes Windows ask the window for its frame again (`SWP_FRAMECHANGED`). A borderless,
/// resizable window keeps `WS_CAPTION` and removes it in winit's `WM_NCCALCSIZE`; when the native
/// window is created again after `release_gpu_when_closed` (Notes / Settings reopened), the frame
/// can stay computed from the creation pass and the OS title bar shows. Recomputing it once
/// after creation drops the caption without moving, resizing or activating the window.
pub(super) fn refresh_frame(window: &WindowHandle) {
    let Some(hwnd) = raw_hwnd(window) else {
        return;
    };
    // SAFETY: `hwnd` is a live window owned by this UI thread; a frame-only `SetWindowPos`
    // keeps position, size, z-order and activation.
    unsafe {
        SetWindowPos(
            hwnd,
            0,
            0,
            0,
            0,
            0,
            SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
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
