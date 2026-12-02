//! Immutable verified copies the app loads from (contract "Snapshot"):
//! `<plugins>/.loaded/<id>/<hash16>/`.
//!
//! A snapshot is trusted only as far as it's checked (R11): every `ensure`
//! checks one already there against the files it should hold (exactly
//! those, each its signed hash, no link anywhere, no dot entry), and a
//! service checks its snapshot again before each load ([`verify_hash`]).
//! One that fails is removed and made again. Its files are read-only. The
//! retention sweep never follows a link out of `.loaded` (R25).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::manifest::{MANIFEST_FILE, Manifest};
use super::signing::{FileHashes, content_hash, sha256_hex};

pub const LOADED_DIR: &str = ".loaded";
/// How long a superseded snapshot stays for an app that's still reloading.
pub const KEEP_PREVIOUS: Duration = Duration::from_secs(60);

pub fn snapshot_dir(plugins_dir: &Path, id: &str, hash: &str) -> PathBuf {
    plugins_dir
        .join(LOADED_DIR)
        .join(id)
        .join(&hash[..hash.len().min(16)])
}

fn validate_component(name: &str, label: &str) -> Result<(), String> {
    if name.is_empty()
        || name == "."
        || name == ".."
        || name.contains(['/', '\\', '\0'])
    {
        return Err(format!("invalid {label}: {name:?}"));
    }
    Ok(())
}

/// Create any missing subdirectories for `rel` strictly inside `base` without
/// ever creating missing ancestors above `base`.
fn ensure_subdir_within(base: &Path, rel: &str) -> Result<PathBuf, String> {
    let to = zeron_plugin_guard::path::join(base, rel)?;
    if let Some(parent) = to.parent()
        && let Ok(rel_parent) = parent.strip_prefix(base)
    {
        let mut cur = base.to_path_buf();
        for comp in rel_parent.components() {
            cur.push(comp);
            match std::fs::create_dir(&cur) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.to_string()),
            }
        }
    }
    Ok(to)
}

/// Make `<id>/<hash16>/` from the plugin's folder unless it's already there.
/// Copies into a temp dir, checks every copy against `files`, then renames
/// it into place: a snapshot is never modified once it exists.
///
/// Anchors every ancestor check, directory creation, and cleanup deletion to
/// already-opened directory handles (`plugins_dir` → `.loaded` → `<id>`) so
/// swapping `.loaded` or `<id>` to a symlink/junction can never redirect
/// cleanup or snapshot writes outside `.loaded` (R25).
pub fn ensure(
    plugins_dir: &Path,
    id: &str,
    // The plugin's own folder, copied from: `<data>/plugins/<id>` for yours,
    // the app's folder of them for Zeron's own (never under `plugins_dir`).
    source: &Path,
    hash: &str,
    manifest_bytes: &[u8],
    files: &FileHashes,
) -> Result<PathBuf, String> {
    let hash_dir = &hash[..hash.len().min(16)];
    validate_component(id, "plugin id")?;
    validate_component(hash_dir, "snapshot hash")?;
    if matches!(
        std::fs::symlink_metadata(plugins_dir),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound
    ) {
        std::fs::create_dir_all(plugins_dir).map_err(|e| e.to_string())?;
    }
    let target = snapshot_dir(plugins_dir, id, hash);
    let parent = target.parent().ok_or("no parent")?.to_path_buf();
    let temp_name = format!(".tmp-{}", crate::new_id());
    let temp = parent.join(&temp_name);

    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let loaded_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(LOADED_DIR))
            .map_err(|e| e.to_string())?;
        let id_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(id))
            .map_err(|e| e.to_string())?;
        let hash_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(hash_dir))
            .map_err(|e| e.to_string())?;
        let temp_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(&temp_name))
            .map_err(|e| e.to_string())?;

        let plugins_fd = unix_nofollow::open_dir_nofollow(plugins_dir).map_err(|e| e.to_string())?;
        let loaded_fd = unix_nofollow::ensure_child_dir_nofollow(plugins_fd.as_fd(), &loaded_cstr)
            .map_err(|e| e.to_string())?;
        let id_fd = unix_nofollow::ensure_child_dir_nofollow(loaded_fd.as_fd(), &id_cstr)
            .map_err(|e| e.to_string())?;

        match unix_nofollow::openat_dir_nofollow_classified(id_fd.as_fd(), &hash_cstr)
            .map_err(|e| e.to_string())?
        {
            unix_nofollow::OpenChildDir::RealDir(existing) => {
                match verify(&target, manifest_bytes, files) {
                    Ok(()) => return Ok(target),
                    Err(why) => {
                        tracing::warn!(plugin = %id, %why, "plugins: a snapshot didn't match what it should hold; made again");
                        drop(existing);
                        unix_nofollow::remove_at_nofollow(id_fd.as_fd(), &hash_cstr)
                            .map_err(|e| e.to_string())?;
                    }
                }
            }
            unix_nofollow::OpenChildDir::NotDirOrLink => {
                unix_nofollow::unlink_non_dir_at(id_fd.as_fd(), &hash_cstr)
                    .map_err(|e| e.to_string())?;
            }
            unix_nofollow::OpenChildDir::NotFound => {}
        }

        let result = (|| -> Result<(), String> {
            unix_nofollow::mkdir_at(id_fd.as_fd(), &temp_cstr).map_err(|e| e.to_string())?;
            let _temp_fd = unix_nofollow::openat_dir_nofollow(id_fd.as_fd(), &temp_cstr)
                .map_err(|e| e.to_string())?;
            for (rel, expected) in files {
                let from = zeron_plugin_guard::path::join(source, rel)?;
                let to = ensure_subdir_within(&temp, rel)?;
                // Refuse a link that appeared since the scan.
                let meta = std::fs::symlink_metadata(&from).map_err(|e| e.to_string())?;
                if !meta.file_type().is_file() {
                    return Err(format!("{rel} changed"));
                }
                std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
                let copied = std::fs::read(&to).map_err(|e| e.to_string())?;
                if &sha256_hex(&copied) != expected {
                    return Err(format!("{rel} changed while it was copied"));
                }
            }
            std::fs::write(temp.join(MANIFEST_FILE), manifest_bytes).map_err(|e| e.to_string())?;
            read_only(&temp);
            drop(_temp_fd);
            match unix_nofollow::rename_at(id_fd.as_fd(), &temp_cstr, &hash_cstr) {
                Ok(()) => Ok(()),
                // Another rescan made it first (and it's a real dir under `id_fd`
                // holding exactly the signed files).
                Err(_)
                    if matches!(
                        unix_nofollow::openat_dir_nofollow_classified(id_fd.as_fd(), &hash_cstr),
                        Ok(unix_nofollow::OpenChildDir::RealDir(_))
                    ) && verify(&target, manifest_bytes, files).is_ok() =>
                {
                    let _ = unix_nofollow::remove_at_nofollow(id_fd.as_fd(), &temp_cstr);
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            }
        })();
        if result.is_err() {
            let _ = unix_nofollow::remove_at_nofollow(id_fd.as_fd(), &temp_cstr);
        }
        return result.map(|()| target);
    }

    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let loaded_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(LOADED_DIR));
        let id_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(id));
        let hash_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(hash_dir));
        let temp_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(&temp_name));

        let plugins_dir_h =
            win_nofollow::open_dir_nofollow(plugins_dir).map_err(|e| e.to_string())?;
        let loaded_dir_h =
            win_nofollow::ensure_child_dir_nofollow(plugins_dir_h.as_handle(), &loaded_u16)
                .map_err(|e| e.to_string())?;
        let id_dir_h = win_nofollow::ensure_child_dir_nofollow(loaded_dir_h.as_handle(), &id_u16)
            .map_err(|e| e.to_string())?;

        match win_nofollow::open_child_dir_nofollow_classified(id_dir_h.as_handle(), &hash_u16)
            .map_err(|e| e.to_string())?
        {
            win_nofollow::OpenChildDir::RealDir(existing) => {
                drop(existing);
                match verify(&target, manifest_bytes, files) {
                    Ok(()) => return Ok(target),
                    Err(why) => {
                        tracing::warn!(plugin = %id, %why, "plugins: a snapshot didn't match what it should hold; made again");
                        win_nofollow::remove_child_nofollow(id_dir_h.as_handle(), &hash_u16)
                            .map_err(|e| e.to_string())?;
                    }
                }
            }
            win_nofollow::OpenChildDir::NotDirOrReparse => {
                win_nofollow::delete_child_non_dir_or_reparse(id_dir_h.as_handle(), &hash_u16)
                    .map_err(|e| e.to_string())?;
            }
            win_nofollow::OpenChildDir::NotFound => {}
        }

        let result = (|| -> Result<(), String> {
            let temp_dir_h =
                win_nofollow::create_child_dir_nofollow(id_dir_h.as_handle(), &temp_u16)
                    .map_err(|e| e.to_string())?;
            drop(temp_dir_h);
            for (rel, expected) in files {
                let from = zeron_plugin_guard::path::join(source, rel)?;
                let to = ensure_subdir_within(&temp, rel)?;
                // Refuse a link that appeared since the scan.
                let meta = std::fs::symlink_metadata(&from).map_err(|e| e.to_string())?;
                if !meta.file_type().is_file() {
                    return Err(format!("{rel} changed"));
                }
                std::fs::copy(&from, &to).map_err(|e| e.to_string())?;
                let copied = std::fs::read(&to).map_err(|e| e.to_string())?;
                if &sha256_hex(&copied) != expected {
                    return Err(format!("{rel} changed while it was copied"));
                }
            }
            std::fs::write(temp.join(MANIFEST_FILE), manifest_bytes).map_err(|e| e.to_string())?;
            read_only(&temp);
            match std::fs::rename(&temp, &target) {
                Ok(()) => Ok(()),
                // Another rescan made it first (and it's a real dir under `id_dir_h`
                // holding exactly the signed files).
                Err(_)
                    if matches!(
                        win_nofollow::open_child_dir_nofollow_classified(
                            id_dir_h.as_handle(),
                            &hash_u16,
                        ),
                        Ok(win_nofollow::OpenChildDir::RealDir(_))
                    ) && verify(&target, manifest_bytes, files).is_ok() =>
                {
                    let _ = win_nofollow::remove_child_nofollow(id_dir_h.as_handle(), &temp_u16);
                    Ok(())
                }
                Err(e) => Err(e.to_string()),
            }
        })();
        if result.is_err() {
            let _ = win_nofollow::remove_child_nofollow(id_dir_h.as_handle(), &temp_u16);
        }
        result.map(|()| target)
    }
}

/// Every file under `dir`, by its `/` path: refused if anything in it is
/// a link, a dot entry, or neither a file nor a folder.
fn walk(dir: &Path, prefix: &str, out: &mut BTreeMap<String, PathBuf>) -> Result<(), String> {
    for entry in std::fs::read_dir(dir).map_err(|e| e.to_string())? {
        let entry = entry.map_err(|e| e.to_string())?;
        let name = entry.file_name().into_string().map_err(|_| "a name that isn't text".to_string())?;
        let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        let kind = entry.file_type().map_err(|e| e.to_string())?;
        let meta = std::fs::symlink_metadata(entry.path()).map_err(|e| e.to_string())?;
        if name.starts_with('.') || kind.is_symlink() || is_reparse_point(&meta) {
            return Err(format!("{rel} isn't part of it"));
        }
        if is_real_dir(&meta) {
            walk(&entry.path(), &rel, out)?;
        } else if meta.is_file() {
            out.insert(rel, entry.path());
        } else {
            return Err(format!("{rel} isn't a file"));
        }
        if out.len() > 20_000 {
            return Err("too many files".into());
        }
    }
    Ok(())
}

fn is_reparse_point(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt as _;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
        (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) != 0
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        false
    }
}

/// Whether `meta` (from `symlink_metadata`) describes a real directory, never
/// a symlink or Windows junction/reparse point.
fn is_real_dir(meta: &std::fs::Metadata) -> bool {
    meta.is_dir() && !meta.file_type().is_symlink() && !is_reparse_point(meta)
}

/// The snapshot folder itself, a real folder (never a link or junction).
fn real_dir(dir: &Path) -> Result<(), String> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) if is_real_dir(&meta) => Ok(()),
        Ok(_) => Err("it isn't a folder of its own".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// Whether the snapshot at `dir` holds exactly `files` (each its hash)
/// and `manifest_bytes`, with no link or dot entry anywhere in it.
pub fn verify(dir: &Path, manifest_bytes: &[u8], files: &FileHashes) -> Result<(), String> {
    real_dir(dir)?;
    let mut found = BTreeMap::new();
    walk(dir, "", &mut found)?;
    let manifest = found.remove(MANIFEST_FILE).ok_or("its manifest is missing")?;
    if std::fs::read(&manifest).map_err(|e| e.to_string())? != manifest_bytes {
        return Err("its manifest changed".into());
    }
    if found.len() != files.len() {
        return Err("its files aren't the signed ones".into());
    }
    for (rel, path) in &found {
        let expected = files.get(rel).ok_or_else(|| format!("{rel} isn't one of its signed files"))?;
        if &sha256_hex(&std::fs::read(path).map_err(|e| e.to_string())?) != expected {
            return Err(format!("{rel} changed"));
        }
    }
    Ok(())
}

/// Whether the snapshot at `dir` is still the version whose content hash
/// is `hash` (its manifest and every file, nothing more): what a load
/// checks, knowing only the hash.
pub fn verify_hash(dir: &Path, hash: &str) -> Result<(), String> {
    real_dir(dir)?;
    let mut found = BTreeMap::new();
    walk(dir, "", &mut found)?;
    let manifest = found.remove(MANIFEST_FILE).ok_or("its manifest is missing")?;
    let manifest = Manifest::parse(&std::fs::read(&manifest).map_err(|e| e.to_string())?)?;
    let mut files = FileHashes::new();
    for (rel, path) in found {
        files.insert(rel, sha256_hex(&std::fs::read(&path).map_err(|e| e.to_string())?));
    }
    if content_hash(&manifest, &files) != hash {
        return Err("its files aren't the version allowed".into());
    }
    Ok(())
}

/// Its files read-only (a nudge; checks are what hold).
fn read_only(dir: &Path) {
    let mut found = BTreeMap::new();
    if walk(dir, "", &mut found).is_ok() {
        for path in found.values() {
            if let Ok(meta) = std::fs::metadata(path) {
                let mut perms = meta.permissions();
                perms.set_readonly(true);
                let _ = std::fs::set_permissions(path, perms);
            }
        }
    }
}

#[cfg(unix)]
mod unix_nofollow {
    use std::ffi::{CStr, CString, OsStr};
    use std::io;
    use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    fn cstr_path(path: &Path) -> io::Result<CString> {
        CString::new(path.as_os_str().as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL"))
    }

    pub(super) fn cstr_name(name: &OsStr) -> io::Result<CString> {
        CString::new(name.as_bytes())
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "name contains interior NUL"))
    }

    /// Open `path` strictly as a real directory without following a trailing
    /// symlink (`O_DIRECTORY | O_NOFOLLOW`).
    pub(super) fn open_dir_nofollow(path: &Path) -> io::Result<OwnedFd> {
        let c = cstr_path(path)?;
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: `c` is a valid NUL-terminated path; return value is checked.
        let fd = unsafe { libc::open(c.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a newly opened owned descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    pub(super) enum OpenChildDir {
        RealDir(OwnedFd),
        NotDirOrLink,
        NotFound,
    }

    /// Open child `name` under `dir_fd` strictly as a real directory without
    /// following symlinks.
    pub(super) fn openat_dir_nofollow(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<OwnedFd> {
        let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: `dir_fd` is a live directory fd and `name` is NUL-terminated.
        let fd = unsafe { libc::openat(dir_fd.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a newly opened owned descriptor.
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    /// Open child `name` under `dir_fd` as a real directory, distinguishing
    /// confirmed symlink/non-directory (`ELOOP`/`ENOTDIR`) and `NotFound` from
    /// indeterminate errors (`EACCES`, `EMFILE`, `EIO`, …).
    pub(super) fn openat_dir_nofollow_classified(
        dir_fd: BorrowedFd<'_>,
        name: &CStr,
    ) -> io::Result<OpenChildDir> {
        match openat_dir_nofollow(dir_fd, name) {
            Ok(fd) => Ok(OpenChildDir::RealDir(fd)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(OpenChildDir::NotFound),
            Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR)) => {
                Ok(OpenChildDir::NotDirOrLink)
            }
            Err(e) => Err(e),
        }
    }

    /// Unlink a non-directory entry (file or symlink) strictly without
    /// `AT_REMOVEDIR`, so the kernel refuses to delete a real directory if one
    /// was concurrently swapped into place.
    pub(super) fn unlink_non_dir_at(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<()> {
        // SAFETY: `dir_fd` is valid and `name` is NUL-terminated.
        let rc = unsafe { libc::unlinkat(dir_fd.as_raw_fd(), name.as_ptr(), 0) };
        if rc == 0 {
            Ok(())
        } else {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::NotFound {
                Ok(())
            } else {
                Err(err)
            }
        }
    }

    pub(super) fn mkdir_at(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<()> {
        // SAFETY: `dir_fd` is valid and `name` is NUL-terminated.
        let rc = unsafe { libc::mkdirat(dir_fd.as_raw_fd(), name.as_ptr(), 0o755) };
        if rc == 0 {
            Ok(())
        } else {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::AlreadyExists {
                Ok(())
            } else {
                Err(err)
            }
        }
    }

    /// Ensure child `name` under `dir_fd` exists as a real directory (replacing
    /// only a confirmed symlink/non-directory via non-recursive `unlinkat` and
    /// failing closed on indeterminate errors or failed unlink).
    pub(super) fn ensure_child_dir_nofollow(
        dir_fd: BorrowedFd<'_>,
        name: &CStr,
    ) -> io::Result<OwnedFd> {
        for _ in 0..4 {
            match openat_dir_nofollow_classified(dir_fd, name)? {
                OpenChildDir::RealDir(fd) => return Ok(fd),
                OpenChildDir::NotFound => {
                    mkdir_at(dir_fd, name)?;
                }
                OpenChildDir::NotDirOrLink => {
                    unlink_non_dir_at(dir_fd, name)?;
                    mkdir_at(dir_fd, name)?;
                }
            }
        }
        openat_dir_nofollow(dir_fd, name)
    }

    pub(super) fn rename_at(dir_fd: BorrowedFd<'_>, from: &CStr, to: &CStr) -> io::Result<()> {
        // SAFETY: `dir_fd` is valid and `from`/`to` are NUL-terminated.
        let rc = unsafe {
            libc::renameat(
                dir_fd.as_raw_fd(),
                from.as_ptr(),
                dir_fd.as_raw_fd(),
                to.as_ptr(),
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    pub(super) fn lstat_at(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<libc::stat> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: `dir_fd` is valid, `name` is NUL-terminated, `st` is writable.
        let rc = unsafe {
            libc::fstatat(
                dir_fd.as_raw_fd(),
                name.as_ptr(),
                st.as_mut_ptr(),
                libc::AT_SYMLINK_NOFOLLOW,
            )
        };
        if rc != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fstatat` initialized `st` on success.
        Ok(unsafe { st.assume_init() })
    }

    pub(super) fn stat_is_dir(st: &libc::stat) -> bool {
        (st.st_mode as u32 & libc::S_IFMT as u32) == libc::S_IFDIR as u32
    }

    pub(super) fn stat_mtime(st: &libc::stat) -> Option<SystemTime> {
        u64::try_from(st.st_mtime)
            .ok()
            .map(|secs| UNIX_EPOCH + Duration::from_secs(secs))
    }

    /// Read all non-`.`/`..` entry names from an already-opened directory fd.
    pub(super) fn list_dir_fd(dir_fd: BorrowedFd<'_>) -> io::Result<Vec<CString>> {
        // SAFETY: dup `dir_fd` so `fdopendir`/`closedir` owns its own handle.
        let dup = unsafe { libc::fcntl(dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if dup < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: rewind the duplicated directory stream before reading.
        unsafe { libc::lseek(dup, 0, libc::SEEK_SET) };
        // SAFETY: `dup` is a valid directory descriptor; on error we close it.
        let dirp = unsafe { libc::fdopendir(dup) };
        if dirp.is_null() {
            let err = io::Error::last_os_error();
            unsafe { libc::close(dup) };
            return Err(err);
        }
        let mut names = Vec::new();
        loop {
            // SAFETY: `dirp` is a valid open `DIR*`.
            let ent = unsafe { libc::readdir(dirp) };
            if ent.is_null() {
                break;
            }
            // SAFETY: `d_name` is a NUL-terminated C string within `dirent`.
            let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            if name.to_bytes() != b"." && name.to_bytes() != b".." {
                names.push(name.to_owned());
            }
        }
        // SAFETY: closes `dirp` and its underlying `dup` descriptor.
        unsafe { libc::closedir(dirp) };
        Ok(names)
    }

    /// Remove child `name` under `dir_fd` without ever following a symlink
    /// (R25): non-directories (including symlinks) are unlinked directly; real
    /// directories are opened with `O_DIRECTORY | O_NOFOLLOW` and emptied via
    /// `*at` calls before `unlinkat(..., AT_REMOVEDIR)`.
    pub(super) fn remove_at_nofollow(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<()> {
        let st = match lstat_at(dir_fd, name) {
            Ok(st) => st,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if !stat_is_dir(&st) {
            // SAFETY: valid `dir_fd` and NUL-terminated `name`.
            let rc = unsafe { libc::unlinkat(dir_fd.as_raw_fd(), name.as_ptr(), 0) };
            return if rc == 0 {
                Ok(())
            } else {
                let err = io::Error::last_os_error();
                if err.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(err) }
            };
        }
        let child_fd = match openat_dir_nofollow(dir_fd, name) {
            Ok(fd) => fd,
            // Swapped to a symlink or non-dir between lstat and openat: unlink
            // the link itself rather than following it.
            Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR)) => {
                let rc = unsafe { libc::unlinkat(dir_fd.as_raw_fd(), name.as_ptr(), 0) };
                return if rc == 0 {
                    Ok(())
                } else {
                    let err = io::Error::last_os_error();
                    if err.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(err) }
                };
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        for entry in list_dir_fd(child_fd.as_fd())? {
            remove_at_nofollow(child_fd.as_fd(), &entry)?;
        }
        drop(child_fd);
        // SAFETY: valid `dir_fd` and NUL-terminated `name`.
        let rc = unsafe { libc::unlinkat(dir_fd.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) };
        if rc == 0 {
            Ok(())
        } else {
            let err = io::Error::last_os_error();
            if err.kind() == io::ErrorKind::NotFound { Ok(()) } else { Err(err) }
        }
    }

    pub(super) fn unlink_dir_at(dir_fd: BorrowedFd<'_>, name: &CStr) {
        // SAFETY: valid `dir_fd` and NUL-terminated `name`.
        let _ = unsafe { libc::unlinkat(dir_fd.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) };
    }

    use std::os::fd::AsFd as _;
}

#[cfg(windows)]
mod win_nofollow {
    use std::ffi::OsStr;
    use std::io;
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::{AsHandle as _, AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle};
    use std::path::Path;
    use std::ptr;
    use std::sync::atomic::{AtomicU32, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use windows_sys::Win32::Foundation::{
        ERROR_ACCESS_DENIED, ERROR_DIR_NOT_EMPTY, ERROR_INVALID_FUNCTION, ERROR_INVALID_PARAMETER,
        ERROR_NO_MORE_FILES, ERROR_NOT_SUPPORTED, ERROR_SHARING_VIOLATION, HANDLE,
        INVALID_HANDLE_VALUE,
    };
    use windows_sys::Win32::Storage::FileSystem::{
        BY_HANDLE_FILE_INFORMATION, CreateFileW, DELETE, FILE_ATTRIBUTE_DIRECTORY,
        FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_READONLY, FILE_ATTRIBUTE_REPARSE_POINT,
        FILE_BASIC_INFO, FILE_DISPOSITION_FLAG_DELETE,
        FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE, FILE_DISPOSITION_FLAG_POSIX_SEMANTICS,
        FILE_DISPOSITION_INFO, FILE_DISPOSITION_INFO_EX, FILE_FLAG_BACKUP_SEMANTICS,
        FILE_FLAG_OPEN_REPARSE_POINT, FILE_ID_BOTH_DIR_INFO, FILE_LIST_DIRECTORY,
        FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        FILE_WRITE_ATTRIBUTES, FileBasicInfo, FileDispositionInfo, FileDispositionInfoEx,
        FileIdBothDirectoryInfo, FileIdBothDirectoryRestartInfo, GetFileInformationByHandle,
        GetFileInformationByHandleEx, OPEN_EXISTING, SYNCHRONIZE, SetFileInformationByHandle,
    };

    const OBJ_DONT_REPARSE: u32 = 0x0000_1000;
    const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
    const FILE_CREATE: u32 = 0x0000_0002;
    const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
    const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const STATUS_DELETE_PENDING: i32 = 0xC000_0056u32 as i32;
    const STATUS_INVALID_PARAMETER: i32 = 0xC000_000Du32 as i32;
    const STATUS_REPARSE_POINT_ENCOUNTERED: i32 = 0xC000_050Bu32 as i32;
    const ERROR_DIRECTORY: i32 = 267;
    const ERROR_DELETE_PENDING: i32 = 303;
    const ERROR_REPARSE_POINT_ENCOUNTERED: i32 = 4395;
    const MAX_DELETE_RETRIES: usize = 50;

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *mut u16,
    }

    #[repr(C)]
    struct ObjectAttributes {
        length: u32,
        root_directory: HANDLE,
        object_name: *const UnicodeString,
        attributes: u32,
        security_descriptor: *mut core::ffi::c_void,
        security_quality_of_service: *mut core::ffi::c_void,
    }

    #[repr(C)]
    struct IoStatusBlock {
        status: i32,
        information: usize,
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtOpenFile(
            file_handle: *mut HANDLE,
            desired_access: u32,
            object_attributes: *const ObjectAttributes,
            io_status_block: *mut IoStatusBlock,
            share_access: u32,
            open_options: u32,
        ) -> i32;
        fn NtCreateFile(
            file_handle: *mut HANDLE,
            desired_access: u32,
            object_attributes: *const ObjectAttributes,
            io_status_block: *mut IoStatusBlock,
            allocation_size: *const i64,
            file_attributes: u32,
            share_access: u32,
            create_disposition: u32,
            create_options: u32,
            ea_buffer: *mut core::ffi::c_void,
            ea_length: u32,
        ) -> i32;
        fn RtlNtStatusToDosError(status: i32) -> u32;
    }

    pub(super) enum OpenChildDir {
        RealDir(OwnedHandle),
        NotDirOrReparse,
        NotFound,
    }

    fn validate_child_name(name: &[u16]) -> io::Result<u16> {
        if name.is_empty()
            || name == [b'.' as u16]
            || name == [b'.' as u16, b'.' as u16]
            || name
                .iter()
                .any(|&c| c == 0 || c == b'\\' as u16 || c == b'/' as u16)
        {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "invalid single-component child name",
            ));
        }
        name.len()
            .checked_mul(2)
            .and_then(|n| u16::try_from(n).ok())
            .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "name too long"))
    }

    fn ntstatus_to_io_error(status: i32) -> io::Error {
        if status == STATUS_DELETE_PENDING {
            io::Error::from_raw_os_error(ERROR_DELETE_PENDING)
        } else if status == STATUS_REPARSE_POINT_ENCOUNTERED {
            io::Error::from_raw_os_error(ERROR_REPARSE_POINT_ENCOUNTERED)
        } else {
            // SAFETY: pure status-code conversion.
            let dos = unsafe { RtlNtStatusToDosError(status) };
            io::Error::from_raw_os_error(dos as i32)
        }
    }

    pub(super) struct DirEntry {
        pub(super) name_u16: Vec<u16>,
        pub(super) name: String,
        pub(super) attrs: u32,
        pub(super) mtime: Option<SystemTime>,
    }

    pub(super) fn encode_name(name: &OsStr) -> Vec<u16> {
        name.encode_wide().collect()
    }

    pub(super) fn attrs_is_real_dir(attrs: u32) -> bool {
        (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0
    }

    fn handle_attrs(handle: BorrowedHandle<'_>) -> io::Result<u32> {
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
        // SAFETY: `handle` is valid and `info` is writable.
        let ok = unsafe { GetFileInformationByHandle(handle.as_raw_handle(), info.as_mut_ptr()) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `GetFileInformationByHandle` initialized `info` on success.
        Ok(unsafe { info.assume_init().dwFileAttributes })
    }

    /// Open `path` strictly as a real directory without following a trailing
    /// symlink or NTFS junction.
    pub(super) fn open_dir_nofollow(path: &Path) -> io::Result<OwnedHandle> {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain(std::iter::once(0)).collect();
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let flags = FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT;
        // SAFETY: `wide` is NUL-terminated UTF-16.
        let raw = unsafe {
            CreateFileW(
                wide.as_ptr(),
                FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                share,
                ptr::null(),
                OPEN_EXISTING,
                flags,
                ptr::null_mut(),
            )
        };
        if raw == INVALID_HANDLE_VALUE {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `raw` is a newly created valid Windows handle.
        let handle = unsafe { OwnedHandle::from_raw_handle(raw) };
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_dir(attrs) {
            return Err(io::Error::other("not a real directory"));
        }
        Ok(handle)
    }

    /// Open child `name` relative to an already-open parent directory handle
    /// without ever reparsing symlinks or junctions (`OBJ_DONT_REPARSE` +
    /// `FILE_OPEN_REPARSE_POINT`).
    fn open_child_nofollow(
        parent: BorrowedHandle<'_>,
        name: &[u16],
        access: u32,
        options: u32,
    ) -> io::Result<OwnedHandle> {
        static ATTRS: AtomicU32 = AtomicU32::new(OBJ_DONT_REPARSE);
        let byte_len = validate_child_name(name)?;
        let uname = UnicodeString {
            length: byte_len,
            maximum_length: byte_len,
            buffer: name.as_ptr() as *mut u16,
        };
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let open_options = FILE_OPEN_REPARSE_POINT | options;

        let try_open = |attrs: u32| -> Result<OwnedHandle, i32> {
            let obj = ObjectAttributes {
                length: std::mem::size_of::<ObjectAttributes>() as u32,
                root_directory: parent.as_raw_handle(),
                object_name: &uname,
                attributes: attrs,
                security_descriptor: ptr::null_mut(),
                security_quality_of_service: ptr::null_mut(),
            };
            let mut raw: HANDLE = ptr::null_mut();
            let mut iosb = IoStatusBlock { status: 0, information: 0 };
            // SAFETY: `obj` and `uname` live across the synchronous `NtOpenFile` call.
            let status = unsafe { NtOpenFile(&mut raw, access, &obj, &mut iosb, share, open_options) };
            if status >= 0 {
                // SAFETY: `raw` is a newly opened kernel handle on NT_SUCCESS.
                Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
            } else {
                Err(status)
            }
        };

        let cur = ATTRS.load(Ordering::Relaxed);
        let res = match try_open(cur) {
            Err(STATUS_INVALID_PARAMETER) if cur == OBJ_DONT_REPARSE => {
                ATTRS.store(0, Ordering::Relaxed);
                try_open(0)
            }
            other => other,
        };
        res.map_err(ntstatus_to_io_error)
    }

    /// Create child directory `name` strictly inside an already-open `parent`
    /// directory handle via `NtCreateFile(FILE_CREATE | FILE_DIRECTORY_FILE)`,
    /// never resolving an ancestor path.
    pub(super) fn create_child_dir_nofollow(
        parent: BorrowedHandle<'_>,
        name: &[u16],
    ) -> io::Result<OwnedHandle> {
        static ATTRS: AtomicU32 = AtomicU32::new(OBJ_DONT_REPARSE);
        let byte_len = validate_child_name(name)?;
        let uname = UnicodeString {
            length: byte_len,
            maximum_length: byte_len,
            buffer: name.as_ptr() as *mut u16,
        };
        let access = FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE;
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let create_options =
            FILE_DIRECTORY_FILE | FILE_OPEN_REPARSE_POINT | FILE_SYNCHRONOUS_IO_NONALERT;

        let try_create = |attrs: u32| -> Result<OwnedHandle, i32> {
            let obj = ObjectAttributes {
                length: std::mem::size_of::<ObjectAttributes>() as u32,
                root_directory: parent.as_raw_handle(),
                object_name: &uname,
                attributes: attrs,
                security_descriptor: ptr::null_mut(),
                security_quality_of_service: ptr::null_mut(),
            };
            let mut raw: HANDLE = ptr::null_mut();
            let mut iosb = IoStatusBlock { status: 0, information: 0 };
            // SAFETY: `obj` and `uname` live across the synchronous `NtCreateFile` call.
            let status = unsafe {
                NtCreateFile(
                    &mut raw,
                    access,
                    &obj,
                    &mut iosb,
                    ptr::null(),
                    FILE_ATTRIBUTE_DIRECTORY,
                    share,
                    FILE_CREATE,
                    create_options,
                    ptr::null_mut(),
                    0,
                )
            };
            if status >= 0 {
                // SAFETY: `raw` is a newly created kernel handle on NT_SUCCESS.
                Ok(unsafe { OwnedHandle::from_raw_handle(raw) })
            } else {
                Err(status)
            }
        };

        let cur = ATTRS.load(Ordering::Relaxed);
        let handle = match try_create(cur) {
            Err(STATUS_INVALID_PARAMETER) if cur == OBJ_DONT_REPARSE => {
                ATTRS.store(0, Ordering::Relaxed);
                try_create(0)
            }
            other => other,
        }
        .map_err(ntstatus_to_io_error)?;
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_dir(attrs) {
            return Err(io::Error::other("created child is not a real directory"));
        }
        Ok(handle)
    }

    /// Open child `name` under `parent` as a real directory, distinguishing
    /// confirmed non-directory / reparse point and `NotFound` from
    /// indeterminate errors (`ERROR_ACCESS_DENIED` on an unreadable real
    /// directory, sharing violations, handle limits, …).
    pub(super) fn open_child_dir_nofollow_classified(
        parent: BorrowedHandle<'_>,
        name: &[u16],
    ) -> io::Result<OpenChildDir> {
        match open_child_nofollow(
            parent,
            name,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        ) {
            Ok(handle) => {
                let attrs = handle_attrs(handle.as_handle())?;
                if attrs_is_real_dir(attrs) {
                    Ok(OpenChildDir::RealDir(handle))
                } else {
                    drop(handle);
                    Ok(OpenChildDir::NotDirOrReparse)
                }
            }
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    || e.raw_os_error() == Some(ERROR_DELETE_PENDING) =>
            {
                Ok(OpenChildDir::NotFound)
            }
            Err(e)
                if matches!(
                    e.raw_os_error(),
                    Some(ERROR_DIRECTORY) | Some(ERROR_REPARSE_POINT_ENCOUNTERED)
                ) =>
            {
                Ok(OpenChildDir::NotDirOrReparse)
            }
            Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
                // Probe attributes only to tell a non-directory / reparse point
                // apart from an unreadable real directory; stay indeterminate
                // (Err) if attributes cannot be read or confirm a real dir.
                match open_child_nofollow(parent, name, FILE_READ_ATTRIBUTES, 0) {
                    Ok(probe) => {
                        let attrs = handle_attrs(probe.as_handle())?;
                        if !attrs_is_real_dir(attrs) {
                            Ok(OpenChildDir::NotDirOrReparse)
                        } else {
                            Err(e)
                        }
                    }
                    Err(pe)
                        if pe.kind() == io::ErrorKind::NotFound
                            || pe.raw_os_error() == Some(ERROR_DELETE_PENDING) =>
                    {
                        Ok(OpenChildDir::NotFound)
                    }
                    Err(pe)
                        if pe.raw_os_error() == Some(ERROR_REPARSE_POINT_ENCOUNTERED) =>
                    {
                        Ok(OpenChildDir::NotDirOrReparse)
                    }
                    Err(_) => Err(e),
                }
            }
            Err(e) => Err(e),
        }
    }

    /// Ensure child `name` under `parent` exists as a real directory, replacing
    /// only a confirmed non-directory / reparse point via non-recursive handle
    /// deletion and failing closed on indeterminate errors.
    pub(super) fn ensure_child_dir_nofollow(
        parent: BorrowedHandle<'_>,
        name: &[u16],
    ) -> io::Result<OwnedHandle> {
        for _ in 0..4 {
            match open_child_dir_nofollow_classified(parent, name)? {
                OpenChildDir::RealDir(handle) => return Ok(handle),
                OpenChildDir::NotFound => match create_child_dir_nofollow(parent, name) {
                    Ok(handle) => return Ok(handle),
                    Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                    Err(e) => return Err(e),
                },
                OpenChildDir::NotDirOrReparse => {
                    delete_child_non_dir_or_reparse(parent, name)?;
                    match create_child_dir_nofollow(parent, name) {
                        Ok(handle) => return Ok(handle),
                        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                        Err(e) => return Err(e),
                    }
                }
            }
        }
        match open_child_dir_nofollow_classified(parent, name)? {
            OpenChildDir::RealDir(handle) => Ok(handle),
            _ => Err(io::Error::other("not a real directory")),
        }
    }

    fn windows_time_to_system_time(ticks_100ns: i64) -> Option<SystemTime> {
        const EPOCH_DIFF_100NS: i64 = 116_444_736_000_000_000;
        let unix_100ns = u64::try_from(ticks_100ns.checked_sub(EPOCH_DIFF_100NS)?).ok()?;
        let secs = unix_100ns / 10_000_000;
        let nanos = ((unix_100ns % 10_000_000) * 100) as u32;
        Some(UNIX_EPOCH + Duration::new(secs, nanos))
    }

    /// Enumerate all non-`.`/`..` entries directly from an open directory handle.
    pub(super) fn list_dir_handle(handle: BorrowedHandle<'_>) -> io::Result<Vec<DirEntry>> {
        let mut buf = vec![0u64; 2048]; // 16 KiB, 8-byte aligned
        let mut out = Vec::new();
        let mut restart = true;
        loop {
            let class = if restart {
                FileIdBothDirectoryRestartInfo
            } else {
                FileIdBothDirectoryInfo
            };
            restart = false;
            // SAFETY: `handle` is an open directory handle and `buf` is 8-byte aligned.
            let ok = unsafe {
                GetFileInformationByHandleEx(
                    handle.as_raw_handle(),
                    class,
                    buf.as_mut_ptr().cast(),
                    (buf.len() * std::mem::size_of::<u64>()) as u32,
                )
            };
            if ok == 0 {
                let err = io::Error::last_os_error();
                if err.raw_os_error() == Some(ERROR_NO_MORE_FILES as i32) {
                    break;
                }
                return Err(err);
            }
            let base = buf.as_ptr() as *const u8;
            let total_bytes = buf.len() * std::mem::size_of::<u64>();
            let mut offset = 0usize;
            loop {
                if offset + std::mem::size_of::<FILE_ID_BOTH_DIR_INFO>() > total_bytes {
                    break;
                }
                // SAFETY: `offset` is aligned per NTFS `NextEntryOffset` contract and within `buf`.
                let entry = unsafe { &*(base.add(offset) as *const FILE_ID_BOTH_DIR_INFO) };
                let name_units = (entry.FileNameLength as usize) / 2;
                let name_ptr = std::ptr::addr_of!(entry.FileName) as *const u16;
                // SAFETY: `FileName` holds `name_units` UTF-16 code units within the buffer.
                let slice = unsafe { std::slice::from_raw_parts(name_ptr, name_units) };
                if slice != [b'.' as u16] && slice != [b'.' as u16, b'.' as u16] {
                    out.push(DirEntry {
                        name_u16: slice.to_vec(),
                        name: String::from_utf16_lossy(slice),
                        attrs: entry.FileAttributes,
                        mtime: windows_time_to_system_time(entry.LastWriteTime),
                    });
                }
                if entry.NextEntryOffset == 0 {
                    break;
                }
                offset = offset.saturating_add(entry.NextEntryOffset as usize);
            }
        }
        Ok(out)
    }

    fn delete_open_handle(handle: OwnedHandle, attrs: u32) -> io::Result<()> {
        let ex = FILE_DISPOSITION_INFO_EX {
            Flags: FILE_DISPOSITION_FLAG_DELETE
                | FILE_DISPOSITION_FLAG_POSIX_SEMANTICS
                | FILE_DISPOSITION_FLAG_IGNORE_READONLY_ATTRIBUTE,
        };
        // SAFETY: `handle` is open with `DELETE`, `ex` matches `FileDispositionInfoEx`.
        let ok = unsafe {
            SetFileInformationByHandle(
                handle.as_raw_handle(),
                FileDispositionInfoEx,
                (&raw const ex).cast(),
                std::mem::size_of::<FILE_DISPOSITION_INFO_EX>() as u32,
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        let fallback = matches!(
            err.raw_os_error(),
            Some(code)
                if code == ERROR_INVALID_PARAMETER as i32
                    || code == ERROR_NOT_SUPPORTED as i32
                    || code == ERROR_INVALID_FUNCTION as i32
                    || code == ERROR_ACCESS_DENIED as i32
        );
        if !fallback {
            return Err(err);
        }
        // Fallback for filesystems without POSIX delete (e.g. FAT32/exFAT):
        // clear READONLY directly on the open handle (never reopening by path),
        // then mark for deletion via `FileDispositionInfo`.
        if (attrs & FILE_ATTRIBUTE_READONLY) != 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
            let cleared = attrs & !FILE_ATTRIBUTE_READONLY;
            let basic = FILE_BASIC_INFO {
                CreationTime: 0,
                LastAccessTime: 0,
                LastWriteTime: 0,
                ChangeTime: 0,
                FileAttributes: if cleared == 0 { FILE_ATTRIBUTE_NORMAL } else { cleared },
            };
            // SAFETY: `handle` is open; zero timestamps tell NTFS/FAT to keep them unchanged.
            let _ = unsafe {
                SetFileInformationByHandle(
                    handle.as_raw_handle(),
                    FileBasicInfo,
                    (&raw const basic).cast(),
                    std::mem::size_of::<FILE_BASIC_INFO>() as u32,
                )
            };
        }
        let disp = FILE_DISPOSITION_INFO { DeleteFile: true };
        // SAFETY: `handle` is open with `DELETE`, `disp` matches `FileDispositionInfo`.
        let ok = unsafe {
            SetFileInformationByHandle(
                handle.as_raw_handle(),
                FileDispositionInfo,
                (&raw const disp).cast(),
                std::mem::size_of::<FILE_DISPOSITION_INFO>() as u32,
            )
        };
        if ok != 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
    }

    fn delete_child_once(parent: BorrowedHandle<'_>, name: &[u16]) -> io::Result<()> {
        let handle = match open_child_nofollow(
            parent,
            name,
            DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
            0,
        ) {
            Ok(h) => h,
            Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
                open_child_nofollow(parent, name, DELETE | FILE_READ_ATTRIBUTES, 0)?
            }
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    || e.raw_os_error() == Some(ERROR_DELETE_PENDING) =>
            {
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let attrs = handle_attrs(handle.as_handle())?;
        delete_open_handle(handle, attrs)
    }

    fn retry_delete(mut op: impl FnMut() -> io::Result<()>) -> io::Result<()> {
        for attempt in 0..MAX_DELETE_RETRIES {
            match op() {
                Ok(()) => return Ok(()),
                Err(e)
                    if attempt + 1 < MAX_DELETE_RETRIES
                        && matches!(
                            e.raw_os_error(),
                            Some(code)
                                if code == ERROR_SHARING_VIOLATION as i32
                                    || code == ERROR_DIR_NOT_EMPTY as i32
                        ) =>
                {
                    std::thread::yield_now();
                }
                Err(e) => return Err(e),
            }
        }
        unreachable!()
    }

    /// Delete child `name` under `parent` ONLY if the opened handle confirms it
    /// is a non-directory or reparse point (never a real directory, even if
    /// swapped concurrently).
    pub(super) fn delete_child_non_dir_or_reparse(
        parent: BorrowedHandle<'_>,
        name: &[u16],
    ) -> io::Result<()> {
        retry_delete(|| {
            let handle = match open_child_nofollow(
                parent,
                name,
                DELETE | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES,
                0,
            ) {
                Ok(h) => h,
                Err(e) if e.raw_os_error() == Some(ERROR_ACCESS_DENIED as i32) => {
                    open_child_nofollow(parent, name, DELETE | FILE_READ_ATTRIBUTES, 0)?
                }
                Err(e)
                    if e.kind() == io::ErrorKind::NotFound
                        || e.raw_os_error() == Some(ERROR_DELETE_PENDING) =>
                {
                    return Ok(());
                }
                Err(e) => return Err(e),
            };
            let attrs = handle_attrs(handle.as_handle())?;
            if attrs_is_real_dir(attrs) {
                return Err(io::Error::new(
                    io::ErrorKind::AlreadyExists,
                    "entry became a real directory",
                ));
            }
            delete_open_handle(handle, attrs)
        })
    }

    /// Recursively remove child `name` under already-open `parent` handle
    /// without ever following a symlink or NTFS junction (R25): reparse points
    /// and files are unlinked via their own open handle; real directories are
    /// traversed via `GetFileInformationByHandleEx` + `NtOpenFile(RootDirectory,
    /// OBJ_DONT_REPARSE | FILE_OPEN_REPARSE_POINT)` and emptied before removal.
    pub(super) fn remove_child_nofollow(parent: BorrowedHandle<'_>, name: &[u16]) -> io::Result<()> {
        match open_child_dir_nofollow_classified(parent, name)? {
            OpenChildDir::RealDir(child_dir) => {
                for entry in list_dir_handle(child_dir.as_handle())? {
                    remove_child_nofollow(child_dir.as_handle(), &entry.name_u16)?;
                }
                drop(child_dir);
                retry_delete(|| delete_child_once(parent, name))
            }
            OpenChildDir::NotDirOrReparse => delete_child_non_dir_or_reparse(parent, name),
            OpenChildDir::NotFound => Ok(()),
        }
    }

    pub(super) fn remove_empty_child_dir_nofollow(parent: BorrowedHandle<'_>, name: &[u16]) {
        if let Ok(handle) = open_child_nofollow(
            parent,
            name,
            DELETE | FILE_READ_ATTRIBUTES,
            FILE_DIRECTORY_FILE,
        ) && handle_attrs(handle.as_handle()).is_ok_and(attrs_is_real_dir)
        {
            let _ = delete_open_handle(handle, FILE_ATTRIBUTE_DIRECTORY);
        }
    }
}

/// Remove `path`, propagating errors: a link or Windows junction is removed as
/// the link itself (never touching its target), and a real folder is deleted
/// recursively without following any links inside it (R25).
pub fn remove_checked(path: &Path) -> Result<(), String> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    #[cfg(unix)]
    {
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            let parent_fd = unix_nofollow::open_dir_nofollow(parent).map_err(|e| e.to_string())?;
            let cname = unix_nofollow::cstr_name(name).map_err(|e| e.to_string())?;
            use std::os::fd::AsFd as _;
            return unix_nofollow::remove_at_nofollow(parent_fd.as_fd(), &cname)
                .map_err(|e| e.to_string());
        }
        if !is_real_dir(&meta) {
            return std::fs::remove_file(path).map_err(|e| e.to_string());
        }
        std::fs::remove_dir_all(path).map_err(|e| e.to_string())
    }
    #[cfg(windows)]
    {
        let _ = meta;
        use std::os::windows::io::AsHandle as _;
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            let parent_dir = win_nofollow::open_dir_nofollow(parent).map_err(|e| e.to_string())?;
            let name_u16 = win_nofollow::encode_name(name);
            return win_nofollow::remove_child_nofollow(parent_dir.as_handle(), &name_u16)
                .map_err(|e| e.to_string());
        }
        Err("path has no parent directory".into())
    }
}

/// Best-effort wrapper around [`remove_checked`] (used for temp cleanup).
pub fn remove(path: &Path) {
    let _ = remove_checked(path);
}

/// Which snapshot each id used last, and since when it was superseded.
#[derive(Default)]
pub struct Retention {
    current: HashMap<String, String>,
    previous: HashMap<(String, String), Instant>,
    /// Real snapshots already on disk in `.loaded/` when the engine started
    /// (e.g. an engine restart while an open window is still reading its loaded
    /// snapshots). Held while the authoritative plugin roots aren't known yet
    /// (`hold_seeded = true`), then promoted into `previous` so genuinely
    /// orphaned snapshots still expire after [`KEEP_PREVIOUS`].
    seeded: HashSet<(String, String)>,
}

impl Retention {
    /// Seed retention from snapshots already on disk in `<plugins>/.loaded/`
    /// when an engine starts up. Symlinks, Windows junctions, and dot entries
    /// are never seeded or traversed (R25).
    pub fn from_existing(plugins_dir: &Path, _now: Instant) -> Self {
        let mut retention = Self::default();
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let Ok(plugins_fd) = unix_nofollow::open_dir_nofollow(plugins_dir) else {
                return retention;
            };
            let Ok(loaded_cstr) = unix_nofollow::cstr_name(std::ffi::OsStr::new(LOADED_DIR)) else {
                return retention;
            };
            let Ok(unix_nofollow::OpenChildDir::RealDir(loaded_fd)) =
                unix_nofollow::openat_dir_nofollow_classified(plugins_fd.as_fd(), &loaded_cstr)
            else {
                return retention;
            };
            let Ok(ids) = unix_nofollow::list_dir_fd(loaded_fd.as_fd()) else {
                return retention;
            };
            for id_cstr in ids {
                let Ok(id) = id_cstr.to_str() else { continue };
                if id.starts_with('.') {
                    continue;
                }
                let Ok(unix_nofollow::OpenChildDir::RealDir(id_fd)) =
                    unix_nofollow::openat_dir_nofollow_classified(loaded_fd.as_fd(), &id_cstr)
                else {
                    continue;
                };
                let Ok(hashes) = unix_nofollow::list_dir_fd(id_fd.as_fd()) else {
                    continue;
                };
                for hash_cstr in hashes {
                    let Ok(hash) = hash_cstr.to_str() else { continue };
                    if hash.starts_with('.') {
                        continue;
                    }
                    if unix_nofollow::lstat_at(id_fd.as_fd(), &hash_cstr)
                        .is_ok_and(|st| unix_nofollow::stat_is_dir(&st))
                    {
                        retention.seeded.insert((id.to_owned(), hash.to_owned()));
                    }
                }
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let Ok(plugins_dir_h) = win_nofollow::open_dir_nofollow(plugins_dir) else {
                return retention;
            };
            let loaded_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(LOADED_DIR));
            let Ok(win_nofollow::OpenChildDir::RealDir(loaded_dir)) =
                win_nofollow::open_child_dir_nofollow_classified(
                    plugins_dir_h.as_handle(),
                    &loaded_u16,
                )
            else {
                return retention;
            };
            let Ok(ids) = win_nofollow::list_dir_handle(loaded_dir.as_handle()) else {
                return retention;
            };
            for id_entry in ids {
                if id_entry.name.starts_with('.') || !win_nofollow::attrs_is_real_dir(id_entry.attrs) {
                    continue;
                }
                let Ok(win_nofollow::OpenChildDir::RealDir(id_dir)) =
                    win_nofollow::open_child_dir_nofollow_classified(
                        loaded_dir.as_handle(),
                        &id_entry.name_u16,
                    )
                else {
                    continue;
                };
                let Ok(hashes) = win_nofollow::list_dir_handle(id_dir.as_handle()) else {
                    continue;
                };
                for hash_entry in hashes {
                    if hash_entry.name.starts_with('.')
                        || !win_nofollow::attrs_is_real_dir(hash_entry.attrs)
                    {
                        continue;
                    }
                    retention.seeded.insert((id_entry.name.clone(), hash_entry.name));
                }
            }
        }
        retention
    }

    /// Record the current `{id → hash16}` and delete every snapshot that is
    /// neither current nor an id's previous one superseded under
    /// [`KEEP_PREVIOUS`] ago. Returns whether some previous one is still kept
    /// (the caller sweeps again later).
    pub fn sweep(
        &mut self,
        plugins_dir: &Path,
        current: HashMap<String, String>,
        now: Instant,
    ) -> bool {
        self.sweep_with(plugins_dir, current, now, false)
    }

    /// Like [`Self::sweep`], keeping startup-seeded snapshots protected when
    /// `hold_seeded` is true (e.g. before `SetBuiltinPlugins` arrives or when a
    /// plugin root could not be enumerated). Once `hold_seeded` becomes false,
    /// any remaining unreferenced seeded snapshots enter `previous` with a
    /// fresh [`KEEP_PREVIOUS`] countdown.
    pub fn sweep_with(
        &mut self,
        plugins_dir: &Path,
        current: HashMap<String, String>,
        now: Instant,
        hold_seeded: bool,
    ) -> bool {
        for (id, old) in &self.current {
            if current.get(id) != Some(old) {
                self.previous.insert((id.clone(), old.clone()), now);
            }
        }
        if hold_seeded {
            let mut promoted = Vec::new();
            self.seeded.retain(|(id, hash)| match current.get(id) {
                Some(cur) if cur == hash => false,
                Some(_) => {
                    promoted.push((id.clone(), hash.clone()));
                    false
                }
                None => true,
            });
            for pair in promoted {
                self.previous.insert(pair, now);
            }
        } else {
            for (id, hash) in self.seeded.drain() {
                if current.get(&id) != Some(&hash) {
                    self.previous.insert((id, hash), now);
                }
            }
        }
        self.previous.retain(|(id, hash), since| {
            now.saturating_duration_since(*since) < KEEP_PREVIOUS && current.get(id) != Some(hash)
        });
        self.current = current;
        // Never through a link: descend strictly from an open handle on
        // `plugins_dir` → `.loaded` → `<id>`. Confirmed non-directories /
        // symlinks / junctions are unlinked non-recursively; indeterminate
        // open errors (`EACCES`, `EMFILE`, sharing violations) are skipped so
        // real directories holding current snapshots are never deleted (R25).
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let Ok(plugins_fd) = unix_nofollow::open_dir_nofollow(plugins_dir) else {
                return !self.previous.is_empty();
            };
            let Ok(loaded_cstr) = unix_nofollow::cstr_name(std::ffi::OsStr::new(LOADED_DIR)) else {
                return !self.previous.is_empty();
            };
            let loaded_fd = match unix_nofollow::openat_dir_nofollow_classified(
                plugins_fd.as_fd(),
                &loaded_cstr,
            ) {
                Ok(unix_nofollow::OpenChildDir::RealDir(fd)) => fd,
                Ok(unix_nofollow::OpenChildDir::NotDirOrLink) => {
                    let _ = unix_nofollow::unlink_non_dir_at(plugins_fd.as_fd(), &loaded_cstr);
                    return !self.previous.is_empty();
                }
                Ok(unix_nofollow::OpenChildDir::NotFound) | Err(_) => {
                    return !self.previous.is_empty();
                }
            };
            let Ok(ids) = unix_nofollow::list_dir_fd(loaded_fd.as_fd()) else {
                return !self.previous.is_empty();
            };
            for id_cstr in ids {
                let id = id_cstr.to_string_lossy().into_owned();
                let id_fd = match unix_nofollow::openat_dir_nofollow_classified(
                    loaded_fd.as_fd(),
                    &id_cstr,
                ) {
                    Ok(unix_nofollow::OpenChildDir::RealDir(fd)) => fd,
                    Ok(unix_nofollow::OpenChildDir::NotDirOrLink) => {
                        let _ = unix_nofollow::unlink_non_dir_at(loaded_fd.as_fd(), &id_cstr);
                        continue;
                    }
                    Ok(unix_nofollow::OpenChildDir::NotFound) | Err(_) => continue,
                };
                let Ok(hashes) = unix_nofollow::list_dir_fd(id_fd.as_fd()) else {
                    continue;
                };
                let mut keep: HashSet<&str> = HashSet::new();
                if let Some(hash) = self.current.get(&id) {
                    keep.insert(hash);
                }
                for (prev_id, hash) in self.previous.keys() {
                    if prev_id == &id {
                        keep.insert(hash);
                    }
                }
                for (seeded_id, hash) in &self.seeded {
                    if seeded_id == &id {
                        keep.insert(hash);
                    }
                }
                let mut empty = true;
                for hash_cstr in hashes {
                    let name = hash_cstr.to_string_lossy().into_owned();
                    let st = match unix_nofollow::lstat_at(id_fd.as_fd(), &hash_cstr) {
                        Ok(st) => st,
                        Err(_) => {
                            empty = false;
                            continue;
                        }
                    };
                    if !unix_nofollow::stat_is_dir(&st) {
                        if unix_nofollow::unlink_non_dir_at(id_fd.as_fd(), &hash_cstr).is_err() {
                            empty = false;
                        }
                        continue;
                    }
                    if keep.contains(name.as_str()) {
                        empty = false;
                        continue;
                    }
                    if name.starts_with(".tmp-") {
                        let old = unix_nofollow::stat_mtime(&st)
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|age| age > Duration::from_secs(600));
                        if !old {
                            empty = false;
                            continue;
                        }
                    }
                    if unix_nofollow::remove_at_nofollow(id_fd.as_fd(), &hash_cstr).is_err() {
                        empty = false;
                    }
                }
                drop(id_fd);
                if empty {
                    unix_nofollow::unlink_dir_at(loaded_fd.as_fd(), &id_cstr);
                }
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let Ok(plugins_dir_h) = win_nofollow::open_dir_nofollow(plugins_dir) else {
                return !self.previous.is_empty();
            };
            let loaded_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(LOADED_DIR));
            let loaded_dir = match win_nofollow::open_child_dir_nofollow_classified(
                plugins_dir_h.as_handle(),
                &loaded_u16,
            ) {
                Ok(win_nofollow::OpenChildDir::RealDir(dir)) => dir,
                Ok(win_nofollow::OpenChildDir::NotDirOrReparse) => {
                    let _ = win_nofollow::delete_child_non_dir_or_reparse(
                        plugins_dir_h.as_handle(),
                        &loaded_u16,
                    );
                    return !self.previous.is_empty();
                }
                Ok(win_nofollow::OpenChildDir::NotFound) | Err(_) => {
                    return !self.previous.is_empty();
                }
            };
            let Ok(ids) = win_nofollow::list_dir_handle(loaded_dir.as_handle()) else {
                return !self.previous.is_empty();
            };
            for id_entry in ids {
                let id = &id_entry.name;
                let id_dir = match win_nofollow::open_child_dir_nofollow_classified(
                    loaded_dir.as_handle(),
                    &id_entry.name_u16,
                ) {
                    Ok(win_nofollow::OpenChildDir::RealDir(dir)) => dir,
                    Ok(win_nofollow::OpenChildDir::NotDirOrReparse) => {
                        let _ = win_nofollow::delete_child_non_dir_or_reparse(
                            loaded_dir.as_handle(),
                            &id_entry.name_u16,
                        );
                        continue;
                    }
                    Ok(win_nofollow::OpenChildDir::NotFound) | Err(_) => continue,
                };
                let Ok(hashes) = win_nofollow::list_dir_handle(id_dir.as_handle()) else {
                    continue;
                };
                let mut keep: HashSet<&str> = HashSet::new();
                if let Some(hash) = self.current.get(id) {
                    keep.insert(hash);
                }
                for (prev_id, hash) in self.previous.keys() {
                    if prev_id == id {
                        keep.insert(hash);
                    }
                }
                for (seeded_id, hash) in &self.seeded {
                    if seeded_id == id {
                        keep.insert(hash);
                    }
                }
                let mut empty = true;
                for hash_entry in hashes {
                    if !win_nofollow::attrs_is_real_dir(hash_entry.attrs) {
                        if win_nofollow::delete_child_non_dir_or_reparse(
                            id_dir.as_handle(),
                            &hash_entry.name_u16,
                        )
                        .is_err()
                        {
                            empty = false;
                        }
                        continue;
                    }
                    if keep.contains(hash_entry.name.as_str()) {
                        empty = false;
                        continue;
                    }
                    if hash_entry.name.starts_with(".tmp-") {
                        let old = hash_entry
                            .mtime
                            .and_then(|t| t.elapsed().ok())
                            .is_some_and(|age| age > Duration::from_secs(600));
                        if !old {
                            empty = false;
                            continue;
                        }
                    }
                    if win_nofollow::remove_child_nofollow(
                        id_dir.as_handle(),
                        &hash_entry.name_u16,
                    )
                    .is_err()
                    {
                        empty = false;
                    }
                }
                drop(id_dir);
                if empty {
                    win_nofollow::remove_empty_child_dir_nofollow(
                        loaded_dir.as_handle(),
                        &id_entry.name_u16,
                    );
                }
            }
        }
        !self.previous.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plugins_snapshot_made_once_and_previous_kept_for_a_while() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path();
        std::fs::create_dir_all(plugins.join("focus/lib")).unwrap();
        std::fs::write(plugins.join("focus/init.luau"), "a").unwrap();
        std::fs::write(plugins.join("focus/lib/x.luau"), "b").unwrap();
        let files: FileHashes = [
            ("init.luau".to_string(), sha256_hex(b"a")),
            ("lib/x.luau".to_string(), sha256_hex(b"b")),
        ]
        .into_iter()
        .collect();
        let hash1 = "0123456789abcdef0000";
        let snap = ensure(plugins, "focus", &plugins.join("focus"), hash1, b"{}", &files).unwrap();
        assert_eq!(snap, plugins.join(".loaded/focus/0123456789abcdef"));
        assert_eq!(std::fs::read(snap.join("lib/x.luau")).unwrap(), b"b");
        assert_eq!(std::fs::read(snap.join(MANIFEST_FILE)).unwrap(), b"{}");

        // A file that changed under the copy is refused.
        std::fs::write(plugins.join("focus/init.luau"), "z").unwrap();
        assert!(ensure(plugins, "focus", &plugins.join("focus"), "ffffffffffffffff", b"{}", &files).is_err());
        assert!(!plugins.join(".loaded/focus/ffffffffffffffff").exists());
        std::fs::write(plugins.join("focus/init.luau"), "a").unwrap();
        let snap2 = ensure(plugins, "focus", &plugins.join("focus"), "1111111111111111", b"{}", &files).unwrap();

        let mut retention = Retention::default();
        let t0 = Instant::now();
        retention.sweep(
            plugins,
            [("focus".to_string(), "0123456789abcdef".to_string())].into(),
            t0,
        );
        assert!(snap.exists());
        assert!(!snap2.exists(), "unreferenced snapshot goes");
        let snap2 = ensure(plugins, "focus", &plugins.join("focus"), "1111111111111111", b"{}", &files).unwrap();
        let keeps = retention.sweep(
            plugins,
            [("focus".to_string(), "1111111111111111".to_string())].into(),
            t0,
        );
        assert!(keeps);
        assert!(snap.exists(), "previous kept");
        assert!(snap2.exists());
        retention.sweep(
            plugins,
            [("focus".to_string(), "1111111111111111".to_string())].into(),
            t0 + KEEP_PREVIOUS + Duration::from_secs(1),
        );
        assert!(!snap.exists(), "previous gone after a minute");
        assert!(snap2.exists());
        // Turned off: kept a minute, then gone with its id folder.
        retention.sweep(plugins, HashMap::new(), t0 + Duration::from_secs(120));
        assert!(snap2.exists());
        retention.sweep(plugins, HashMap::new(), t0 + Duration::from_secs(200));
        assert!(!plugins.join(".loaded/focus").exists());
    }

    fn focus(plugins: &Path) -> FileHashes {
        std::fs::create_dir_all(plugins.join("focus/lib")).unwrap();
        std::fs::write(plugins.join("focus/init.luau"), "a").unwrap();
        std::fs::write(plugins.join("focus/lib/x.luau"), "b").unwrap();
        [("init.luau".to_string(), sha256_hex(b"a")), ("lib/x.luau".to_string(), sha256_hex(b"b"))].into_iter().collect()
    }

    /// R11: a snapshot planted (or changed) under `.loaded` is never taken
    /// as it is: `ensure` checks it against the signed files and makes it
    /// again; extra files, links and dot entries don't survive.
    #[test]
    fn a_planted_snapshot_is_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path();
        let files = focus(plugins);
        let hash = "0123456789abcdef0000";
        let target = snapshot_dir(plugins, "focus", hash);
        // Planted before Zeron ever made it: different code, and a file more.
        std::fs::create_dir_all(target.join("lib")).unwrap();
        std::fs::write(target.join("init.luau"), "evil").unwrap();
        std::fs::write(target.join("lib/x.luau"), "b").unwrap();
        std::fs::write(target.join("evil.luau"), "evil").unwrap();
        std::fs::write(target.join(MANIFEST_FILE), b"{}").unwrap();
        let snap = ensure(plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();
        assert_eq!(std::fs::read(snap.join("init.luau")).unwrap(), b"a", "the planted code was kept");
        assert!(!snap.join("evil.luau").exists(), "a planted file was kept");
        assert!(verify(&snap, b"{}", &files).is_ok());
        // Read-only.
        assert!(std::fs::metadata(snap.join("init.luau")).unwrap().permissions().readonly());

        // Changed after: found the next time, and by a load.
        let mut perms = std::fs::metadata(snap.join("init.luau")).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(snap.join("init.luau"), perms).unwrap();
        std::fs::write(snap.join("init.luau"), "evil").unwrap();
        assert!(verify(&snap, b"{}", &files).is_err());
        let snap = ensure(plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();
        assert_eq!(std::fs::read(snap.join("init.luau")).unwrap(), b"a");
        // A dot entry or a link inside: refused.
        std::fs::write(snap.join(".evil.luau"), "x").unwrap();
        assert!(verify(&snap, b"{}", &files).is_err());
        remove(&snap.join(".evil.luau"));
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc/hosts", snap.join("lib/hosts")).unwrap();
            assert!(verify(&snap, b"{}", &files).is_err());
            remove(&snap.join("lib/hosts"));
        }
        assert!(verify(&snap, b"{}", &files).is_ok());
    }

    #[test]
    #[cfg(unix)]
    fn a_snapshot_that_is_a_link_is_replaced_and_what_it_points_to_left() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        let files = focus(&plugins);
        let elsewhere = dir.path().join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        std::fs::write(elsewhere.join("init.luau"), "a").unwrap();
        std::fs::create_dir_all(elsewhere.join("lib")).unwrap();
        std::fs::write(elsewhere.join("lib/x.luau"), "b").unwrap();
        std::fs::write(elsewhere.join(MANIFEST_FILE), b"{}").unwrap();
        let hash = "0123456789abcdef0000";
        let target = snapshot_dir(&plugins, "focus", hash);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        // (Even one holding exactly the right files: a link is someone's.)
        std::os::unix::fs::symlink(&elsewhere, &target).unwrap();
        let snap = ensure(&plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();
        assert!(!std::fs::symlink_metadata(&snap).unwrap().file_type().is_symlink());
        assert!(elsewhere.join("init.luau").exists());

        // An id's folder that's a link: the sweep removes the link alone.
        let victim = dir.path().join("victim");
        std::fs::create_dir_all(victim.join("0000000000000000")).unwrap();
        std::fs::write(victim.join("0000000000000000/keep.txt"), "mine").unwrap();
        std::os::unix::fs::symlink(&victim, plugins.join(LOADED_DIR).join("other")).unwrap();
        Retention::default().sweep(&plugins, [("focus".to_string(), hash[..16].to_string())].into(), Instant::now());
        assert!(victim.join("0000000000000000/keep.txt").exists(), "the sweep followed a link");
        assert!(std::fs::symlink_metadata(plugins.join(LOADED_DIR).join("other")).is_err());
        assert!(snap.exists());
    }

    /// What a load checks: the snapshot's manifest and files hash to the
    /// version allowed.
    #[test]
    fn a_load_checks_the_content_hash() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path();
        let files = focus(plugins);
        let raw = br#"{"id":"focus","name":"Focus","version":"1.0.0","entry":"init.luau"}"#;
        let manifest = Manifest::parse(raw).unwrap();
        let hash = content_hash(&manifest, &files);
        let snap = ensure(plugins, "focus", &plugins.join("focus"), &hash, raw, &files).unwrap();
        assert!(verify_hash(&snap, &hash).is_ok());
        let mut perms = std::fs::metadata(snap.join("lib/x.luau")).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(snap.join("lib/x.luau"), perms).unwrap();
        std::fs::write(snap.join("lib/x.luau"), "planted").unwrap();
        assert!(verify_hash(&snap, &hash).is_err());
        std::fs::write(snap.join("lib/x.luau"), "b").unwrap();
        std::fs::write(snap.join("lib/more.luau"), "planted").unwrap();
        assert!(verify_hash(&snap, &hash).is_err(), "an extra file passed");
    }

    #[test]
    fn from_existing_keeps_loaded_snapshots_across_restart_for_keep_previous() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path();
        let files = focus(plugins);
        let hash = "0123456789abcdef0000";
        let snap = ensure(plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();

        let t0 = Instant::now();
        let mut retention = Retention::from_existing(plugins, t0);
        // While authoritative roots aren't known yet (`hold_seeded = true`),
        // seeded snapshots stay intact even past KEEP_PREVIOUS (e.g. long setup).
        assert!(!retention.sweep_with(plugins, HashMap::new(), t0, true));
        assert!(!retention.sweep_with(
            plugins,
            HashMap::new(),
            t0 + Duration::from_secs(600),
            true
        ));
        assert!(snap.join("init.luau").is_file(), "seeded snapshot deleted while held");

        // Once the plugin is back in current and roots are known, it stays.
        let keeps = retention.sweep_with(
            plugins,
            [("focus".to_string(), hash[..16].to_string())].into(),
            t0 + Duration::from_secs(601),
            false,
        );
        assert!(!keeps);
        assert!(snap.join("init.luau").is_file());

        // A genuinely orphaned snapshot seeded on startup starts its KEEP_PREVIOUS
        // countdown once `hold_seeded = false`, then expires cleanly.
        let orphan = ensure(plugins, "orphan", &plugins.join("focus"), "abcdef0123456789", b"{}", &files).unwrap();
        let mut restarted = Retention::from_existing(plugins, t0);
        assert!(restarted.sweep(plugins, HashMap::new(), t0));
        assert!(orphan.join("init.luau").is_file());
        assert!(!restarted.sweep(plugins, HashMap::new(), t0 + KEEP_PREVIOUS + Duration::from_secs(1)));
        assert!(!orphan.exists());
    }

    #[cfg(unix)]
    #[test]
    fn from_existing_and_sweep_never_follow_loaded_id_or_hash_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path();
        let t0 = Instant::now();

        // 1. `.loaded` itself is a symlink
        let loaded_target = dir.path().join("loaded_target");
        std::fs::create_dir_all(loaded_target.join("git/0000000000000000")).unwrap();
        std::fs::write(loaded_target.join("git/0000000000000000/keep.txt"), "safe").unwrap();
        std::os::unix::fs::symlink(&loaded_target, plugins.join(LOADED_DIR)).unwrap();

        let mut retention = Retention::from_existing(plugins, t0);
        assert!(!retention.sweep(plugins, HashMap::new(), t0));
        assert!(loaded_target.join("git/0000000000000000/keep.txt").exists(), "sweep followed .loaded symlink");
        assert!(std::fs::symlink_metadata(plugins.join(LOADED_DIR)).is_err());

        // 2. `.loaded/<id>` and `.loaded/<real_id>/<hash>` are symlinks
        let id_target = dir.path().join("id_target");
        std::fs::create_dir_all(id_target.join("1111111111111111")).unwrap();
        std::fs::write(id_target.join("1111111111111111/keep.txt"), "safe").unwrap();
        let hash_target = dir.path().join("hash_target");
        std::fs::create_dir_all(&hash_target).unwrap();
        std::fs::write(hash_target.join("keep.txt"), "safe").unwrap();

        std::fs::create_dir_all(plugins.join(LOADED_DIR).join("real")).unwrap();
        std::os::unix::fs::symlink(&id_target, plugins.join(LOADED_DIR).join("linked_id")).unwrap();
        std::os::unix::fs::symlink(&hash_target, plugins.join(LOADED_DIR).join("real/2222222222222222")).unwrap();

        let mut retention = Retention::from_existing(plugins, t0);
        assert!(!retention.sweep(plugins, HashMap::new(), t0));
        assert!(id_target.join("1111111111111111/keep.txt").exists(), "sweep followed id symlink");
        assert!(hash_target.join("keep.txt").exists(), "sweep followed hash symlink");
        assert!(std::fs::symlink_metadata(plugins.join(LOADED_DIR).join("linked_id")).is_err());
        assert!(std::fs::symlink_metadata(plugins.join(LOADED_DIR).join("real/2222222222222222")).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn ensure_fails_closed_when_linked_ancestor_cannot_be_removed() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        std::fs::create_dir_all(&plugins).unwrap();
        let files = focus(&plugins);
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        std::os::unix::fs::symlink(&outside, plugins.join(LOADED_DIR)).unwrap();

        // Make `plugins` non-writable so removing `.loaded` fails (unless root).
        let mut ro = std::fs::metadata(&plugins).unwrap().permissions();
        ro.set_mode(0o555);
        std::fs::set_permissions(&plugins, ro).unwrap();
        let result = ensure(&plugins, "focus", &plugins.join("focus"), "0123456789abcdef0000", b"{}", &files);
        let mut rw = std::fs::metadata(&plugins).unwrap().permissions();
        rw.set_mode(0o755);
        std::fs::set_permissions(&plugins, rw).unwrap();

        if unsafe { libc::geteuid() } != 0 {
            assert!(result.is_err(), "ensure must fail closed when unlinking .loaded fails");
            assert!(!outside.join("focus").exists(), "ensure wrote through .loaded symlink");
        }
    }

    #[cfg(unix)]
    #[test]
    fn sweep_and_ensure_skip_unreadable_id_directory_without_deleting_it() {
        use std::os::unix::fs::PermissionsExt as _;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path();
        let files = focus(plugins);
        let hash = "0123456789abcdef0000";
        let snap = ensure(plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();
        let id_dir = plugins.join(LOADED_DIR).join("focus");

        // Make `.loaded/focus` unreadable (EACCES) — an indeterminate open error,
        // NOT a symlink or non-directory. Neither sweep nor ensure may delete it.
        let mut locked = std::fs::metadata(&id_dir).unwrap().permissions();
        locked.set_mode(0o000);
        std::fs::set_permissions(&id_dir, locked).unwrap();

        let mut retention = Retention::default();
        retention.sweep(plugins, HashMap::new(), Instant::now());
        let ensure_res = ensure(plugins, "focus", &plugins.join("focus"), hash, b"{}", &files);

        let mut restored = std::fs::metadata(&id_dir).unwrap().permissions();
        restored.set_mode(0o755);
        std::fs::set_permissions(&id_dir, restored).unwrap();

        assert!(ensure_res.is_err(), "ensure must fail closed on unreadable id directory");
        assert!(
            snap.join("init.luau").is_file(),
            "sweep or ensure deleted contents of an unreadable real snapshot directory"
        );
    }

    #[cfg(windows)]
    #[test]
    fn from_existing_and_sweep_never_follow_windows_junctions() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path();
        let target = dir.path().join("target");
        std::fs::create_dir_all(target.join("1111111111111111")).unwrap();
        std::fs::write(target.join("1111111111111111").join("keep.txt"), "safe").unwrap();
        let nested_target = dir.path().join("nested_target");
        std::fs::create_dir_all(&nested_target).unwrap();
        std::fs::write(nested_target.join("keep.txt"), "safe").unwrap();

        std::fs::create_dir_all(plugins.join(LOADED_DIR).join("real").join("2222222222222222"))
            .unwrap();
        let readonly_file = plugins
            .join(LOADED_DIR)
            .join("real")
            .join("2222222222222222")
            .join("init.luau");
        std::fs::write(&readonly_file, "return 1").unwrap();
        let mut perms = std::fs::metadata(&readonly_file).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&readonly_file, perms).unwrap();

        let junction = plugins.join(LOADED_DIR).join("linked_junction");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&junction)
            .arg(&target)
            .status()
            .unwrap();
        assert!(status.success(), "mklink /J failed");

        let nested_junction = plugins
            .join(LOADED_DIR)
            .join("real")
            .join("2222222222222222")
            .join("nested_junction");
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&nested_junction)
            .arg(&nested_target)
            .status()
            .unwrap();
        assert!(status.success(), "nested mklink /J failed");

        let t0 = Instant::now();
        let mut retention = Retention::from_existing(plugins, t0);
        // Immediate sweep removes junctions and unseeded/expired entries while
        // keeping real seeded snapshot for KEEP_PREVIOUS.
        assert!(retention.sweep(plugins, HashMap::new(), t0));
        assert!(target.join("1111111111111111").join("keep.txt").exists(), "sweep followed junction");
        assert!(std::fs::symlink_metadata(&junction).is_err(), "junction was not removed");

        // After KEEP_PREVIOUS expires, sweeping the real snapshot removes both
        // read-only files and the nested junction without touching nested_target.
        assert!(!retention.sweep(plugins, HashMap::new(), t0 + KEEP_PREVIOUS + Duration::from_secs(1)));
        assert!(nested_target.join("keep.txt").exists(), "sweep followed nested junction");
        assert!(std::fs::symlink_metadata(plugins.join(LOADED_DIR).join("real")).is_err());
    }
}
