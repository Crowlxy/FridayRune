//! Minimal, zero-dependency Windows Win32 API bindings for shell execution, clipboard,
//! system actions, Window Switcher enumeration, and Window Management snapping.
//!
//! Every `unsafe` block is narrowly scoped and carries a `// SAFETY:` invariant.

use friday_core::models::{SwitcherWindowItem, TileTone};

#[cfg(any(windows, test))]
fn clipboard_is_private(excluded: bool, history_permission: Option<Option<u32>>) -> bool {
    excluded || matches!(history_permission, Some(None | Some(0)))
}

#[cfg(any(windows, test))]
const MAX_CLIPBOARD_TEXT_UNITS: usize = 32_000;

#[cfg(any(windows, test))]
fn clipboard_text_within_limit(units: &[u16]) -> Option<String> {
    let bounded = &units[..units.len().min(MAX_CLIPBOARD_TEXT_UNITS + 1)];
    let end = bounded
        .iter()
        .position(|&unit| unit == 0)
        .unwrap_or(bounded.len());
    (end <= MAX_CLIPBOARD_TEXT_UNITS).then(|| String::from_utf16_lossy(&bounded[..end]))
}

#[cfg(any(windows, test))]
fn is_password_manager(app: &str) -> bool {
    [
        "1password",
        "keepass",
        "keepassxc",
        "bitwarden",
        "enpass",
        "dashlane",
        "lastpass",
        "roboform",
        "nordpass",
        "protonpass",
    ]
    .iter()
    .any(|stem| app.eq_ignore_ascii_case(stem))
}

#[cfg(any(windows, test))]
fn matches_excluded_app(app: &str, excluded_apps: &[String]) -> bool {
    if app.is_empty() || excluded_apps.is_empty() {
        return false;
    }
    excluded_apps.iter().any(|entry| {
        let stem = entry
            .trim()
            .trim_end_matches(".exe")
            .trim_end_matches(".EXE");
        !stem.is_empty() && app.eq_ignore_ascii_case(stem)
    })
}

#[cfg(any(windows, test))]
fn matches_excluded_title(title: &str, excluded_titles: &[String]) -> bool {
    if title.is_empty() || excluded_titles.is_empty() {
        return false;
    }
    let lower = title.to_lowercase();
    excluded_titles.iter().any(|needle| {
        let n = needle.trim();
        !n.is_empty() && lower.contains(&n.to_lowercase())
    })
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_wide_drop_file_lists() {
        let mut bytes = vec![0u8; 20];
        bytes[0] = 20; // pFiles
        bytes[16] = 1; // fWide
        for path in [r"C:\a.txt", r"D:\資料"] {
            bytes.extend(path.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
        }
        bytes.extend([0, 0]);
        assert_eq!(super::drop_files_paths(&bytes), [r"C:\a.txt", r"D:\資料"]);
        bytes[16] = 0;
        assert!(
            super::drop_files_paths(&bytes).is_empty(),
            "ANSI lists are not read"
        );
        assert!(super::drop_files_paths(&bytes[..10]).is_empty());
    }

    /// Writes a 3×2 picture to the real clipboard (run by hand: it replaces the clipboard).
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn writes_image_clips_as_dib_to_the_real_clipboard() {
        let rgba: Vec<u8> = (0..6)
            .flat_map(|i| [i * 40, 0, 255 - i * 40, 255])
            .collect();
        assert!(super::write_clipboard_image(None, 3, 2, &rgba).is_ok());
        assert!(super::write_clipboard_image(None, 3, 3, &rgba).is_err());
    }

    use super::*;

    #[test]
    fn placement_reverses_asymmetric_dwm_frame_margins() {
        use friday_core::window_layout::PixelRect;
        let outer = PixelRect::new(10, 20, 1010, 810);
        let frame = PixelRect::new(17, 20, 1001, 798);
        let target = PixelRect::new(-1920, 12, -960, 1020);
        assert_eq!(
            outer_for_visible(target, outer, frame),
            PixelRect::new(-1927, 12, -951, 1032)
        );
    }

    #[test]
    fn clipboard_dib_conversion_accounts_for_headers_and_requires_all_pixels() {
        let mut dib = vec![0; 44];
        dib[..4].copy_from_slice(&40u32.to_le_bytes());
        dib[4..8].copy_from_slice(&1u32.to_le_bytes());
        dib[8..12].copy_from_slice(&(-1i32).to_le_bytes());
        dib[12..14].copy_from_slice(&1u16.to_le_bytes());
        dib[14..16].copy_from_slice(&24u16.to_le_bytes());
        let bmp = bmp_from_dib(&dib).unwrap();
        assert_eq!(&bmp[..2], b"BM");
        assert_eq!(&bmp[10..14], &54u32.to_le_bytes());
        assert_eq!(&bmp[14..], &dib);
        assert!(bmp_from_dib(&dib[..43]).is_none());
    }

    #[test]
    fn clipboard_exclusion_and_history_permission_are_fail_closed() {
        assert!(clipboard_is_private(true, Some(Some(1))));
        assert!(clipboard_is_private(false, Some(Some(0))));
        assert!(clipboard_is_private(false, Some(None)));
        assert!(!clipboard_is_private(false, Some(Some(1))));
        assert!(!clipboard_is_private(false, None));
        assert!(matches_excluded_app(
            "MyVault",
            &["myvault.exe".to_owned(), "Other".to_owned()]
        ));
        assert!(!matches_excluded_app(
            "Notepad",
            &["myvault.exe".to_owned()]
        ));
        assert!(matches_excluded_title(
            "Sign in - Secret Vault",
            &["secret vault".to_owned()]
        ));
        assert!(!matches_excluded_title(
            "Document.txt",
            &["secret vault".to_owned()]
        ));
    }

    #[test]
    fn password_manager_detection_matches_executable_stems_case_insensitively() {
        for app in [
            "1Password",
            "KeePass",
            "KeePassXC",
            "BITWARDEN",
            "Enpass",
            "Dashlane",
            "LastPass",
            "RoboForm",
            "NordPass",
            "ProtonPass",
        ] {
            assert!(is_password_manager(app));
        }
        assert!(!is_password_manager("bitwarden-helper"));
        assert!(!is_password_manager("notepad"));
    }

    #[test]
    fn clipboard_text_limit_rejects_oversize_content_without_truncating() {
        let mut text: Vec<_> = "😀"
            .repeat(MAX_CLIPBOARD_TEXT_UNITS / 2)
            .encode_utf16()
            .collect();
        text.extend([0, u16::from(b'a')]);
        assert_eq!(
            clipboard_text_within_limit(&text)
                .unwrap()
                .encode_utf16()
                .count(),
            MAX_CLIPBOARD_TEXT_UNITS
        );
        text[MAX_CLIPBOARD_TEXT_UNITS] = u16::from(b'a');
        assert_eq!(clipboard_text_within_limit(&text), None);
    }
}

#[cfg(windows)]
const MODIFIER_VKS: [i32; 8] = [0xA0, 0xA1, 0xA2, 0xA3, 0xA4, 0xA5, 0x5B, 0x5C];

fn command_working_directory(directory: Option<&str>) -> Result<Option<&std::path::Path>, String> {
    directory
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(|directory| {
            let path = std::path::Path::new(directory);
            if path.is_dir() {
                Ok(path)
            } else {
                Err(format!(
                    "作業フォルダーが見つからないか、ディレクトリではありません: {directory}"
                ))
            }
        })
        .transpose()
}

#[cfg(any(windows, test))]
fn outer_for_visible(
    target: friday_core::window_layout::PixelRect,
    outer: friday_core::window_layout::PixelRect,
    visible: friday_core::window_layout::PixelRect,
) -> friday_core::window_layout::PixelRect {
    friday_core::window_layout::PixelRect::new(
        target.left - (visible.left - outer.left),
        target.top - (visible.top - outer.top),
        target.right + (outer.right - visible.right),
        target.bottom + (outer.bottom - visible.bottom),
    )
}

#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) enum ClipboardCapture {
    Text(String),
    Image(Vec<u8>),
    /// Files copied in Explorer (`CF_HDROP`), at most [`MAX_CLIPBOARD_FILES`].
    Files(Vec<String>),
}

/// Files kept from one copy (C# `ClipboardCapturePolicy.MaxFiles`).
pub(crate) const MAX_CLIPBOARD_FILES: usize = 32;

/// Paths of a `DROPFILES` block (`CF_HDROP`): the header's `pFiles` offset, then NUL-separated
/// UTF-16 paths ending with an empty one. ANSI lists (`fWide` = 0) are not read.
#[cfg_attr(not(windows), allow(dead_code))]
fn drop_files_paths(bytes: &[u8]) -> Vec<String> {
    let dword = |at: usize| {
        bytes
            .get(at..at + 4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    };
    let (Some(offset), Some(wide)) = (dword(0), dword(16)) else {
        return Vec::new();
    };
    let Some(list) = bytes.get(offset as usize..).filter(|_| wide != 0) else {
        return Vec::new();
    };
    let units: Vec<u16> = list
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| u16::from_le_bytes(*c))
        .collect();
    units
        .split(|&u| u == 0)
        .take_while(|path| !path.is_empty())
        .filter_map(|path| String::from_utf16(path).ok())
        .collect()
}

/// Whether `path` is under a temporary folder whose files vanish soon (C#
/// `ClipboardCapturePolicy.IsVolatile`): `%TEMP%`, `%LOCALAPPDATA%\Temp`, the browser cache,
/// `%WINDIR%\Temp`.
#[cfg_attr(not(windows), allow(dead_code))]
fn is_volatile_path(path: &str) -> bool {
    let env = |name: &str| std::env::var(name).unwrap_or_default();
    let local = env("LOCALAPPDATA");
    let roots = [
        std::env::temp_dir().display().to_string(),
        format!(r"{local}\Temp"),
        format!(r"{local}\Microsoft\Windows\INetCache"),
        format!(r"{}\Temp", env("WINDIR")),
    ];
    let lower = path.to_lowercase();
    roots.iter().any(|root| {
        let root = root.trim_end_matches('\\').to_lowercase();
        root.len() > 3 && lower.starts_with(&format!("{root}\\"))
    })
}

pub(crate) const MAX_CLIPBOARD_IMAGE_BYTES: usize = 32 * 1024 * 1024;

#[cfg(any(windows, test))]
fn bmp_from_dib(dib: &[u8]) -> Option<Vec<u8>> {
    let word = |offset| {
        Some(u16::from_le_bytes(
            dib.get(offset..offset + 2)?.try_into().ok()?,
        ))
    };
    let dword = |offset| {
        Some(u32::from_le_bytes(
            dib.get(offset..offset + 4)?.try_into().ok()?,
        ))
    };
    let header = dword(0)? as usize;
    if !matches!(header, 40 | 52 | 56 | 108 | 124) || dib.len() < header || word(12)? != 1 {
        return None;
    }
    let bits = word(14)?;
    if !matches!(bits, 1 | 4 | 8 | 16 | 24 | 32) {
        return None;
    }
    let compression = dword(16)?;
    if !matches!(compression, 0 | 1 | 2 | 3 | 6) {
        return None;
    }
    let masks = match (header, compression) {
        (40, 3) => 12,
        (40, 6) => 16,
        _ => 0,
    };
    let colors = match dword(32)? {
        0 if bits <= 8 => 1usize << bits,
        count => usize::try_from(count).ok()?,
    };
    let pixel_offset = header
        .checked_add(masks)?
        .checked_add(colors.checked_mul(4)?)?;
    let width = dword(4)? as i32;
    let height = (dword(8)? as i32).unsigned_abs();
    if width <= 0
        || height == 0
        || width as u64 * u64::from(height) > 100_000_000
        || pixel_offset >= dib.len()
    {
        return None;
    }
    if matches!(compression, 0 | 3 | 6) {
        let row_bytes = (width as u64 * u64::from(bits)).div_ceil(32) * 4;
        if ((dib.len() - pixel_offset) as u64) < row_bytes * u64::from(height) {
            return None;
        }
    }
    let size = dib.len().checked_add(14)?;
    if size > MAX_CLIPBOARD_IMAGE_BYTES {
        return None;
    }
    let mut bmp = Vec::with_capacity(size);
    bmp.extend_from_slice(b"BM");
    bmp.extend_from_slice(&(size as u32).to_le_bytes());
    bmp.extend_from_slice(&[0; 4]);
    bmp.extend_from_slice(&((pixel_offset + 14) as u32).to_le_bytes());
    bmp.extend_from_slice(dib);
    Some(bmp)
}

#[derive(Default)]
pub(crate) struct WindowManagement {
    #[cfg(windows)]
    memory: friday_core::window_layout::WindowActionMemory<isize>,
    #[cfg(windows)]
    partitions: std::collections::HashMap<isize, &'static str>,
}

/// Native Win32 window info for Window Switcher & Window Management.
#[derive(Clone, Debug)]
pub struct NativeWindow {
    pub hwnd: isize,
    pub title: String,
    pub app_name: String,
    pub exe_path: Option<String>,
    pub width: i32,
    pub height: i32,
    pub minimized: bool,
    pub monitor: isize,
}

#[cfg(target_os = "windows")]
mod imp {
    use super::{MODIFIER_VKS, NativeWindow, WindowManagement, command_working_directory};
    use friday_core::window_layout::{
        CycleMode, PixelRect, WindowAction, WindowEdge, WindowLayoutRequest, WorkArea,
        calculate_window_layout, cycle_length, find_window_command,
    };
    use std::ffi::OsStr;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use std::process::Command;
    use std::ptr;

    type Hwnd = isize;
    type Hinstance = isize;
    type Handle = isize;
    type Hmonitor = isize;
    type Bool = i32;

    const SW_SHOWNORMAL: i32 = 1;
    const SW_MINIMIZE: i32 = 6;
    const SW_RESTORE: i32 = 9;
    const SW_MAXIMIZE: i32 = 3;
    const INPUT_KEYBOARD: u32 = 1;
    const KEYEVENTF_EXTENDEDKEY: u32 = 0x0001;
    const KEYEVENTF_KEYUP: u32 = 0x0002;
    const VK_CONTROL: u16 = 0x11;
    const VK_V: u16 = 0x56;
    const CF_UNICODETEXT: u32 = 13;
    const CF_HDROP: u32 = 15;
    const DRIVE_FIXED: u32 = 3;
    const GMEM_MOVEABLE: u32 = 0x0002;
    const HWND_MESSAGE: Hwnd = -3;
    const GWL_EXSTYLE: i32 = -20;
    const WS_EX_TOOLWINDOW: isize = 0x0000_0080;
    const WS_EX_APPWINDOW: isize = 0x0004_0000;
    const WS_EX_NOACTIVATE: isize = 0x0800_0000;
    const DWMWA_EXTENDED_FRAME_BOUNDS: u32 = 9;
    const DWMWA_CLOAKED: u32 = 14;
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    const MONITOR_DEFAULTTONEAREST: u32 = 2;
    const SWP_NOSIZE: u32 = 0x0001;
    const SWP_NOMOVE: u32 = 0x0002;
    const SWP_NOOWNERZORDER: u32 = 0x0200;
    const SWP_NOZORDER: u32 = 0x0004;
    const SWP_NOACTIVATE: u32 = 0x0010;
    const FO_DELETE: u32 = 0x0003;
    const FOF_SILENT: u16 = 0x0004;
    const FOF_NOCONFIRMATION: u16 = 0x0010;
    const FOF_ALLOWUNDO: u16 = 0x0040;
    const FOF_NOERRORUI: u16 = 0x0400;
    const HKEY_CURRENT_USER: isize = -2147483647; // 0x80000001
    const HKEY_LOCAL_MACHINE: isize = -2147483646; // 0x80000002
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
    #[derive(Default)]
    struct Point {
        x: i32,
        y: i32,
    }

    #[repr(C)]
    #[derive(Default)]
    struct WindowPlacement {
        length: u32,
        flags: u32,
        show_cmd: u32,
        min_position: [i32; 2],
        max_position: [i32; 2],
        normal_position: Rect,
    }

    #[repr(C)]
    struct MonitorInfo {
        cb_size: u32,
        rc_monitor: Rect,
        rc_work: Rect,
        dw_flags: u32,
    }

    #[repr(C)]
    #[derive(Clone, Copy, Default)]
    struct SystemTime {
        year: u16,
        month: u16,
        day_of_week: u16,
        day: u16,
        hour: u16,
        minute: u16,
        second: u16,
        milliseconds: u16,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct KeybdInput {
        w_vk: u16,
        w_scan: u16,
        dw_flags: u32,
        time: u32,
        dw_extra_info: usize,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    union InputUnion {
        ki: KeybdInput,
        // MOUSEINPUT is 32 bytes on x64 (24 on x86); pad union to match Windows `INPUT`.
        _pad: [usize; 4],
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Input {
        r#type: u32,
        u: InputUnion,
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
    }

    #[link(name = "shlwapi")]
    unsafe extern "system" {
        fn AssocQueryStringW(
            flags: u32,
            str_kind: u32,
            psz_assoc: *const u16,
            psz_extra: *const u16,
            psz_out: *mut u16,
            pcch_out: *mut u32,
        ) -> i32;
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
        fn RegGetValueW(
            key: isize,
            subkey: *const u16,
            value: *const u16,
            flags: u32,
            kind: *mut u32,
            data: *mut std::ffi::c_void,
            bytes: *mut u32,
        ) -> u32;
        fn RegDeleteValueW(hkey: isize, lp_value_name: *const u16) -> u32;
        fn RegCloseKey(hkey: isize) -> u32;
        fn RegEnumKeyExW(
            hkey: isize,
            index: u32,
            name: *mut u16,
            name_len: *mut u32,
            reserved: *mut u32,
            class: *mut u16,
            class_len: *mut u32,
            last_write: *mut u64,
        ) -> u32;
    }

    #[link(name = "user32")]
    unsafe extern "system" {
        fn LockWorkStation() -> Bool;
        fn ExitWindowsEx(u_flags: u32, dw_reason: u32) -> Bool;
        fn GetClipboardSequenceNumber() -> u32;
        fn OpenClipboard(hwnd_new_owner: Hwnd) -> Bool;
        fn CloseClipboard() -> Bool;
        fn GetClipboardOwner() -> Hwnd;
        fn RegisterClipboardFormatW(format: *const u16) -> u32;
        fn IsClipboardFormatAvailable(format: u32) -> Bool;
        fn EmptyClipboard() -> Bool;
        fn GetClipboardData(u_format: u32) -> Handle;
        fn SetClipboardData(u_format: u32, h_mem: Handle) -> Handle;
        fn GetClassNameW(hwnd: Hwnd, lp_class_name: *mut u16, n_max_count: i32) -> i32;
        fn GetAsyncKeyState(v_key: i32) -> i16;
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
        fn EnumChildWindows(
            parent: Hwnd,
            callback: unsafe extern "system" fn(Hwnd, isize) -> Bool,
            data: isize,
        ) -> Bool;
        fn IsWindowVisible(hwnd: Hwnd) -> Bool;
        fn IsWindow(hwnd: Hwnd) -> Bool;
        fn IsZoomed(hwnd: Hwnd) -> Bool;
        fn SetThreadDpiAwarenessContext(context: isize) -> isize;
        fn IsIconic(hwnd: Hwnd) -> Bool;
        fn GetWindow(hwnd: Hwnd, cmd: u32) -> Hwnd;
        fn GetAncestor(hwnd: Hwnd, flags: u32) -> Hwnd;
        fn GetWindowPlacement(hwnd: Hwnd, placement: *mut WindowPlacement) -> Bool;
        fn PostMessageW(hwnd: Hwnd, message: u32, wparam: usize, lparam: isize) -> Bool;
        fn MonitorFromPoint(point: Point, flags: u32) -> Hmonitor;
        fn GetCursorPos(point: *mut Point) -> Bool;
        fn GetWindowTextLengthW(hwnd: Hwnd) -> i32;
        fn GetWindowTextW(hwnd: Hwnd, lp_string: *mut u16, n_max_count: i32) -> i32;
        fn GetWindowLongPtrW(hwnd: Hwnd, n_index: i32) -> isize;
        fn GetWindowRect(hwnd: Hwnd, lp_rect: *mut Rect) -> Bool;
        fn GetWindowThreadProcessId(hwnd: Hwnd, lpdw_process_id: *mut u32) -> u32;
        fn GetForegroundWindow() -> Hwnd;
        fn SetForegroundWindow(hwnd: Hwnd) -> Bool;
        fn BringWindowToTop(hwnd: Hwnd) -> Bool;
        fn AttachThreadInput(from: u32, to: u32, attach: Bool) -> Bool;
        fn SwitchToThisWindow(hwnd: Hwnd, alt_tab: Bool);
        fn RedrawWindow(hwnd: Hwnd, update: *const Rect, region: Handle, flags: u32) -> Bool;
        fn ShowWindow(hwnd: Hwnd, n_cmd_show: i32) -> Bool;
        fn MonitorFromWindow(hwnd: Hwnd, dw_flags: u32) -> Hmonitor;
        fn GetMonitorInfoW(h_monitor: Hmonitor, lpmi: *mut MonitorInfo) -> Bool;
        fn EnumDisplayMonitors(
            hdc: Handle,
            lprc_clip: *const Rect,
            lpfn_enum: unsafe extern "system" fn(Hmonitor, Handle, *mut Rect, isize) -> Bool,
            dw_data: isize,
        ) -> Bool;
        fn SendInput(c_inputs: u32, p_inputs: *const Input, cb_size: i32) -> u32;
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
        fn GetCurrentThreadId() -> u32;
        fn CompareStringOrdinal(
            a: *const u16,
            a_len: i32,
            b: *const u16,
            b_len: i32,
            ignore_case: Bool,
        ) -> i32;
        fn CompareStringEx(
            locale: *const u16,
            flags: u32,
            a: *const u16,
            a_len: i32,
            b: *const u16,
            b_len: i32,
            version: *const core::ffi::c_void,
            reserved: *mut core::ffi::c_void,
            param: isize,
        ) -> i32;
        fn MoveFileW(source: *const u16, destination: *const u16) -> i32;
        fn LoadLibraryExW(name: *const u16, file: Handle, flags: u32) -> Handle;
        fn GetProcAddress(module: Handle, name: *const u8) -> *const std::ffi::c_void;
        fn GetLocalTime(lp_system_time: *mut SystemTime);
        fn GetLocaleInfoEx(locale: *const u16, lc_type: u32, data: *mut u16, len: i32) -> i32;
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
        fn GetDriveTypeW(lp_root_path_name: *const u16) -> u32;
    }

    #[link(name = "version")]
    unsafe extern "system" {
        fn GetFileVersionInfoSizeW(name: *const u16, handle: *mut u32) -> u32;
        fn GetFileVersionInfoW(
            name: *const u16,
            handle: u32,
            len: u32,
            data: *mut std::ffi::c_void,
        ) -> Bool;
        fn VerQueryValueW(
            data: *const std::ffi::c_void,
            key: *const u16,
            value: *mut *mut std::ffi::c_void,
            len: *mut u32,
        ) -> Bool;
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
        fn GetPwrCapabilities(lp_capabilities: *mut u8) -> u8;
    }

    fn to_wide_null(s: &str) -> Vec<u16> {
        OsStr::new(s).encode_wide().chain(Some(0)).collect()
    }

    pub fn shell_open(target: &str) -> Result<(), String> {
        shell_open_with(target, None, None)
    }

    pub(crate) fn open_web_target(target: &str, browser: Option<&str>) -> Result<(), String> {
        let Some(key) = browser.filter(|key| !key.trim().is_empty()) else {
            return shell_open(target);
        };
        let exe = registered_browser(key)
            .ok_or_else(|| format!("設定のブラウザが見つかりません: {key}"))?;
        if target.chars().any(char::is_control) {
            return Err("Web リンクを開けませんでした".to_owned());
        }
        let args = format!("\"{}\"", target.replace('"', "%22"));
        shell_open_with(&exe, Some(&args), None)
    }

    /// The browser a web tile opens with (C# `BrowserIcon.ExecutableFor`): the configured browser
    /// (no silent fallback when it is missing), else Windows' default for https → http → .html.
    pub(crate) fn browser_executable(browser: Option<&str>) -> Option<String> {
        if let Some(key) = browser.filter(|key| !key.trim().is_empty()) {
            return registered_browser(key);
        }
        const ASSOCSTR_EXECUTABLE: u32 = 2;
        const CAPACITY: u32 = 520;
        let verb = to_wide_null("open");
        for association in ["https", "http", ".html"] {
            let assoc = to_wide_null(association);
            let mut buffer = vec![0u16; CAPACITY as usize];
            let mut length = CAPACITY;
            // SAFETY: Both strings are NUL-terminated, `buffer` holds `length` u16s and
            // `length` is a valid in/out pointer for the duration of the call.
            let hr = unsafe {
                AssocQueryStringW(
                    0,
                    ASSOCSTR_EXECUTABLE,
                    assoc.as_ptr(),
                    verb.as_ptr(),
                    buffer.as_mut_ptr(),
                    &mut length,
                )
            };
            if hr < 0 || length <= 1 {
                continue;
            }
            let path = String::from_utf16_lossy(&buffer[..(length as usize - 1).min(buffer.len())]);
            if std::path::Path::new(&path).is_file() {
                return Some(path);
            }
        }
        None
    }

    /// C# `BrowserCatalog.Enumerate`: browsers under `Clients\StartMenuInternet` (current user,
    /// then 64-bit, then 32-bit machine keys; first wins), as (key, name) sorted by name.
    /// Entries whose program is missing and Internet Explorer are left out.
    pub(crate) fn registered_browsers() -> Vec<(String, String)> {
        const KEY_READ: u32 = 0x2_0019;
        const STRING_TYPES: u32 = 0x06;
        let clients = to_wide_null(r"SOFTWARE\Clients\StartMenuInternet");
        let mut found: Vec<(String, String)> = Vec::new();
        for (hive, view) in [
            (HKEY_CURRENT_USER, 0),
            (HKEY_LOCAL_MACHINE, 0x0100),
            (HKEY_LOCAL_MACHINE, 0x0200),
        ] {
            let mut hkey: isize = 0;
            // SAFETY: Predefined hive, NUL-terminated subkey and a valid out pointer.
            if unsafe { RegOpenKeyExW(hive, clients.as_ptr(), 0, KEY_READ | view, &mut hkey) } != 0
                || hkey == 0
            {
                continue;
            }
            for index in 0..256 {
                let mut name = [0u16; 256];
                let mut len = name.len() as u32;
                // SAFETY: `hkey` is open; `name` holds `len` u16s; optional outputs are null.
                let rc = unsafe {
                    RegEnumKeyExW(
                        hkey,
                        index,
                        name.as_mut_ptr(),
                        &mut len,
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                        ptr::null_mut(),
                    )
                };
                if rc != 0 {
                    break;
                }
                let key = String::from_utf16_lossy(&name[..(len as usize).min(name.len())]);
                if found.iter().any(|(k, _)| k.eq_ignore_ascii_case(&key))
                    || registered_browser(&key).is_none()
                {
                    continue;
                }
                let sub = to_wide_null(&key);
                let mut display = vec![0u16; 512];
                let mut bytes = (display.len() * std::mem::size_of::<u16>()) as u32;
                // SAFETY: `hkey` is open, `sub` is NUL-terminated, the default value (null name)
                // is read into `display` whose byte capacity is `bytes`.
                let rc = unsafe {
                    RegGetValueW(
                        hkey,
                        sub.as_ptr(),
                        ptr::null(),
                        STRING_TYPES,
                        ptr::null_mut(),
                        display.as_mut_ptr().cast(),
                        &mut bytes,
                    )
                };
                let shown = if rc == 0 {
                    String::from_utf16_lossy(&display[..(bytes as usize / 2).min(display.len())])
                        .trim_end_matches('\0')
                        .trim()
                        .to_owned()
                } else {
                    String::new()
                };
                // `@file,-id` is a resource reference; C# shows the key name instead.
                let shown = if shown.is_empty() || shown.starts_with('@') {
                    key.clone()
                } else {
                    shown
                };
                found.push((key, shown));
            }
            // SAFETY: Closes the key opened above.
            unsafe { RegCloseKey(hkey) };
        }
        found.sort_by_key(|(_, name)| name.to_lowercase());
        found
    }

    fn registered_browser(key: &str) -> Option<String> {
        const STRING_TYPES: u32 = 0x06;
        if key.contains(['\\', '/', '\0']) || key.eq_ignore_ascii_case("IEXPLORE.EXE") {
            return None;
        }
        let path = to_wide_null(&format!(
            r"SOFTWARE\Clients\StartMenuInternet\{key}\shell\open\command"
        ));
        let mut command = vec![0u16; 32768];
        for (hive, view) in [
            (HKEY_CURRENT_USER, 0),
            (HKEY_LOCAL_MACHINE, 0x0001_0000),
            (HKEY_LOCAL_MACHINE, 0x0002_0000),
        ] {
            let mut bytes = (command.len() * std::mem::size_of::<u16>()) as u32;
            // SAFETY: The predefined hives and flags are valid, the subkey is NUL terminated,
            // and command is writable for the exact byte capacity passed to RegGetValueW.
            let rc = unsafe {
                RegGetValueW(
                    hive,
                    path.as_ptr(),
                    ptr::null(),
                    STRING_TYPES | view,
                    ptr::null_mut(),
                    command.as_mut_ptr().cast(),
                    &mut bytes,
                )
            };
            if rc != 0 {
                continue;
            }
            let wide = &command[..(bytes as usize / 2).min(command.len())];
            let command = String::from_utf16_lossy(wide)
                .trim_end_matches('\0')
                .trim()
                .to_owned();
            let exe = if let Some(quoted) = command.strip_prefix('"') {
                quoted
                    .split_once('"')
                    .map(|(name, _)| name)
                    .unwrap_or_default()
            } else {
                &command[..command
                    .to_ascii_lowercase()
                    .find(".exe")
                    .map_or(command.len(), |end| end + 4)]
            };
            let file = std::path::Path::new(exe);
            if file.is_absolute() && file.is_file() {
                return Some(exe.to_owned());
            }
        }
        None
    }

    pub fn shell_open_with(
        target: &str,
        args: Option<&str>,
        working_directory: Option<&str>,
    ) -> Result<(), String> {
        let verb = to_wide_null("open");
        let file = to_wide_null(target);
        let args = args.map(to_wide_null);
        let directory = working_directory.map(to_wide_null);
        // SAFETY: Each pointer is null or a live, NUL-terminated UTF-16 buffer.
        let rc = unsafe {
            ShellExecuteW(
                0,
                verb.as_ptr(),
                file.as_ptr(),
                args.as_ref().map_or(ptr::null(), Vec::as_ptr),
                directory.as_ref().map_or(ptr::null(), Vec::as_ptr),
                SW_SHOWNORMAL,
            )
        };
        if rc > 32 {
            Ok(())
        } else {
            Err(format!("開けませんでした (ShellExecuteW code {rc})"))
        }
    }

    pub(crate) fn launch_custom_command(
        target: &str,
        args: Option<&str>,
        directory: Option<&str>,
    ) -> Result<(), String> {
        use std::os::windows::process::CommandExt;
        let directory = command_working_directory(directory)?;
        if std::path::Path::new(target).extension().is_none_or(|ext| {
            ["exe", "com", "cmd", "bat"]
                .iter()
                .any(|kind| ext.eq_ignore_ascii_case(kind))
        }) {
            let mut command = Command::new(target);
            if let Some(args) = args {
                command.raw_arg(args);
            }
            if let Some(directory) = directory {
                command.current_dir(directory);
            }
            const CREATE_BREAKAWAY_FROM_JOB: u32 = 0x0100_0000;
            match command.creation_flags(CREATE_BREAKAWAY_FROM_JOB).spawn() {
                Ok(_) => return Ok(()),
                // A host job can deny breakaway. Try normal Shell activation in that case
                // and for executable names that only exist in Shell's App Paths.
                Err(error) if matches!(error.raw_os_error(), Some(2 | 5)) => {}
                Err(error) => return Err(format!("コマンドを起動できません: {target}: {error}")),
            }
        }
        shell_open_with(target, args, directory.and_then(std::path::Path::to_str))
    }

    pub fn eq_ordinal_ignore_case(a: &str, b: &str) -> bool {
        if a.is_ascii() && b.is_ascii() {
            return a.eq_ignore_ascii_case(b);
        }
        let a: Vec<_> = a.encode_utf16().collect();
        let b: Vec<_> = b.encode_utf16().collect();
        let (Ok(a_len), Ok(b_len)) = (i32::try_from(a.len()), i32::try_from(b.len())) else {
            return false;
        };
        // SAFETY: Both pointers refer to UTF-16 buffers with the specified lengths.
        unsafe { CompareStringOrdinal(a.as_ptr(), a_len, b.as_ptr(), b_len, 1) == 2 }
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

    /// Returns whether `path` resides on a local fixed drive that supports Recycle Bin deletion
    /// (matching C# `MainWindow.FileSearch.MoveToTrashAsync`: rejects UNC & removable drives).
    pub fn is_fixed_drive_recyclable(path: &str) -> bool {
        let trimmed = path.trim();
        if trimmed.len() < 3 || trimmed.starts_with(r"\\") {
            return false;
        }
        let bytes = trimmed.as_bytes();
        if !bytes[0].is_ascii_alphabetic() || bytes[1] != b':' || !matches!(bytes[2], b'\\' | b'/')
        {
            return false;
        }
        let root = format!("{}:\\", bytes[0] as char);
        let wide = to_wide_null(&root);
        // SAFETY: `wide` is a valid NUL-terminated UTF-16 drive root string.
        unsafe { GetDriveTypeW(wide.as_ptr()) == DRIVE_FIXED }
    }

    pub fn trash_file(path: &str) -> Result<(), String> {
        if !is_fixed_drive_recyclable(path) {
            return Err("この場所の項目はゴミ箱へ移動できません".to_owned());
        }
        trash_file_with_owner(path, 0, 0)
    }

    pub(crate) fn trash_note_file(path: &str) -> Result<(), String> {
        const FOF_WANTNUKEWARNING: u16 = 0x4000;
        let owner = PASTEABLE_OWN_HWND.load(std::sync::atomic::Ordering::Relaxed);
        trash_file_with_owner(path, owner, FOF_WANTNUKEWARNING)
    }

    fn trash_file_with_owner(path: &str, owner: isize, flags: u16) -> Result<(), String> {
        // SHFileOperationW requires a double-NUL-terminated string list.
        let mut from: Vec<u16> = OsStr::new(path).encode_wide().collect();
        from.push(0);
        from.push(0);
        let mut op = ShFileOpStructW {
            hwnd: owner,
            w_func: FO_DELETE,
            p_from: from.as_ptr(),
            p_to: ptr::null(),
            f_flags: FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_SILENT | FOF_NOERRORUI | flags,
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

    pub(crate) fn compare_japanese(a: &str, b: &str) -> std::cmp::Ordering {
        let locale = to_wide_null("ja-JP");
        let (wide_a, wide_b) = (to_wide_null(a), to_wide_null(b));
        // SAFETY: These are live UTF-16 strings; the three optional parameters are unused.
        let result = unsafe {
            CompareStringEx(
                locale.as_ptr(),
                1,
                wide_a.as_ptr(),
                -1,
                wide_b.as_ptr(),
                -1,
                ptr::null(),
                ptr::null_mut(),
                0,
            )
        };
        if result == 0 {
            a.cmp(b)
        } else {
            result.cmp(&2)
        }
    }

    pub(crate) fn rename_note_file(source: &Path, destination: &Path) -> std::io::Result<()> {
        let wide = |path: &Path| {
            path.as_os_str()
                .encode_wide()
                .chain([0])
                .collect::<Vec<_>>()
        };
        let (source, destination) = (wide(source), wide(destination));
        // SAFETY: Both arguments point to live, NUL-terminated UTF-16 paths.
        if unsafe { MoveFileW(source.as_ptr(), destination.as_ptr()) } == 0 {
            Err(std::io::Error::last_os_error())
        } else {
            Ok(())
        }
    }

    /// C# `NativeSystemActions` `OpenRecycleBin`: opens `shell:RecycleBinFolder` in Explorer.
    pub fn open_recycle_bin() -> Result<(), String> {
        shell_open("shell:RecycleBinFolder")
    }

    /// `(can_sleep, can_hibernate)` from `GetPwrCapabilities`, as C# `NativeSystemActions`:
    /// sleep needs S1–S3; hibernate needs S4, a hibernation file, and a full file (type 2).
    pub fn power_capabilities() -> (bool, bool) {
        // SYSTEM_POWER_CAPABILITIES is 76 bytes; read the BOOLEAN fields by offset like C#:
        // S1..S4 at 3..=6, HiberFilePresent at 8, HiberFileType at 22.
        let mut caps = [0u8; 128];
        // SAFETY: `caps` is a writable buffer larger than SYSTEM_POWER_CAPABILITIES.
        let ok = unsafe { GetPwrCapabilities(caps.as_mut_ptr()) };
        if ok == 0 {
            return (false, false);
        }
        let can_sleep = caps[3] != 0 || caps[4] != 0 || caps[5] != 0;
        let can_hibernate = caps[6] != 0 && caps[8] != 0 && caps[22] == 2;
        (can_sleep, can_hibernate)
    }

    pub fn hibernate_system() -> Result<(), String> {
        // SAFETY: `SetSuspendState(1, 0, 0)` requests hibernation; no pointers are passed.
        let ok = unsafe { SetSuspendState(1, 0, 0) };
        if ok != 0 {
            Ok(())
        } else {
            Err("休止状態に移行できませんでした".to_owned())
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

    fn window_title(hwnd: Hwnd) -> String {
        if hwnd == 0 {
            return String::new();
        }
        // SAFETY: Read-only Win32 window title query.
        unsafe {
            let len = GetWindowTextLengthW(hwnd);
            if len <= 0 {
                return String::new();
            }
            let mut buf = vec![0u16; (len as usize) + 1];
            let got = GetWindowTextW(hwnd, buf.as_mut_ptr(), buf.len() as i32);
            if got <= 0 {
                return String::new();
            }
            String::from_utf16_lossy(&buf[..got as usize])
        }
    }

    fn window_class_name(hwnd: Hwnd) -> String {
        if hwnd == 0 {
            return String::new();
        }
        let mut buf = [0u16; 128];
        // SAFETY: `buf` is a writable UTF-16 buffer of length `buf.len()`.
        let got = unsafe { GetClassNameW(hwnd, buf.as_mut_ptr(), buf.len() as i32) };
        if got <= 0 {
            return String::new();
        }
        String::from_utf16_lossy(&buf[..got as usize])
    }

    /// Rejects shell surfaces (taskbar, desktop, tray overflow) and tool windows so we never
    /// snap the taskbar/desktop or record them as paste targets (matching Friday `CanManageWindow`).
    fn is_manageable_window(hwnd: Hwnd) -> bool {
        if hwnd == 0 {
            return false;
        }
        // SAFETY: Read-only Win32 window style & class queries.
        unsafe {
            if IsWindowVisible(hwnd) == 0 {
                return false;
            }
            let ex_style = GetWindowLongPtrW(hwnd, GWL_EXSTYLE);
            if (ex_style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)) != 0 {
                return false;
            }
        }
        let class = window_class_name(hwnd);
        !matches!(
            class.as_str(),
            "Shell_TrayWnd"
                | "Shell_SecondaryTrayWnd"
                | "NotifyIconOverflowWindow"
                | "Progman"
                | "WorkerW"
                | "Windows.UI.Core.CoreWindow"
        )
    }

    pub fn read_clipboard_text(
        exclude_passwords: bool,
        excluded_apps: &[String],
        excluded_titles: &[String],
    ) -> std::io::Result<Option<(String, String)>> {
        Ok(
            read_clipboard(exclude_passwords, excluded_apps, excluded_titles, false)?.and_then(
                |(content, source)| {
                    if let super::ClipboardCapture::Text(text) = content {
                        Some((text, source))
                    } else {
                        None
                    }
                },
            ),
        )
    }

    pub(crate) fn read_clipboard(
        exclude_passwords: bool,
        excluded_apps: &[String],
        excluded_titles: &[String],
        images: bool,
    ) -> std::io::Result<Option<(super::ClipboardCapture, String)>> {
        struct OpenClipboardGuard;
        impl Drop for OpenClipboardGuard {
            fn drop(&mut self) {
                // SAFETY: This guard is created only after opening the clipboard on this thread.
                unsafe { CloseClipboard() };
            }
        }

        static FORMATS: std::sync::OnceLock<(u32, u32, u32)> = std::sync::OnceLock::new();
        let &(exclusion, viewer_ignore, permission) = FORMATS.get_or_init(|| {
            let exclusion = to_wide_null("ExcludeClipboardContentFromMonitorProcessing");
            let viewer_ignore = to_wide_null("Clipboard Viewer Ignore");
            let permission = to_wide_null("CanIncludeInClipboardHistory");
            // SAFETY: Format names are valid, NUL-terminated UTF-16 buffers.
            unsafe {
                (
                    RegisterClipboardFormatW(exclusion.as_ptr()),
                    RegisterClipboardFormatW(viewer_ignore.as_ptr()),
                    RegisterClipboardFormatW(permission.as_ptr()),
                )
            }
        });
        if exclusion == 0 || viewer_ignore == 0 || permission == 0 {
            return Ok(None);
        }
        // SAFETY: Zero opens the clipboard for this thread without a window owner.
        if unsafe { OpenClipboard(0) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let _clipboard = OpenClipboardGuard;
        // SAFETY: The format IDs were registered successfully and the clipboard is open.
        let (excluded, has_permission) = unsafe {
            (
                IsClipboardFormatAvailable(exclusion) != 0
                    || IsClipboardFormatAvailable(viewer_ignore) != 0,
                IsClipboardFormatAvailable(permission) != 0,
            )
        };
        if super::clipboard_is_private(
            excluded,
            (!excluded && has_permission).then(|| {
                with_clipboard_data(permission, |data, bytes| {
                    if bytes < size_of::<u32>() {
                        return None;
                    }
                    // SAFETY: This locked buffer contains at least one DWORD.
                    Some(unsafe { data.cast::<u32>().read_unaligned() })
                })
                .flatten()
            }),
        ) {
            return Ok(None);
        }

        // SAFETY: Both functions only read the current window handles.
        let (owner, foreground) = unsafe { (GetClipboardOwner(), GetForegroundWindow()) };
        let (owner_app, owner_path) = process_info_for_hwnd(owner);
        let (foreground_app, foreground_path) = if foreground == owner {
            (owner_app.clone(), owner_path.clone())
        } else {
            process_info_for_hwnd(foreground)
        };
        if exclude_passwords
            && (super::is_password_manager(&owner_app)
                || super::is_password_manager(&foreground_app))
        {
            return Ok(None);
        }
        if super::matches_excluded_app(&owner_app, excluded_apps)
            || super::matches_excluded_app(&foreground_app, excluded_apps)
        {
            return Ok(None);
        }
        if !excluded_titles.is_empty() {
            let fg_title = window_title(foreground);
            let owner_title = if owner == foreground {
                String::new()
            } else {
                window_title(owner)
            };
            if super::matches_excluded_title(&fg_title, excluded_titles)
                || super::matches_excluded_title(&owner_title, excluded_titles)
            {
                return Ok(None);
            }
        }
        let mut foreground_pid = 0;
        // SAFETY: The foreground handle is observed above, and the PID buffer is writable.
        unsafe {
            GetWindowThreadProcessId(foreground, &mut foreground_pid);
        }
        let source = if foreground_path.is_some() && foreground_pid != std::process::id() {
            foreground_app
        } else if owner_path.is_some() {
            owner_app
        } else {
            "Windows".to_owned()
        };
        // C# `ClipboardMonitor.StoreAsync`: copied files that still exist and are not in a
        // temporary folder come first; with none left, the text (or image) is kept instead.
        let files: Vec<String> = with_clipboard_data(CF_HDROP, |data, bytes| {
            // SAFETY: Clipboard holds the locked global memory for exactly these bytes.
            super::drop_files_paths(unsafe { std::slice::from_raw_parts(data, bytes) })
        })
        .unwrap_or_default()
        .into_iter()
        .filter(|path| !super::is_volatile_path(path) && Path::new(path).exists())
        .take(super::MAX_CLIPBOARD_FILES)
        .collect();
        if !files.is_empty() {
            return Ok(Some((super::ClipboardCapture::Files(files), source)));
        }
        let text = with_clipboard_data(CF_UNICODETEXT, |data, bytes| {
            let units = (bytes / size_of::<u16>()).min(super::MAX_CLIPBOARD_TEXT_UNITS + 1);
            // SAFETY: Win32 returns aligned global memory and units are bounded by its size.
            let text = unsafe { std::slice::from_raw_parts(data.cast::<u16>(), units) };
            super::clipboard_text_within_limit(text)
        });
        if let Some(value) = text {
            match value {
                Some(text) if !images || !text.trim().is_empty() => {
                    return Ok(Some((super::ClipboardCapture::Text(text), source)));
                }
                None => return Ok(None), // An oversized text capture is not replaced with image history.
                _ => {}
            }
        }
        if !images {
            return Ok(None);
        }
        static PNG_FORMAT: std::sync::OnceLock<u32> = std::sync::OnceLock::new();
        let png = *PNG_FORMAT.get_or_init(|| {
            // SAFETY: to_wide_null provides a valid clipboard format string.
            unsafe { RegisterClipboardFormatW(to_wide_null("PNG").as_ptr()) }
        });
        let image = [png, 17, 8]
            .into_iter()
            .filter(|&format| format != 0)
            .find_map(|format| {
                with_clipboard_data(format, |data, bytes| {
                    if bytes == 0 || bytes > super::MAX_CLIPBOARD_IMAGE_BYTES {
                        return None;
                    }
                    // SAFETY: Clipboard holds the locked global memory for exactly these bytes.
                    let bytes = unsafe { std::slice::from_raw_parts(data, bytes) };
                    if format == png {
                        bytes
                            .starts_with(b"\x89PNG\r\n\x1a\n")
                            .then(|| bytes.to_vec())
                    } else {
                        super::bmp_from_dib(bytes)
                    }
                })
                .flatten()
            });
        Ok(image.map(|bytes| (super::ClipboardCapture::Image(bytes), source)))
    }

    fn with_clipboard_data<T>(format: u32, read: impl FnOnce(*const u8, usize) -> T) -> Option<T> {
        // SAFETY: The caller holds the open-clipboard guard while borrowing the data handle.
        let handle = unsafe { GetClipboardData(format) };
        if handle == 0 {
            return None;
        }
        // SAFETY: These formats store data in an HGLOBAL owned by the clipboard.
        let (data, size) = unsafe { (GlobalLock(handle), GlobalSize(handle)) };
        if data.is_null() {
            return None;
        }
        let result = read(data, size);
        // SAFETY: Balances the successful GlobalLock while the clipboard is still open.
        unsafe { GlobalUnlock(handle) };
        Some(result)
    }

    pub fn write_clipboard_text(text: &str) -> Result<u32, String> {
        write_clipboard_text_inner(text, false)
    }

    /// Writes `text` to the clipboard with Windows privacy exclusion markers
    /// (`ExcludeClipboardContentFromMonitorProcessing`, `CanIncludeInClipboardHistory = 0`,
    /// `CanUploadToCloudClipboard = 0`), used when pasting expanded snippets (matching Friday).
    pub fn write_clipboard_text_private(text: &str) -> Result<u32, String> {
        write_clipboard_text_inner(text, true)
    }

    fn alloc_dword_global(val: u32) -> Handle {
        // SAFETY: Allocates 4 bytes of moveable global memory and writes a u32 value.
        unsafe {
            let h = GlobalAlloc(GMEM_MOVEABLE, size_of::<u32>());
            if h == 0 {
                return 0;
            }
            let p = GlobalLock(h);
            if p.is_null() {
                let _ = GlobalFree(h);
                return 0;
            }
            p.cast::<u32>().write_unaligned(val);
            let _ = GlobalUnlock(h);
            h
        }
    }

    fn write_clipboard_text_inner(text: &str, private: bool) -> Result<u32, String> {
        static PRIVATE_FORMATS: std::sync::OnceLock<(u32, u32, u32)> = std::sync::OnceLock::new();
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
            let mut transferred = false;
            let written = if owner != 0 && OpenClipboard(owner) != 0 {
                transferred = EmptyClipboard() != 0 && SetClipboardData(CF_UNICODETEXT, hmem) != 0;
                let mut protected = true;
                if transferred && private {
                    let &(excl, hist, cloud) = PRIVATE_FORMATS.get_or_init(|| {
                        let e = to_wide_null("ExcludeClipboardContentFromMonitorProcessing");
                        let h = to_wide_null("CanIncludeInClipboardHistory");
                        let c = to_wide_null("CanUploadToCloudClipboard");
                        (
                            RegisterClipboardFormatW(e.as_ptr()),
                            RegisterClipboardFormatW(h.as_ptr()),
                            RegisterClipboardFormatW(c.as_ptr()),
                        )
                    });
                    for (fmt, val) in [(excl, 1u32), (hist, 0u32), (cloud, 0u32)] {
                        let h = if fmt == 0 { 0 } else { alloc_dword_global(val) };
                        if h == 0 {
                            protected = false;
                        } else if SetClipboardData(fmt, h) == 0 {
                            let _ = GlobalFree(h);
                            protected = false;
                        }
                    }
                    if !protected {
                        let _ = EmptyClipboard();
                    }
                }
                let _ = CloseClipboard();
                transferred && protected
            } else {
                false
            };
            if owner != 0 {
                let _ = DestroyWindow(owner);
            }
            // Read after CloseClipboard/DestroyWindow: closing synthesizes CF_TEXT, CF_OEMTEXT and
            // CF_LOCALE, which bumps the sequence (by 3 for text), and the paste check compares
            // this value with the live one.
            let sequence = written.then(|| GetClipboardSequenceNumber());
            sequence.ok_or_else(|| {
                if !transferred {
                    let _ = GlobalFree(hmem);
                }
                "クリップボードへ書き込めませんでした".to_owned()
            })
        }
    }

    /// Writes a file/folder path to the Windows clipboard as both `CF_HDROP` (so Explorer/email
    /// paste the actual file) and `CF_UNICODETEXT` (the path string), matching C# `CopyFileAsync`.
    pub fn write_clipboard_file(path: &str) -> Result<u32, String> {
        #[repr(C)]
        struct DropFiles {
            p_files: u32,
            pt_x: i32,
            pt_y: i32,
            f_nc: Bool,
            f_wide: Bool,
        }
        let mut hdrop_path: Vec<u16> = OsStr::new(path).encode_wide().collect();
        hdrop_path.push(0);
        hdrop_path.push(0);
        let drop_bytes = size_of::<DropFiles>() + hdrop_path.len() * size_of::<u16>();
        let text_wide: Vec<u16> = OsStr::new(path).encode_wide().chain(Some(0)).collect();
        let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
        // SAFETY: Allocates moveable global memory for CF_HDROP (DROPFILES + double-NUL UTF-16)
        // and CF_UNICODETEXT, and transfers ownership to the OS clipboard on SetClipboardData success.
        unsafe {
            let hdrop = GlobalAlloc(GMEM_MOVEABLE, drop_bytes);
            if hdrop == 0 {
                return Err("クリップボードメモリを確保できませんでした".to_owned());
            }
            let drop_ptr = GlobalLock(hdrop);
            if drop_ptr.is_null() {
                let _ = GlobalFree(hdrop);
                return Err("クリップボードメモリをロックできませんでした".to_owned());
            }
            let header = DropFiles {
                p_files: size_of::<DropFiles>() as u32,
                pt_x: 0,
                pt_y: 0,
                f_nc: 0,
                f_wide: 1,
            };
            ptr::write_unaligned(drop_ptr.cast::<DropFiles>(), header);
            ptr::copy_nonoverlapping(
                hdrop_path.as_ptr().cast::<u8>(),
                drop_ptr.add(size_of::<DropFiles>()),
                hdrop_path.len() * size_of::<u16>(),
            );
            let _ = GlobalUnlock(hdrop);

            let htext = GlobalAlloc(GMEM_MOVEABLE, size_of_val(text_wide.as_slice()));
            if htext == 0 {
                let _ = GlobalFree(hdrop);
                return Err("クリップボードメモリを確保できませんでした".to_owned());
            }
            let text_ptr = GlobalLock(htext) as *mut u16;
            if text_ptr.is_null() {
                let _ = GlobalFree(hdrop);
                let _ = GlobalFree(htext);
                return Err("クリップボードメモリをロックできませんでした".to_owned());
            }
            ptr::copy_nonoverlapping(text_wide.as_ptr(), text_ptr, text_wide.len());
            let _ = GlobalUnlock(htext);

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
            let mut drop_transferred = false;
            let mut text_transferred = false;
            let written = if owner != 0 && OpenClipboard(owner) != 0 {
                if EmptyClipboard() != 0 {
                    drop_transferred = SetClipboardData(CF_HDROP, hdrop) != 0;
                    if drop_transferred {
                        text_transferred = SetClipboardData(CF_UNICODETEXT, htext) != 0;
                    }
                }
                let _ = CloseClipboard();
                drop_transferred
            } else {
                false
            };
            if owner != 0 {
                let _ = DestroyWindow(owner);
            }
            // After closing: CloseClipboard synthesizes formats and bumps the sequence.
            let sequence = written.then(|| GetClipboardSequenceNumber());
            if !drop_transferred {
                let _ = GlobalFree(hdrop);
            }
            if !text_transferred {
                let _ = GlobalFree(htext);
            }
            sequence.ok_or_else(|| "コピーできません".to_owned())
        }
    }

    /// Writes an image as the registered `PNG` format (when `png` is given) and `CF_DIB`
    /// (32-bit bottom-up BGRA from straight `rgba`), like C# `ClipboardAccess.WriteImage`.
    pub fn write_clipboard_image(
        png: Option<&[u8]>,
        width: u32,
        height: u32,
        rgba: &[u8],
    ) -> Result<u32, String> {
        const CF_DIB: u32 = 8;
        let row = width as usize * 4;
        if width == 0 || height == 0 || rgba.len() != row * height as usize {
            return Err("画像を読めないため、コピーできません".to_owned());
        }
        let mut dib = Vec::with_capacity(40 + rgba.len());
        for field in [40u32, width, height] {
            dib.extend_from_slice(&field.to_le_bytes());
        }
        dib.extend_from_slice(&1u16.to_le_bytes()); // planes
        dib.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        dib.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
        dib.extend_from_slice(&(rgba.len() as u32).to_le_bytes());
        dib.extend_from_slice(&[0u8; 16]); // resolution and palette counts
        for line in rgba.chunks_exact(row).rev() {
            for px in line.as_chunks::<4>().0 {
                dib.extend_from_slice(&[px[2], px[1], px[0], px[3]]);
            }
        }
        let png_format = {
            let name = to_wide_null("PNG");
            // SAFETY: `name` is a NUL-terminated UTF-16 string that outlives the call.
            unsafe { RegisterClipboardFormatW(name.as_ptr()) }
        };
        let mut parts: Vec<(u32, &[u8])> = vec![(CF_DIB, &dib)];
        if let Some(png) = png.filter(|_| png_format != 0) {
            parts.insert(0, (png_format, png));
        }
        write_clipboard_bytes(&parts)
    }

    /// Replaces the clipboard with `parts` (format, bytes). The first format must be set for
    /// success; later ones are best effort. Returns the new clipboard sequence number.
    fn write_clipboard_bytes(parts: &[(u32, &[u8])]) -> Result<u32, String> {
        let class: Vec<u16> = "STATIC".encode_utf16().chain(Some(0)).collect();
        let mut handles = Vec::with_capacity(parts.len());
        // SAFETY: Each block is a fresh moveable global sized for its bytes; ownership moves to
        // the clipboard only when `SetClipboardData` succeeds, and every other block is freed.
        unsafe {
            for (_, bytes) in parts {
                let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len().max(1));
                let dst = if h == 0 {
                    ptr::null_mut()
                } else {
                    GlobalLock(h)
                };
                if dst.is_null() {
                    if h != 0 {
                        let _ = GlobalFree(h);
                    }
                    for (h, _) in handles {
                        let _ = GlobalFree(h);
                    }
                    return Err("クリップボードメモリを確保できませんでした".to_owned());
                }
                ptr::copy_nonoverlapping(bytes.as_ptr(), dst.cast::<u8>(), bytes.len());
                let _ = GlobalUnlock(h);
                handles.push((h, false));
            }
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
            let written = if owner != 0 && OpenClipboard(owner) != 0 {
                if EmptyClipboard() != 0 {
                    for ((format, _), (h, given)) in parts.iter().zip(handles.iter_mut()) {
                        *given = SetClipboardData(*format, *h) != 0;
                    }
                }
                let ok = handles.first().is_some_and(|(_, given)| *given);
                let _ = CloseClipboard();
                ok
            } else {
                false
            };
            if owner != 0 {
                let _ = DestroyWindow(owner);
            }
            // After closing: CloseClipboard synthesizes formats (CF_BITMAP, ...) and bumps the
            // sequence.
            let sequence = written.then(|| GetClipboardSequenceNumber());
            for (h, given) in handles {
                if !given {
                    let _ = GlobalFree(h);
                }
            }
            sequence.ok_or_else(|| "クリップボードへ書き込めませんでした".to_owned())
        }
    }

    /// Process ID of window `hwnd`, or `None` when the window no longer exists.
    pub fn window_process_id(hwnd: isize) -> Option<u32> {
        // SAFETY: Read-only queries; Win32 validates the handle.
        unsafe {
            if IsWindow(hwnd) == 0 {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(hwnd, &mut pid);
            (pid != 0).then_some(pid)
        }
    }

    fn process_info_for_hwnd(hwnd: Hwnd) -> (String, Option<String>) {
        let mut pid: u32 = 0;
        // SAFETY: pid points to a writable process ID. Win32 validates the window.
        unsafe { GetWindowThreadProcessId(hwnd, &mut pid) };
        process_info(pid)
    }

    fn process_info(pid: u32) -> (String, Option<String>) {
        // SAFETY: The process handle is closed before returning and the path buffer is writable.
        unsafe {
            if pid == 0 {
                return ("App".to_owned(), None);
            }
            let proc = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if proc == 0 {
                return ("App".to_owned(), None);
            }
            let mut buf = [0u16; 32768];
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

    fn switcher_process_info(hwnd: Hwnd, pid: u32) -> (String, Option<String>) {
        let outer = process_info(pid);
        if !outer.0.eq_ignore_ascii_case("ApplicationFrameHost") {
            return outer;
        }
        unsafe extern "system" fn visit(child: Hwnd, data: isize) -> Bool {
            // SAFETY: EnumChildWindows borrows the two process IDs until enumeration returns.
            let ids = unsafe { &mut *(data as *mut [u32; 2]) };
            let mut pid = 0;
            // SAFETY: pid is writable and Windows validates the passed child HWND.
            unsafe { GetWindowThreadProcessId(child, &mut pid) };
            if pid != 0 && pid != ids[0] && window_class_name(child).contains("CoreWindow") {
                ids[1] = pid;
                return 0;
            }
            1
        }
        let mut ids = [pid, 0];
        // SAFETY: Enumeration is synchronous and ids lives until all callbacks return.
        unsafe { EnumChildWindows(hwnd, visit, (&mut ids as *mut [u32; 2]) as isize) };
        if ids[1] == 0 {
            outer
        } else {
            process_info(ids[1])
        }
    }

    fn switcher_app_name(path: &str, fallback: String) -> String {
        use std::collections::HashMap;
        use std::sync::{Mutex, OnceLock};
        static CACHE: OnceLock<Mutex<HashMap<String, String>>> = OnceLock::new();
        let mut names = CACHE
            .get_or_init(Mutex::default)
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        names
            .entry(path.to_uppercase())
            .or_insert_with(|| file_description(path).unwrap_or(fallback))
            .clone()
    }

    fn file_description(path: &str) -> Option<String> {
        let path = to_wide_null(path);
        let mut unused = 0;
        // SAFETY: path is NUL terminated and unused is a writable DWORD.
        let bytes = unsafe { GetFileVersionInfoSizeW(path.as_ptr(), &mut unused) };
        if bytes == 0 {
            return None;
        }
        let mut info = vec![0u32; (bytes as usize).div_ceil(4)];
        let data = info.as_mut_ptr().cast();
        // SAFETY: The aligned buffer contains at least bytes writable bytes.
        if unsafe { GetFileVersionInfoW(path.as_ptr(), 0, bytes, data) } == 0 {
            return None;
        }
        let query = |key: &str| {
            let key = to_wide_null(key);
            let mut value = ptr::null_mut();
            let mut length = 0;
            // SAFETY: data contains Windows version info, and the outputs are writable.
            (unsafe { VerQueryValueW(data, key.as_ptr(), &mut value, &mut length) } != 0
                && !value.is_null()
                && length != 0)
                .then_some((value.cast::<u16>(), length as usize))
        };
        let translation = query("\\VarFileInfo\\Translation")
            .filter(|(_, bytes)| *bytes >= 4)
            .map(|(value, _)| {
                // SAFETY: Windows returned a buffer with at least two 16-bit translation codes.
                unsafe { (value.read_unaligned(), value.add(1).read_unaligned()) }
            });
        [translation, Some((0x0409, 0x04b0)), Some((0x0409, 0x04e4))]
            .into_iter()
            .flatten()
            .find_map(|(language, code_page)| {
                let (value, len) = query(&format!(
                    "\\StringFileInfo\\{language:04x}{code_page:04x}\\FileDescription"
                ))?;
                // SAFETY: Windows returns len UTF-16 code units from the live version buffer.
                let wide = unsafe { std::slice::from_raw_parts(value, len.saturating_sub(1)) };
                let name = String::from_utf16_lossy(wide).trim().to_owned();
                (!name.is_empty()).then_some(name)
            })
    }

    #[repr(C)]
    struct VirtualDesktopVtable {
        query_interface: usize,
        add_ref: usize,
        release: unsafe extern "system" fn(*mut *const VirtualDesktopVtable) -> u32,
        is_current:
            unsafe extern "system" fn(*mut *const VirtualDesktopVtable, Hwnd, *mut Bool) -> i32,
    }

    struct VirtualDesktops {
        interface: *mut *const VirtualDesktopVtable,
        uninitialize: bool,
    }

    impl VirtualDesktops {
        fn new() -> Self {
            use windows_sys::Win32::System::Com::{
                CLSCTX_ALL, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
            };
            use windows_sys::core::GUID;
            const CLASS: GUID = GUID::from_u128(0xaa509086_5ca9_4c25_8f95_589d3c07b48a);
            const INTERFACE: GUID = GUID::from_u128(0xa5cd92ff_29be_454c_8d04_d82879fb3f1b);
            let mut object = ptr::null_mut();
            // SAFETY: Initializes COM for this thread, or reports the existing apartment model.
            let uninitialize =
                unsafe { CoInitializeEx(ptr::null(), COINIT_APARTMENTTHREADED as u32) } >= 0;
            // SAFETY: The GUIDs specify IVirtualDesktopManager and the out pointer is writable.
            let result = unsafe {
                CoCreateInstance(&CLASS, ptr::null_mut(), CLSCTX_ALL, &INTERFACE, &mut object)
            };
            Self {
                interface: if result >= 0 {
                    object.cast()
                } else {
                    ptr::null_mut()
                },
                uninitialize,
            }
        }

        fn is_other_desktop(&self, hwnd: Hwnd) -> bool {
            if self.interface.is_null() {
                return false;
            }
            let mut current = 1;
            // SAFETY: The live interface returned by CoCreateInstance owns this vtable.
            let result =
                unsafe { ((**self.interface).is_current)(self.interface, hwnd, &mut current) };
            result >= 0 && current == 0
        }
    }

    impl Drop for VirtualDesktops {
        fn drop(&mut self) {
            if !self.interface.is_null() {
                // SAFETY: We are releasing the one reference received from CoCreateInstance.
                unsafe { ((**self.interface).release)(self.interface) };
            }
            if self.uninitialize {
                // SAFETY: This pairs with our successful CoInitializeEx on the same thread.
                unsafe { windows_sys::Win32::System::Com::CoUninitialize() };
            }
        }
    }

    pub fn enumerate_windows() -> Vec<NativeWindow> {
        struct EnumCtx {
            self_pid: u32,
            out: Vec<NativeWindow>,
            desktops: VirtualDesktops,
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
                if (ex_style & (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE)) != 0
                    || (GetWindow(hwnd, 4) != 0 && (ex_style & WS_EX_APPWINDOW) == 0)
                {
                    return 1;
                }
                let mut cloaked: u32 = 0;
                let hr = DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_CLOAKED,
                    (&mut cloaked as *mut u32).cast(),
                    std::mem::size_of::<u32>() as u32,
                );
                if hr >= 0 && cloaked != 0 && !ctx.desktops.is_other_desktop(hwnd) {
                    return 1;
                }
                let mut pid: u32 = 0;
                let _ = GetWindowThreadProcessId(hwnd, &mut pid);
                if pid == 0 || pid == ctx.self_pid {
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
                if title.trim().is_empty() {
                    return 1;
                }
                let minimized = IsIconic(hwnd) != 0;
                let mut rect = Rect::default();
                if minimized {
                    let mut placement = WindowPlacement {
                        length: std::mem::size_of::<WindowPlacement>() as u32,
                        ..Default::default()
                    };
                    if GetWindowPlacement(hwnd, &mut placement) != 0 {
                        rect = placement.normal_position;
                    }
                } else {
                    let _ = GetWindowRect(hwnd, &mut rect);
                }
                let (exe_name, exe_path) = switcher_process_info(hwnd, pid);
                let app_name = exe_path
                    .as_ref()
                    .map_or_else(|| title.clone(), |path| switcher_app_name(path, exe_name));
                ctx.out.push(NativeWindow {
                    hwnd,
                    title,
                    app_name,
                    exe_path,
                    width: rect.right - rect.left,
                    height: rect.bottom - rect.top,
                    minimized,
                    monitor: current_monitor(hwnd),
                });
            }
            1
        }

        let mut ctx = EnumCtx {
            self_pid: std::process::id(),
            out: Vec::new(),
            desktops: VirtualDesktops::new(),
        };
        let _dpi = PerMonitorDpi::enter();
        // SAFETY: `EnumWindows` invokes `enum_proc` synchronously on this thread while `ctx` lives.
        unsafe {
            let _ = EnumWindows(enum_proc, (&mut ctx as *mut EnumCtx) as isize);
        }
        ctx.out.sort_by_key(|window| window.minimized);
        ctx.out
    }

    /// The user's Desktop folder (`FOLDERID_Desktop`, follows OneDrive redirection).
    pub fn desktop_directory() -> Option<std::path::PathBuf> {
        #[repr(C)]
        struct Guid(u32, u16, u16, [u8; 8]);
        const FOLDERID_DESKTOP: Guid = Guid(
            0xB4BF_CC3A,
            0xDB2C,
            0x424C,
            [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41],
        );
        #[link(name = "shell32")]
        unsafe extern "system" {
            fn SHGetKnownFolderPath(
                id: *const Guid,
                flags: u32,
                token: isize,
                out: *mut *mut u16,
            ) -> i32;
        }
        #[link(name = "ole32")]
        unsafe extern "system" {
            fn CoTaskMemFree(pv: *mut std::ffi::c_void);
        }
        let mut raw = ptr::null_mut();
        // SAFETY: Valid known-folder GUID and out pointer; no token (current user).
        let hr = unsafe { SHGetKnownFolderPath(&FOLDERID_DESKTOP, 0, 0, &mut raw) };
        if raw.is_null() {
            return None;
        }
        let path = (hr >= 0).then(|| {
            // SAFETY: `raw` is a NUL-terminated UTF-16 string from the shell.
            let len = unsafe { (0..).take_while(|&i| *raw.add(i) != 0).count() };
            // SAFETY: `len` UTF-16 units before the NUL are readable.
            let wide = unsafe { std::slice::from_raw_parts(raw, len) };
            std::path::PathBuf::from(String::from_utf16_lossy(wide))
        });
        // SAFETY: The shell allocated `raw` with CoTaskMemAlloc (also on failure).
        unsafe { CoTaskMemFree(raw.cast()) };
        path
    }

    /// First day of the week of the user's region (0 = Sunday), as .NET `FirstDayOfWeek` with
    /// user overrides reads it. Sunday when unknown.
    pub fn first_day_of_week_sun0() -> u8 {
        const LOCALE_IFIRSTDAYOFWEEK: u32 = 0x100C;
        let mut data = [0u16; 4];
        // SAFETY: A null locale name is the user default; the buffer length matches `data`.
        let len = unsafe {
            GetLocaleInfoEx(
                std::ptr::null(),
                LOCALE_IFIRSTDAYOFWEEK,
                data.as_mut_ptr(),
                data.len() as i32,
            )
        };
        // "0" = Monday … "6" = Sunday.
        match (len >= 2).then(|| data[0].wrapping_sub(u16::from(b'0'))) {
            Some(day @ 0..=6) => ((day + 1) % 7) as u8,
            _ => 0,
        }
    }

    pub fn local_date_time() -> friday_core::template::LocalDateTime {
        let mut st = SystemTime::default();
        // SAFETY: `st` is a valid mutable `SYSTEMTIME` struct.
        unsafe {
            GetLocalTime(&mut st);
        }
        friday_core::template::LocalDateTime {
            year: i32::from(st.year),
            month: st.month as u8,
            day: st.day as u8,
            hour: st.hour as u8,
            minute: st.minute as u8,
            second: st.second as u8,
        }
    }

    static PASTEABLE_OWN_HWND: std::sync::atomic::AtomicIsize =
        std::sync::atomic::AtomicIsize::new(0);

    /// Registers an independent Friday window HWND (such as the detached Notes editor) that is
    /// allowed to receive clipboard/snippet paste from the Palette when it was the foreground
    /// window before the Palette opened. Pass `0` to clear when the window closes.
    pub fn register_pasteable_own_window(hwnd: isize) {
        PASTEABLE_OWN_HWND.store(hwnd, std::sync::atomic::Ordering::Relaxed);
    }

    /// Returns `(hwnd, app_name)` of the current foreground window if it is a manageable
    /// non-Friday application window (or the registered Friday Notes window).
    pub fn foreground_window() -> Option<(isize, String)> {
        let self_pid = std::process::id();
        // SAFETY: Read-only foreground window query.
        let fg = unsafe { GetForegroundWindow() };
        if fg == 0 || !is_manageable_window(fg) {
            return None;
        }
        let mut pid = 0u32;
        // SAFETY: Valid pointer `pid`.
        unsafe {
            let _ = GetWindowThreadProcessId(fg, &mut pid);
        }
        if pid == 0 {
            return None;
        }
        if pid == self_pid {
            let own_pasteable = PASTEABLE_OWN_HWND.load(std::sync::atomic::Ordering::Relaxed);
            if own_pasteable != 0 && fg == own_pasteable {
                return Some((fg, "Notes".to_owned()));
            }
            return None;
        }
        let (app_name, _) = process_info_for_hwnd(fg);
        Some((fg, app_name))
    }

    fn keyboard_input(vk: u16, flags: u32) -> Input {
        Input {
            r#type: INPUT_KEYBOARD,
            u: InputUnion {
                ki: KeybdInput {
                    w_vk: vk,
                    w_scan: 0,
                    dw_flags: flags,
                    time: 0,
                    dw_extra_info: 0,
                },
            },
        }
    }

    fn paste_keystrokes() -> [Input; 4] {
        [
            keyboard_input(VK_CONTROL, 0),
            keyboard_input(VK_V, 0),
            keyboard_input(VK_V, KEYEVENTF_KEYUP),
            keyboard_input(VK_CONTROL, KEYEVENTF_KEYUP),
        ]
    }

    fn send_keys(inputs: &[Input]) -> Result<(), String> {
        // SAFETY: The slice contains initialized INPUT structures with the correct ABI.
        let sent = unsafe {
            SendInput(
                inputs.len() as u32,
                inputs.as_ptr(),
                std::mem::size_of::<Input>() as i32,
            )
        };
        if sent == inputs.len() as u32 {
            Ok(())
        } else {
            Err("貼り付けキーを送信できませんでした".to_owned())
        }
    }

    /// Sends a synthetic Ctrl+V to the current foreground window.
    pub fn send_ctrl_v() -> Result<(), String> {
        send_keys(&paste_keystrokes())
    }

    /// A typed keyword's expansion (raw-input thread; the app is already in front and the caller
    /// checked that no modifier is down): `delete_count` Backspaces, then Ctrl+V, in batches.
    pub(crate) fn replace_keyword_checked(
        delete_count: usize,
        expected_seq: u32,
    ) -> Result<(), String> {
        // SAFETY: GetForegroundWindow only reads the current foreground HWND.
        let hwnd = unsafe { GetForegroundWindow() };
        let mut port = Win32Paste { hwnd, expected_seq };
        crate::paste::send_batches(&mut port, &crate::paste::paste_batches(&[], delete_count))
    }

    /// The Win32 side of [`crate::paste::run_paste`].
    struct Win32Paste {
        hwnd: Hwnd,
        expected_seq: u32,
    }

    impl crate::paste::PastePort for Win32Paste {
        fn sleep_ms(&mut self, ms: u64) {
            std::thread::sleep(std::time::Duration::from_millis(ms));
        }

        fn key_down(&mut self, vk: u16) -> bool {
            // SAFETY: Read-only async key state query for a virtual-key code.
            unsafe { GetAsyncKeyState(i32::from(vk)) < 0 }
        }

        fn can_send(&mut self) -> bool {
            // SAFETY: Read-only queries; Win32 validates the handle.
            let in_front =
                unsafe { IsWindow(self.hwnd) != 0 && GetForegroundWindow() == self.hwnd };
            self.hwnd != 0 && in_front && verify_clipboard_sequence(self.expected_seq).is_ok()
        }

        fn send(&mut self, keys: &[crate::paste::Key]) -> bool {
            let inputs: Vec<Input> = keys
                .iter()
                .map(|k| {
                    let mut flags = if k.up { KEYEVENTF_KEYUP } else { 0 };
                    if crate::paste::needs_extended_flag(k.vk) {
                        flags |= KEYEVENTF_EXTENDEDKEY;
                    }
                    keyboard_input(k.vk, flags)
                })
                .collect();
            send_keys(&inputs).is_ok()
        }
    }

    pub(crate) fn snippet_target_allowed(hwnd: Hwnd, control: Hwnd, excluded: &[String]) -> bool {
        let (app, path) = process_info_for_hwnd(hwnd);
        path.is_some()
            && is_manageable_window(hwnd)
            && !super::is_password_manager(&app)
            && !super::matches_excluded_app(&app, excluded)
            && snippet_target_allowed_style(control)
    }

    pub(crate) fn snippet_target_allowed_style(control: Hwnd) -> bool {
        const GWL_STYLE: i32 = -16;
        const ES_PASSWORD: isize = 0x20;
        !window_class_name(control).eq_ignore_ascii_case("Edit")
            // SAFETY: Read-only query of the native edit control's style.
            || unsafe { GetWindowLongPtrW(control, GWL_STYLE) & ES_PASSWORD == 0 }
    }

    pub fn paste_into_window(target_hwnd: Option<isize>) -> Result<(), String> {
        paste_into_window_checked(target_hwnd, clipboard_sequence_number())
    }

    /// Activates the target now and pastes from a worker ([`crate::paste`]); the paste's own
    /// failures (target lost, clipboard changed, keys refused) are logged.
    pub fn paste_into_window_checked(
        target_hwnd: Option<isize>,
        expected_seq: u32,
    ) -> Result<(), String> {
        paste_into_window_replacing(target_hwnd, expected_seq, 0)
    }

    /// [`paste_into_window_checked`] that first deletes `backspaces` characters (a keyword typed
    /// before the palette asked for the snippet's arguments, C# `TakePendingKeyword`).
    pub fn paste_into_window_replacing(
        target_hwnd: Option<isize>,
        expected_seq: u32,
        backspaces: usize,
    ) -> Result<(), String> {
        let Some(hwnd) = target_hwnd else {
            return Ok(());
        };
        if hwnd == 0 || !is_manageable_window(hwnd) {
            return Err("貼り付け先のウィンドウが見つかりません".to_owned());
        }
        // C# `PerformClipAsync`: move the foreground first, while Friday is still in front (once
        // the palette is hidden Windows may refuse), then return so the UI thread hides the
        // palette; the keys go from a worker after the hide and the target settled.
        activate_for_paste(hwnd)?;
        crate::paste::spawn(move || {
            let mut port = Win32Paste { hwnd, expected_seq };
            if let Err(message) = crate::paste::run_paste(&mut port, backspaces) {
                crate::log_warn!("貼り付け: {message}");
            }
        });
        Ok(())
    }

    /// C# `Paster.Activate`: a live window whose `SetForegroundWindow` succeeded counts as
    /// activated, even before `GetForegroundWindow` reports it (the switch completes when the
    /// target's thread runs; the worker checks the foreground again before any key).
    fn activate_for_paste(hwnd: Hwnd) -> Result<(), String> {
        restore_for_activation(hwnd)?;
        // SAFETY: Win32 validates the handle; these only query and request the foreground.
        let activated = unsafe {
            IsWindow(hwnd) != 0 && (GetForegroundWindow() == hwnd || SetForegroundWindow(hwnd) != 0)
        };
        let result = if activated {
            Ok(())
        } else {
            set_foreground(hwnd)
        };
        redraw_activated_window(hwnd);
        result
    }

    pub(crate) fn modifiers_pressed() -> bool {
        MODIFIER_VKS.iter().any(|&vk| {
            // SAFETY: A valid modifier VK is a read-only GetAsyncKeyState query.
            unsafe { GetAsyncKeyState(vk) < 0 }
        })
    }

    pub(crate) fn verify_clipboard_sequence(expected_seq: u32) -> Result<(), String> {
        if expected_seq != 0 && clipboard_sequence_number() == expected_seq {
            Ok(())
        } else {
            Err("クリップボードが変更されたため貼り付けを中止しました".to_owned())
        }
    }

    struct PerMonitorDpi(isize);

    impl PerMonitorDpi {
        fn enter() -> Self {
            // SAFETY: -4 is the predefined per-monitor v2 DPI context. This changes only the calling thread.
            Self(unsafe { SetThreadDpiAwarenessContext(-4) })
        }
    }

    impl Drop for PerMonitorDpi {
        fn drop(&mut self) {
            if self.0 != 0 {
                // SAFETY: Restores the previous context on the same thread.
                unsafe {
                    SetThreadDpiAwarenessContext(self.0);
                }
            }
        }
    }

    fn monitor_dpi(monitor: Hmonitor) -> i32 {
        type GetDpiForMonitor = unsafe extern "system" fn(Hmonitor, i32, *mut u32, *mut u32) -> i32;
        static DPI_FUNCTION: std::sync::OnceLock<Option<GetDpiForMonitor>> =
            std::sync::OnceLock::new();
        let function = DPI_FUNCTION.get_or_init(|| {
            // SAFETY: Loads the system copy only. Keep the module loaded for the lifetime of the cached function.
            let module = unsafe { LoadLibraryExW(to_wide_null("shcore.dll").as_ptr(), 0, 0x800) };
            if module == 0 {
                return None;
            }
            // SAFETY: The exact export has the GetDpiForMonitor signature and the module stays loaded.
            let address = unsafe { GetProcAddress(module, c"GetDpiForMonitor".as_ptr().cast()) };
            if address.is_null() {
                return None;
            }
            // SAFETY: Non-null address of the named GetDpiForMonitor export.
            Some(unsafe {
                std::mem::transmute::<*const std::ffi::c_void, GetDpiForMonitor>(address)
            })
        });
        let mut x = 0;
        let mut y = 0;
        if let Some(function) = function {
            // SAFETY: The OS validates the HMONITOR and the DPI output pointers are valid.
            if unsafe { function(monitor, 0, &mut x, &mut y) } == 0 && x > 0 {
                return i32::try_from(x).unwrap_or(96);
            }
        }
        96
    }

    fn monitor_work_area(monitor: Hmonitor) -> Option<WorkArea> {
        let mut info = MonitorInfo {
            cb_size: std::mem::size_of::<MonitorInfo>() as u32,
            rc_monitor: Rect::default(),
            rc_work: Rect::default(),
            dw_flags: 0,
        };
        // SAFETY: The output MonitorInfo is initialized with the required structure size.
        if unsafe { GetMonitorInfoW(monitor, &mut info) } == 0 {
            return None;
        }
        let r = info.rc_work;
        Some(WorkArea {
            bounds: PixelRect::new(r.left, r.top, r.right, r.bottom),
            dpi: monitor_dpi(monitor),
        })
    }

    pub(crate) fn window_frames(hwnd: Hwnd) -> Option<(PixelRect, PixelRect)> {
        let _dpi = PerMonitorDpi::enter();
        let mut rect = Rect::default();
        let mut frame = Rect::default();
        // SAFETY: The OS validates the HWND and both output buffers have the correct size.
        let (outer_ok, frame_result) = unsafe {
            (
                GetWindowRect(hwnd, &mut rect),
                DwmGetWindowAttribute(
                    hwnd,
                    DWMWA_EXTENDED_FRAME_BOUNDS,
                    (&mut frame as *mut Rect).cast(),
                    std::mem::size_of::<Rect>() as u32,
                ),
            )
        };
        if outer_ok == 0 {
            return None;
        }
        let outer = PixelRect::new(rect.left, rect.top, rect.right, rect.bottom);
        let visible = if frame_result >= 0 && frame.right > frame.left && frame.bottom > frame.top {
            PixelRect::new(frame.left, frame.top, frame.right, frame.bottom)
        } else {
            outer
        };
        Some((outer, visible))
    }

    fn current_monitor(hwnd: Hwnd) -> Hmonitor {
        // SAFETY: MonitorFromWindow validates the HWND and returns a borrowed monitor handle.
        unsafe { MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST) }
    }

    pub fn raw_foreground_window() -> isize {
        // SAFETY: This only queries the OS foreground handle.
        unsafe { GetForegroundWindow() }
    }

    pub(crate) fn dpi_at_point(x: i32, y: i32) -> u32 {
        let _dpi = PerMonitorDpi::enter();
        // SAFETY: The point is passed by value and the returned monitor is a borrowed handle.
        let monitor = unsafe { MonitorFromPoint(Point { x, y }, MONITOR_DEFAULTTONEAREST) };
        monitor_dpi(monitor) as u32
    }

    pub fn switcher_monitor(foreground: isize) -> (isize, Option<WorkArea>) {
        let _dpi = PerMonitorDpi::enter();
        let monitor = if foreground == 0 {
            let mut point = Point::default();
            // SAFETY: point is writable; MonitorFromPoint accepts coordinates by value.
            unsafe {
                GetCursorPos(&mut point);
                MonitorFromPoint(point, MONITOR_DEFAULTTONEAREST)
            }
        } else {
            current_monitor(foreground)
        };
        (monitor, monitor_work_area(monitor))
    }

    pub fn switcher_key_down(vk: i32) -> bool {
        // SAFETY: This only queries the key state for the given virtual key.
        unsafe { GetAsyncKeyState(vk) < 0 }
    }

    pub fn close_switcher_window(hwnd: isize) -> Result<(), String> {
        // SAFETY: These queries validate the foreign HWND before posting the ordinary close request.
        let success = unsafe {
            let mut pid = 0;
            GetWindowThreadProcessId(hwnd, &mut pid);
            hwnd != 0
                && pid != 0
                && pid != std::process::id()
                && IsWindow(hwnd) != 0
                && PostMessageW(hwnd, 0x0010, 0, 0) != 0
        };
        success
            .then_some(())
            .ok_or_else(|| "ウィンドウを閉じられませんでした".into())
    }

    fn place_visible_bounds(
        hwnd: Hwnd,
        target: PixelRect,
        anchor: WindowEdge,
    ) -> Result<(), String> {
        let frames =
            || window_frames(hwnd).ok_or_else(|| "ウィンドウの位置を取得できません".to_owned());
        let set = |bounds: PixelRect, extra: u32| {
            // SAFETY: All geometry is by value, and Windows validates the target window handle.
            if unsafe {
                SetWindowPos(
                    hwnd,
                    0,
                    bounds.left,
                    bounds.top,
                    bounds.width().max(1),
                    bounds.height().max(1),
                    SWP_NOZORDER | SWP_NOACTIVATE | SWP_NOOWNERZORDER | extra,
                )
            } == 0
            {
                return Err(format!(
                    "ウィンドウを配置できませんでした: {}",
                    std::io::Error::last_os_error()
                ));
            }
            Ok(())
        };
        let (outer, visible) = frames()?;
        let first = super::outer_for_visible(target, outer, visible);
        set(first, SWP_NOMOVE)?;
        set(first, SWP_NOSIZE)?;
        let (outer, visible) = frames()?;
        let placed = super::outer_for_visible(target, outer, visible);
        set(placed, 0)?;
        // Minimum window sizes can leave the opposite edge past its intended anchor.
        if let Some((outer, visible)) = window_frames(hwnd) {
            let dx = if anchor == WindowEdge::Right {
                target.right - visible.right
            } else {
                target.left - visible.left
            };
            let dy = if anchor == WindowEdge::Bottom {
                target.bottom - visible.bottom
            } else {
                target.top - visible.top
            };
            if (target.left - visible.left).abs() > 2
                || (target.top - visible.top).abs() > 2
                || (target.right - visible.right).abs() > 2
                || (target.bottom - visible.bottom).abs() > 2
            {
                set(
                    PixelRect::new(
                        outer.left + dx,
                        outer.top + dy,
                        outer.right + dx,
                        outer.bottom + dy,
                    ),
                    SWP_NOSIZE,
                )?;
            }
        }
        Ok(())
    }

    fn enumerate_monitors() -> Vec<(Hmonitor, friday_core::window_layout::WorkArea)> {
        unsafe extern "system" fn mon_proc(
            hmon: Hmonitor,
            _hdc: Handle,
            _rect: *mut Rect,
            lparam: isize,
        ) -> Bool {
            // SAFETY: `lparam` points to the `Vec` owned on the stack of `enumerate_monitors`.
            let out = unsafe {
                &mut *(lparam as *mut Vec<(Hmonitor, friday_core::window_layout::WorkArea)>)
            };
            if let Some(area) = monitor_work_area(hmon) {
                out.push((hmon, area));
            }
            1
        }
        let mut out = Vec::new();
        // SAFETY: `EnumDisplayMonitors` invokes `mon_proc` synchronously while `out` is alive.
        unsafe {
            let _ = EnumDisplayMonitors(
                0,
                ptr::null(),
                mon_proc,
                (&mut out as *mut Vec<(Hmonitor, friday_core::window_layout::WorkArea)>) as isize,
            );
        }
        out
    }

    /// Start the switcher commit. The host hides the switcher before retrying foreground.
    pub fn begin_switcher_activation(hwnd: isize) -> Result<(), String> {
        restore_for_activation(hwnd)?;
        let _ = set_foreground(hwnd);
        Ok(())
    }

    fn restore_for_activation(hwnd: isize) -> Result<(), String> {
        // SAFETY: IsWindow validates the handle without operating on the window.
        if hwnd == 0 || unsafe { IsWindow(hwnd) } == 0 {
            return Err("対象ウィンドウが見つかりません".to_owned());
        }
        // SAFETY: HWND was validated; restore the window the user selected.
        unsafe {
            if IsIconic(hwnd) != 0 {
                let _ = ShowWindow(hwnd, SW_RESTORE);
                if IsIconic(hwnd) != 0 {
                    SwitchToThisWindow(hwnd, 1);
                }
            }
        }
        Ok(())
    }

    pub fn activate_window(hwnd: isize) -> Result<(), String> {
        restore_for_activation(hwnd)?;
        let result = set_foreground(hwnd).or_else(|_| set_foreground(hwnd));
        redraw_activated_window(hwnd);
        result
    }

    pub fn redraw_activated_window(hwnd: isize) {
        // SAFETY: This queues a redraw for the validated window without waiting on its thread.
        unsafe { RedrawWindow(hwnd, ptr::null(), 0, 0x0001 | 0x0004 | 0x0080) };
    }

    pub fn set_foreground(hwnd: Hwnd) -> Result<(), String> {
        // SAFETY: All HWNDs are validated by the OS. The two input queues are always detached
        // after a successful attachment, even when Windows rejects the foreground change.
        unsafe {
            if GetForegroundWindow() == hwnd
                || (SetForegroundWindow(hwnd) != 0 && GetForegroundWindow() == hwnd)
            {
                return Ok(());
            }
            let foreground = GetForegroundWindow();
            let foreground_thread = GetWindowThreadProcessId(foreground, ptr::null_mut());
            let own = GetCurrentThreadId();
            if foreground_thread != 0
                && foreground_thread != own
                && AttachThreadInput(own, foreground_thread, 1) != 0
            {
                BringWindowToTop(hwnd);
                SetForegroundWindow(hwnd);
                AttachThreadInput(own, foreground_thread, 0);
                if GetForegroundWindow() == hwnd {
                    return Ok(());
                }
            }
        }
        Err("ウィンドウを前面に切り替えられませんでした".to_owned())
    }

    /// Snaps the explicit palette target or the window currently in the foreground.
    /// (plus legacy `win:*` aliases).
    pub fn snap_window(target_hwnd: Option<isize>, layout: &str, gap: i32) -> Result<(), String> {
        snap_window_with_memory(
            target_hwnd,
            layout,
            gap,
            CycleMode::Off,
            &mut WindowManagement::default(),
        )
    }

    pub(crate) fn can_manage_window(hwnd: Hwnd) -> bool {
        // SAFETY: Win32 validates the handle. GA_ROOT is 2; child windows cannot be managed.
        // The palette itself is never a target (C# `CanManageWindow`: `window != Hwnd`); Friday's
        // Settings and Notes windows stay manageable.
        let eligible = unsafe {
            hwnd != 0
                && hwnd != super::palette_window()
                && IsWindow(hwnd) != 0
                && IsIconic(hwnd) == 0
                && GetAncestor(hwnd, 2) == hwnd
                && (GetWindowLongPtrW(hwnd, GWL_EXSTYLE) & WS_EX_TOOLWINDOW) == 0
        };
        eligible
            && !matches!(
                window_class_name(hwnd).as_str(),
                "Progman" | "WorkerW" | "Shell_TrayWnd" | "Shell_SecondaryTrayWnd"
            )
    }

    pub(crate) fn snap_window_with_memory(
        target_hwnd: Option<isize>,
        layout: &str,
        gap: i32,
        cycle: CycleMode,
        state: &mut WindowManagement,
    ) -> Result<(), String> {
        let _dpi = PerMonitorDpi::enter();
        let hwnd = target_hwnd.unwrap_or_else(raw_foreground_window);
        if !can_manage_window(hwnd) {
            return Err("配置できるウィンドウが見つかりません".into());
        }

        // Map legacy short names from `win:*` (`left`, `right`, `top`, `bottom`, `max`, `thirds`)
        // to canonical Friday command IDs.
        let command_id = match layout {
            "left" => "friday:window:left-half",
            "right" => "friday:window:right-half",
            "top" => "friday:window:top-half",
            "bottom" => "friday:window:bottom-half",
            "top-left" => "friday:window:top-left-quarter",
            "top-right" => "friday:window:top-right-quarter",
            "bottom-left" => "friday:window:bottom-left-quarter",
            "bottom-right" => "friday:window:bottom-right-quarter",
            "thirds" => "friday:window:center-third",
            "max" => "friday:window:maximize",
            other => find_window_command(other)
                .map(|command| command.id)
                .ok_or_else(|| "未知のコマンドです。".to_owned())?,
        };

        let is_window = |hwnd| {
            // SAFETY: IsWindow accepts any HWND value and has no side effects.
            unsafe { IsWindow(hwnd) != 0 }
        };
        state.memory.prune(|&hwnd| is_window(hwnd));
        state.partitions.retain(|&hwnd, _| is_window(hwnd));
        let monitor = current_monitor(hwnd);
        let mut monitors = enumerate_monitors();
        if monitors.is_empty() {
            let area = monitor_work_area(monitor)
                .ok_or_else(|| "ディスプレイ情報を取得できませんでした".to_owned())?;
            monitors.push((monitor, area));
        }
        // C# `ReadDisplays`: displays are ordered left to right, then top to bottom, so
        // next/previous display and the display cycle follow the physical arrangement.
        monitors.sort_by_key(|(_, area)| (area.bounds.left, area.bounds.top));
        let current_idx = monitors
            .iter()
            .position(|(h, _)| *h == monitor)
            .unwrap_or(0);
        let displays: Vec<_> = monitors.iter().map(|&(_, area)| area).collect();
        let (_, visible) =
            window_frames(hwnd).ok_or_else(|| "ウィンドウの位置を取得できません".to_owned())?;
        let now = std::time::Instant::now();
        let length = cycle_length(command_id, cycle, displays.len());
        let decision = state
            .memory
            .decide(&hwnd, visible, command_id, current_idx, length, now);
        let display_move = matches!(
            command_id,
            "friday:window:next-display" | "friday:window:previous-display"
        );
        let prior_partition = state.partitions.get(&hwnd).copied();
        let mut request = WindowLayoutRequest {
            displays: &displays,
            visible_bounds: visible,
            command_id,
            gap_dip: gap,
            cycle,
            stage: decision.stage,
            current_display_index: current_idx,
            last_partition_command_id: prior_partition,
            origin_display_index: Some(decision.origin_display_index),
        };
        let mut plan = calculate_window_layout(&request).map_err(str::to_owned)?;
        match plan.action {
            WindowAction::Maximize => {
                // SAFETY: ShowWindow requests a state change on the validated HWND.
                unsafe {
                    ShowWindow(hwnd, SW_MAXIMIZE);
                }
            }
            WindowAction::Minimize => {
                // SAFETY: ShowWindow requests a state change on the validated HWND.
                unsafe {
                    ShowWindow(hwnd, SW_MINIMIZE);
                }
                return Ok(());
            }
            WindowAction::Restore => {
                if decision.can_restore {
                    // SAFETY: These calls query and, if necessary, unmaximize the validated HWND.
                    unsafe {
                        if IsZoomed(hwnd) != 0 {
                            ShowWindow(hwnd, SW_RESTORE);
                        }
                    }
                    place_visible_bounds(hwnd, decision.restore_bounds, WindowEdge::None)?;
                    state.memory.remove(&hwnd);
                    state.partitions.remove(&hwnd);
                }
                return Ok(());
            }
            WindowAction::Place => {
                // SAFETY: IsZoomed only queries the validated HWND.
                if unsafe { IsZoomed(hwnd) } != 0 {
                    // SAFETY: ShowWindow restores the validated HWND to normal margins.
                    unsafe {
                        ShowWindow(hwnd, SW_RESTORE);
                    }
                    let (_, restored) = window_frames(hwnd)
                        .ok_or_else(|| "ウィンドウの位置を取得できません".to_owned())?;
                    request.visible_bounds = restored;
                    plan = calculate_window_layout(&request).map_err(str::to_owned)?;
                }
                place_visible_bounds(hwnd, plan.bounds, plan.anchor)?;
            }
            WindowAction::None => return Ok(()),
        }
        if let Some((_, observed)) = window_frames(hwnd) {
            state.memory.commit(
                hwnd,
                observed,
                command_id,
                plan.display_index,
                decision,
                now,
            );
        }
        if plan.action == WindowAction::Place {
            if find_window_command(command_id).is_some_and(|command| command.is_partition) {
                state.partitions.insert(hwnd, command_id);
            } else if !display_move {
                state.partitions.remove(&hwnd);
            }
        }
        Ok(())
    }

    #[cfg(test)]
    #[test]
    fn captures_real_print_window_pixels() {
        struct TestWindow(Hwnd);
        impl Drop for TestWindow {
            fn drop(&mut self) {
                // SAFETY: Destroys the test window on the thread that owns it.
                unsafe {
                    DestroyWindow(self.0);
                }
            }
        }
        let class = to_wide_null("STATIC");
        let _dpi = PerMonitorDpi::enter();
        // SAFETY: The system STATIC class creates an off-screen tool window without activation.
        let hwnd = unsafe {
            CreateWindowExW(
                (WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE) as u32,
                class.as_ptr(),
                ptr::null(),
                0x9000_0006,
                -30000,
                -30000,
                160,
                100,
                0,
                0,
                0,
                ptr::null(),
            )
        };
        assert_ne!(hwnd, 0);
        let window = TestWindow(hwnd);
        let image = crate::icons::capture_window_thumbnail(window.0, 80, 80).unwrap();
        assert_eq!((image.width, image.height), (80, 50));
        assert_eq!(image.rgba.len(), 80 * 50 * 4);
        assert!(
            image
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .all(|pixel| pixel[3] == 255)
        );
    }

    #[cfg(test)]
    #[test]
    fn monitor_dpi_and_observed_placement_feed_the_next_cycle_stage() {
        let _dpi = PerMonitorDpi::enter();
        assert_eq!(monitor_dpi(0), 96);
        for (monitor, area) in enumerate_monitors() {
            assert_eq!(area.dpi, monitor_dpi(monitor));
            assert!(area.dpi > 0);
        }
        let displays = [WorkArea {
            bounds: PixelRect::new(0, 0, 1920, 1080),
            dpi: 144,
        }];
        let initial = PixelRect::new(200, 100, 1600, 900);
        let now = std::time::Instant::now();
        let mut management = WindowManagement::default();
        let command = "friday:window:left-half";
        let cycle = CycleMode::Sizes;
        let length = cycle_length(command, cycle, displays.len());
        let first = management
            .memory
            .decide(&42, initial, command, 0, length, now);
        let plan = calculate_window_layout(&WindowLayoutRequest {
            displays: &displays,
            visible_bounds: initial,
            command_id: command,
            gap_dip: 8,
            cycle,
            stage: first.stage,
            current_display_index: 0,
            last_partition_command_id: None,
            origin_display_index: Some(first.origin_display_index),
        })
        .unwrap();
        assert_eq!(plan.bounds.left, 12);
        management
            .memory
            .commit(42, plan.bounds, command, plan.display_index, first, now);
        let next = management
            .memory
            .decide(&42, plan.bounds, command, 0, length, now);
        assert_eq!(next.stage, 1);
        assert_eq!(next.restore_bounds, initial);
        assert_eq!(
            management.memory.last_partition_command(&42, plan.bounds),
            Some(command)
        );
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
    pub(crate) fn open_web_target(target: &str, _browser: Option<&str>) -> Result<(), String> {
        shell_open(target)
    }
    pub(crate) fn browser_executable(_browser: Option<&str>) -> Option<String> {
        None
    }
    pub(crate) fn registered_browsers() -> Vec<(String, String)> {
        Vec::new()
    }
    pub fn shell_open_with(
        target: &str,
        _args: Option<&str>,
        _directory: Option<&str>,
    ) -> Result<(), String> {
        shell_open(target)
    }
    pub(crate) fn launch_custom_command(
        target: &str,
        args: Option<&str>,
        directory: Option<&str>,
    ) -> Result<(), String> {
        super::command_working_directory(directory)?;
        shell_open_with(target, args, directory)
    }
    pub fn eq_ordinal_ignore_case(a: &str, b: &str) -> bool {
        a.chars()
            .zip(b.chars())
            .all(|(a, b)| a.to_uppercase().eq(b.to_uppercase()))
            && a.chars().count() == b.chars().count()
    }
    pub fn reveal_in_explorer(_path: &str) -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn trash_file(_path: &str) -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }

    pub(crate) fn trash_note_file(path: &str) -> Result<(), String> {
        trash_file(path)
    }

    pub(crate) fn compare_japanese(a: &str, b: &str) -> std::cmp::Ordering {
        a.to_lowercase().cmp(&b.to_lowercase())
    }

    pub(crate) fn rename_note_file(
        source: &std::path::Path,
        destination: &std::path::Path,
    ) -> std::io::Result<()> {
        std::fs::hard_link(source, destination)?;
        if let Err(error) = std::fs::remove_file(source) {
            let _ = std::fs::remove_file(destination);
            return Err(error);
        }
        Ok(())
    }
    pub fn open_recycle_bin() -> Result<(), String> {
        Err("Windows 専用機能です".to_owned())
    }
    pub fn power_capabilities() -> (bool, bool) {
        (false, false)
    }
    pub fn hibernate_system() -> Result<(), String> {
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
    pub fn read_clipboard_text(
        _exclude_passwords: bool,
        _excluded_apps: &[String],
        _excluded_titles: &[String],
    ) -> std::io::Result<Option<(String, String)>> {
        Ok(None)
    }
    pub(crate) fn read_clipboard(
        _exclude_passwords: bool,
        _excluded_apps: &[String],
        _excluded_titles: &[String],
        _images: bool,
    ) -> std::io::Result<Option<(super::ClipboardCapture, String)>> {
        Ok(None)
    }
    pub fn write_clipboard_text(_text: &str) -> Result<u32, String> {
        Ok(0)
    }
    pub fn write_clipboard_text_private(_text: &str) -> Result<u32, String> {
        Ok(0)
    }
    pub fn write_clipboard_image(
        _png: Option<&[u8]>,
        _width: u32,
        _height: u32,
        _rgba: &[u8],
    ) -> Result<u32, String> {
        Err("クリップボードはこの OS では使えません".to_owned())
    }
    pub fn write_clipboard_file(_path: &str) -> Result<u32, String> {
        Ok(0)
    }
    pub fn is_fixed_drive_recyclable(_path: &str) -> bool {
        false
    }
    pub fn enumerate_windows() -> Vec<NativeWindow> {
        Vec::new()
    }
    pub fn raw_foreground_window() -> isize {
        0
    }
    pub fn switcher_monitor(
        _foreground: isize,
    ) -> (isize, Option<friday_core::window_layout::WorkArea>) {
        (0, None)
    }
    pub fn switcher_key_down(_vk: i32) -> bool {
        false
    }
    pub fn close_switcher_window(_hwnd: isize) -> Result<(), String> {
        Ok(())
    }
    pub fn desktop_directory() -> Option<std::path::PathBuf> {
        None
    }

    pub fn first_day_of_week_sun0() -> u8 {
        0
    }
    pub fn local_date_time() -> friday_core::template::LocalDateTime {
        friday_core::template::LocalDateTime::from_unix_with_offset(crate::paths::now_unix(), 0)
    }
    pub fn register_pasteable_own_window(_hwnd: isize) {}
    pub fn foreground_window() -> Option<(isize, String)> {
        None
    }
    pub fn window_process_id(_hwnd: isize) -> Option<u32> {
        None
    }
    pub fn send_ctrl_v() -> Result<(), String> {
        Ok(())
    }
    pub fn paste_into_window(_target_hwnd: Option<isize>) -> Result<(), String> {
        Ok(())
    }
    pub fn paste_into_window_checked(
        target_hwnd: Option<isize>,
        _expected_seq: u32,
    ) -> Result<(), String> {
        paste_into_window(target_hwnd)
    }
    pub fn paste_into_window_replacing(
        target_hwnd: Option<isize>,
        _expected_seq: u32,
        _backspaces: usize,
    ) -> Result<(), String> {
        paste_into_window(target_hwnd)
    }
    pub(crate) fn snap_window_with_memory(
        target_hwnd: Option<isize>,
        layout: &str,
        gap: i32,
        _cycle: friday_core::window_layout::CycleMode,
        _state: &mut super::WindowManagement,
    ) -> Result<(), String> {
        snap_window(target_hwnd, layout, gap)
    }
    pub fn activate_window(_hwnd: isize) -> Result<(), String> {
        Ok(())
    }
    pub fn begin_switcher_activation(_hwnd: isize) -> Result<(), String> {
        Ok(())
    }
    pub fn set_foreground(_hwnd: isize) -> Result<(), String> {
        Ok(())
    }
    pub fn redraw_activated_window(_hwnd: isize) {}
    pub(crate) fn can_manage_window(hwnd: isize) -> bool {
        hwnd != 0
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

static PALETTE_WINDOW: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

/// Records the palette's HWND. Window management never targets it (C# `CanManageWindow`).
pub fn set_palette_window(hwnd: isize) {
    PALETTE_WINDOW.store(hwnd, std::sync::atomic::Ordering::Relaxed);
}

/// The palette's HWND, or 0 before it exists.
pub fn palette_window() -> isize {
    PALETTE_WINDOW.load(std::sync::atomic::Ordering::Relaxed)
}

/// The window the palette's window commands act on (C# `CaptureWindowManagementTarget`):
/// the foreground window, or 0 when the palette itself is in front.
pub fn window_management_target() -> isize {
    let foreground = raw_foreground_window();
    if foreground == palette_window() {
        0
    } else {
        foreground
    }
}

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
            let ratio = (f64::from(w.width) / f64::from(w.height) * 100.0).round() as u16;
            let badge_key = friday_core::window_layout::window_switch_number_key(idx)
                .map(|c| c.to_string())
                .unwrap_or_default();
            let tone = tone_for_app(&w.app_name).unwrap_or(TONES[idx % TONES.len()]);
            SwitcherWindowItem {
                id: format!("hwnd:{}", w.hwnd),
                title: w.title.clone(),
                app_name: w.app_name.clone(),
                exe_path: w.exe_path.clone(),
                tone,
                aspect_ratio: ratio,
                badge_key,
                minimized: w.minimized,
                monitor: w.monitor,
                native_size: Some((w.width, w.height)),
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
