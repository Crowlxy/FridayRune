//! Minimal, zero-dependency Windows Win32 API bindings for shell execution, clipboard,
//! system actions, Window Switcher enumeration, and Window Management snapping.
//!
//! Every `unsafe` block is narrowly scoped and carries a `// SAFETY:` invariant.

use friday_core::models::{SwitcherWindowItem, TileTone};

/// Native Win32 window info for Window Switcher & Window Management.
#[derive(Clone, Debug)]
pub struct NativeWindow {
    pub hwnd: isize,
    pub title: String,
    pub app_name: String,
    pub exe_path: Option<String>,
    pub width: i32,
    pub height: i32,
}

#[cfg(target_os = "windows")]
mod imp {
    use super::NativeWindow;
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::process::Command;
    use std::ptr;

    type Hwnd = isize;
    type Hinstance = isize;
    type Handle = isize;
    type Hmonitor = isize;
    type Bool = i32;

    const SW_SHOWNORMAL: i32 = 1;
    const SW_RESTORE: i32 = 9;
    const SW_MAXIMIZE: i32 = 3;
    const CF_UNICODETEXT: u32 = 13;
    const GMEM_MOVEABLE: u32 = 0x0002;
    const HWND_MESSAGE: Hwnd = -3;
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
    const WS_EX_NOACTIVATE: isize = 0x0800_0000;
    const DWMWA_CLOAKED: u32 = 14;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const MONITOR_DEFAULTTONEAREST: u32 = 2;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const FO_DELETE: u32 = 0x0003;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;
    const SHERB_NOCONFIRMATION: u32 = 0x0000_0001;
    const SHERB_NOPROGRESSUI: u32 = 0x0000_0002;
    const SHERB_NOSOUND: u32 = 0x0000_0004;
    const HKEY_CURRENT_USER: isize = -2147483647; // 0x80000001
    const KEY_SET_VALUE: u32 = 0x0002;
    const REG_SZ: u32 = 1;
    const ERROR_FILE_NOT_FOUND: u32 = 2;

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct Rect {
        left: i32,
        top: i32,
        right: i32,
        bottom: i32,
    }

    #[repr(C)]
    struct MonitorInfo {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
    }

    #[repr(C)]
    struct ShFileOpStructW {
        hwnd: Hwnd,
        w_func: u32,
        p_from: *const u16,
        p_to: *const u16,
        f_flags: u16,
        f_any_operations_aborted: Bool,
        h_name_mappings: *mut std::ffi::c_void,
        lpsz_progress_title: *const u16,
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn ShellExecuteW(
            hwnd: Hwnd,
            lp_operation: *const u16,
            lp_file: *const u16,
            lp_parameters: *const u16,
            lp_directory: *const u16,
            n_show_cmd: i32,
        ) -> Hinstance;
        fn SHFileOperationW(lp_file_op: *mut ShFileOpStructW) -> i32;
        fn SHEmptyRecycleBinW(hwnd: Hwnd, psz_root_path: *const u16, dw_flags: u32) -> i32;
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn RegOpenKeyExW(
            hkey: isize,
            lp_sub_key: *const u16,
            ul_options: u32,
            sam_desired: u32,
            phk_result: *mut isize,
        ) -> u32;
        fn RegSetValueExW(
            hkey: isize,
            lp_value_name: *const u16,
            reserved: u32,
            dw_type: u32,
            lp_data: *const u8,
            cb_data: u32,
        ) -> u32;
        fn RegDeleteValueW(hkey: isize, lp_value_name: *const u16) -> u32;
        fn RegCloseKey(hkey: isize) -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn LockWorkStation() -> Bool;
        fn ExitWindowsEx(u_flags: u32, dw_reason: u32) -> Bool;
        fn GetClipboardSequenceNumber() -> u32;
        fn OpenClipboard(hwnd_new_owner: Hwnd) -> Bool;
        fn CloseClipboard() -> Bool;
        fn EmptyClipboard() -> Bool;
        fn GetClipboardData(u_format: u32) -> Handle;
        fn SetClipboardData(u_format: u32, h_mem: Handle) -> Handle;
        fn CreateWindowExW(
            ex_style: u32,
            class_name: *const u16,
            window_name: *const u16,
            style: u32,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
            parent: Hwnd,
            menu: Handle,
            instance: Hinstance,
            param: *const std::ffi::c_void,
        ) -> Hwnd;
        fn DestroyWindow(hwnd: Hwnd) -> Bool;
        fn EnumWindows(
            lp_enum_func: unsafe extern "system" fn(Hwnd, isize) -> Bool,
            l_param: isize,
        ) -> Bool;
        fn IsWindowVisible(hwnd: Hwnd) -> Bool;
        fn IsIconic(hwnd: Hwnd) -> Bool;
        fn GetWindowTextLengthW(hwnd: Hwnd) -> i32;
        fn GetWindowTextW(hwnd: Hwnd, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn GetWindowLongPtrW(hwnd: Hwnd, n_index: i32) -> isize;
        fn GetWindowRect(hwnd: Hwnd, lp_rect: *mut Rect) -> Bool;
        fn GetWindowThreadProcessId(hwnd: Hwnd, lpdw_process_id: *mut u32) -> u32;
        fn GetForegroundWindow() -> Hwnd;
        fn SetForegroundWindow(hwnd: Hwnd) -> Bool;
        fn ShowWindow(hwnd: Hwnd, n_cmd_show: i32) -> Bool;
        fn MonitorFromWindow(hwnd: Hwnd, dw_flags: u32) -> Hmonitor;
        fn GetMonitorInfoW(h_monitor: Hmonitor, lpmi: *mut MonitorInfo) -> Bool;
        fn SetWindowPos(
            hwnd: Hwnd,
            hwnd_insert_after: Hwnd,
            x: i32,
            y: i32,
            cx: i32,
            cy: i32,
            u_flags: u32,
        ) -> Bool;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(u_flags: u32, dw_bytes: usize) -> Handle;
        fn GlobalLock(h_mem: Handle) -> *mut u8;
        fn GlobalUnlock(h_mem: Handle) -> Bool;
        fn GlobalSize(h_mem: Handle) -> usize;
        fn GlobalFree(h_mem: Handle) -> Handle;
        fn OpenProcess(
            dw_desired_access: u32,
            b_inherit_handle: Bool,
            dw_process_id: u32,
        ) -> Handle;
        fn QueryFullProcessImageNameW(
            h_process: Handle,
            dw_flags: u32,
            lp_exe_name: *mut u16,
            lpdw_size: *mut u32,
        ) -> Bool;
        fn CloseHandle(h_object: Handle) -> Bool;
    }

    #[link(name = "dwmapi")]
    unsafe extern "system" {
        fn DwmGetWindowAttribute(
            hwnd: Hwnd,
            dw_attribute: u32,
            pv_attribute: *mut std::ffi::c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    #[link(name = "powrprof")]
    unsafe extern "system" {
        fn SetSuspendState(b_hibernate: u8, b_force: u8, b_wakeup_events_disabled: u8) -> u8;
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    pub fn shell_open(target: &str) -> Result<(), String> {
        let verb = to_wide_null("open");
        let file = to_wide_null(target);
        // SAFETY: `verb` and `file` are valid NUL-terminated UTF-16 buffers alive across the call.
        let rc = unsafe {
            ShellExecuteW(
                0,
                verb.as_ptr(),
                file.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if rc > 32 {
            Ok(())
        } else {
            Err(format!("開けませんでした (ShellExecuteW code {rc})"))
        }
    }

    pub fn shell_open_as_admin(target: &str) -> Result<(), String> {
        let verb = to_wide_null("runas");
        let file = to_wide_null(target);
        // SAFETY: `verb` and `file` are valid NUL-terminated UTF-16 buffers alive across the call.
        let rc = unsafe {
            ShellExecuteW(
                0,
                verb.as_ptr(),
                file.as_ptr(),
                ptr::null(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if rc > 32 {
            Ok(())
        } else {
            Err(format!("管理者として開けませんでした (code {rc})"))
        }
    }

    pub fn reveal_in_explorer(path: &str) -> Result<(), String> {
        let arg = format!("/select,\"{path}\"");
        let verb = to_wide_null("open");
        let exe = to_wide_null("explorer.exe");
        let params = to_wide_null(&arg);
        // SAFETY: All UTF-16 buffers are NUL-terminated and live for the duration of the call.
        let rc = unsafe {
            ShellExecuteW(
                0,
                verb.as_ptr(),
                exe.as_ptr(),
                params.as_ptr(),
                ptr::null(),
                SW_SHOWNORMAL,
            )
        };
        if rc > 32 {
            Ok(())
        } else {
            Err(format!("エクスプローラーで開けませんでした (code {rc})"))
        }
    }

    pub fn trash_file(path: &str) -> Result<(), String> {
        // SHFileOperationW requires a double-NUL-terminated string list.
        let mut from: Vec<u16> = OsStr::new(path).encode_wide().collect();
        from.push(0);
        from.push(0);
        let mut op = ShFileOpStructW {
            hwnd: 0,
            w_func: FO_DELETE,
            p_from: from.as_ptr(),
            p_to: ptr::null(),
            f_flags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI,
            f_any_operations_aborted: 0,
            h_name_mappings: ptr::null_mut(),
            lpsz_progress_title: ptr::null(),
        };
        // SAFETY: `op.p_from` points to a valid double-NUL-terminated UTF-16 string alive for the call.
        let rc = unsafe { SHFileOperationW(&mut op) };
        if rc == 0 && op.f_any_operations_aborted == 0 {
            Ok(())
        } else {
            Err(format!("ゴミ箱へ移動できませんでした (code {rc})"))
        }
    }

    pub fn empty_recycle_bin() -> Result<(), String> {
        // SAFETY: Passing NULL `psz_root_path` empties the Recycle Bin for all drives.
        let hr = unsafe {
            SHEmptyRecycleBinW(
                0,
                ptr::null(),
                SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND,
            )
        };
        if hr == 0 || hr == -2147418113 {
            // S_OK or E_UNEXPECTED (already empty)
            Ok(())
        } else {
            Err(format!("ゴミ箱を空にできませんでした (0x{hr:08X})"))
        }
    }

    pub fn lock_workstation() -> Result<(), String> {
        // SAFETY: `LockWorkStation` takes no parameters and locks the active desktop session.
        let ok = unsafe { LockWorkStation() };
        if ok != 0 {
            Ok(())
        } else {
            Err("画面をロックできませんでした".to_owned())
        }
    }

    pub fn sleep_system() -> Result<(), String> {
        // SAFETY: `SetSuspendState(0, 0, 0)` requests standard S3/Modern Standby sleep.
        let ok = unsafe { SetSuspendState(0, 0, 0) };
        if ok != 0 {
            Ok(())
        } else {
            Err("スリープに移行できませんでした".to_owned())
        }
    }

    pub fn sign_out() -> Result<(), String> {
        // SAFETY: `ExitWindowsEx(EWX_LOGOFF=0, 0)` logs off the current user session.
        let ok = unsafe { ExitWindowsEx(0, 0) };
        if ok != 0 {
            Ok(())
        } else {
            Err("サインアウトできませんでした".to_owned())
        }
    }

    pub fn restart_system() -> Result<(), String> {
        Command::new("shutdown")
            .args(["/r", "/t", "0"])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("再起動に失敗しました: {e}"))
    }

    pub fn shutdown_system() -> Result<(), String> {
        Command::new("shutdown")
            .args(["/s", "/t", "0"])
            .spawn()
            .map(|_| ())
            .map_err(|e| format!("シャットダウンに失敗しました: {e}"))
    }

    pub fn clipboard_sequence_number() -> u32 {
        // SAFETY: `GetClipboardSequenceNumber` is thread-safe and read-only.
        unsafe { GetClipboardSequenceNumber() }
    }

    pub fn read_clipboard_text() -> std::io::Result<Option<String>> {
        // SAFETY: Balanced `OpenClipboard` / `CloseClipboard`, with `GlobalLock` / `GlobalUnlock`.
        unsafe {
            if OpenClipboard(0) == 0 {
                return Err(std::io::Error::last_os_error());
            }
            let handle = GetClipboardData(CF_UNICODETEXT);
            let result = if handle != 0 {
                let ptr = GlobalLock(handle) as *const u16;
                if !ptr.is_null() {
                    let units = (GlobalSize(handle) / size_of::<u16>()).min(1_000_000);
                    let slice = std::slice::from_raw_parts(ptr, units);
                    let end = slice.iter().position(|&unit| unit == 0).unwrap_or(units);
                    let text = String::from_utf16_lossy(&slice[..end]);
                    let _ = GlobalUnlock(handle);
                    Some(text)
                } else {
                    None
                }
            } else {
                None
            };
            let _ = CloseClipboard();
            Ok(result)
        }
    }

    pub fn write_clipboard_text(text: &str) -> Result<u32, String> {
        let wide: Vec<u16> = OsStr::new(text).encode_wide().chain(Some(0)).collect();
        let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
        // SAFETY: Allocates moveable global memory, copies NUL-terminated UTF-16, and transfers
        // ownership to the OS clipboard on `SetClipboardData` success (freeing on failure).
        unsafe {
            let hmem = GlobalAlloc(GMEM_MOVEABLE, size_of_val(wide.as_slice()));
            if hmem == 0 {
                return Err("クリップボードメモリを確保できませんでした".to_owned());
            }
            let dst = GlobalLock(hmem) as *mut u16;
            if dst.is_null() {
                let _ = GlobalFree(hmem);
                return Err("クリップボードメモリをロックできませんでした".to_owned());
            }
            ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
            let _ = GlobalUnlock(hmem);
            // EmptyClipboard needs a real window as owner for SetClipboardData to succeed.
            let owner = CreateWindowExW(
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
            );
            let sequence = if owner != 0 && OpenClipboard(owner) != 0 {
                let written = EmptyClipboard() != 0 && SetClipboardData(CF_UNICODETEXT, hmem) != 0;
                let sequence = written.then(|| GetClipboardSequenceNumber());
                let _ = CloseClipboard();
                sequence
            } else {
                None
            };
            if owner != 0 {
                let _ = DestroyWindow(owner);
            }
            sequence.ok_or_else(|| {
                let _ = GlobalFree(hmem);
                "クリップボードへ書き込めませんでした".to_owned()
            })
        }
    }

    fn process_info_for_hwnd(hwnd: Hwnd) -> (String, Option<String>) {
        let mut pid: u32 = 0;
        // SAFETY: Valid HWND and output pointer; handles are closed before returning.
        unsafe {
            let _ = GetWindowThreadProcessId(hwnd, &mut pid);
            if pid == 0 {
                return ("App".to_owned(), None);
            }
            let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if proc == 0 {
                return ("App".to_owned(), None);
            }
            let mut buf = [0u16; 512];
            let mut size = buf.len() as u32;
            let ok = QueryFullProcessImageNameW(proc, 0, buf.as_mut_ptr(), &mut size);
            let _ = CloseHandle(proc);
            if ok == 0 || size == 0 {
                return ("App".to_owned(), None);
            }
            let path = String::from_utf16_lossy(&buf[..size as usize]);
            let app_name = std::path::Path::new(&path)
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_else(|| "App".to_owned());
            (app_name, Some(path))
        }
    }

    pub fn enumerate_windows() -> Vec<NativeWindow> {
        struct EnumCtx {
            self_pid: u32,
            out: Vec<NativeWindow>,
        }

        unsafe extern "system" fn enum_proc(hwnd: Hwnd, lparam: isize) -> Bool {
            // SAFETY: `lparam` points to `EnumCtx` owned on the stack of `enumerate_windows`.
            let ctx = unsafe { &mut *(lparam as *mut EnumCtx) };
            // SAFETY: Read-only Win32 window queries for `hwnd`.
            unsafe {
                if IsWindowVisible(hwnd) == 0 {
                    return 1;
                }
                let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
                if (ex_style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)) != 0 {
                    return 1;
                }
                let mut cloaked: u32 = 0;
                let hr = DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                );
                if hr == 0 && cloaked != 0 {
                    return 1;
                }
                let mut pid: u32 = 0;
                let _ = GetWindowThreadProcessId(hwnd, &mut pid);
                if pid == ctx.self_pid {
                    return 1;
                }
                let title_len = GetWindowTextLengthW(hwnd);
                if title_len <= 0 {
                    return 1;
                }
                let mut buf = vec![0u16; (title_len as usize) + 1];
                let got = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
                if got <= 0 {
                    return 1;
                }
                let title = String::from_utf16_lossy(&buf[..got as usize]);
                if title == "Program Manager" || title == "Windows Input Experience" {
                    return 1;
                }
                let mut rect = Rect::default();
                let _ = GetWindowRect(hwnd, &mut rect);
                let width = (rect.right - rect.left).max(1);
                let height = (rect.bottom - rect.top).max(1);
                if width < 80 || height < 60 {
                    return 1;
                }
                let (app_name, exe_path) = process_info_for_hwnd(hwnd);
                ctx.out.push(NativeWindow {
                    hwnd,
                    title,
                    app_name,
                    exe_path,
                    width,
                    height,
                });
            }
            1
        }

        let mut ctx = EnumCtx {
            self_pid: std::process::id(),
            out: Vec::new(),
        };
        // SAFETY: `EnumWindows` invokes `enum_proc` synchronously on this thread while `ctx` lives.
        unsafe {
            let _ = EnumWindows(enum_proc, (&mut ctx as *mut EnumCtx) as isize);
        }
        ctx.out
    }

    pub fn activate_window(hwnd: isize) -> Result<(), String> {
        if hwnd == 0 {
            return Err("対象ウィンドウが見つかりません".to_owned());
        }
        // SAFETY: Valid Win32 calls operating on an enumerated top-level HWND.
        unsafe {
            if IsIconic(hwnd) != 0 {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            }
            let _ = SetForegroundWindow(hwnd);
        }
        Ok(())
    }

    /// Snaps the best target non-Friday window (`target_hwnd` or current foreground/topmost)
    /// into a Windows monitor work-area layout.
    pub fn snap_window(target_hwnd: Option<isize>, layout: &str, gap: i32) -> Result<(), String> {
        let self_pid = std::process::id();
        let hwnd = target_hwnd
            .filter(|&h| h != 0)
            .or_else(|| {
                // SAFETY: Read-only foreground window query.
                let fg = unsafe { GetForegroundWindow() };
                if fg != 0 {
                    let mut pid = 0u32;
                    // SAFETY: Valid pointer `pid`.
                    unsafe {
                        let _ = GetWindowThreadProcessId(fg, &mut pid);
                    }
                    if pid != self_pid {
                        return Some(fg);
                    }
                }
                enumerate_windows().first().map(|w| w.hwnd)
            })
            .ok_or_else(|| "配置できるウィンドウが見つかりません".to_owned())?;

        // SAFETY: Queries monitor work area and applies `ShowWindow` / `SetWindowPos` to `hwnd`.
        unsafe {
            if layout == "maximize" {
                let _ = ShowWindow(hwnd, SW_MAXIMIZE);
                let _ = SetForegroundWindow(hwnd);
                return Ok(());
            }
            if IsIconic(hwnd) != 0 {
                let _ = ShowWindow(hwnd, SW_RESTORE);
            } else {
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            }
            let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
            let mut mi = MonitorInfo {
                cb_size: std::mem::size_of::<MonitorInfo>() as u32,
                rc_monitor: Rect::default(),
                rc_work: Rect::default(),
                dw_flags: 0,
            };
            if GetMonitorInfoW(mon, &mut mi) == 0 {
                return Err("ディスプレイ情報を取得できませんでした".to_owned());
            }
            let work = mi.rc_work;
            let g = gap.max(0);
            let w = (work.right - work.left - g * 2).max(200);
            let h = (work.bottom - work.top - g * 2).max(200);
            let half_w = (w - g) / 2;
            let half_h = (h - g) / 2;
            let x0 = work.left + g;
            let y0 = work.top + g;

            let (x, y, cx, cy) = match layout {
                "left" => (x0, y0, half_w, h),
                "right" => (x0 + half_w + g, y0, w - half_w - g, h),
                "top" => (x0, y0, w, half_h),
                "bottom" => (x0, y0 + half_h + g, w, h - half_h - g),
                "top-left" => (x0, y0, half_w, half_h),
                "top-right" => (x0 + half_w + g, y0, w - half_w - g, half_h),
                "bottom-left" => (x0, y0 + half_h + g, half_w, h - half_h - g),
                "bottom-right" => (
                    x0 + half_w + g,
                    y0 + half_h + g,
                    w - half_w - g,
                    h - half_h - g,
                ),
                "thirds" => (x0, y0, (w - g * 2) / 3, h),
                "center" => {
                    let cw = (w * 72) / 100;
                    let ch = (h * 78) / 100;
                    (x0 + (w - cw) / 2, y0 + (h - ch) / 2, cw, ch)
                }
                _ => (x0, y0, w, h),
            };
            let _ = SetWindowPos(hwnd, 0, x, y, cx, cy, SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = SetForegroundWindow(hwnd);
        }
        Ok(())
    }

    /// Synchronizes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run\Friday` with the current
    /// executable path. Skipped when `FRIDAY_DATA_DIR` is set so isolated tests never mutate the
    /// user's real Windows startup registry.
    pub fn sync_startup_registration(enabled: bool) -> Result<(), String> {
        if std::env::var_os("FRIDAY_DATA_DIR").is_some() {
            return Ok(());
        }
        let subkey = to_wide_null(r"Software\Microsoft\Windows\CurrentVersion\Run");
        let value_name = to_wide_null("Friday");
        let mut hkey: isize = 0;
        // SAFETY: Valid NUL-terminated UTF-16 subkey path and output HKEY pointer.
        let open_rc = unsafe {
            RegOpenKeyExW(
                HKEY_CURRENT_USER,
                subkey.as_ptr(),
                0,
                KEY_SET_VALUE,
                &mut hkey,
            )
        };
        if open_rc != 0 || hkey == 0 {
            return Err(format!(
                "スタートアップレジストリを開けませんでした (code {open_rc})"
            ));
        }
        let result = if enabled {
            let exe = std::env::current_exe()
                .map_err(|e| format!("実行ファイルのパスを取得できませんでした: {e}"))?;
            let quoted = format!("\"{}\"", exe.display());
            let wide = to_wide_null(&quoted);
            let bytes = (wide.len() * std::mem::size_of::<u16>()) as u32;
            // SAFETY: `hkey` is an open registry key and `wide` is NUL-terminated UTF-16 of `bytes` bytes.
            let rc = unsafe {
                RegSetValueExW(
                    hkey,
                    value_name.as_ptr(),
                    0,
                    REG_SZ,
                    wide.as_ptr().cast(),
                    bytes,
                )
            };
            if rc == 0 {
                Ok(())
            } else {
                Err(format!("スタートアップ登録に失敗しました (code {rc})"))
            }
        } else {
            // SAFETY: `hkey` is an open registry key and `value_name` is NUL-terminated UTF-16.
            let rc = unsafe { RegDeleteValueW(hkey, value_name.as_ptr()) };
            if rc == 0 || rc == ERROR_FILE_NOT_FOUND {
                Ok(())
            } else {
                Err(format!("スタートアップ解除に失敗しました (code {rc})"))
            }
        };
        // SAFETY: Closes the key opened above.
        unsafe {
            let _ = RegCloseKey(hkey);
        }
        result
    }
}

#[cfg(not(target_os = "windows"))]
mod imp {
    use super::NativeWindow;
    pub fn shell_open(_target: &str) -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn shell_open_as_admin(_target: &str) -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn reveal_in_explorer(_path: &str) -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn trash_file(_path: &str) -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn empty_recycle_bin() -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn lock_workstation() -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn sleep_system() -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn sign_out() -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn restart_system() -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn shutdown_system() -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn clipboard_sequence_number() -> u32 {
        0
    }
    pub fn read_clipboard_text() -> std::io::Result<Option<String>> {
        Ok(None)
    }
    pub fn write_clipboard_text(_text: &str) -> Result<u32, String> {
        Ok(0)
    }
    pub fn enumerate_windows() -> Vec<NativeWindow> {
        Vec::new()
    }
    pub fn activate_window(_hwnd: isize) -> Result<(), String> {
        Ok(())
    }
    pub fn snap_window(
        _target_hwnd: Option<isize>,
        _layout: &str,
        _gap: i32,
    ) -> Result<(), String> {
        Ok(())
    }
    pub fn sync_startup_registration(_enabled: bool) -> Result<(), String> {
        Ok(())
    }
}

pub use imp::*;

/// Converts enumerated native windows into `friday_core::models::SwitcherWindowItem` cards.
pub fn to_switcher_items(windows: &[NativeWindow]) -> Vec<SwitcherWindowItem> {
    const TONES: [TileTone; 7] = [
        TileTone::Blue,
        TileTone::Teal,
        TileTone::Green,
        TileTone::Amber,
        TileTone::Orange,
        TileTone::Purple,
        TileTone::Slate,
    ];
    windows
        .iter()
        .enumerate()
        .map(|(idx, w)| {
            let ratio = ((w.width as f32 / w.height.max(1) as f32) * 100.0)
                .clamp(90.0, 210.0)
                .round() as u16;
            let badge_key = if idx < 9 {
                format!("{}", idx + 1)
            } else {
                String::new()
            };
            let tone = tone_for_app(&w.app_name).unwrap_or(TONES[idx % TONES.len()]);
            SwitcherWindowItem {
                id: format!("hwnd:{}", w.hwnd),
                title: w.title.clone(),
                app_name: w.app_name.clone(),
                exe_path: w.exe_path.clone(),
                tone,
                aspect_ratio: ratio,
                badge_key,
            }
        })
        .collect()
}

fn tone_for_app(app_name: &str) -> Option<TileTone> {
    let lower = app_name.to_ascii_lowercase();
    if lower.contains("code") || lower.contains("edge") || lower.contains("chrome") {
        Some(TileTone::Blue)
    } else if lower.contains("terminal") || lower.contains("powershell") || lower.contains("cmd") {
        Some(TileTone::Ink)
    } else if lower.contains("excel") || lower.contains("spotify") {
        Some(TileTone::Green)
    } else if lower.contains("explorer") || lower.contains("notepad") {
        Some(TileTone::Amber)
    } else if lower.contains("slack") || lower.contains("discord") || lower.contains("teams") {
        Some(TileTone::Purple)
    } else if lower.contains("firefox") || lower.contains("claude") {
        Some(TileTone::Orange)
    } else {
        None
    }
}
