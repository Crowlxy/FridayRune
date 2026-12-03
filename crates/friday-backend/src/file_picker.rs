//! OS pickers for registering Tile Launcher tiles (C# `TileWindow.PickPathsAsync`).
//!
//! - Files: the Explorer-style common 「開く」 dialog (`GetOpenFileNameW`), a port of C#
//!   `Native/FileDialog.cs`. `OFN_NODEREFERENCELINKS` keeps a picked shortcut (`.lnk`) as the
//!   shortcut itself, so its arguments and working folder survive registration (the WinRT picker
//!   and `IFileOpenDialog` without `FOS_NODEREFERENCELINKS` resolve it to the target).
//! - Folders: `IFileOpenDialog` with `FOS_PICKFOLDERS`, starting at This PC like C#'s
//!   `FolderPicker { SuggestedStartLocation = ComputerFolder }`.
//!
//! Both block their calling thread until the dialog closes, so callers run them on a worker
//! thread; the owner window is disabled while the dialog is up.

/// Window title of the file picker (C# `FileDialog.PickFiles(..., "登録するファイルを選ぶ", ...)`).
pub const PICK_FILES_TITLE: &str = "登録するファイルを選ぶ";

/// Shows the picker owned by `owner` (an `HWND`, `0` for none). `Ok(vec![])` when cancelled; `Err`
/// with the reason when no dialog could show.
pub fn pick_paths(owner: isize, folder: bool, multiple: bool) -> Result<Vec<String>, String> {
    #[cfg(windows)]
    {
        if folder {
            imp::pick_folder(owner)
        } else {
            imp::pick_files(owner, multiple)
        }
    }
    #[cfg(not(windows))]
    {
        let _ = (owner, folder, multiple);
        Err("選択画面はこの OS では使えません".to_owned())
    }
}

/// Shows the 「保存」 (`save`) or 「開く」 dialog for a `.fridaybackup` owned by `owner`
/// (C# `BackupFileDialog`). `Ok(None)` when cancelled.
pub fn pick_backup_file(
    owner: isize,
    save: bool,
    suggested: &str,
) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        imp::pick_backup_file(owner, save, suggested)
    }
    #[cfg(not(windows))]
    {
        let _ = (owner, save, suggested);
        Err("選択画面はこの OS では使えません".to_owned())
    }
}

/// Shows the 「開く」 dialog for a shared definition file (`.json`, C# `PickFileAsync(".json")`).
/// `Ok(None)` when cancelled.
pub fn pick_shared_definition_file(owner: isize) -> Result<Option<String>, String> {
    #[cfg(windows)]
    {
        imp::pick_one(
            owner,
            false,
            "",
            "共有定義 (*.json)\0*.json\0すべてのファイル (*.*)\0*.*\0\0",
            "共有定義ファイルを選ぶ",
            "json",
        )
    }
    #[cfg(not(windows))]
    {
        let _ = owner;
        Err("選択画面はこの OS では使えません".to_owned())
    }
}

/// Splits a `GetOpenFileNameW` result buffer: one full path, or (multi-select) the folder followed
/// by file names, each NUL-terminated and ended by an empty string (C# `FileDialog.PickFiles`).
pub fn split_open_file_buffer(buffer: &[u16]) -> Vec<String> {
    let mut parts = Vec::new();
    let mut start = 0;
    while start < buffer.len() && buffer[start] != 0 {
        let Some(len) = buffer[start..].iter().position(|&c| c == 0) else {
            break;
        };
        parts.push(String::from_utf16_lossy(&buffer[start..start + len]));
        start += len + 1;
    }
    if parts.len() <= 1 {
        return parts;
    }
    let dir = parts.remove(0);
    parts
        .into_iter()
        .map(|name| {
            std::path::Path::new(&dir)
                .join(name)
                .to_string_lossy()
                .into_owned()
        })
        .collect()
}

#[cfg(windows)]
mod imp {
    use std::ffi::c_void;
    use std::ptr;

    type HResult = i32;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);

    const CLSID_FILE_OPEN_DIALOG: Guid = Guid(
        0xDC1C_5A9C,
        0xE88A,
        0x4DDE,
        [0xA5, 0xA1, 0x60, 0xF8, 0x2A, 0x20, 0xAE, 0xF7],
    );
    const IID_IFILE_OPEN_DIALOG: Guid = Guid(
        0xD57C_7288,
        0xD4AD,
        0x4768,
        [0xBE, 0x02, 0x9D, 0x96, 0x95, 0x32, 0xD9, 0x60],
    );
    const IID_ISHELL_ITEM: Guid = Guid(
        0x4382_6D1E,
        0xE718,
        0x42EE,
        [0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE],
    );

    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const COINIT_DISABLE_OLE1DDE: u32 = 0x4;
    const CLSCTX_INPROC_SERVER: u32 = 0x1;
    const FOS_NOCHANGEDIR: u32 = 0x8;
    const FOS_PICKFOLDERS: u32 = 0x20;
    const FOS_FORCEFILESYSTEM: u32 = 0x40;
    const FOS_PATHMUSTEXIST: u32 = 0x800;
    const SIGDN_FILESYSPATH: i32 = 0x8005_8000_u32 as i32;
    /// `HRESULT_FROM_WIN32(ERROR_CANCELLED)`.
    const E_CANCELLED: HResult = 0x8007_04C7_u32 as i32;
    /// This PC (`FOLDERID_ComputerFolder`) as a parsing name.
    const THIS_PC: &str = "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}";

    const OFN_HIDEREADONLY: u32 = 0x4;
    const OFN_NOCHANGEDIR: u32 = 0x8;
    const OFN_ALLOWMULTISELECT: u32 = 0x200;
    const OFN_PATHMUSTEXIST: u32 = 0x800;
    const OFN_FILEMUSTEXIST: u32 = 0x1000;
    const OFN_EXPLORER: u32 = 0x80000;
    const OFN_NODEREFERENCELINKS: u32 = 0x10_0000;
    const OFN_ENABLESIZING: u32 = 0x80_0000;
    /// One buffer for every picked name (C# `BufferChars`, 32K characters).
    const BUFFER_CHARS: usize = 32 * 1024;

    #[repr(C)]
    struct OpenFileNameW {
        struct_size: u32,
        owner: isize,
        instance: isize,
        filter: *const u16,
        custom_filter: *mut u16,
        max_custom_filter: u32,
        filter_index: u32,
        file: *mut u16,
        max_file: u32,
        file_title: *mut u16,
        max_file_title: u32,
        initial_dir: *const u16,
        title: *const u16,
        flags: u32,
        file_offset: u16,
        file_extension: u16,
        default_extension: *const u16,
        custom_data: isize,
        hook: *const c_void,
        template_name: *const u16,
        reserved: *mut c_void,
        reserved_dword: u32,
        flags_ex: u32,
    }

    #[link(name = "comdlg32")]
    unsafe extern "system" {
        fn GetOpenFileNameW(ofn: *mut OpenFileNameW) -> i32;
        fn GetSaveFileNameW(ofn: *mut OpenFileNameW) -> i32;
        fn CommDlgExtendedError() -> u32;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> HResult;
        fn CoUninitialize();
        fn CoCreateInstance(
            class: *const Guid,
            outer: *mut c_void,
            context: u32,
            iid: *const Guid,
            out: *mut *mut c_void,
        ) -> HResult;
        fn CoTaskMemFree(pv: *mut c_void);
    }

    #[link(name = "shell32")]
    unsafe extern "system" {
        fn SHCreateItemFromParsingName(
            path: *const u16,
            bind: *mut c_void,
            iid: *const Guid,
            out: *mut *mut c_void,
        ) -> HResult;
    }

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// STA COM for this worker thread (the common dialogs host shell views).
    struct ComGuard(bool);
    impl ComGuard {
        fn init() -> Self {
            // SAFETY: Plain apartment initialisation of the calling thread, undone in `Drop`.
            let hr = unsafe {
                CoInitializeEx(
                    ptr::null_mut(),
                    COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE,
                )
            };
            Self(hr >= 0)
        }
    }
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Balances the successful `CoInitializeEx` above on the same thread.
                unsafe { CoUninitialize() };
            }
        }
    }

    /// Owned COM interface pointer released on drop.
    struct Com(*mut c_void);
    impl Com {
        fn slot(&self, index: usize) -> *const c_void {
            // SAFETY: `self.0` is a live COM object whose first field is its vtable pointer; the
            // callers only index slots their interface defines.
            unsafe { *(*(self.0 as *const *const *const c_void)).add(index) }
        }
    }
    impl Drop for Com {
        fn drop(&mut self) {
            if self.0.is_null() {
                return;
            }
            // SAFETY: Slot 2 of every COM vtable is `IUnknown::Release`.
            let release: unsafe extern "system" fn(*mut c_void) -> u32 =
                unsafe { std::mem::transmute(self.slot(2)) };
            // SAFETY: Releases the single reference this wrapper owns.
            unsafe { release(self.0) };
        }
    }

    pub(super) fn pick_files(owner: isize, multiple: bool) -> Result<Vec<String>, String> {
        let _com = ComGuard::init();
        let mut buffer = vec![0u16; BUFFER_CHARS];
        // 「すべてのファイル」 only, double-NUL terminated (C# `FilterText`).
        let filter: Vec<u16> = "すべてのファイル (*.*)\0*.*\0\0".encode_utf16().collect();
        let title = wide(super::PICK_FILES_TITLE);
        let mut flags = OFN_EXPLORER
            | OFN_NODEREFERENCELINKS
            | OFN_FILEMUSTEXIST
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_HIDEREADONLY
            | OFN_ENABLESIZING;
        if multiple {
            flags |= OFN_ALLOWMULTISELECT;
        }
        let mut ofn = OpenFileNameW {
            struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
            owner,
            instance: 0,
            filter: filter.as_ptr(),
            custom_filter: ptr::null_mut(),
            max_custom_filter: 0,
            filter_index: 1,
            file: buffer.as_mut_ptr(),
            max_file: BUFFER_CHARS as u32,
            file_title: ptr::null_mut(),
            max_file_title: 0,
            initial_dir: ptr::null(),
            title: title.as_ptr(),
            flags,
            file_offset: 0,
            file_extension: 0,
            default_extension: ptr::null(),
            custom_data: 0,
            hook: ptr::null(),
            template_name: ptr::null(),
            reserved: ptr::null_mut(),
            reserved_dword: 0,
            flags_ex: 0,
        };
        // SAFETY: `ofn` is fully initialised; the filter, title and file buffer outlive the call
        // and `max_file` is the buffer's length in UTF-16 units.
        if unsafe { GetOpenFileNameW(&mut ofn) } == 0 {
            // SAFETY: Reads the thread's last common-dialog error; no arguments.
            let code = unsafe { CommDlgExtendedError() };
            return if code == 0 {
                Ok(Vec::new())
            } else {
                Err(format!("選択画面を開けませんでした（0x{code:X}）"))
            };
        }
        Ok(super::split_open_file_buffer(&buffer))
    }

    pub(super) fn pick_backup_file(
        owner: isize,
        save: bool,
        suggested: &str,
    ) -> Result<Option<String>, String> {
        pick_one(
            owner,
            save,
            suggested,
            "Friday のバックアップ (*.fridaybackup)\0*.fridaybackup\0すべてのファイル (*.*)\0*.*\0\0",
            if save {
                "バックアップを書き出す"
            } else {
                "バックアップを読み込む"
            },
            "fridaybackup",
        )
    }

    /// One file through the common 「保存」 (`save`) or 「開く」 dialog. `filter` is the
    /// NUL-separated `OPENFILENAMEW` filter list ending in two NULs.
    pub(super) fn pick_one(
        owner: isize,
        save: bool,
        suggested: &str,
        filter: &str,
        title: &str,
        extension: &str,
    ) -> Result<Option<String>, String> {
        const OFN_OVERWRITEPROMPT: u32 = 0x2;
        let _com = ComGuard::init();
        let mut buffer = vec![0u16; BUFFER_CHARS];
        for (slot, unit) in buffer
            .iter_mut()
            .zip(suggested.encode_utf16())
            .take(BUFFER_CHARS - 1)
        {
            *slot = unit;
        }
        let filter: Vec<u16> = filter.encode_utf16().collect();
        let title = wide(title);
        let extension = wide(extension);
        let mut flags = OFN_EXPLORER
            | OFN_PATHMUSTEXIST
            | OFN_NOCHANGEDIR
            | OFN_HIDEREADONLY
            | OFN_ENABLESIZING;
        flags |= if save {
            OFN_OVERWRITEPROMPT
        } else {
            OFN_FILEMUSTEXIST
        };
        let mut ofn = OpenFileNameW {
            struct_size: std::mem::size_of::<OpenFileNameW>() as u32,
            owner,
            instance: 0,
            filter: filter.as_ptr(),
            custom_filter: ptr::null_mut(),
            max_custom_filter: 0,
            filter_index: 1,
            file: buffer.as_mut_ptr(),
            max_file: BUFFER_CHARS as u32,
            file_title: ptr::null_mut(),
            max_file_title: 0,
            initial_dir: ptr::null(),
            title: title.as_ptr(),
            flags,
            file_offset: 0,
            file_extension: 0,
            default_extension: extension.as_ptr(),
            custom_data: 0,
            hook: ptr::null(),
            template_name: ptr::null(),
            reserved: ptr::null_mut(),
            reserved_dword: 0,
            flags_ex: 0,
        };
        // SAFETY: `ofn` is fully initialised; the filter, title, extension and file buffer
        // outlive the call and `max_file` is the buffer's length in UTF-16 units.
        let ok = unsafe {
            if save {
                GetSaveFileNameW(&mut ofn)
            } else {
                GetOpenFileNameW(&mut ofn)
            }
        };
        if ok == 0 {
            // SAFETY: Reads the thread's last common-dialog error; no arguments.
            let code = unsafe { CommDlgExtendedError() };
            return if code == 0 {
                Ok(None)
            } else {
                Err(format!("選択画面を開けませんでした（0x{code:X}）"))
            };
        }
        Ok(super::split_open_file_buffer(&buffer).into_iter().next())
    }

    pub(super) fn pick_folder(owner: isize) -> Result<Vec<String>, String> {
        let _com = ComGuard::init();
        let mut raw = ptr::null_mut();
        // SAFETY: Creates the in-process FileOpenDialog; `raw` is a valid out pointer.
        let hr = unsafe {
            CoCreateInstance(
                &CLSID_FILE_OPEN_DIALOG,
                ptr::null_mut(),
                CLSCTX_INPROC_SERVER,
                &IID_IFILE_OPEN_DIALOG,
                &mut raw,
            )
        };
        if hr < 0 || raw.is_null() {
            return Err(format!("選択画面を開けませんでした（0x{:X}）", hr as u32));
        }
        let dialog = Com(raw);

        // SAFETY: IFileDialog slot 10 is GetOptions(DWORD*), slot 9 SetOptions(DWORD).
        let get_options: unsafe extern "system" fn(*mut c_void, *mut u32) -> HResult =
            unsafe { std::mem::transmute(dialog.slot(10)) };
        // SAFETY: See above.
        let set_options: unsafe extern "system" fn(*mut c_void, u32) -> HResult =
            unsafe { std::mem::transmute(dialog.slot(9)) };
        let mut options = 0u32;
        // SAFETY: `dialog` is live and `options` is writable.
        unsafe { get_options(dialog.0, &mut options) };
        // SAFETY: `dialog` is live.
        unsafe {
            set_options(
                dialog.0,
                options
                    | FOS_PICKFOLDERS
                    | FOS_FORCEFILESYSTEM
                    | FOS_PATHMUSTEXIST
                    | FOS_NOCHANGEDIR,
            )
        };

        // Start at This PC when there is no remembered folder (C# `ComputerFolder`).
        let this_pc = wide(THIS_PC);
        let mut item = ptr::null_mut();
        // SAFETY: NUL-terminated parsing name and a valid out pointer.
        if unsafe {
            SHCreateItemFromParsingName(
                this_pc.as_ptr(),
                ptr::null_mut(),
                &IID_ISHELL_ITEM,
                &mut item,
            )
        } >= 0
            && !item.is_null()
        {
            let item = Com(item);
            // SAFETY: IFileDialog slot 11 is SetDefaultFolder(IShellItem*).
            let set_default: unsafe extern "system" fn(*mut c_void, *mut c_void) -> HResult =
                unsafe { std::mem::transmute(dialog.slot(11)) };
            // SAFETY: Both interfaces are live; the dialog AddRefs what it keeps.
            unsafe { set_default(dialog.0, item.0) };
        }

        // SAFETY: IModalWindow slot 3 is Show(HWND).
        let show: unsafe extern "system" fn(*mut c_void, isize) -> HResult =
            unsafe { std::mem::transmute(dialog.slot(3)) };
        // SAFETY: `dialog` is live; `owner` is a window handle or 0.
        let hr = unsafe { show(dialog.0, owner) };
        if hr == E_CANCELLED {
            return Ok(Vec::new());
        }
        if hr < 0 {
            return Err(format!("選択画面を開けませんでした（0x{:X}）", hr as u32));
        }
        // SAFETY: IFileDialog slot 20 is GetResult(IShellItem**).
        let get_result: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> HResult =
            unsafe { std::mem::transmute(dialog.slot(20)) };
        let mut picked = ptr::null_mut();
        // SAFETY: `dialog` is live and `picked` is a valid out pointer.
        if unsafe { get_result(dialog.0, &mut picked) } < 0 || picked.is_null() {
            return Ok(Vec::new());
        }
        let picked = Com(picked);
        // SAFETY: IShellItem slot 5 is GetDisplayName(SIGDN, LPWSTR*).
        let display_name: unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> HResult =
            unsafe { std::mem::transmute(picked.slot(5)) };
        let mut name = ptr::null_mut();
        // SAFETY: `picked` is live and `name` receives a CoTaskMem string we free below.
        if unsafe { display_name(picked.0, SIGDN_FILESYSPATH, &mut name) } < 0 || name.is_null() {
            return Ok(Vec::new());
        }
        // SAFETY: `name` is a NUL-terminated UTF-16 string from the shell.
        let len = unsafe { (0..).take_while(|&i| *name.add(i) != 0).count() };
        // SAFETY: `len` UTF-16 units before the NUL are readable.
        let path = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name, len) });
        // SAFETY: Frees the CoTaskMem string returned by GetDisplayName.
        unsafe { CoTaskMemFree(name.cast()) };
        Ok(vec![path])
    }
}

#[cfg(test)]
mod tests {
    use super::split_open_file_buffer;

    fn buf(s: &str) -> Vec<u16> {
        let mut v: Vec<u16> = s.encode_utf16().collect();
        v.resize(v.len() + 4, 0);
        v
    }

    #[test]
    fn splits_single_and_multi_select_buffers_like_csharp() {
        assert_eq!(
            split_open_file_buffer(&buf("C:\\Docs\\a.lnk\0")),
            ["C:\\Docs\\a.lnk"]
        );
        assert_eq!(
            split_open_file_buffer(&buf("C:\\Docs\0a.txt\0b.lnk\0\0")),
            ["C:\\Docs\\a.txt", "C:\\Docs\\b.lnk"]
        );
        assert!(split_open_file_buffer(&buf("")).is_empty());
    }
}
