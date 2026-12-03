//! Store (packaged) apps for the launcher (C# `StoreAppProvider`, audit H7/L3).
//!
//! C# lists them through WinRT `PackageManager`. Friday (Rust) has no WinRT bindings, so it
//! walks the shell's Applications folder (`shell:AppsFolder`) instead: every entry whose parsing
//! name is an AppUserModelID (`PackageFamilyName!AppId`) is a packaged app. Desktop programs in
//! that folder are skipped; the Start Menu scan already finds their shortcuts.
//!
//! Listing takes up to about a second, so it runs once on a background thread after start.
//! Items open through `shell:AppsFolder\<AUMID>` like C#.

/// C# `StoreAppProvider.AppsFolderPrefix`.
pub const APPS_FOLDER_PREFIX: &str = "shell:AppsFolder\\";

/// A packaged app: display name and AppUserModelID.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StoreApp {
    pub name: String,
    pub aumid: String,
}

/// Whether a shell parsing name is an AppUserModelID of a packaged app (`Family_hash!App`).
pub fn is_packaged_aumid(parsing: &str) -> bool {
    let Some((family, app)) = parsing.split_once('!') else {
        return false;
    };
    !app.is_empty()
        && family.contains('_')
        && !family.contains(['\\', '/', ':', '{'])
        && !app.contains(['\\', '/'])
}

/// Lists packaged apps of the current user. Empty when the shell cannot be asked.
pub fn enumerate() -> Vec<StoreApp> {
    #[cfg(windows)]
    {
        imp::enumerate()
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// Argument that makes `friday.exe` print the packaged apps and exit ([`run_child_if_requested`]).
pub const CHILD_FLAG: &str = "--friday-list-store-apps";

/// Lists packaged apps in a short-lived child process (`friday.exe` with [`CHILD_FLAG`]).
///
/// Walking `shell:AppsFolder` loads shell extensions that keep about 4 MiB of commit, 160
/// handles and 4 threads in the process for good. The resident tray process stays at its
/// v0.2.2 footprint when a child does it. Falls back to listing here when no child can run.
pub fn enumerate_isolated() -> Vec<StoreApp> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};

        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let output = std::env::current_exe().and_then(|exe| {
            Command::new(exe)
                .arg(CHILD_FLAG)
                .env_remove("FRIDAY_BENCH_LOG")
                .stdin(Stdio::null())
                .stderr(Stdio::null())
                .creation_flags(CREATE_NO_WINDOW)
                .output()
        });
        match output {
            Ok(out) if out.status.success() => {
                parse_child_output(&String::from_utf8_lossy(&out.stdout))
            }
            _ => enumerate(),
        }
    }
    #[cfg(not(windows))]
    {
        Vec::new()
    }
}

/// In the child process started by [`enumerate_isolated`]: prints one `aumid\tname` line per
/// app and returns `true` (the caller exits). Returns `false` for a normal start.
pub fn run_child_if_requested() -> bool {
    use std::io::Write;

    if std::env::args_os().nth(1).as_deref() != Some(std::ffi::OsStr::new(CHILD_FLAG)) {
        return false;
    }
    let clean = |s: &str| s.replace(['\t', '\r', '\n'], " ");
    let mut text = String::new();
    for app in enumerate() {
        text.push_str(&clean(&app.aumid));
        text.push('\t');
        text.push_str(&clean(&app.name));
        text.push('\n');
    }
    let _ = std::io::stdout().write_all(text.as_bytes());
    let _ = std::io::stdout().flush();
    true
}

fn parse_child_output(text: &str) -> Vec<StoreApp> {
    text.lines()
        .filter_map(|line| line.split_once('\t'))
        .filter(|(aumid, name)| is_packaged_aumid(aumid) && !name.trim().is_empty())
        .map(|(aumid, name)| StoreApp {
            name: name.to_owned(),
            aumid: aumid.to_owned(),
        })
        .collect()
}

#[cfg(windows)]
mod imp {
    use std::collections::HashSet;
    use std::ffi::c_void;
    use std::ptr;

    use super::{StoreApp, is_packaged_aumid};

    type HResult = i32;

    #[repr(C)]
    struct Guid(u32, u16, u16, [u8; 8]);

    const IID_ISHELL_ITEM: Guid = Guid(
        0x4382_6D1E,
        0xE718,
        0x42EE,
        [0xBC, 0x55, 0xA1, 0xE2, 0x61, 0xC3, 0x7B, 0xFE],
    );
    const IID_IENUM_SHELL_ITEMS: Guid = Guid(
        0x7062_9033,
        0xE363,
        0x4A28,
        [0xA5, 0x67, 0x0D, 0xB7, 0x80, 0x06, 0xE6, 0xD7],
    );
    const BHID_ENUM_ITEMS: Guid = Guid(
        0x94F6_0519,
        0x2850,
        0x4924,
        [0xAA, 0x5A, 0xD1, 0x5E, 0x84, 0x86, 0x80, 0x39],
    );
    const COINIT_APARTMENTTHREADED: u32 = 0x2;
    const SIGDN_NORMALDISPLAY: i32 = 0;
    const SIGDN_PARENTRELATIVEPARSING: i32 = 0x8001_8001_u32 as i32;
    /// Safety stop for a broken enumerator.
    const MAX_ITEMS: usize = 5000;

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CoInitializeEx(reserved: *mut c_void, flags: u32) -> HResult;
        fn CoUninitialize();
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

    struct ComGuard(bool);
    impl Drop for ComGuard {
        fn drop(&mut self) {
            if self.0 {
                // SAFETY: Balances the successful `CoInitializeEx` in `enumerate` on this thread.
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

    fn display_name(item: &Com, sigdn: i32) -> Option<String> {
        // SAFETY: IShellItem slot 5 is GetDisplayName(SIGDN, LPWSTR*).
        let get: unsafe extern "system" fn(*mut c_void, i32, *mut *mut u16) -> HResult =
            unsafe { std::mem::transmute(item.slot(5)) };
        let mut name = ptr::null_mut();
        // SAFETY: `item` is live and `name` receives a CoTaskMem string freed below.
        if unsafe { get(item.0, sigdn, &mut name) } < 0 || name.is_null() {
            return None;
        }
        // SAFETY: `name` is a NUL-terminated UTF-16 string from the shell.
        let len = unsafe { (0..).take_while(|&i| *name.add(i) != 0).count() };
        // SAFETY: `len` UTF-16 units before the NUL are readable.
        let text = String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(name, len) });
        // SAFETY: Frees the CoTaskMem string returned by GetDisplayName.
        unsafe { CoTaskMemFree(name.cast()) };
        Some(text)
    }

    pub(super) fn enumerate() -> Vec<StoreApp> {
        // SAFETY: Plain apartment initialisation of this worker thread, undone by the guard.
        let _com =
            ComGuard(unsafe { CoInitializeEx(ptr::null_mut(), COINIT_APARTMENTTHREADED) } >= 0);
        let folder: Vec<u16> = "shell:AppsFolder".encode_utf16().chain(Some(0)).collect();
        let mut raw = ptr::null_mut();
        // SAFETY: NUL-terminated parsing name and a valid out pointer.
        if unsafe {
            SHCreateItemFromParsingName(
                folder.as_ptr(),
                ptr::null_mut(),
                &IID_ISHELL_ITEM,
                &mut raw,
            )
        } < 0
            || raw.is_null()
        {
            return Vec::new();
        }
        let folder = Com(raw);
        // SAFETY: IShellItem slot 3 is BindToHandler(IBindCtx*, REFGUID, REFIID, void**).
        let bind: unsafe extern "system" fn(
            *mut c_void,
            *mut c_void,
            *const Guid,
            *const Guid,
            *mut *mut c_void,
        ) -> HResult = unsafe { std::mem::transmute(folder.slot(3)) };
        let mut raw = ptr::null_mut();
        // SAFETY: `folder` is live; the GUIDs and out pointer are valid.
        if unsafe {
            bind(
                folder.0,
                ptr::null_mut(),
                &BHID_ENUM_ITEMS,
                &IID_IENUM_SHELL_ITEMS,
                &mut raw,
            )
        } < 0
            || raw.is_null()
        {
            return Vec::new();
        }
        let items = Com(raw);
        // SAFETY: IEnumShellItems slot 3 is Next(ULONG, IShellItem**, ULONG*).
        let next: unsafe extern "system" fn(
            *mut c_void,
            u32,
            *mut *mut c_void,
            *mut u32,
        ) -> HResult = unsafe { std::mem::transmute(items.slot(3)) };
        let mut seen = HashSet::new();
        let mut apps = Vec::new();
        for _ in 0..MAX_ITEMS {
            let mut raw = ptr::null_mut();
            let mut fetched = 0u32;
            // SAFETY: `items` is live; one item is written to `raw` when `fetched == 1`.
            let hr = unsafe { next(items.0, 1, &mut raw, &mut fetched) };
            if hr != 0 || fetched != 1 || raw.is_null() {
                break;
            }
            let item = Com(raw);
            let Some(aumid) = display_name(&item, SIGDN_PARENTRELATIVEPARSING) else {
                continue;
            };
            if !is_packaged_aumid(&aumid) {
                continue;
            }
            let Some(name) = display_name(&item, SIGDN_NORMALDISPLAY)
                .map(|n| n.trim().to_owned())
                .filter(|n| !n.is_empty())
            else {
                continue;
            };
            if seen.insert(name.to_lowercase()) {
                apps.push(StoreApp { name, aumid });
            }
        }
        apps
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognises_packaged_app_ids_only() {
        assert!(is_packaged_aumid(
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
        ));
        assert!(!is_packaged_aumid(
            "{6D809377-6AF0-444B-8957-A3773F02200E}\\app.exe"
        ));
        assert!(!is_packaged_aumid("Microsoft.Windows.Explorer"));
        assert!(!is_packaged_aumid("C:\\tools\\a!b.exe"));
        assert!(!is_packaged_aumid("Family_hash!"));
    }

    #[test]
    fn reads_the_child_process_listing() {
        let apps = parse_child_output(
            "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App\t電卓\r\nnot-an-app\tX\nFam_h!A\t \nbroken\n",
        );
        assert_eq!(
            apps,
            [StoreApp {
                name: "電卓".to_owned(),
                aumid: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App".to_owned(),
            }]
        );
    }

    /// Lists the real Applications folder (run by hand: depends on this PC).
    #[cfg(windows)]
    #[test]
    #[ignore]
    fn lists_store_apps_on_this_pc() {
        let started = std::time::Instant::now();
        let apps = enumerate();
        eprintln!("{} apps in {:?}", apps.len(), started.elapsed());
        for app in apps.iter().take(8) {
            eprintln!("{} = {}", app.name, app.aumid);
        }
        assert!(!apps.is_empty());
    }
}
