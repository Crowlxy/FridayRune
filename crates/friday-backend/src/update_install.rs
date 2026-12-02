use std::env;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::windows::fs::MetadataExt;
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
        .join("Friday"),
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
            let ready = is_ready(&path);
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

/// Launches the newest completely staged version and tells the current process to exit.
pub fn try_handoff_to_newer(args: &[OsString]) -> Result<bool, String> {
    let current = Version::parse(CURRENT_VERSION).map_err(|_| "現在の版番号を読めません")?;
    let root = install_root()?;
    let mut directories = versions(&root);
    directories.sort_by_key(|entry| std::cmp::Reverse(entry.version));
    if let Some(entry) = directories.into_iter().find(|entry| entry.ready) {
        let version =
            Version::parse(&entry.version.to_string()).map_err(|_| "用意した版番号を読めません")?;
        if version.cmp_precedence(&current).is_gt() {
            launch_version(&entry.name, args)?;
            return Ok(true);
        }
    }
    Ok(false)
}

pub(super) fn maintain_installation(start_with_windows: bool) {
    let Ok(root) = install_root() else { return };
    let Ok(exe) = env::current_exe() else { return };
    let Some(current) = AppVersion::parse(CURRENT_VERSION) else {
        return;
    };
    let Some(directory) = exe.parent() else {
        return;
    };
    if !exe
        .file_name()
        .is_some_and(|name| name.eq_ignore_ascii_case(OsStr::new(EXE_NAME)))
        || !directory
            .file_name()
            .and_then(OsStr::to_str)
            .is_some_and(|name| AppVersion::from_directory_name(name) == Some(current))
        || !directory.parent().is_some_and(|parent| {
            fs::canonicalize(parent)
                .ok()
                .zip(fs::canonicalize(&root).ok())
                .is_some_and(|(parent, root)| parent == root)
        })
        || !is_ready(directory)
    {
        return;
    }
    if start_with_windows && let Err(error) = crate::win32::sync_startup_registration(true) {
        eprintln!("{error}");
    }
    let _ = thread::Builder::new()
        .name("friday-update-cleanup".into())
        .spawn(move || {
            if let Ok(_lock) = lock_installation(&root) {
                for directory in obsolete_directories(&versions(&root), current) {
                    // Only direct version directories in the installation root are selected.
                    let _ = fs::remove_dir_all(directory);
                }
            }
        });
}

fn lock_installation(root: &Path) -> io::Result<File> {
    let lock = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(root.join(".update.lock"))?;
    lock.try_lock()?;
    Ok(lock)
}

pub(super) fn stage(
    version: AppVersion,
    manifest: &ReleaseManifest,
    feed: &Feed,
    asset: &Asset,
    progress: impl Fn(u32),
) -> Result<PathBuf, String> {
    let file = executable_entry(manifest)?;
    let root = install_root()?;
    fs::create_dir_all(&root).map_err(install_error)?;
    let _lock = lock_installation(&root).map_err(install_error)?;
    let target = root.join(version.directory_name(false));
    if is_ready(&target) && matches_file(&target.join(EXE_NAME), file) {
        return Ok(target);
    }
    if fs::symlink_metadata(&target).is_ok() {
        return Err("同じ版の導入先に検証できないファイルがあります".to_owned());
    }
    let partial = root.join(version.directory_name(true));
    match fs::create_dir(&partial) {
        Ok(()) => {}
        Err(error) if error.kind() == io::ErrorKind::AlreadyExists && plain_directory(&partial) => {
        }
        Err(error) => return Err(install_error(error)),
    }

    let destination = partial.join(EXE_NAME);
    if !matches_file(&destination, file) {
        let temp = partial.join("friday.exe.download");
        remove_temp(&temp)?;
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
                copy_verified(feed.asset(asset)?, &mut output, file, &progress)?;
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
    fs::rename(partial, &target).map_err(install_error)?;
    Ok(target)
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
