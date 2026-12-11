use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{self, Command};
use std::thread;

use semver::Version;
use sha2::{Digest, Sha256};

use crate::update_feed::{Asset, Feed};
use crate::update_manifest::{
    AppVersion, EXE_NAME, MANIFEST_NAME, ReleaseFile, ReleaseManifest, VersionDirectory,
    is_safe_relative_path, obsolete_directories,
};

pub(super) const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");
pub const AFTER_UPDATE_ARG: &str = "--after-update";
/// The installed version was started by setup (C# `AppInstaller.InstalledArgument`).
pub const INSTALLED_ARG: &str = "--installed";
const REPARSE_POINT: u32 = 0x400;
const FILE_MISMATCH: &str = "friday.exe の内容が release.json と一致しません";

pub(super) fn normalized_release(tag: &str) -> Option<(Version, AppVersion)> {
    let version = Version::parse(tag.strip_prefix('v')?).ok()?;
    if !version.pre.is_empty() || !version.build.is_empty() {
        return None;
    }
    let normalized = AppVersion::parse(&version.to_string())?;
    Some((version, normalized))
}

fn install_root() -> Result<PathBuf, String> {
    let root = match env::var_os("FRIDAY_INSTALL_ROOT").filter(|s| !s.is_empty()) {
        Some(root) => PathBuf::from(root),
        None => PathBuf::from(
            env::var_os("LOCALAPPDATA")
                .filter(|s| !s.is_empty())
                .ok_or("更新の導入先を特定できません")?,
        )
        .join("Programs")
        .join("FridayRune"),
    };
    std::path::absolute(root).map_err(|error| format!("更新の導入先を特定できません: {error}"))
}

fn plain_directory(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.is_dir() && meta.file_attributes() & REPARSE_POINT == 0)
}

fn plain_file(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .is_ok_and(|meta| meta.is_file() && meta.file_attributes() & REPARSE_POINT == 0)
}

pub(super) fn is_ready(directory: &Path) -> bool {
    plain_directory(directory)
        && plain_file(&directory.join(MANIFEST_NAME))
        && plain_file(&directory.join(EXE_NAME))
}

/// Writes the GitHub Releases manifest next to the executable it describes.
pub fn make_release_manifest(exe: &Path, version: &str) -> Result<PathBuf, String> {
    let (_, version) = normalized_release(&format!("v{version}"))
        .ok_or("版番号は MAJOR.MINOR.PATCH で指定してください")?;
    if exe.file_name() != Some(OsStr::new(EXE_NAME)) {
        return Err("配布するファイル名は friday.exe にしてください".to_owned());
    }
    let mut file = File::open(exe).map_err(install_error)?;
    let mut digest = Sha256::new();
    let bytes = io::copy(&mut file, &mut digest).map_err(install_error)?;
    let size = i64::try_from(bytes).map_err(|_| "friday.exe が大きすぎます")?;
    let manifest =
        ReleaseManifest::for_executable(version, size, format!("{:x}", digest.finalize()));
    let json = manifest.serialize().map_err(|e| e.to_string())?;
    let output = exe.with_file_name(MANIFEST_NAME);
    crate::paths::write_atomic(&output, json.as_bytes()).map_err(install_error)?;
    Ok(output)
}

fn versions(root: &Path) -> Vec<VersionDirectory<PathBuf>> {
    let Ok(entries) = fs::read_dir(root) else {
        return Vec::new();
    };
    let mut directories: Vec<_> = entries
        .filter_map(Result::ok)
        .filter_map(|entry| {
            let path = entry.path();
            if !plain_directory(&path) {
                return None;
            }
            let name = entry.file_name();
            if path.join("Friday.App.exe").is_file() {
                return None;
            }
            let ready = is_ready(&path)
                && read_installed_manifest(&path).is_ok_and(|manifest| {
                    AppVersion::parse(&manifest.version)
                        == name.to_str().and_then(AppVersion::from_directory_name)
                        && executable_entry(&manifest).is_ok_and(|file| {
                            fs::metadata(path.join(EXE_NAME))
                                .is_ok_and(|metadata| metadata.len() == file.size as u64)
                        })
                });
            VersionDirectory::parse(name.to_str()?, path, ready)
        })
        .collect();
    // A stable order also handles two directory names for the same normalized version.
    directories.sort_by_cached_key(|entry| entry.name.to_string_lossy().to_ascii_lowercase());
    directories
}

pub(super) fn launch_version(directory: &Path, args: &[OsString]) -> Result<(), String> {
    if !is_ready(directory) {
        return Err("用意できた更新はありません".to_owned());
    }
    let manifest = read_installed_manifest(directory)?;
    let version = directory
        .file_name()
        .and_then(OsStr::to_str)
        .and_then(AppVersion::from_directory_name);
    if version != AppVersion::parse(&manifest.version)
        || !matches_file(&directory.join(EXE_NAME), executable_entry(&manifest)?)
    {
        return Err(FILE_MISMATCH.to_owned());
    }
    let mut command = Command::new(directory.join(EXE_NAME));
    command.current_dir(directory);
    if env::var_os("FRIDAY_INSTALL_ROOT").is_some()
        && let Some(root) = directory.parent()
    {
        command.env("FRIDAY_INSTALL_ROOT", root);
    }
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        if arg == AFTER_UPDATE_ARG {
            args.next();
        } else {
            command.arg(arg);
        }
    }
    command
        .arg(AFTER_UPDATE_ARG)
        .arg(process::id().to_string())
        .spawn()
        .map_err(|error| format!("新しいバージョンを起動できません: {error}"))?;
    Ok(())
}

fn read_installed_manifest(directory: &Path) -> Result<ReleaseManifest, String> {
    let marker = directory.join(MANIFEST_NAME);
    if !plain_file(&marker) {
        return Err("用意した release.json を読めません".to_owned());
    }
    let json = crate::update_feed::read_text(File::open(marker).map_err(install_error)?)?;
    ReleaseManifest::parse(&json).ok_or_else(|| "用意した release.json を読めません".to_owned())
}

/// Launches the newest completely staged version and tells the current process to exit.
pub fn try_handoff_to_newer(args: &[OsString]) -> Result<bool, String> {
    let current = Version::parse(CURRENT_VERSION).map_err(|_| "現在の版番号を読めません")?;
    let root = install_root()?;
    let mut directories = versions(&root);
    directories.sort_by_key(|entry| std::cmp::Reverse(entry.version));
    let mut failure = None;
    for entry in directories.into_iter().filter(|entry| entry.ready) {
        let version =
            Version::parse(&entry.version.to_string()).map_err(|_| "用意した版番号を読めません")?;
        if version.cmp_precedence(&current).is_gt() {
            match launch_version(&entry.name, args) {
                Ok(()) => return Ok(true),
                Err(error) => {
                    failure.get_or_insert(error);
                }
            }
        }
    }
    failure.map_or(Ok(false), Err)
}

/// The installation root and this version's directory, when Friday runs from an installed
/// version (C# `AppInstaller.IsInstalled`). Development builds and distribution folders: `None`.
pub(super) fn installed_directory() -> Option<(PathBuf, PathBuf)> {
    let root = install_root().ok()?;
    let exe = env::current_exe().ok()?;
    let current = AppVersion::parse(CURRENT_VERSION)?;
    let directory = exe.parent()?;
    let installed = exe
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(OsStr::new(EXE_NAME)))
        && directory
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| AppVersion::from_directory_name(name) == Some(current))
        && directory.parent().is_some_and(|parent| {
            fs::canonicalize(parent)
                .ok()
                .zip(fs::canonicalize(&root).ok())
                .is_some_and(|(parent, root)| parent == root)
        })
        && is_ready(directory);
    installed.then(|| (root, directory.to_path_buf()))
}

/// Every version directory in the installation root, ready or not (C#
/// `InstallLayout.AllVersionDirectories`): what an uninstall removes.
pub(super) fn all_version_directories(root: &Path) -> Vec<PathBuf> {
    versions(root).into_iter().map(|entry| entry.name).collect()
}

/// Started from a distribution folder: `release.json` sits next to this `friday.exe` and this is
/// not an installed version (C# `AppInstaller.NeedsSetup`). A development build has no
/// `release.json`, so `cargo run` never asks. Only two file checks: no folder scan.
pub fn needs_setup() -> bool {
    if env::var_os("FRIDAY_DATA_DIR").is_some() {
        return false;
    }
    let Ok(exe) = env::current_exe() else {
        return false;
    };
    exe.file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(OsStr::new(EXE_NAME)))
        && exe
            .parent()
            .is_some_and(|directory| plain_file(&directory.join(MANIFEST_NAME)))
        && installed_directory().is_none()
}

/// Copies this distribution's `friday.exe` (checked against its `release.json`) into the
/// installation root (C# `AppInstaller.InstallAsync`). Returns the version directory.
pub fn install_current() -> Result<PathBuf, String> {
    let exe = env::current_exe().map_err(|_| "実行ファイルの場所を特定できません".to_owned())?;
    let directory = exe.parent().ok_or("実行ファイルの場所を特定できません")?;
    let manifest = read_installed_manifest(directory)?;
    let version =
        AppVersion::parse(&manifest.version).ok_or("release.json の版番号を読めません")?;
    let file = executable_entry(&manifest)?;
    if !matches_file(&exe, file) {
        return Err(FILE_MISMATCH.to_owned());
    }
    stage_from(
        version,
        &manifest,
        || File::open(&exe).map_err(install_error),
        |_| {},
    )
}

/// Starts the installed version (it shows itself; this process then exits).
pub fn launch_installed(directory: &Path) -> Result<(), String> {
    launch_version(directory, &[OsString::from(INSTALLED_ARG)])
}

pub(super) fn maintain_installation(start_with_windows: bool) {
    // C# `SyncStartupRegistration` (audit L-05): with the setting off, a registration left from an
    // earlier run is removed at every start (one registry call). Turning it on is only re-applied
    // by an installed copy, so a portable or development build never registers itself.
    if !start_with_windows && let Err(error) = crate::win32::sync_startup_registration(false) {
        crate::log_warn!("{error}");
    }
    let Some((root, directory)) = installed_directory() else {
        return;
    };
    let Some(current) = AppVersion::parse(CURRENT_VERSION) else {
        return;
    };
    if start_with_windows && let Err(error) = crate::win32::sync_startup_registration(true) {
        crate::log_warn!("{error}");
    }
    let _ = thread::Builder::new()
        .name("friday-update-cleanup".into())
        .spawn(move || {
            // C# `AppInstaller.AfterLaunch`: a version started by setup or an update points the
            // Start menu shortcut (and a desktop one) at itself.
            if env::args_os().any(|arg| arg == AFTER_UPDATE_ARG) {
                crate::setup::repoint_shortcuts(&directory.join(EXE_NAME));
            }
            if let Ok(_lock) = lock_installation(&root) {
                for directory in obsolete_directories(&versions(&root), current) {
                    // Only direct version directories in the installation root are selected.
                    let _ = fs::remove_dir_all(directory);
                }
            }
        });
}

fn lock_installation(root: &Path) -> io::Result<File> {
    const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
    OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(root.join(".update.lock"))
}

pub(super) fn stage(
    version: AppVersion,
    manifest: &ReleaseManifest,
    feed: &Feed,
    asset: &Asset,
    progress: impl Fn(u32),
) -> Result<PathBuf, String> {
    stage_from(version, manifest, || feed.asset(asset), progress)
}

/// Stages `version` into the installation root, copying `friday.exe` from this executable when it
/// matches the manifest, else from `open_remote`.
fn stage_from<R: Read>(
    version: AppVersion,
    manifest: &ReleaseManifest,
    open_remote: impl FnOnce() -> Result<R, String>,
    progress: impl Fn(u32),
) -> Result<PathBuf, String> {
    let file = executable_entry(manifest)?;
    let root = install_root()?;
    fs::create_dir_all(&root).map_err(install_error)?;
    let _lock = lock_installation(&root).map_err(install_error)?;
    let target = root.join(version.directory_name(false));
    if is_ready(&target)
        && matches_file(&target.join(EXE_NAME), file)
        && read_installed_manifest(&target).is_ok_and(|installed| {
            AppVersion::parse(&installed.version) == Some(version)
                && executable_entry(&installed).is_ok_and(|exe| {
                    exe.size == file.size
                        && exe
                            .sha256
                            .as_ref()
                            .zip(file.sha256.as_ref())
                            .is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
                })
        })
    {
        return Ok(target);
    }
    let partial = root.join(version.directory_name(true));
    match fs::create_dir(&partial) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && plain_directory(&partial) => {
        }
        Err(error) => return Err(install_error(error)),
    }

    let destination = partial.join(EXE_NAME);
    let temp = partial.join("friday.exe.download");
    remove_temp(&temp)?;
    if !matches_file(&destination, file) {
        let result = (|| {
            let mut output = File::create_new(&temp).map_err(install_error)?;
            let copy_local = env::current_exe().ok().and_then(|path| {
                if matches_file(&path, file) {
                    File::open(path).ok()
                } else {
                    None
                }
            });
            if let Some(source) = copy_local {
                copy_verified(source, &mut output, file, &progress)?;
            } else {
                copy_verified(open_remote()?, &mut output, file, &progress)?;
            }
            output.sync_all().map_err(install_error)?;
            drop(output);
            fs::rename(&temp, &destination).map_err(install_error)
        })();
        if result.is_err() {
            let _ = fs::remove_file(&temp);
        }
        result?;
    }
    progress(100);

    let marker = partial.join(MANIFEST_NAME);
    let manifest = manifest
        .serialize()
        .map_err(|_| "release.json を書き出せません")?;
    let temp = partial.join("release.json.download");
    remove_temp(&temp)?;
    let mut output = File::create_new(&temp).map_err(install_error)?;
    output
        .write_all(manifest.as_bytes())
        .map_err(install_error)?;
    output.sync_all().map_err(install_error)?;
    drop(output);
    fs::rename(temp, marker).map_err(install_error)?;
    clear_incomplete_target(&target)?;
    fs::rename(partial, &target).map_err(install_error)?;
    Ok(target)
}

fn clear_incomplete_target(target: &Path) -> Result<(), String> {
    match fs::symlink_metadata(target) {
        Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(()),
        Err(error) => return Err(install_error(error)),
        Ok(_) => {}
    }
    let unexpected = "同じ版の導入先に検証できないファイルがあります";
    if !plain_directory(target) {
        return Err(unexpected.to_owned());
    }
    let mut stale = Vec::new();
    for entry in fs::read_dir(target).map_err(install_error)? {
        let entry = entry.map_err(install_error)?;
        let path = entry.path();
        if ![EXE_NAME, MANIFEST_NAME]
            .iter()
            .any(|name| entry.file_name().eq_ignore_ascii_case(OsStr::new(name)))
            || !plain_file(&path)
        {
            return Err(unexpected.to_owned());
        }
        stale.push(path);
    }
    // Delete the executable first: a running executable must keep its original marker.
    stale.sort_by_key(|path| {
        path.file_name()
            .is_some_and(|name| name.eq_ignore_ascii_case(OsStr::new(MANIFEST_NAME)))
    });
    for path in stale {
        fs::remove_file(path).map_err(install_error)?;
    }
    fs::remove_dir(target).map_err(install_error)
}

fn executable_entry(manifest: &ReleaseManifest) -> Result<&ReleaseFile, String> {
    let mut executable = None;
    for file in &manifest.files {
        let file = file
            .as_ref()
            .ok_or("release.json のファイル定義を読めません")?;
        let path = file.path.as_deref().unwrap_or_default();
        if !is_safe_relative_path(path) {
            return Err(format!("不正なパスを含んでいます: {path}"));
        }
        if path.eq_ignore_ascii_case(MANIFEST_NAME) {
            continue;
        }
        if !path.eq_ignore_ascii_case(EXE_NAME) {
            return Err(format!("配布ファイル {path} を取得できません"));
        }
        if executable.is_some()
            || file.size < 0
            || !file
                .sha256
                .as_deref()
                .is_some_and(|hash| hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
        {
            return Err("release.json の friday.exe の定義を読めません".to_owned());
        }
        executable = Some(file);
    }
    executable.ok_or_else(|| "release.json に friday.exe の定義がありません".to_owned())
}

fn remove_temp(path: &Path) -> Result<(), String> {
    match fs::remove_file(path) {
        Err(error) if error.kind() != io::ErrorKind::NotFound => Err(install_error(error)),
        _ => Ok(()),
    }
}

fn matches_file(path: &Path, file: &ReleaseFile) -> bool {
    if !plain_file(path) {
        return false;
    }
    let Ok(mut input) = File::open(path) else {
        return false;
    };
    if !input
        .metadata()
        .is_ok_and(|metadata| metadata.len() == file.size as u64)
    {
        return false;
    }
    let mut digest = Sha256::new();
    io::copy(&mut input, &mut digest).is_ok() && hash_matches(digest, file)
}

fn hash_matches(digest: Sha256, file: &ReleaseFile) -> bool {
    let hex = format!("{:x}", digest.finalize());
    file.sha256
        .as_deref()
        .is_some_and(|expected| expected.eq_ignore_ascii_case(&hex))
}

fn copy_verified(
    mut input: impl Read,
    mut output: impl Write,
    file: &ReleaseFile,
    progress: impl Fn(u32),
) -> Result<(), String> {
    let size = file.size as u64;
    let mut total = 0;
    let mut last_progress = 0;
    let mut digest = Sha256::new();
    let mut buffer = [0; 64 * 1024];
    loop {
        let limit = (size - total + 1).min(buffer.len() as u64) as usize;
        let read = input
            .read(&mut buffer[..limit])
            .map_err(|_| "friday.exe の読み込みに失敗しました".to_owned())?;
        if read == 0 {
            break;
        }
        total += read as u64;
        if total > size {
            return Err("friday.exe が release.json に記載されたサイズを超えています".to_owned());
        }
        output.write_all(&buffer[..read]).map_err(install_error)?;
        digest.update(&buffer[..read]);
        let percent = ((u128::from(total) * 100) / u128::from(size.max(1))) as u32;
        if percent != last_progress {
            progress(percent);
            last_progress = percent;
        }
    }
    if total != size || !hash_matches(digest, file) {
        return Err(FILE_MISMATCH.to_owned());
    }
    Ok(())
}

fn install_error(error: io::Error) -> String {
    format!("更新ファイルを導入先に保存できません: {error}")
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn github_tags_compare_numerically_and_require_three_components() {
        assert!(normalized_release("v1.10.0").unwrap().0 > normalized_release("v1.2.0").unwrap().0);
        for bad in [
            "1.2.0",
            "v1.2",
            "v01.2.3",
            "v1.2.3.4",
            "v1.2.3-beta",
            "v1.2.3+build",
        ] {
            assert!(normalized_release(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn download_reads_at_most_one_byte_over_manifest_size() {
        let mut input = Cursor::new([b'x'; 100]);
        let mut output = Vec::new();
        let file = ReleaseFile {
            path: None,
            size: 5,
            sha256: None,
        };
        assert!(
            copy_verified(&mut input, &mut output, &file, |_| {})
                .unwrap_err()
                .contains("超えています")
        );
        assert_eq!(input.position(), 6);
        assert!(output.len() <= 5);
    }

    #[test]
    fn same_length_wrong_hash_is_rejected() {
        let file = ReleaseFile {
            path: Some(EXE_NAME.to_owned()),
            size: 3,
            sha256: Some(format!("{:x}", Sha256::digest(b"yes"))),
        };
        assert_eq!(
            copy_verified(&b"bad"[..], io::sink(), &file, |_| {}),
            Err(FILE_MISMATCH.into())
        );
    }
}
