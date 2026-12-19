//! Setup, shortcuts and uninstall (C# `AppInstaller`, `AppUninstaller`, `ShellLink`,
//! `Updates/Uninstall.cs`; ADR-0031, ADR-0193, audit M22).

use std::ffi::{OsString, c_void};
use std::fs;
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::MetadataExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::ptr;
use std::sync::Mutex;

use crate::update_install;

/// C# `AppInstaller.ShortcutDescription`.
const SHORTCUT_DESCRIPTION: &str = "Windows のランチャー";
/// The shortcut file name in the Start menu and on the desktop (the Run key value is also
/// 「Friday」).
const SHORTCUT_NAME: &str = "Friday.lnk";
/// C# `Uninstall.Attempts`: about one try a second while Friday quits.
const ATTEMPTS: u32 = 60;
const REPARSE_POINT: u32 = 0x400;
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Image and document formats Friday never deletes (C# `ProtectedFiles`, ADR-0028).
const PROTECTED_EXTENSIONS: [&str; 17] = [
    "png", "jpg", "jpeg", "gif", "bmp", "tif", "tiff", "webp", "heic", "ico", "pdf", "doc", "docx",
    "xls", "xlsx", "ppt", "pptx",
];

/// `Some(remove_data)` once an uninstall began; [`finish_uninstall`] acts on it after quit.
static UNINSTALL: Mutex<Option<(bool, Vec<PathBuf>)>> = Mutex::new(None);

type HResult = i32;

#[repr(C)]
struct Guid(u32, u16, u16, [u8; 8]);

const CLSID_SHELL_LINK: Guid = Guid(0x0002_1401, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_ISHELL_LINK_W: Guid = Guid(0x0002_14F9, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
const IID_IPERSIST_FILE: Guid = Guid(0x0000_010B, 0, 0, [0xC0, 0, 0, 0, 0, 0, 0, 0x46]);
/// `FOLDERID_Programs` (the user's Start menu programs).
const FOLDERID_PROGRAMS: Guid = Guid(
    0xA77F_5D77,
    0x2E2B,
    0x44C3,
    [0xA6, 0xA2, 0xAB, 0xA6, 0x01, 0x05, 0x4A, 0x51],
);
/// `FOLDERID_Desktop`.
const FOLDERID_DESKTOP: Guid = Guid(
    0xB4BF_CC3A,
    0xDB2C,
    0x424C,
    [0xB0, 0x29, 0x7F, 0xE9, 0x9A, 0x87, 0xC6, 0x41],
);
const CLSCTX_INPROC_SERVER: u32 = 0x1;
const COINIT_APARTMENTTHREADED: u32 = 0x2;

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
    fn SHGetKnownFolderPath(
        id: *const Guid,
        flags: u32,
        token: isize,
        path: *mut *mut u16,
    ) -> HResult;
}

fn wide(path: &Path) -> Vec<u16> {
    path.as_os_str()
        .encode_wide()
        .chain(std::iter::once(0))
        .collect()
}

fn wide_str(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// COM for the calling thread, undone on drop when this call initialised it.
struct ComGuard(bool);

impl ComGuard {
    fn init() -> Self {
        // SAFETY: Plain apartment initialisation of the calling thread, undone in `Drop`.
        let hr = unsafe { CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED) };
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
        // SAFETY: `self.0` is a live COM object whose first field is its vtable pointer; callers
        // only index slots their interface defines.
        unsafe { *(*(self.0 as *const *const *const c_void)).add(index) }
    }

    /// Calls a `HRESULT Method(this, LPCWSTR)` slot.
    fn call_str(&self, index: usize, value: &[u16]) -> HResult {
        // SAFETY: Every slot passed here has the `(this, LPCWSTR) -> HRESULT` signature.
        let method: unsafe extern "system" fn(*mut c_void, *const u16) -> HResult =
            unsafe { std::mem::transmute(self.slot(index)) };
        // SAFETY: `self.0` is live and `value` is NUL-terminated.
        unsafe { method(self.0, value.as_ptr()) }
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

/// Writes (or replaces) a shortcut at `link` that starts `target` (C# `ShellLink.Write`).
pub fn write_shortcut(link: &Path, target: &Path) -> Result<(), String> {
    let _com = ComGuard::init();
    let mut raw = ptr::null_mut();
    // SAFETY: Creates the in-process ShellLink object; `raw` is a valid out pointer.
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_SHELL_LINK,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ISHELL_LINK_W,
            &mut raw,
        )
    };
    if hr < 0 || raw.is_null() {
        return Err("ショートカットの部品を作れません".to_owned());
    }
    let shell_link = Com(raw);
    let directory = target.parent().unwrap_or(target);
    // IShellLinkW slots: 7 SetDescription, 9 SetWorkingDirectory, 20 SetPath.
    let failed = shell_link.call_str(20, &wide(target)) < 0
        || shell_link.call_str(9, &wide(directory)) < 0
        || shell_link.call_str(7, &wide_str(SHORTCUT_DESCRIPTION)) < 0;
    // SAFETY: IShellLinkW slot 17 is SetIconLocation(LPCWSTR, int).
    let set_icon: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HResult =
        unsafe { std::mem::transmute(shell_link.slot(17)) };
    let icon = wide(target);
    // SAFETY: `shell_link` is live and `icon` is NUL-terminated.
    let failed = failed || unsafe { set_icon(shell_link.0, icon.as_ptr(), 0) } < 0;
    if failed {
        return Err("ショートカットを書けません".to_owned());
    }

    let mut persist = ptr::null_mut();
    // SAFETY: Slot 0 is `IUnknown::QueryInterface(REFIID, void**)`.
    let query: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult =
        unsafe { std::mem::transmute(shell_link.slot(0)) };
    // SAFETY: `shell_link` is live; `persist` is a valid out pointer.
    if unsafe { query(shell_link.0, &IID_IPERSIST_FILE, &mut persist) } < 0 || persist.is_null() {
        return Err("ショートカットを書けません".to_owned());
    }
    let persist = Com(persist);
    if let Some(parent) = link.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("ショートカットを書けません: {e}"))?;
    }
    // SAFETY: IPersistFile slot 6 is Save(LPCOLESTR, BOOL).
    let save: unsafe extern "system" fn(*mut c_void, *const u16, i32) -> HResult =
        unsafe { std::mem::transmute(persist.slot(6)) };
    let path = wide(link);
    // SAFETY: `persist` is live and `path` is NUL-terminated.
    let hr = unsafe { save(persist.0, path.as_ptr(), 1) };
    if hr < 0 {
        return Err(format!("ショートカットを書けません（0x{:X}）", hr as u32));
    }
    Ok(())
}

/// Reads the target file path of a `.lnk` shortcut without resolving network/missing targets.
/// Returns `None` when the shortcut has no file-system target (e.g. UWP / virtual targets) or
/// cannot be opened.
pub(crate) fn read_shortcut_target(link: &Path) -> Option<PathBuf> {
    let _com = ComGuard::init();
    let mut raw = ptr::null_mut();
    // SAFETY: Creates the in-process ShellLink object; `raw` is a valid out pointer.
    let hr = unsafe {
        CoCreateInstance(
            &CLSID_SHELL_LINK,
            ptr::null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ISHELL_LINK_W,
            &mut raw,
        )
    };
    if hr < 0 || raw.is_null() {
        return None;
    }
    let shell_link = Com(raw);

    let mut persist = ptr::null_mut();
    // SAFETY: Slot 0 is `IUnknown::QueryInterface(REFIID, void**)`.
    let query: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> HResult =
        unsafe { std::mem::transmute(shell_link.slot(0)) };
    // SAFETY: `shell_link` is live; `persist` is a valid out pointer.
    if unsafe { query(shell_link.0, &IID_IPERSIST_FILE, &mut persist) } < 0 || persist.is_null() {
        return None;
    }
    let persist = Com(persist);

    // SAFETY: IPersistFile slot 5 is `Load(LPCOLESTR, DWORD dwMode)`. `0` = `STGM_READ`.
    let load: unsafe extern "system" fn(*mut c_void, *const u16, u32) -> HResult =
        unsafe { std::mem::transmute(persist.slot(5)) };
    let link_wide = wide(link);
    // SAFETY: `persist` is live and `link_wide` is NUL-terminated.
    if unsafe { load(persist.0, link_wide.as_ptr(), 0) } < 0 {
        return None;
    }

    // SAFETY: IShellLinkW slot 3 is `GetPath(LPWSTR, int, WIN32_FIND_DATAW*, DWORD)`.
    let get_path: unsafe extern "system" fn(
        *mut c_void,
        *mut u16,
        i32,
        *mut c_void,
        u32,
    ) -> HResult = unsafe { std::mem::transmute(shell_link.slot(3)) };
    let mut buf = [0u16; 1024];
    // SAFETY: `shell_link` is live and `buf` has space for 1024 UTF-16 units including NUL.
    let hr = unsafe {
        get_path(
            shell_link.0,
            buf.as_mut_ptr(),
            buf.len() as i32,
            ptr::null_mut(),
            0,
        )
    };
    // S_OK (0) indicates a file-system target; S_FALSE (1) means no file path (e.g. virtual/UWP).
    if hr != 0 {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    if len == 0 {
        return None;
    }
    Some(PathBuf::from(OsString::from_wide(&buf[..len])))
}

fn known_folder(id: &Guid) -> Option<PathBuf> {
    let mut raw: *mut u16 = ptr::null_mut();
    // SAFETY: `id` is a valid KNOWNFOLDERID and `raw` a valid out pointer; the buffer is freed
    // below with `CoTaskMemFree` as the API requires.
    let hr = unsafe { SHGetKnownFolderPath(id, 0, 0, &mut raw) };
    if raw.is_null() {
        return None;
    }
    let path = (hr >= 0).then(|| {
        let mut len = 0;
        // SAFETY: On success `raw` is a NUL-terminated UTF-16 string.
        while unsafe { *raw.add(len) } != 0 {
            len += 1;
        }
        // SAFETY: `len` units were just read from `raw`.
        PathBuf::from(String::from_utf16_lossy(unsafe {
            std::slice::from_raw_parts(raw, len)
        }))
    });
    // SAFETY: Frees the buffer `SHGetKnownFolderPath` allocated.
    unsafe { CoTaskMemFree(raw.cast()) };
    path
}

/// The Start menu shortcut (C# `AppInstaller.StartMenuShortcut`).
pub fn start_menu_shortcut() -> Option<PathBuf> {
    known_folder(&FOLDERID_PROGRAMS).map(|dir| dir.join(SHORTCUT_NAME))
}

/// The desktop shortcut chosen at setup (C# `AppInstaller.DesktopShortcut`).
pub fn desktop_shortcut() -> Option<PathBuf> {
    known_folder(&FOLDERID_DESKTOP).map(|dir| dir.join(SHORTCUT_NAME))
}

/// Setup from a distribution folder (C# `SetupWindow` → `InstallAsync` → `LaunchInstalled`):
/// copies `friday.exe` into the installation root, writes the Start menu shortcut (and the
/// desktop one when chosen), then starts the installed version.
pub fn install_and_launch(desktop: bool) -> Result<(), String> {
    let directory = update_install::install_current()?;
    let exe = directory.join(crate::update_manifest::EXE_NAME);
    for link in [
        start_menu_shortcut(),
        desktop.then(desktop_shortcut).flatten(),
    ]
    .into_iter()
    .flatten()
    {
        if let Err(error) = write_shortcut(&link, &exe) {
            crate::log_warn!("Friday セットアップ: {error}");
        }
    }
    update_install::launch_installed(&directory)
}

/// After an installed version starts: points the Start menu shortcut (and a desktop shortcut that
/// exists) at this version (C# `AppInstaller.AfterLaunch`). Runs off the UI thread.
pub(crate) fn repoint_shortcuts(exe: &Path) {
    for link in [start_menu_shortcut(), desktop_shortcut()]
        .into_iter()
        .flatten()
        .enumerate()
        .filter(|(i, link)| *i == 0 || link.is_file())
        .map(|(_, link)| link)
    {
        if let Err(error) = write_shortcut(&link, exe) {
            crate::log_warn!("Friday ショートカット: {error}");
        }
    }
}

/// Whether this build can uninstall itself: only an installed version (C#
/// `AppUninstaller.IsAvailable`).
pub fn can_uninstall() -> bool {
    static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *INSTALLED.get_or_init(|| update_install::installed_directory().is_some())
}

/// C# `Uninstall.CleanupArguments`: `cmd.exe` arguments that wait for `pid` to quit, remove each
/// version directory, then the root once empty, retrying about once a second. `None` when a path
/// cannot be passed to cmd (`"`, `%`, line breaks, or not absolute).
pub(crate) fn cleanup_arguments(root: &Path, directories: &[PathBuf], pid: u32) -> Option<String> {
    fn safe(path: &Path) -> Option<&str> {
        let text = path.to_str()?;
        (!text.is_empty() && path.is_absolute() && !text.contains(['"', '%', '\r', '\n']))
            .then_some(text)
    }
    let root = safe(root)?;
    let mut removes = String::new();
    for directory in directories {
        removes.push_str(&format!("rmdir /s /q \"{}\" & ", safe(directory)?));
    }
    let body = format!(
        "(tasklist /nh /fi \"PID eq {pid}\" | find \"{pid}\" >nul || ({removes}rmdir \"{root}\")) 2>nul & (if not exist \"{root}\" exit /b 0) & ping -n 2 127.0.0.1 >nul"
    );
    Some(format!(
        "/d /s /c \"for /l %i in (1,1,{ATTEMPTS}) do @({body})\""
    ))
}

fn is_protected(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
        PROTECTED_EXTENSIONS
            .iter()
            .any(|p| p.eq_ignore_ascii_case(e))
    })
}

fn is_reparse_point(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_attributes() & REPARSE_POINT != 0)
}

/// C# `Uninstall.DeleteData`: deletes every file under `roots` except the protected formats,
/// without following reparse points, then removes the emptied folders. Returns how many files
/// remain (protected or in use).
pub(crate) fn delete_data(roots: &[PathBuf]) -> usize {
    fn walk(dir: &Path, remaining: &mut usize) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if is_reparse_point(&path) {
                continue;
            }
            match entry.file_type() {
                Ok(kind) if kind.is_dir() => {
                    walk(&path, remaining);
                    let _ = fs::remove_dir(&path);
                }
                Ok(_) if is_protected(&path) => *remaining += 1,
                Ok(_) => {
                    if let Ok(meta) = fs::metadata(&path) {
                        let mut permissions = meta.permissions();
                        #[allow(clippy::permissions_set_readonly_false)]
                        permissions.set_readonly(false);
                        let _ = fs::set_permissions(&path, permissions);
                    }
                    if fs::remove_file(&path).is_err() {
                        *remaining += 1;
                    }
                }
                Err(_) => *remaining += 1,
            }
        }
    }
    let mut remaining = 0;
    for root in roots {
        if !root.is_dir() || is_reparse_point(root) {
            continue;
        }
        walk(root, &mut remaining);
        let _ = fs::remove_dir(root);
    }
    remaining
}

/// Settings › 情報 「アンインストール」 (C# `AppUninstaller.Begin`): starts the cmd that removes
/// the version directories after Friday quits, removes the sign-in start and the shortcuts, and
/// remembers whether to delete `data_roots` in [`finish_uninstall`]. On error nothing changed and
/// Friday keeps running; on success the caller quits.
pub fn begin_uninstall(remove_data: bool, data_roots: Vec<PathBuf>) -> Result<(), String> {
    let Some((root, _)) = update_install::installed_directory() else {
        return Err("このバージョンはアンインストールできません".to_owned());
    };
    let directories = update_install::all_version_directories(&root);
    let arguments = cleanup_arguments(&root, &directories, std::process::id())
        .ok_or("インストール先のパスを扱えないため、アンインストールできません")?;
    let system = std::env::var_os("SystemRoot")
        .map(|r| PathBuf::from(r).join("System32"))
        .unwrap_or_else(|| PathBuf::from(r"C:\Windows\System32"));
    Command::new(system.join("cmd.exe"))
        .raw_arg(arguments)
        // A folder being removed cannot be the working directory.
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()
        .map_err(|_| "アンインストールを開始できませんでした".to_owned())?;
    if let Err(error) = crate::win32::sync_startup_registration(false) {
        crate::log_warn!("アンインストール: {error}");
    }
    for link in [start_menu_shortcut(), desktop_shortcut()]
        .into_iter()
        .flatten()
    {
        if let Err(error) = fs::remove_file(&link)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            crate::log_warn!("アンインストール: ショートカットを消せません: {error}");
        }
    }
    if let Ok(mut state) = UNINSTALL.lock() {
        *state = Some((remove_data, data_roots));
    }
    Ok(())
}

/// After the app loop ends (C# `AppUninstaller.Finish`): deletes the data when chosen, and opens
/// the folders that still hold protected files so the user can remove them.
pub fn finish_uninstall() {
    let Some((true, roots)) = UNINSTALL.lock().ok().and_then(|mut s| s.take()) else {
        return;
    };
    // The log lives in the data folder: stop it so it does not recreate the folder.
    crate::app_log::stop();
    if delete_data(&roots) == 0 {
        return;
    }
    for root in roots.iter().filter(|r| r.is_dir()) {
        let _ = crate::win32::shell_open(&root.to_string_lossy());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("friday-setup-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn cleanup_arguments_match_csharp_and_reject_unsafe_paths() {
        let root = PathBuf::from(r"C:\Users\a\AppData\Local\Programs\FridayRune");
        let dirs = vec![root.join("app-1.2.3"), root.join("app-1.2.4.partial")];
        let args = cleanup_arguments(&root, &dirs, 42).unwrap();
        assert_eq!(
            args,
            format!(
                "/d /s /c \"for /l %i in (1,1,60) do @((tasklist /nh /fi \"PID eq 42\" | find \"42\" >nul || (rmdir /s /q \"{0}\\app-1.2.3\" & rmdir /s /q \"{0}\\app-1.2.4.partial\" & rmdir \"{0}\")) 2>nul & (if not exist \"{0}\" exit /b 0) & ping -n 2 127.0.0.1 >nul)\"",
                root.display()
            )
        );
        assert!(cleanup_arguments(Path::new(r"C:\a%b"), &[], 1).is_none());
        assert!(cleanup_arguments(&root, &[PathBuf::from("relative")], 1).is_none());
        assert!(cleanup_arguments(&root, &[root.join("a\"b")], 1).is_none());
    }

    #[test]
    fn delete_data_keeps_images_and_documents_and_removes_empty_folders() {
        let root = temp("data");
        fs::create_dir_all(root.join("notes/sub")).unwrap();
        fs::write(root.join("settings.json"), "{}").unwrap();
        fs::write(root.join("notes/sub/a.md"), "x").unwrap();
        fs::write(root.join("notes/photo.PNG"), "x").unwrap();
        fs::create_dir_all(root.join("empty")).unwrap();
        let remaining = delete_data(std::slice::from_ref(&root));
        assert_eq!(remaining, 1);
        assert!(root.join("notes/photo.PNG").is_file());
        assert!(!root.join("settings.json").exists());
        assert!(!root.join("notes/sub").exists());
        assert!(!root.join("empty").exists());
        let _ = fs::remove_dir_all(&root);
        assert_eq!(delete_data(&[root.join("missing")]), 0);
    }

    #[test]
    fn writes_a_shortcut_in_a_temp_folder() {
        let root = temp("lnk");
        let link = root.join("sub").join("Friday.lnk");
        let target = std::env::current_exe().unwrap();
        write_shortcut(&link, &target).unwrap();
        let bytes = fs::read(&link).unwrap();
        // Shell link header: HeaderSize 0x4C.
        assert_eq!(&bytes[..4], &[0x4C, 0, 0, 0]);
        let resolved = read_shortcut_target(&link).expect("shortcut target should be readable");
        assert!(resolved
            .to_string_lossy()
            .eq_ignore_ascii_case(&target.to_string_lossy()));
        let _ = fs::remove_dir_all(&root);
    }
}
