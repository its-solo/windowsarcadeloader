//! Links of the run directory to the game's files, on each platform.
//!
//! Linux: symlinks. Windows: a folder is a junction (no privilege needed, any local volume), or
//! a symlink when it is on a network share (Windows makes a junction to a share but never
//! follows it; Developer Mode or an administrator, else an error saying so); a file is a
//! symlink when Windows allows it (Developer Mode or an administrator), else a hard link (same
//! volume only), else a copy (DLLs and programs, which Windows' loader must find, and files up
//! to 64 MB), else nothing: [`Linked::Skipped`], the payload opens it in the dump instead
//! (`WAL_RUN_FALLBACK`: a dump on another drive, a SquashFS image's mount, without Developer
//! Mode). A hard link cannot be told from the game's own files by its type: [`is_link`] takes a
//! file with several names for a link (a file the game creates has one).

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
#[cfg(any(windows, test))]
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result};

/// The dump folder of a Unity game's own log (`-logFile Y:\SDEC\log\output_log.txt`, on a
/// cabinet drive of the profile). `None`: no such argument, or a log beside the game.
fn log_folder(args: &[String], drives: &BTreeMap<String, PathBuf>, game_root: &Path) -> Option<PathBuf> {
    let file = &args[args.iter().position(|a| a.eq_ignore_ascii_case("-logFile"))? + 1..].first()?.replace('\\', "/");
    let (letter, path) = file.split_once(":/")?;
    let (folder, _) = path.rsplit_once('/')?;
    let plain = Path::new(folder).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    let (_, drive) = drives.iter().find(|(l, _)| l.trim_end_matches(':').eq_ignore_ascii_case(letter))?;
    plain.then(|| game_root.join(drive).join(folder))
}

/// The folder of the game's own log made when the dump does not have it (an empty folder, lost by
/// many copies): Unity's player ends at its first line when it cannot open the log (Chrono
/// Regalia, exit code 0xc0000409 on Windows, issue #218).
pub fn make_log_folder(args: &[String], drives: &BTreeMap<String, PathBuf>, game_root: &Path) -> Result<()> {
    if let Some(folder) = log_folder(args, drives, game_root).filter(|f| !f.is_dir()) {
        fs::create_dir_all(&folder).with_context(|| format!("creating the game's log folder {}", folder.display()))?;
        eprintln!("launcher: the game's log folder made: {}", folder.display());
    }
    Ok(())
}

#[cfg(test)]
mod log_folder_tests {
    use super::*;

    #[test]
    fn folder_on_a_cabinet_drive() {
        let args = |v: &[&str]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>();
        let drives = BTreeMap::from([("y".to_string(), PathBuf::from("AppData"))]);
        let of = |v: &[&str]| log_folder(&args(v), &drives, Path::new("dump"));
        assert_eq!(of(&["-c", "a.json", "-logFile", r"Y:\SDEC\log\out.txt"]), Some(PathBuf::from("dump/AppData/SDEC/log")));
        // beside the game, at the drive's root, another drive, out of the dump, no value
        for a in ["Player.log", r"rewrite\Player.log", r"Y:\out.txt", r"X:\log\out.txt", r"Y:\..\..\log\out.txt"] {
            assert_eq!(of(&["-logFile", a]), None, "{a}");
        }
        assert_eq!(of(&["-logFile"]), None);
        assert_eq!(of(&["-silent-crashes"]), None);
    }
}

/// What [`link`] made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Linked {
    /// A link (or a copy): the file is in the run directory.
    Yes,
    /// Nothing: the payload reaches the file in the dump (Windows, another volume).
    Skipped,
}

/// Links `dst` to `src` (a file or a folder).
#[cfg(unix)]
pub fn link(src: &Path, dst: &Path) -> Result<Linked> {
    std::os::unix::fs::symlink(src, dst).with_context(|| format!("linking {}", dst.display()))?;
    Ok(Linked::Yes)
}

/// The entry is one of the links [`link`] makes.
#[cfg(unix)]
pub fn is_link(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_symlink())
}

/// Removes a link, never what it points to.
#[cfg(unix)]
pub fn remove_link(path: &Path) -> Result<()> {
    fs::remove_file(path).with_context(|| format!("removing {}", path.display()))
}

/// Files larger than this are never copied when no link can be made: the dump's GB archives.
#[cfg(windows)]
const MAX_COPY: u64 = 64 << 20;

#[cfg(windows)]
pub fn link(src: &Path, dst: &Path) -> Result<Linked> {
    if src.is_dir() {
        win::link_folder(src, dst).with_context(|| format!("linking folder {}", dst.display()))?;
        return Ok(Linked::Yes);
    }
    if win::symlink_file(src, dst).is_ok() || fs::hard_link(src, dst).is_ok() {
        return Ok(Linked::Yes);
    }
    // the loader opens DLLs and programs itself (no payload redirect there): copied
    let size = fs::metadata(src).map(|m| m.len()).unwrap_or(u64::MAX);
    if is_code(src) || size <= MAX_COPY {
        fs::copy(src, dst).with_context(|| format!("copying {}", dst.display()))?;
        return Ok(Linked::Yes);
    }
    Ok(Linked::Skipped)
}

/// Whether `dst`, a file already in the run directory, is an old copy of another version of the
/// dump's `src` (the game folder replaced by another dump: the previous executable was started,
/// issue #175). A program or DLL whose size or date is not the dump's; another file only when
/// nothing wrote to it since it was copied ([`untouched_copy`]): the game's saves stay.
#[cfg(windows)]
pub fn stale_copy(src: &Path, dst: &Path) -> bool {
    let (Ok(s), Ok(d)) = (fs::metadata(src), fs::symlink_metadata(dst)) else { return false };
    if !s.is_file() || !d.is_file() {
        return false;
    }
    let (Ok(src_time), Ok(dst_time)) = (s.modified(), d.modified()) else { return false };
    if s.len() == d.len() && same_time(src_time, dst_time) {
        return false;
    }
    is_code(src) || d.created().is_ok_and(|created| untouched_copy(dst_time, created))
}

/// (Linux: always links.)
#[cfg(unix)]
pub fn stale_copy(_src: &Path, _dst: &Path) -> bool {
    false
}

/// The same file date (FAT drives keep it to 2 seconds).
#[cfg(any(windows, test))]
fn same_time(a: SystemTime, b: SystemTime) -> bool {
    a.duration_since(b).or_else(|_| b.duration_since(a)).is_ok_and(|d| d <= Duration::from_secs(2))
}

/// Windows copies a file with its date: a copy is modified before it is created, a file the
/// game wrote is not.
#[cfg(any(windows, test))]
fn untouched_copy(modified: SystemTime, created: SystemTime) -> bool {
    modified < created && !same_time(modified, created)
}

/// A program or a DLL.
#[cfg(windows)]
fn is_code(path: &Path) -> bool {
    path.extension().is_some_and(|e| e.eq_ignore_ascii_case("dll") || e.eq_ignore_ascii_case("exe"))
}

#[cfg(windows)]
pub fn is_link(path: &Path) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else { return false };
    // symlinks and junctions (name surrogate reparse points)
    meta.file_type().is_symlink() || (meta.is_file() && win::link_count(path) > 1)
}

#[cfg(windows)]
pub fn remove_link(path: &Path) -> Result<()> {
    // a junction or a folder's symlink is a folder: removed as one (its target untouched)
    let junction = fs::symlink_metadata(path).is_ok_and(|m| {
        use std::os::windows::fs::MetadataExt;
        m.file_attributes() & 0x10 != 0
    });
    if junction { fs::remove_dir(path) } else { fs::remove_file(path) }.with_context(|| format!("removing {}", path.display()))
}

#[cfg(windows)]
mod win {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;

    use windows_sys::Win32::Foundation::{CloseHandle, ERROR_PRIVILEGE_NOT_HELD, GENERIC_WRITE, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateFileW, CreateSymbolicLinkW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
        FILE_SHARE_READ, FILE_SHARE_WRITE, GetFileInformationByHandle, OPEN_EXISTING, SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE,
        SYMBOLIC_LINK_FLAG_DIRECTORY,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::FSCTL_SET_REPARSE_POINT;

    fn wide(p: &Path) -> Vec<u16> {
        p.as_os_str().encode_wide().chain([0]).collect()
    }

    /// `path` without the `\\?\` prefix of a canonical path.
    fn plain(path: &Path) -> String {
        let s = path.display().to_string();
        // `\\?\UNC\server\share\...` (a network drive's folder): `\\server\share\...`
        if let Some(rest) = s.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}");
        }
        s.strip_prefix(r"\\?\").map(str::to_string).unwrap_or(s)
    }

    pub fn symlink_file(src: &Path, dst: &Path) -> std::io::Result<()> {
        let ok = unsafe { CreateSymbolicLinkW(wide(dst).as_ptr(), wide(src).as_ptr(), SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE) };
        if !ok { Err(std::io::Error::last_os_error()) } else { Ok(()) }
    }

    /// Number of names of the file (hard links).
    pub fn link_count(path: &Path) -> u32 {
        unsafe {
            let h = CreateFileW(wide(path).as_ptr(), 0, FILE_SHARE_READ | FILE_SHARE_WRITE | 4, std::ptr::null(), OPEN_EXISTING, FILE_FLAG_BACKUP_SEMANTICS, std::ptr::null_mut());
            if h == INVALID_HANDLE_VALUE {
                return 0;
            }
            let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
            let ok = GetFileInformationByHandle(h, &mut info);
            CloseHandle(h);
            if ok == 0 { 0 } else { info.nNumberOfLinks }
        }
    }

    /// `dst`, a link to the folder `src`: a junction, or a symlink for a folder on a network
    /// share (a mapped drive's too: its canonical path is the share's). A junction there is
    /// made without an error, but its folder cannot be opened: black screen (issue #69).
    pub fn link_folder(src: &Path, dst: &Path) -> anyhow::Result<()> {
        let target = plain(&std::fs::canonicalize(src)?);
        if !target.starts_with(r"\\") {
            return Ok(junction(&target, dst)?);
        }
        let flags = SYMBOLIC_LINK_FLAG_DIRECTORY | SYMBOLIC_LINK_FLAG_ALLOW_UNPRIVILEGED_CREATE;
        if unsafe { CreateSymbolicLinkW(wide(dst).as_ptr(), wide(Path::new(&target)).as_ptr(), flags) } {
            return Ok(());
        }
        let e = std::io::Error::last_os_error();
        if e.raw_os_error() == Some(ERROR_PRIVILEGE_NOT_HELD as i32) {
            anyhow::bail!(
                "the game is on a network share ({target}): Windows links its folders only with Developer Mode on \
                 (Windows Settings, search \"developer\") or as administrator; turn it on, or copy the game to a local disk"
            );
        }
        Err(e.into())
    }

    /// A junction `dst` (made here, an empty folder) to the local folder `target`
    /// (`FSCTL_SET_REPARSE_POINT`, `IO_REPARSE_TAG_MOUNT_POINT`).
    fn junction(target: &str, dst: &Path) -> std::io::Result<()> {
        let substitute: Vec<u16> = format!(r"\??\{target}").encode_utf16().collect();
        let print: Vec<u16> = target.encode_utf16().collect();
        // MountPointReparseBuffer: SubstituteNameOffset/Length, PrintNameOffset/Length, PathBuffer
        let mut path_buffer: Vec<u16> = substitute.clone();
        path_buffer.push(0);
        path_buffer.extend(&print);
        path_buffer.push(0);
        let data_len = 8 + path_buffer.len() * 2;
        let mut buf: Vec<u8> = Vec::with_capacity(8 + data_len);
        buf.extend(0xA000_0003u32.to_le_bytes()); // IO_REPARSE_TAG_MOUNT_POINT
        buf.extend((data_len as u16).to_le_bytes());
        buf.extend(0u16.to_le_bytes());
        buf.extend(0u16.to_le_bytes());
        buf.extend(((substitute.len() * 2) as u16).to_le_bytes());
        buf.extend((((substitute.len() + 1) * 2) as u16).to_le_bytes());
        buf.extend(((print.len() * 2) as u16).to_le_bytes());
        for c in path_buffer {
            buf.extend(c.to_le_bytes());
        }
        std::fs::create_dir(dst)?;
        let result = unsafe {
            let h = CreateFileW(
                wide(dst).as_ptr(),
                GENERIC_WRITE,
                0,
                std::ptr::null(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                std::ptr::null_mut(),
            );
            if h == INVALID_HANDLE_VALUE {
                Err(std::io::Error::last_os_error())
            } else {
                let mut out = 0u32;
                let ok = DeviceIoControl(h, FSCTL_SET_REPARSE_POINT, buf.as_ptr() as *const c_void, buf.len() as u32, std::ptr::null_mut(), 0, &mut out, std::ptr::null_mut());
                let r = if ok == 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) };
                CloseHandle(h);
                r
            }
        };
        if result.is_err() {
            let _ = std::fs::remove_dir(dst);
        }
        result
    }
}

#[cfg(test)]
mod time_tests {
    use super::*;

    #[test]
    fn copies_told_from_the_games_files() {
        let t = |s| SystemTime::UNIX_EPOCH + Duration::from_secs(s);
        assert!(same_time(t(100), t(102)) && same_time(t(102), t(100)) && !same_time(t(100), t(103)));
        assert!(untouched_copy(t(100), t(500)));
        // written by the game when it was created, or later
        assert!(!untouched_copy(t(500), t(500)) && !untouched_copy(t(900), t(500)));
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    /// A folder linked, read through its link, and unlinked with its files untouched.
    fn round_trip(base: &Path) {
        let name = format!("wal-fsutil-{}", std::process::id());
        let (src, dst) = (base.join(&name), std::env::temp_dir().join(format!("{name}-link")));
        fs::create_dir_all(src.join("sub")).unwrap();
        fs::write(src.join("sub").join("a.txt"), "x").unwrap();
        link(&src, &dst).unwrap();
        assert!(is_link(&dst));
        assert_eq!(fs::read_to_string(dst.join("sub").join("a.txt")).unwrap(), "x");
        remove_link(&dst).unwrap();
        assert!(fs::symlink_metadata(&dst).is_err());
        assert!(src.join("sub").join("a.txt").exists());
        fs::remove_dir_all(&src).unwrap();
    }

    /// Another dump's executable replaces the old copy; a file the game wrote stays.
    #[test]
    fn old_copies() {
        let base = std::env::temp_dir().join(format!("wal-stale-{}", std::process::id()));
        fs::create_dir_all(&base).unwrap();
        let (src, dst) = (base.join("a.exe"), base.join("b.exe"));
        fs::write(&src, "one").unwrap();
        fs::copy(&src, &dst).unwrap();
        assert!(!stale_copy(&src, &dst));
        fs::write(&src, "another").unwrap();
        assert!(stale_copy(&src, &dst));
        let (src, dst) = (base.join("a.sav"), base.join("b.sav"));
        fs::write(&src, "dump").unwrap();
        fs::write(&dst, "the game's own").unwrap();
        assert!(!stale_copy(&src, &dst));
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn local_folder() {
        round_trip(&std::env::temp_dir());
    }

    /// `WAL_TEST_SHARE`: a writable folder of a network share (issue #69).
    #[test]
    #[ignore = "needs a network share"]
    fn network_folder() {
        round_trip(Path::new(&std::env::var("WAL_TEST_SHARE").unwrap()));
    }
}
