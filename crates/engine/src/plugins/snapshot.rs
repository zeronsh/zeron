//! Immutable verified copies the app loads from (contract "Snapshot"):
//! `<plugins>/.loaded/<id>/<hash16>/`.
//!
//! A snapshot is trusted only as far as it's checked (R11): every `ensure`
//! checks one already there against the files it should hold (exactly
//! those, each its signed hash, no link anywhere, no dot entry), and a
//! service checks its snapshot again before each load ([`verify_hash`]).
//! One that fails is removed and made again. Its files are read-only. Every
//! creation, write, verification, rename, and retention sweep inside `.loaded`
//! operates strictly relative to held directory handles (`plugins_dir` →
//! `.loaded` → `<id>` → temp/target) without ever following a link or junction
//! out of `.loaded` (R25).

use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use sha2::Digest as _;

use super::files::{MAX_BYTES as MAX_SNAPSHOT_BYTES, MAX_FILES as MAX_SNAPSHOT_FILES};
use super::manifest::{MANIFEST_FILE, Manifest};
use super::signing::{FileHashes, content_hash, hex, sha256_hex};

pub const LOADED_DIR: &str = ".loaded";
pub const KEEP_PREVIOUS: Duration = Duration::from_secs(60);
const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
const MAX_SNAPSHOT_DEPTH: usize = 32;
const MAX_SNAPSHOT_ENTRIES: usize = MAX_SNAPSHOT_FILES * 2 + 16;
const MAX_REMOVE_DEPTH: usize = MAX_SNAPSHOT_DEPTH + 4;
const MAX_REMOVE_ENTRIES: usize = MAX_SNAPSHOT_ENTRIES * 2;
const REMOVE_BATCH_SIZE: usize = 64;

/// Platform-specific filesystem identity of an already-open real directory
/// handle, used to confirm that a published snapshot or registered built-in
/// root is still the exact same directory object (not swapped out by pathname).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct DirIdentity {
    #[cfg(unix)]
    dev: u64,
    #[cfg(unix)]
    ino: u64,
    #[cfg(windows)]
    volume_serial: u32,
    #[cfg(windows)]
    index_high: u32,
    #[cfg(windows)]
    index_low: u32,
}

impl DirIdentity {
    /// Encode this OS directory identity as a stable `(u64, u64)` pair for
    /// durable transaction journals (`(dev, ino)` on Unix,
    /// `(volume_serial, (index_high << 32) | index_low)` on Windows).
    pub fn to_pair(self) -> (u64, u64) {
        #[cfg(unix)]
        {
            (self.dev, self.ino)
        }
        #[cfg(windows)]
        {
            (
                u64::from(self.volume_serial),
                (u64::from(self.index_high) << 32) | u64::from(self.index_low),
            )
        }
    }
}

#[cfg(windows)]
fn sha256_bytes_array(bytes: &[u8]) -> [u8; 32] {
    use sha2::Digest as _;
    let digest = sha2::Sha256::digest(bytes);
    let mut out = [0u8; 32];
    out.copy_from_slice(&digest);
    out
}

/// Provenance state carried alongside `DirIdentity` on Windows, where
/// long-lived directory handles are not held (to avoid blocking directory
/// renames/deletes) and file IDs can be reused across directory deletion and
/// recreation (including on FAT/exFAT/NTFS).
#[cfg(windows)]
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum WinRootProvenance {
    /// Root's `.state.json` carries a cryptographically random `root_id`.
    Token(String),
    /// Root had a legacy `.state.json` without `root_id` yet: bound to its
    /// exact `.state.json` SHA-256 content hash while read-only (never trusted
    /// to restore deferred state across an offline interval), and upgraded to
    /// a fresh `Token` on first writable load or write.
    LegacyUnstamped([u8; 32]),
    /// Root existed with no `.state.json` yet (zero saved authority).
    NoStateFile,
}

/// Pinned OS directory identity that retains an open directory file descriptor
/// on Unix (`Arc<OwnedFd>`) so the kernel cannot recycle `(dev, ino)` after
/// the directory is deleted while this identity is still held as current or
/// deferred root state, and carries cryptographic `.state.json` `root_id`
/// provenance on Windows so file-ID reuse cannot carry authority across roots.
#[derive(Debug, Clone)]
pub struct RootPin {
    identity: DirIdentity,
    #[cfg(unix)]
    _hold: std::sync::Arc<std::os::fd::OwnedFd>,
    #[cfg(windows)]
    provenance: WinRootProvenance,
}

impl RootPin {
    pub fn identity(&self) -> DirIdentity {
        self.identity
    }

    pub fn with_state_provenance(self, had_state_file: bool, root_id: Option<&str>) -> Self {
        #[cfg(unix)]
        {
            let _ = (had_state_file, root_id);
            self
        }
        #[cfg(windows)]
        {
            let provenance = match root_id.filter(|s| !s.is_empty()) {
                Some(token) => WinRootProvenance::Token(token.to_owned()),
                None if had_state_file => match self.provenance {
                    WinRootProvenance::LegacyUnstamped(hash) => {
                        WinRootProvenance::LegacyUnstamped(hash)
                    }
                    _ => WinRootProvenance::LegacyUnstamped([0u8; 32]),
                },
                None => WinRootProvenance::NoStateFile,
            };
            Self {
                identity: self.identity,
                provenance,
            }
        }
    }

    pub fn is_legacy_unstamped(&self) -> bool {
        #[cfg(unix)]
        {
            false
        }
        #[cfg(windows)]
        {
            matches!(self.provenance, WinRootProvenance::LegacyUnstamped(_))
        }
    }

    /// Whether this pin can establish directory continuity across an offline
    /// interval (always true on Unix via the held `OwnedFd`; on Windows, only
    /// when a persisted cryptographic `root_id` token exists in `.state.json`).
    pub fn can_preserve_deferred(&self) -> bool {
        #[cfg(unix)]
        {
            true
        }
        #[cfg(windows)]
        {
            matches!(self.provenance, WinRootProvenance::Token(_))
        }
    }

    /// Whether a freshly loaded root matches this deferred pin closely enough
    /// to restore deferred authority into it.
    pub fn matches_loaded_for_deferred(&self, loaded: &RootPin) -> bool {
        if self.identity != loaded.identity {
            return false;
        }
        #[cfg(unix)]
        {
            true
        }
        #[cfg(windows)]
        {
            matches!(
                (&self.provenance, &loaded.provenance),
                (WinRootProvenance::Token(a), WinRootProvenance::Token(b)) if a == b
            )
        }
    }

    /// Whether two pins identify the same root instance.
    pub fn same_root(&self, other: &RootPin) -> bool {
        #[cfg(unix)]
        {
            self.identity == other.identity
        }
        #[cfg(windows)]
        {
            self.identity == other.identity && self.provenance == other.provenance
        }
    }
}

/// Open `path` strictly as a real directory (never following a trailing symlink
/// or Windows junction) and return its OS directory identity.
pub fn dir_identity_nofollow(path: &Path) -> std::io::Result<DirIdentity> {
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let fd = unix_nofollow::open_dir_nofollow(path)?;
        unix_nofollow::fd_identity(fd.as_fd())
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let h = win_nofollow::open_dir_nofollow(path)?;
        win_nofollow::handle_identity(h.as_handle())
    }
}

/// A verified plugin snapshot anchored to its open directory handle and the
/// exact relative file hashes that hashed to the approved content hash.
///
/// Reading any `.luau` file through [`Self::read_luau`] opens strictly relative
/// to the held directory handle without following symlinks/junctions AND
/// re-verifies the bytes' SHA-256 against the verified hash table before
/// returning them to the VM, eliminating verification-to-load TOCTOU.
pub struct VerifiedSnapshot {
    #[cfg(unix)]
    dir: std::os::fd::OwnedFd,
    #[cfg(windows)]
    dir: std::os::windows::io::OwnedHandle,
    files: FileHashes,
}

impl VerifiedSnapshot {
    /// Read a verified UTF-8 `.luau` source file relative to this snapshot's
    /// held directory handle, enforcing `max_bytes` while reading and checking
    /// that its SHA-256 matches the verified snapshot inventory.
    pub fn read_luau(&self, rel: &str, max_bytes: usize) -> Result<String, String> {
        let expected = self
            .files
            .get(rel)
            .ok_or_else(|| format!("{rel} isn't in the plugin"))?;
        let (dirs, file_name) = split_rel_parts(rel)?;
        #[cfg(unix)]
        let bytes = {
            use std::os::fd::AsFd as _;
            unix_nofollow::read_rel_file_bounded_nofollow(
                self.dir.as_fd(),
                &dirs,
                file_name,
                max_bytes,
                &format!("{rel} is over {} bytes", max_bytes),
            )?
        };
        #[cfg(windows)]
        let bytes = {
            use std::os::windows::io::AsHandle as _;
            win_nofollow::read_rel_file_bounded_nofollow(
                self.dir.as_handle(),
                &dirs,
                file_name,
                max_bytes,
                &format!("{rel} is over {} bytes", max_bytes),
            )?
        };
        if &sha256_hex(&bytes) != expected {
            return Err(format!("{rel} changed after verification"));
        }
        String::from_utf8(bytes).map_err(|_| format!("{rel} isn't UTF-8 text"))
    }
}

#[derive(Default)]
struct WalkedSnapshot {
    manifest: Option<Vec<u8>>,
    files: FileHashes,
    #[cfg(unix)]
    file_exec_modes: HashMap<String, u32>,
    total_bytes: u64,
    entries_seen: usize,
}

/// Typed error from [`ensure_checked`], distinguishing transient OS read/lock
/// errors (where callers should schedule a bounded retry rescan) from
/// non-transient verification or filesystem failures.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EnsureError {
    Transient(String),
    Failed(String),
}

impl EnsureError {
    fn from_io(err: std::io::Error) -> Self {
        let msg = err.to_string();
        if zeron_update::is_transient_io_error(&err) {
            Self::Transient(msg)
        } else {
            Self::Failed(msg)
        }
    }

    fn from_io_or(err: std::io::Error, fallback_msg: impl FnOnce() -> String) -> Self {
        if zeron_update::is_transient_io_error(&err) {
            Self::Transient(err.to_string())
        } else {
            Self::Failed(fallback_msg())
        }
    }

    pub fn into_string(self) -> String {
        match self {
            Self::Transient(msg) | Self::Failed(msg) => msg,
        }
    }
}

impl std::fmt::Display for EnsureError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transient(msg) | Self::Failed(msg) => f.write_str(msg),
        }
    }
}

impl From<CacheVerifyError> for EnsureError {
    fn from(err: CacheVerifyError) -> Self {
        match err {
            CacheVerifyError::Transient(msg) => Self::Transient(msg),
            CacheVerifyError::Invalid(msg) => Self::Failed(msg),
        }
    }
}

/// Typed result of walking/verifying an existing cached snapshot so transient
/// OS read errors (e.g. temporary `EACCES`, `EMFILE`, Windows sharing locks)
/// withhold the snapshot path for that scan WITHOUT deleting the cached
/// directory, while confirmed mismatches/symlinks/corruption trigger rebuild.
pub(super) enum CacheVerifyError {
    Invalid(String),
    Transient(String),
}

impl CacheVerifyError {
    fn from_io(err: std::io::Error) -> Self {
        let msg = err.to_string();
        if zeron_update::is_transient_io_error(&err) {
            Self::Transient(msg)
        } else {
            Self::Invalid(msg)
        }
    }

    fn into_string(self) -> String {
        match self {
            Self::Invalid(msg) | Self::Transient(msg) => msg,
        }
    }
}

fn read_bounded_checked(
    file: &mut std::fs::File,
    limit: usize,
    too_big_msg: &str,
) -> Result<Vec<u8>, CacheVerifyError> {
    let mut out = Vec::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let n = file.read(&mut chunk).map_err(CacheVerifyError::from_io)?;
        if n == 0 {
            break;
        }
        if out.len().saturating_add(n) > limit {
            return Err(CacheVerifyError::Invalid(too_big_msg.to_owned()));
        }
        out.extend_from_slice(&chunk[..n]);
    }
    Ok(out)
}

fn hash_file_bounded_checked(
    file: &mut std::fs::File,
    total: &mut u64,
    limit: u64,
) -> Result<String, CacheVerifyError> {
    let mut hasher = sha2::Sha256::new();
    let mut chunk = [0u8; 16 * 1024];
    loop {
        let n = file.read(&mut chunk).map_err(CacheVerifyError::from_io)?;
        if n == 0 {
            break;
        }
        *total = total.saturating_add(n as u64);
        if *total > limit {
            return Err(CacheVerifyError::Invalid("snapshot exceeds size limit".into()));
        }
        hasher.update(&chunk[..n]);
    }
    Ok(hex(&hasher.finalize()))
}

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

/// Split a verified relative plugin path (`lib/x.luau`) into `(parent_dirs, file_name)`,
/// rejecting empty segments, `.`, `..`, backslashes, or NULs.
fn split_rel_parts(rel: &str) -> Result<(Vec<&str>, &str), String> {
    if rel.is_empty() || rel.starts_with('/') || rel.ends_with('/') || rel.contains(['\\', '\0']) {
        return Err(format!("invalid relative path: {rel:?}"));
    }
    let mut parts: Vec<&str> = rel.split('/').collect();
    for part in &parts {
        if part.is_empty() || *part == "." || *part == ".." || part.starts_with('.') {
            return Err(format!("invalid relative path component in {rel:?}"));
        }
    }
    let file = parts.pop().ok_or_else(|| format!("empty relative path: {rel:?}"))?;
    Ok((parts, file))
}

fn check_verified_walk(
    walked: WalkedSnapshot,
    manifest_bytes: &[u8],
    files: &FileHashes,
) -> Result<(), String> {
    let manifest = walked.manifest.ok_or("its manifest is missing")?;
    if manifest != manifest_bytes {
        return Err("its manifest changed".into());
    }
    if walked.files.len() != files.len() {
        return Err("its files aren't the signed ones".into());
    }
    for (rel, digest) in &walked.files {
        let expected = files
            .get(rel)
            .ok_or_else(|| format!("{rel} isn't one of its signed files"))?;
        if digest != expected {
            return Err(format!("{rel} changed"));
        }
    }
    Ok(())
}

fn check_verified_hash_walk(walked: WalkedSnapshot, hash: &str) -> Result<FileHashes, String> {
    let manifest_bytes = walked.manifest.ok_or("its manifest is missing")?;
    let manifest = Manifest::parse(&manifest_bytes)?;
    if content_hash(&manifest, &walked.files) != hash {
        return Err("its files aren't the version allowed".into());
    }
    Ok(walked.files)
}

/// Atomically write a private file (`0o600` on Unix) directly inside an
/// ALREADY-EXISTING real directory `dir` without ever calling `create_dir_all`
/// or following symlinks/junctions.
pub fn write_private_in_existing_dir(dir: &Path, name: &str, bytes: &[u8]) -> Result<(), String> {
    validate_component(name, "file name")?;
    let temp_name = format!(".{name}.tmp-{}", crate::new_id());
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let dir_fd = unix_nofollow::open_dir_nofollow(dir).map_err(|e| e.to_string())?;
        let temp_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(&temp_name))
            .map_err(|e| e.to_string())?;
        let name_cstr =
            unix_nofollow::cstr_name(std::ffi::OsStr::new(name)).map_err(|e| e.to_string())?;
        let mut created_temp = false;
        let mut renamed = false;
        let res = (|| -> std::io::Result<()> {
            unix_nofollow::create_temp_file_mode_at(
                dir_fd.as_fd(),
                &temp_cstr,
                bytes,
                0o600,
                true,
                &mut created_temp,
            )?;
            unix_nofollow::rename_at(dir_fd.as_fd(), &temp_cstr, &name_cstr)?;
            renamed = true;
            unix_nofollow::sync_dir_fd(dir_fd.as_fd())
        })();
        if res.is_err() {
            if created_temp && !renamed {
                let _ = unix_nofollow::unlink_non_dir_at(dir_fd.as_fd(), &temp_cstr);
            }
            return res.map_err(|e| e.to_string());
        }
        Ok(())
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let dir_h = win_nofollow::open_dir_nofollow(dir).map_err(|e| e.to_string())?;
        let temp_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(&temp_name));
        let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(name));
        let res = (|| -> std::io::Result<()> {
            let file_h = win_nofollow::create_private_file_for_rename(
                dir_h.as_handle(),
                &temp_u16,
                bytes,
            )?;
            win_nofollow::rename_open_handle(
                file_h.as_handle(),
                dir_h.as_handle(),
                &name_u16,
                true,
            )
        })();
        if res.is_err() {
            let _ = win_nofollow::delete_child_non_dir_or_reparse(dir_h.as_handle(), &temp_u16);
            return res.map_err(|e| e.to_string());
        }
        Ok(())
    }
}

/// Hidden per-transaction provenance marker written inside a privately staged
/// `NewPlugin` directory before publication and removed once `.state.json.rollback`
/// has been durably cleared. Ignored by plugin hashing, snapshots, exports, and
/// file watching, so normal edits to scaffold files or `zeron-plugin.json` while
/// a rollback journal is still on disk never invalidate publication evidence.
pub const PUBLISH_TOKEN_FILE: &str = ".zeron-publish";
const MAX_PUBLISH_TOKEN_BYTES: usize = 256;

/// Whether direct entry `name` exists (without following symlinks/junctions)
/// inside an already-existing real directory `dir`.
pub fn file_exists_in_existing_real_dir(dir: &Path, name: &str) -> Result<bool, String> {
    validate_component(name, "file name")?;
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let dir_fd = unix_nofollow::open_dir_nofollow(dir).map_err(|e| e.to_string())?;
        let name_cstr =
            unix_nofollow::cstr_name(std::ffi::OsStr::new(name)).map_err(|e| e.to_string())?;
        match unix_nofollow::lstat_at(dir_fd.as_fd(), &name_cstr) {
            Ok(_) => Ok(true),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
            Err(err) => Err(err.to_string()),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let dir_h = win_nofollow::open_dir_nofollow(dir).map_err(|e| e.to_string())?;
        let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(name));
        match win_nofollow::open_child_dir_nofollow_classified(dir_h.as_handle(), &name_u16) {
            Ok(win_nofollow::OpenChildDir::NotFound) => Ok(false),
            Ok(_) => Ok(true),
            Err(err) => Err(err.to_string()),
        }
    }
}

/// Identifying details recorded in a `NewPlugin` transaction journal so
/// recovery can distinguish a committed publication of the exact staged tree
/// from an unpublished or colliding failure even after normal user edits or
/// auto-resigns (and remains backwards-compatible with journals written by the
/// preceding schema lacking `publish_token` / `signing_key`).
pub struct JournalProbe {
    pub pending_id: String,
    pub staged_identity: (u64, u64),
    pub publish_token: Option<String>,
    pub manifest_sha256: String,
    pub signing_key: Option<String>,
}

/// Outcome of loading a state file from an existing real directory while
/// resolving any pending transaction journal first.
pub enum LoadRecovered<T> {
    Loaded {
        value: T,
        journal_pending: bool,
        had_journal: bool,
        root_pin: RootPin,
    },
    FileMissing {
        root_pin: RootPin,
    },
    DirMissing,
    Error(String),
}

#[cfg(unix)]
fn read_child_file_bytes_in_dir_fd(
    child_fd: std::os::fd::BorrowedFd<'_>,
    file_name: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, String> {
    let file_cstr =
        unix_nofollow::cstr_name(std::ffi::OsStr::new(file_name)).map_err(|e| e.to_string())?;
    let mut file = match unix_nofollow::openat_file_with_mode_nofollow(child_fd, &file_cstr) {
        Ok((file, _)) => file,
        Err(err)
            if err.kind() == std::io::ErrorKind::NotFound
                || matches!(
                    err.raw_os_error(),
                    Some(libc::ELOOP | libc::ENOTDIR | libc::EISDIR)
                ) =>
        {
            return Ok(None);
        }
        Err(err) if err.kind() == std::io::ErrorKind::Other => return Ok(None),
        Err(err) => return Err(err.to_string()),
    };
    match read_bounded_checked(&mut file, max_bytes, "file exceeds size limit") {
        Ok(bytes) => Ok(Some(bytes)),
        Err(CacheVerifyError::Invalid(_)) => Ok(None),
        Err(CacheVerifyError::Transient(msg)) => Err(msg),
    }
}

#[cfg(unix)]
fn published_evidence_matches_in_dir_fd(
    child_fd: std::os::fd::BorrowedFd<'_>,
    probe: &JournalProbe,
) -> Result<bool, String> {
    if let Some(expected_token) = probe.publish_token.as_deref()
        && let Some(token_bytes) =
            read_child_file_bytes_in_dir_fd(child_fd, PUBLISH_TOKEN_FILE, MAX_PUBLISH_TOKEN_BYTES)?
        && token_bytes == expected_token.as_bytes()
    {
        return Ok(true);
    }
    let Some(manifest_bytes) =
        read_child_file_bytes_in_dir_fd(child_fd, MANIFEST_FILE, MAX_MANIFEST_BYTES)?
    else {
        return Ok(false);
    };
    if super::signing::sha256_hex(&manifest_bytes) == probe.manifest_sha256 {
        return Ok(true);
    }
    Ok(probe.signing_key.as_deref().is_some_and(|key| {
        super::signing::manifest_signed_by_key(&manifest_bytes, &probe.pending_id, key)
    }))
}

#[cfg(windows)]
fn read_child_file_bytes_in_dir_handle(
    child_h: std::os::windows::io::BorrowedHandle<'_>,
    file_name: &str,
    max_bytes: usize,
) -> Result<Option<Vec<u8>>, String> {
    let file_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(file_name));
    let mut file = match win_nofollow::open_child_file_nofollow_classified(child_h, &file_u16) {
        Ok(win_nofollow::OpenChildFile::Regular(file)) => file,
        Ok(win_nofollow::OpenChildFile::NotFoundOrNotRegular) => return Ok(None),
        Err(err) => return Err(err.to_string()),
    };
    match read_bounded_checked(&mut file, max_bytes, "file exceeds size limit") {
        Ok(bytes) => Ok(Some(bytes)),
        Err(CacheVerifyError::Invalid(_)) => Ok(None),
        Err(CacheVerifyError::Transient(msg)) => Err(msg),
    }
}

#[cfg(windows)]
fn published_evidence_matches_in_dir_handle(
    child_h: std::os::windows::io::BorrowedHandle<'_>,
    probe: &JournalProbe,
) -> Result<bool, String> {
    if let Some(expected_token) = probe.publish_token.as_deref()
        && let Some(token_bytes) =
            read_child_file_bytes_in_dir_handle(child_h, PUBLISH_TOKEN_FILE, MAX_PUBLISH_TOKEN_BYTES)?
        && token_bytes == expected_token.as_bytes()
    {
        return Ok(true);
    }
    let Some(manifest_bytes) =
        read_child_file_bytes_in_dir_handle(child_h, MANIFEST_FILE, MAX_MANIFEST_BYTES)?
    else {
        return Ok(false);
    };
    if super::signing::sha256_hex(&manifest_bytes) == probe.manifest_sha256 {
        return Ok(true);
    }
    Ok(probe.signing_key.as_deref().is_some_and(|key| {
        super::signing::manifest_signed_by_key(&manifest_bytes, &probe.pending_id, key)
    }))
}

/// Open `dir` strictly as a real directory (nofollow) ONCE, inspect
/// `rollback_name` first:
/// - If present, parse the transaction journal via `parse_journal` (failing
///   closed without modifying `name` if corrupt, non-regular, symlinked, or
///   unreadable).
/// - Verify inside the SAME open directory handle whether `<pending_id>` was
///   published by THIS exact transaction (matching BOTH `staged_identity` AND
///   `<pending_id>/zeron-plugin.json`'s SHA-256 digest), choosing `committed`
///   if published and `previous` otherwise (and failing closed on transient OS
///   read errors).
/// - Heal disk inside the SAME directory handle by durably writing `name`
///   first and ONLY then unlinking `rollback_name`; if healing fails (e.g.
///   read-only FS or Windows sharing lock), keep `rollback_name` intact and
///   report `journal_pending: true`.
/// - If `rollback_name` is absent, read & parse `name` via `parse_state`.
pub fn load_and_recover_state_in_real_dir<T>(
    dir: &Path,
    name: &str,
    rollback_name: &str,
    parse_state: impl FnOnce(&[u8]) -> Result<T, String>,
    parse_journal: impl FnOnce(&[u8]) -> Result<(JournalProbe, T, T, Vec<u8>, Vec<u8>), String>,
) -> LoadRecovered<T> {
    if let Err(err) = validate_component(name, "file name") {
        return LoadRecovered::Error(err);
    }
    if let Err(err) = validate_component(rollback_name, "rollback file name") {
        return LoadRecovered::Error(err);
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let dir_fd = match unix_nofollow::open_dir_nofollow(dir) {
            Ok(fd) => std::sync::Arc::new(fd),
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return LoadRecovered::DirMissing;
            }
            Err(err) => return LoadRecovered::Error(err.to_string()),
        };
        let root_identity = match unix_nofollow::fd_identity(dir_fd.as_fd()) {
            Ok(id) => id,
            Err(err) => return LoadRecovered::Error(err.to_string()),
        };
        let root_pin = RootPin {
            identity: root_identity,
            _hold: std::sync::Arc::clone(&dir_fd),
        };
        let rb_cstr = match unix_nofollow::cstr_name(std::ffi::OsStr::new(rollback_name)) {
            Ok(c) => c,
            Err(err) => return LoadRecovered::Error(err.to_string()),
        };
        let name_cstr = match unix_nofollow::cstr_name(std::ffi::OsStr::new(name)) {
            Ok(c) => c,
            Err(err) => return LoadRecovered::Error(err.to_string()),
        };
        match unix_nofollow::openat_file_with_mode_nofollow(dir_fd.as_fd(), &rb_cstr) {
            Ok((mut file, _)) => {
                let mut bytes = Vec::new();
                if let Err(err) = file.read_to_end(&mut bytes) {
                    return LoadRecovered::Error(err.to_string());
                }
                let (probe, previous, committed, prev_bytes, committed_bytes) =
                    match parse_journal(&bytes) {
                        Ok(parsed) => parsed,
                        Err(err) => return LoadRecovered::Error(err),
                    };
                if let Err(err) = validate_component(&probe.pending_id, "pending plugin id") {
                    return LoadRecovered::Error(err);
                }
                let pending_cstr =
                    match unix_nofollow::cstr_name(std::ffi::OsStr::new(&probe.pending_id)) {
                        Ok(c) => c,
                        Err(err) => return LoadRecovered::Error(err.to_string()),
                    };
                let (published_matches, published_child) =
                    match unix_nofollow::openat_dir_nofollow_classified(dir_fd.as_fd(), &pending_cstr)
                    {
                        Ok(unix_nofollow::OpenChildDir::RealDir(child_fd)) => {
                            let child_id = match unix_nofollow::fd_identity(child_fd.as_fd()) {
                                Ok(id) => id,
                                Err(err) => return LoadRecovered::Error(err.to_string()),
                            };
                            if child_id.to_pair() != probe.staged_identity {
                                (false, None)
                            } else {
                                match published_evidence_matches_in_dir_fd(child_fd.as_fd(), &probe)
                                {
                                    Ok(true) => (true, Some(child_fd)),
                                    Ok(false) => (false, None),
                                    Err(err) => return LoadRecovered::Error(err),
                                }
                            }
                        }
                        Ok(
                            unix_nofollow::OpenChildDir::NotFound
                            | unix_nofollow::OpenChildDir::NotDirOrLink,
                        ) => (false, None),
                        Err(err) => return LoadRecovered::Error(err.to_string()),
                    };
                let (chosen, chosen_bytes) = if published_matches {
                    (committed, committed_bytes)
                } else {
                    (previous, prev_bytes)
                };
                let temp_name = format!(".{name}.tmp-{}", crate::new_id());
                let healed = (|| -> std::io::Result<()> {
                    let temp_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(&temp_name))?;
                    let mut created_temp = false;
                    let mut renamed = false;
                    let write_res = (|| -> std::io::Result<()> {
                        unix_nofollow::create_temp_file_mode_at(
                            dir_fd.as_fd(),
                            &temp_cstr,
                            &chosen_bytes,
                            0o600,
                            true,
                            &mut created_temp,
                        )?;
                        unix_nofollow::rename_at(dir_fd.as_fd(), &temp_cstr, &name_cstr)?;
                        renamed = true;
                        unix_nofollow::sync_dir_fd(dir_fd.as_fd())
                    })();
                    if let Err(err) = write_res {
                        if created_temp && !renamed {
                            let _ = unix_nofollow::unlink_non_dir_at(dir_fd.as_fd(), &temp_cstr);
                        }
                        return Err(err);
                    }
                    unix_nofollow::unlink_non_dir_at(dir_fd.as_fd(), &rb_cstr)?;
                    unix_nofollow::sync_dir_fd(dir_fd.as_fd())
                })()
                .is_ok();
                if healed
                    && let Some(child_fd) = published_child
                    && let Ok(token_cstr) =
                        unix_nofollow::cstr_name(std::ffi::OsStr::new(PUBLISH_TOKEN_FILE))
                {
                    let _ = unix_nofollow::unlink_non_dir_at(child_fd.as_fd(), &token_cstr);
                }
                return LoadRecovered::Loaded {
                    value: chosen,
                    journal_pending: !healed,
                    had_journal: true,
                    root_pin,
                };
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return LoadRecovered::Error(err.to_string()),
        }
        match unix_nofollow::openat_file_with_mode_nofollow(dir_fd.as_fd(), &name_cstr) {
            Ok((mut file, _)) => {
                let mut bytes = Vec::new();
                if let Err(err) = file.read_to_end(&mut bytes) {
                    return LoadRecovered::Error(err.to_string());
                }
                match parse_state(&bytes) {
                    Ok(value) => LoadRecovered::Loaded {
                        value,
                        journal_pending: false,
                        had_journal: false,
                        root_pin,
                    },
                    Err(err) => LoadRecovered::Error(err),
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                LoadRecovered::FileMissing { root_pin }
            }
            Err(err) => LoadRecovered::Error(err.to_string()),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let dir_h = match win_nofollow::open_dir_nofollow(dir) {
            Ok(h) => h,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return LoadRecovered::DirMissing;
            }
            Err(err) => return LoadRecovered::Error(err.to_string()),
        };
        let root_identity = match win_nofollow::handle_identity(dir_h.as_handle()) {
            Ok(id) => id,
            Err(err) => return LoadRecovered::Error(err.to_string()),
        };
        let root_pin = RootPin {
            identity: root_identity,
            provenance: WinRootProvenance::NoStateFile,
        };
        let rb_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(rollback_name));
        let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(name));
        match win_nofollow::open_child_file_nofollow(dir_h.as_handle(), &rb_u16) {
            Ok(mut file) => {
                let mut bytes = Vec::new();
                if let Err(err) = file.read_to_end(&mut bytes) {
                    return LoadRecovered::Error(err.to_string());
                }
                drop(file);
                let (probe, previous, committed, prev_bytes, committed_bytes) =
                    match parse_journal(&bytes) {
                        Ok(parsed) => parsed,
                        Err(err) => return LoadRecovered::Error(err),
                    };
                if let Err(err) = validate_component(&probe.pending_id, "pending plugin id") {
                    return LoadRecovered::Error(err);
                }
                let pending_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(&probe.pending_id));
                let (published_matches, published_child) =
                    match win_nofollow::open_child_dir_nofollow_classified(
                        dir_h.as_handle(),
                        &pending_u16,
                    ) {
                        Ok(win_nofollow::OpenChildDir::RealDir(child_h)) => {
                            let child_id = match win_nofollow::handle_identity(child_h.as_handle())
                            {
                                Ok(id) => id,
                                Err(err) => return LoadRecovered::Error(err.to_string()),
                            };
                            if child_id.to_pair() != probe.staged_identity {
                                (false, None)
                            } else {
                                match published_evidence_matches_in_dir_handle(
                                    child_h.as_handle(),
                                    &probe,
                                ) {
                                    Ok(true) => (true, Some(child_h)),
                                    Ok(false) => (false, None),
                                    Err(err) => return LoadRecovered::Error(err),
                                }
                            }
                        }
                        Ok(
                            win_nofollow::OpenChildDir::NotFound
                            | win_nofollow::OpenChildDir::NotDirOrReparse,
                        ) => (false, None),
                        Err(err) => return LoadRecovered::Error(err.to_string()),
                    };
                let (chosen, chosen_bytes) = if published_matches {
                    (committed, committed_bytes)
                } else {
                    (previous, prev_bytes)
                };
                let temp_name = format!(".{name}.tmp-{}", crate::new_id());
                let temp_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(&temp_name));
                let healed = (|| -> std::io::Result<()> {
                    let write_res = (|| -> std::io::Result<()> {
                        let file_h = win_nofollow::create_private_file_for_rename(
                            dir_h.as_handle(),
                            &temp_u16,
                            &chosen_bytes,
                        )?;
                        win_nofollow::rename_open_handle(
                            file_h.as_handle(),
                            dir_h.as_handle(),
                            &name_u16,
                            true,
                        )
                    })();
                    if let Err(err) = write_res {
                        let _ = win_nofollow::delete_child_non_dir_or_reparse(
                            dir_h.as_handle(),
                            &temp_u16,
                        );
                        return Err(err);
                    }
                    win_nofollow::delete_child_non_dir_or_reparse(dir_h.as_handle(), &rb_u16)
                })()
                .is_ok();
                if healed && let Some(child_h) = published_child {
                    let token_u16 =
                        win_nofollow::encode_name(std::ffi::OsStr::new(PUBLISH_TOKEN_FILE));
                    let _ = win_nofollow::delete_child_non_dir_or_reparse(
                        child_h.as_handle(),
                        &token_u16,
                    );
                }
                return LoadRecovered::Loaded {
                    value: chosen,
                    journal_pending: !healed,
                    had_journal: true,
                    root_pin: RootPin {
                        identity: root_identity,
                        provenance: WinRootProvenance::LegacyUnstamped(sha256_bytes_array(
                            &chosen_bytes,
                        )),
                    },
                };
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {}
            Err(err) => return LoadRecovered::Error(err.to_string()),
        }
        match win_nofollow::open_child_file_nofollow(dir_h.as_handle(), &name_u16) {
            Ok(mut file) => {
                let mut bytes = Vec::new();
                if let Err(err) = file.read_to_end(&mut bytes) {
                    return LoadRecovered::Error(err.to_string());
                }
                match parse_state(&bytes) {
                    Ok(value) => LoadRecovered::Loaded {
                        value,
                        journal_pending: false,
                        had_journal: false,
                        root_pin: RootPin {
                            identity: root_identity,
                            provenance: WinRootProvenance::LegacyUnstamped(sha256_bytes_array(
                                &bytes,
                            )),
                        },
                    },
                    Err(err) => LoadRecovered::Error(err),
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                LoadRecovered::FileMissing { root_pin }
            }
            Err(err) => LoadRecovered::Error(err.to_string()),
        }
    }
}

/// Outcome of reading a regular child file inside an existing real directory
/// strictly relative to a nofollow directory handle (never following symlinks
/// or NTFS junctions at either the directory or child file).
pub enum ReadInRealDir {
    Bytes(Vec<u8>),
    FileMissing,
    DirMissing,
    Error(String),
}

pub fn read_file_in_existing_real_dir(dir: &Path, name: &str) -> ReadInRealDir {
    if let Err(err) = validate_component(name, "file name") {
        return ReadInRealDir::Error(err);
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let dir_fd = match unix_nofollow::open_dir_nofollow(dir) {
            Ok(fd) => fd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return ReadInRealDir::DirMissing;
            }
            Err(err) => return ReadInRealDir::Error(err.to_string()),
        };
        let name_cstr = match unix_nofollow::cstr_name(std::ffi::OsStr::new(name)) {
            Ok(c) => c,
            Err(err) => return ReadInRealDir::Error(err.to_string()),
        };
        match unix_nofollow::openat_file_with_mode_nofollow(dir_fd.as_fd(), &name_cstr) {
            Ok((mut file, _)) => {
                let mut bytes = Vec::new();
                match file.read_to_end(&mut bytes) {
                    Ok(_) => ReadInRealDir::Bytes(bytes),
                    Err(err) => ReadInRealDir::Error(err.to_string()),
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => ReadInRealDir::FileMissing,
            Err(err) => ReadInRealDir::Error(err.to_string()),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let dir_h = match win_nofollow::open_dir_nofollow(dir) {
            Ok(h) => h,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return ReadInRealDir::DirMissing;
            }
            Err(err) => return ReadInRealDir::Error(err.to_string()),
        };
        let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(name));
        match win_nofollow::open_child_file_nofollow(dir_h.as_handle(), &name_u16) {
            Ok(mut file) => {
                let mut bytes = Vec::new();
                match file.read_to_end(&mut bytes) {
                    Ok(_) => ReadInRealDir::Bytes(bytes),
                    Err(err) => ReadInRealDir::Error(err.to_string()),
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => ReadInRealDir::FileMissing,
            Err(err) => ReadInRealDir::Error(err.to_string()),
        }
    }
}

/// Enumerate non-dot plugin folders or links directly inside an existing real
/// directory `dir`, strictly relative to a nofollow directory handle (never
/// following a symlink or Windows junction at `dir`).
pub fn list_plugin_subdirs_nofollow(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    #[cfg(unix)]
    {
        use std::ffi::OsStr;
        use std::os::fd::AsFd as _;
        use std::os::unix::ffi::OsStrExt as _;
        let dir_fd = unix_nofollow::open_dir_nofollow(dir)?;
        let names = unix_nofollow::list_dir_fd(dir_fd.as_fd())?;
        let mut dirs = Vec::new();
        for cname in names {
            let name = OsStr::from_bytes(cname.as_bytes());
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            let st = unix_nofollow::lstat_at(dir_fd.as_fd(), &cname)?;
            let kind = (st.st_mode as u32) & (libc::S_IFMT as u32);
            // A folder, or a link (reported broken), not a stray file.
            if kind == libc::S_IFDIR as u32 || kind == libc::S_IFLNK as u32 {
                dirs.push(dir.join(name));
            }
        }
        dirs.sort();
        Ok(dirs)
    }
    #[cfg(windows)]
    {
        use std::ffi::OsString;
        use std::os::windows::ffi::OsStringExt as _;
        use std::os::windows::io::AsHandle as _;
        let dir_h = win_nofollow::open_dir_nofollow(dir)?;
        let entries = win_nofollow::list_dir_handle(dir_h.as_handle())?;
        let mut dirs = Vec::new();
        for entry in entries {
            let name = OsString::from_wide(&entry.name_u16);
            if name.to_string_lossy().starts_with('.') {
                continue;
            }
            if win_nofollow::attrs_is_dir_or_link(entry.attrs, entry.reparse_tag) {
                dirs.push(dir.join(name));
            }
        }
        dirs.sort();
        Ok(dirs)
    }
}

/// Read regular child file `name` inside `parent_dir/child_dir` strictly
/// relative to nofollow directory handles at every step (never following
/// symlinks or NTFS junctions at `parent_dir`, `child_dir`, or `name`).
pub fn read_file_in_child_dir_nofollow(
    parent_dir: &Path,
    child_dir: &str,
    name: &str,
) -> ReadInRealDir {
    if let Err(err) = validate_component(child_dir, "directory name") {
        return ReadInRealDir::Error(err);
    }
    if let Err(err) = validate_component(name, "file name") {
        return ReadInRealDir::Error(err);
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let parent_fd = match unix_nofollow::open_dir_nofollow(parent_dir) {
            Ok(fd) => fd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return ReadInRealDir::DirMissing;
            }
            Err(err) => return ReadInRealDir::Error(err.to_string()),
        };
        let child_cstr = match unix_nofollow::cstr_name(std::ffi::OsStr::new(child_dir)) {
            Ok(c) => c,
            Err(err) => return ReadInRealDir::Error(err.to_string()),
        };
        let child_fd = match unix_nofollow::openat_dir_nofollow(parent_fd.as_fd(), &child_cstr) {
            Ok(fd) => fd,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return ReadInRealDir::DirMissing;
            }
            Err(err) => return ReadInRealDir::Error(err.to_string()),
        };
        let name_cstr = match unix_nofollow::cstr_name(std::ffi::OsStr::new(name)) {
            Ok(c) => c,
            Err(err) => return ReadInRealDir::Error(err.to_string()),
        };
        match unix_nofollow::openat_file_with_mode_nofollow(child_fd.as_fd(), &name_cstr) {
            Ok((mut file, _)) => {
                let mut bytes = Vec::new();
                match file.read_to_end(&mut bytes) {
                    Ok(_) => ReadInRealDir::Bytes(bytes),
                    Err(err) => ReadInRealDir::Error(err.to_string()),
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => ReadInRealDir::FileMissing,
            Err(err) => ReadInRealDir::Error(err.to_string()),
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let parent_h = match win_nofollow::open_dir_nofollow(parent_dir) {
            Ok(h) => h,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return ReadInRealDir::DirMissing;
            }
            Err(err) => return ReadInRealDir::Error(err.to_string()),
        };
        let child_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(child_dir));
        let child_h = match win_nofollow::open_child_dir_nofollow_classified(
            parent_h.as_handle(),
            &child_u16,
        ) {
            Ok(win_nofollow::OpenChildDir::RealDir(h)) => h,
            Ok(win_nofollow::OpenChildDir::NotFound) => return ReadInRealDir::DirMissing,
            Ok(win_nofollow::OpenChildDir::NotDirOrReparse) => {
                return ReadInRealDir::Error("not a real directory".into());
            }
            Err(err) => return ReadInRealDir::Error(err.to_string()),
        };
        let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(name));
        match win_nofollow::open_child_file_nofollow(child_h.as_handle(), &name_u16) {
            Ok(mut file) => {
                let mut bytes = Vec::new();
                match file.read_to_end(&mut bytes) {
                    Ok(_) => ReadInRealDir::Bytes(bytes),
                    Err(err) => ReadInRealDir::Error(err.to_string()),
                }
            }
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => ReadInRealDir::FileMissing,
            Err(err) => ReadInRealDir::Error(err.to_string()),
        }
    }
}

/// Delete every direct entry inside `plugins_dir/child_dir` strictly relative
/// to held nofollow directory handles at both `plugins_dir` and `child_dir`.
/// Never follows symlinks or Windows junctions at `plugins_dir`, `child_dir`,
/// or inside any child subtree.
pub fn sweep_child_dir_nofollow(plugins_dir: &Path, child_dir: &str) {
    if validate_component(child_dir, "directory name").is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let Ok(plugins_fd) = unix_nofollow::open_dir_nofollow(plugins_dir) else {
            return;
        };
        let Ok(child_cstr) = unix_nofollow::cstr_name(std::ffi::OsStr::new(child_dir)) else {
            return;
        };
        let Ok(removed_fd) = unix_nofollow::openat_dir_nofollow(plugins_fd.as_fd(), &child_cstr)
        else {
            return;
        };
        let Ok(names) = unix_nofollow::list_dir_fd(removed_fd.as_fd()) else {
            return;
        };
        for cname in names {
            if let Err(error) = unix_nofollow::remove_at_nofollow(removed_fd.as_fd(), &cname) {
                tracing::debug!(
                    entry = %cname.to_string_lossy(),
                    %error,
                    "plugins: couldn't delete a removed plugin yet"
                );
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let Ok(plugins_h) = win_nofollow::open_dir_nofollow(plugins_dir) else {
            return;
        };
        let child_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(child_dir));
        let Ok(win_nofollow::OpenChildDir::RealDir(removed_h)) =
            win_nofollow::open_child_dir_nofollow_classified(plugins_h.as_handle(), &child_u16)
        else {
            return;
        };
        let Ok(entries) = win_nofollow::list_dir_handle(removed_h.as_handle()) else {
            return;
        };
        for entry in entries {
            if let Err(error) =
                win_nofollow::remove_child_nofollow(removed_h.as_handle(), &entry.name_u16)
            {
                tracing::debug!(
                    entry = ?entry.name,
                    %error,
                    "plugins: couldn't delete a removed plugin yet"
                );
            }
        }
    }
}

/// Remove non-directory files `names` directly inside `plugins_dir/child_dir`
/// strictly relative to held nofollow directory handles.
pub fn remove_files_in_child_dir_nofollow(plugins_dir: &Path, child_dir: &str, names: &[String]) {
    if validate_component(child_dir, "directory name").is_err() {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let Ok(plugins_fd) = unix_nofollow::open_dir_nofollow(plugins_dir) else {
            return;
        };
        let Ok(child_cstr) = unix_nofollow::cstr_name(std::ffi::OsStr::new(child_dir)) else {
            return;
        };
        let Ok(dir_fd) = unix_nofollow::openat_dir_nofollow(plugins_fd.as_fd(), &child_cstr) else {
            return;
        };
        for name in names {
            if validate_component(name, "file name").is_err() {
                continue;
            }
            if let Ok(cstr) = unix_nofollow::cstr_name(std::ffi::OsStr::new(name)) {
                let _ = unix_nofollow::unlink_non_dir_at(dir_fd.as_fd(), &cstr);
            }
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let Ok(plugins_h) = win_nofollow::open_dir_nofollow(plugins_dir) else {
            return;
        };
        let child_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(child_dir));
        let Ok(win_nofollow::OpenChildDir::RealDir(dir_h)) =
            win_nofollow::open_child_dir_nofollow_classified(plugins_h.as_handle(), &child_u16)
        else {
            return;
        };
        for name in names {
            if validate_component(name, "file name").is_err() {
                continue;
            }
            let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(name));
            let _ = win_nofollow::delete_child_non_dir_or_reparse(dir_h.as_handle(), &name_u16);
        }
    }
}

/// Pinned handle to an already-verified real root directory (such as
/// `<data>/plugins`), carrying its OS directory identity so callers can
/// perform state writes, renames, unlinks, and identity checks strictly inside
/// the exact same directory object without reopening by path.
pub struct PinnedRoot {
    #[cfg(unix)]
    root: std::sync::Arc<std::os::fd::OwnedFd>,
    #[cfg(windows)]
    root: std::os::windows::io::OwnedHandle,
    root_identity: DirIdentity,
}

/// Result of reading `zeron-plugin.json` directly from a [`PinnedRoot`].
pub(super) enum ManifestReadError {
    Missing,
    Link,
    Transient,
    Invalid,
}

/// Result of checking whether a path currently resolves (nofollow) to a
/// [`PinnedRoot`]'s directory identity, distinguishing a confirmed replacement
/// root (`DifferentRoot`) from an indeterminate lookup failure (`Indeterminate`,
/// e.g. `EIO`, `EACCES`, or temporary disappearance).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootPathMatch {
    Matches,
    DifferentRoot,
    Indeterminate,
}

/// Classified error from [`PinnedRoot::list_child_dirs`], preserving whether
/// directory enumeration hit a transient I/O error (e.g. `EIO`, `EMFILE`,
/// Windows sharing violation) so callers schedule transient retry rather than
/// stranding the user root as unready.
#[derive(Debug)]
pub enum ListChildDirsError {
    Transient(String),
    Invalid(String),
}

impl std::fmt::Display for ListChildDirsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Transient(msg) | Self::Invalid(msg) => f.write_str(msg),
        }
    }
}

/// Error returned by [`PinnedRoot::open_child_dir`], distinguishing definitive
/// absence or non-directory/symlink targets from transient OS I/O errors.
#[derive(Debug)]
pub enum OpenChildDirError {
    NotFound,
    NotDirOrLink,
    Io(std::io::Error),
    Invalid(String),
}

impl PinnedRoot {
    /// Open an existing real directory without following links and capture its
    /// exact OS directory identity on the open handle.
    pub fn open_existing(dir: &Path) -> std::io::Result<Self> {
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let root = std::sync::Arc::new(unix_nofollow::open_dir_nofollow(dir)?);
            let root_identity = unix_nofollow::fd_identity(root.as_fd())?;
            Ok(Self {
                root,
                root_identity,
            })
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let root = win_nofollow::open_dir_nofollow(dir)?;
            let root_identity = win_nofollow::handle_identity(root.as_handle())?;
            Ok(Self {
                root,
                root_identity,
            })
        }
    }

    /// Return a [`RootPin`] sharing this pinned directory's Unix fd (preventing
    /// inode reuse while the pin is held) and its OS directory identity.
    pub fn pin(&self) -> RootPin {
        RootPin {
            identity: self.root_identity,
            #[cfg(unix)]
            _hold: std::sync::Arc::clone(&self.root),
            #[cfg(windows)]
            provenance: WinRootProvenance::NoStateFile,
        }
    }

    #[cfg(windows)]
    fn read_state_provenance(&self, state_file: &str) -> std::io::Result<WinRootProvenance> {
        use std::io::Read as _;
        use std::os::windows::io::AsHandle as _;
        #[derive(serde::Deserialize)]
        struct StateRootIdOnly {
            #[serde(default)]
            root_id: Option<String>,
        }
        let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(state_file));
        let mut file = match win_nofollow::open_child_file_nofollow(self.root.as_handle(), &name_u16)
        {
            Ok(file) => file,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Ok(WinRootProvenance::NoStateFile);
            }
            Err(err) => return Err(err),
        };
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        let parsed: StateRootIdOnly = serde_json::from_slice(&bytes)
            .map_err(|err| std::io::Error::other(format!("invalid {state_file}: {err}")))?;
        Ok(match parsed.root_id.filter(|s| !s.is_empty()) {
            Some(token) => WinRootProvenance::Token(token),
            None => WinRootProvenance::LegacyUnstamped(sha256_bytes_array(&bytes)),
        })
    }

    /// Whether this pinned directory still matches `pin` for reading/reusing
    /// cached authority. On Unix, the live `OwnedFd` in `pin` guarantees
    /// `(dev, ino)` cannot be reused; on Windows, `.state.json`'s `root_id`
    /// (or exact raw bytes SHA-256 while a read-only legacy state file cannot
    /// be stamped yet) is re-checked strictly through this handle.
    pub fn matches_current_pin(&self, pin: &RootPin, state_file: &str) -> bool {
        if self.root_identity != pin.identity {
            return false;
        }
        #[cfg(unix)]
        {
            let _ = state_file;
            true
        }
        #[cfg(windows)]
        {
            match (&pin.provenance, self.read_state_provenance(state_file)) {
                (WinRootProvenance::Token(expected), Ok(WinRootProvenance::Token(ref got))) => {
                    expected == got
                }
                (WinRootProvenance::NoStateFile, Ok(WinRootProvenance::NoStateFile)) => true,
                (
                    WinRootProvenance::LegacyUnstamped(expected),
                    Ok(WinRootProvenance::LegacyUnstamped(got)),
                ) => *expected == got,
                _ => false,
            }
        }
    }

    /// Like [`Self::matches_current_pin`], for persisting state into this
    /// exact handle: matches `Token`, `NoStateFile`, or exact-hash
    /// `LegacyUnstamped` so the first write can upgrade a legacy root with a
    /// fresh `root_id` token while rejecting any replacement directory.
    pub fn matches_pin_for_write(&self, pin: &RootPin, state_file: &str) -> bool {
        self.matches_current_pin(pin, state_file)
    }

    /// List direct non-dot real subdirectory names strictly inside this pinned
    /// directory handle (sorted lexicographically, never following symlinks or
    /// Windows junctions), preserving transient vs non-transient classification.
    pub fn list_child_dirs(&self) -> Result<Vec<String>, ListChildDirsError> {
        let mut names = Vec::new();
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            unix_nofollow::for_each_dir_entry_fd(self.root.as_fd(), |cname| {
                let Some(name) = cname.to_str().ok() else {
                    return Ok(());
                };
                if name.starts_with('.') {
                    return Ok(());
                }
                let st = unix_nofollow::lstat_at(self.root.as_fd(), cname)
                    .map_err(CacheVerifyError::from_io)?;
                if (st.st_mode as u32 & libc::S_IFMT as u32) == libc::S_IFDIR as u32 {
                    names.push(name.to_owned());
                }
                Ok(())
            })
            .map_err(|err| match err {
                CacheVerifyError::Transient(msg) => ListChildDirsError::Transient(msg),
                CacheVerifyError::Invalid(msg) => ListChildDirsError::Invalid(msg),
            })?;
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            win_nofollow::for_each_dir_entry_handle(self.root.as_handle(), |name_u16, attrs| {
                let Ok(name) = String::from_utf16(name_u16) else {
                    return Ok(());
                };
                if name.starts_with('.') {
                    return Ok(());
                }
                if (attrs & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY) != 0
                    && (attrs
                        & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT)
                        == 0
                {
                    names.push(name);
                }
                Ok(())
            })
            .map_err(|err| match err {
                CacheVerifyError::Transient(msg) => ListChildDirsError::Transient(msg),
                CacheVerifyError::Invalid(msg) => ListChildDirsError::Invalid(msg),
            })?;
        }
        names.sort();
        Ok(names)
    }

    /// Read `zeron-plugin.json` directly inside this pinned plugin directory
    /// handle without following symlinks/junctions, matching `scan::inspect`'s
    /// error classification.
    pub(super) fn read_manifest_for_inspect(&self) -> Result<Vec<u8>, ManifestReadError> {
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let name_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(MANIFEST_FILE))
                .map_err(|_| ManifestReadError::Invalid)?;
            let st = match unix_nofollow::lstat_at(self.root.as_fd(), &name_cstr) {
                Ok(st) => st,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return Err(ManifestReadError::Missing);
                }
                Err(err) if zeron_update::is_transient_io_error(&err) => {
                    return Err(ManifestReadError::Transient);
                }
                Err(_) => return Err(ManifestReadError::Missing),
            };
            let kind = st.st_mode as u32 & libc::S_IFMT as u32;
            if kind == libc::S_IFLNK as u32 {
                return Err(ManifestReadError::Link);
            }
            if kind != libc::S_IFREG as u32 {
                return Err(ManifestReadError::Missing);
            }
            let (mut file, _) =
                match unix_nofollow::openat_file_with_mode_nofollow(self.root.as_fd(), &name_cstr) {
                    Ok(opened) => opened,
                    Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                        return Err(ManifestReadError::Missing);
                    }
                    Err(err) if err.raw_os_error() == Some(libc::ELOOP) => {
                        return Err(ManifestReadError::Link);
                    }
                    Err(err) if zeron_update::is_transient_io_error(&err) => {
                        return Err(ManifestReadError::Transient);
                    }
                    Err(_) => return Err(ManifestReadError::Invalid),
                };
            let mut bytes = Vec::new();
            match file.read_to_end(&mut bytes) {
                Ok(_) => Ok(bytes),
                Err(err) if zeron_update::is_transient_io_error(&err) => {
                    Err(ManifestReadError::Transient)
                }
                Err(_) => Err(ManifestReadError::Invalid),
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(MANIFEST_FILE));
            let mut file = match win_nofollow::open_child_file_nofollow(self.root.as_handle(), &name_u16) {
                Ok(file) => file,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                    return Err(ManifestReadError::Missing);
                }
                Err(err) if err.raw_os_error() == Some(4395) => {
                    return Err(ManifestReadError::Link);
                }
                Err(err) if zeron_update::is_transient_io_error(&err) => {
                    return Err(ManifestReadError::Transient);
                }
                Err(_) => return Err(ManifestReadError::Invalid),
            };
            let mut bytes = Vec::new();
            match file.read_to_end(&mut bytes) {
                Ok(_) => Ok(bytes),
                Err(err) if zeron_update::is_transient_io_error(&err) => {
                    Err(ManifestReadError::Transient)
                }
                Err(_) => Err(ManifestReadError::Invalid),
            }
        }
    }

    /// Hash every non-dot regular file (excluding `zeron-plugin.json`) strictly
    /// relative to this pinned plugin directory handle without following links
    /// or junctions, matching `files::hash_files_checked` error classification.
    pub(super) fn hash_files_for_inspect(&self) -> Result<FileHashes, (String, bool)> {
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            fn walk_inspect_fd(
                dir_fd: std::os::fd::BorrowedFd<'_>,
                prefix: &str,
                depth: usize,
                files: &mut FileHashes,
                total_bytes: &mut u64,
            ) -> Result<(), (String, bool)> {
                if depth > MAX_SNAPSHOT_DEPTH {
                    return Err(("Its folder is nested too deeply".into(), false));
                }
                let mut entries: Vec<std::ffi::CString> = Vec::new();
                unix_nofollow::for_each_dir_entry_fd(dir_fd, |cname| {
                    entries.push(cname.to_owned());
                    Ok(())
                })
                .map_err(|err| match err {
                    CacheVerifyError::Transient(_) => ("Its folder can't be read".into(), true),
                    CacheVerifyError::Invalid(_) => ("Its folder can't be read".into(), false),
                })?;
                for cname in entries {
                    let Some(name) = cname.to_str().ok() else {
                        return Err(("It has a file whose name isn't valid text".into(), false));
                    };
                    if name.starts_with('.') {
                        continue;
                    }
                    let rel = if prefix.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{prefix}/{name}")
                    };
                    let st = unix_nofollow::lstat_at(dir_fd, &cname).map_err(|e| {
                        (
                            "Its folder can't be read".into(),
                            zeron_update::is_transient_io_error(&e),
                        )
                    })?;
                    let kind = st.st_mode as u32 & libc::S_IFMT as u32;
                    if kind == libc::S_IFLNK as u32 {
                        return Err((super::files::LINK_ERROR.into(), false));
                    }
                    if kind == libc::S_IFDIR as u32 {
                        let sub = unix_nofollow::openat_dir_nofollow(dir_fd, &cname).map_err(|e| {
                            if e.raw_os_error() == Some(libc::ELOOP) {
                                (super::files::LINK_ERROR.into(), false)
                            } else {
                                (
                                    "Its folder can't be read".into(),
                                    zeron_update::is_transient_io_error(&e),
                                )
                            }
                        })?;
                        walk_inspect_fd(sub.as_fd(), &rel, depth + 1, files, total_bytes)?;
                        continue;
                    }
                    if kind != libc::S_IFREG as u32 || rel == MANIFEST_FILE {
                        continue;
                    }
                    if files.len() >= super::files::MAX_FILES {
                        return Err((
                            format!("It has more than {} files", super::files::MAX_FILES),
                            false,
                        ));
                    }
                    let (mut file, _) =
                        unix_nofollow::openat_file_with_mode_nofollow(dir_fd, &cname).map_err(|e| {
                            if e.raw_os_error() == Some(libc::ELOOP) {
                                (super::files::LINK_ERROR.into(), false)
                            } else {
                                (
                                    format!("Its file {rel} can't be read"),
                                    zeron_update::is_transient_io_error(&e),
                                )
                            }
                        })?;
                    let digest = hash_file_bounded_checked(
                        &mut file,
                        total_bytes,
                        super::files::MAX_BYTES,
                    )
                    .map_err(|err| match err {
                        CacheVerifyError::Transient(_) => {
                            (format!("Its file {rel} can't be read"), true)
                        }
                        CacheVerifyError::Invalid(msg) => (msg, false),
                    })?;
                    files.insert(rel, digest);
                }
                Ok(())
            }
            let mut files = FileHashes::new();
            let mut total_bytes = 0u64;
            walk_inspect_fd(self.root.as_fd(), "", 0, &mut files, &mut total_bytes)?;
            Ok(files)
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            fn walk_inspect_handle(
                dir: std::os::windows::io::BorrowedHandle<'_>,
                prefix: &str,
                depth: usize,
                files: &mut FileHashes,
                total_bytes: &mut u64,
            ) -> Result<(), (String, bool)> {
                if depth > MAX_SNAPSHOT_DEPTH {
                    return Err(("Its folder is nested too deeply".into(), false));
                }
                let mut entries: Vec<(Vec<u16>, u32)> = Vec::new();
                win_nofollow::for_each_dir_entry_handle(dir, |name_u16, attrs| {
                    entries.push((name_u16.to_vec(), attrs));
                    Ok(())
                })
                .map_err(|err| match err {
                    CacheVerifyError::Transient(_) => ("Its folder can't be read".into(), true),
                    CacheVerifyError::Invalid(_) => ("Its folder can't be read".into(), false),
                })?;
                for (name_u16, attrs) in entries {
                    let Ok(name) = String::from_utf16(&name_u16) else {
                        return Err(("It has a file whose name isn't valid text".into(), false));
                    };
                    if name.starts_with('.') {
                        continue;
                    }
                    if (attrs
                        & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT)
                        != 0
                    {
                        return Err((super::files::LINK_ERROR.into(), false));
                    }
                    let rel = if prefix.is_empty() {
                        name
                    } else {
                        format!("{prefix}/{name}")
                    };
                    if (attrs & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY)
                        != 0
                    {
                        let sub = match win_nofollow::open_child_dir_nofollow_classified(
                            dir, &name_u16,
                        ) {
                            Ok(win_nofollow::OpenChildDir::RealDir(h)) => h,
                            Ok(win_nofollow::OpenChildDir::NotDirOrReparse) => {
                                return Err((super::files::LINK_ERROR.into(), false));
                            }
                            Ok(win_nofollow::OpenChildDir::NotFound) => {
                                return Err(("Its folder can't be read".into(), true));
                            }
                            Err(e) => {
                                return Err((
                                    "Its folder can't be read".into(),
                                    zeron_update::is_transient_io_error(&e),
                                ));
                            }
                        };
                        walk_inspect_handle(sub.as_handle(), &rel, depth + 1, files, total_bytes)?;
                        continue;
                    }
                    if rel == MANIFEST_FILE {
                        continue;
                    }
                    if files.len() >= super::files::MAX_FILES {
                        return Err((
                            format!("It has more than {} files", super::files::MAX_FILES),
                            false,
                        ));
                    }
                    let mut file = win_nofollow::open_child_file_nofollow(dir, &name_u16).map_err(
                        |e| {
                            if e.raw_os_error() == Some(4395) {
                                (super::files::LINK_ERROR.into(), false)
                            } else {
                                (
                                    format!("Its file {rel} can't be read"),
                                    zeron_update::is_transient_io_error(&e),
                                )
                            }
                        },
                    )?;
                    let digest = hash_file_bounded_checked(
                        &mut file,
                        total_bytes,
                        super::files::MAX_BYTES,
                    )
                    .map_err(|err| match err {
                        CacheVerifyError::Transient(_) => {
                            (format!("Its file {rel} can't be read"), true)
                        }
                        CacheVerifyError::Invalid(msg) => (msg, false),
                    })?;
                    files.insert(rel, digest);
                }
                Ok(())
            }
            let mut files = FileHashes::new();
            let mut total_bytes = 0u64;
            walk_inspect_handle(self.root.as_handle(), "", 0, &mut files, &mut total_bytes)?;
            Ok(files)
        }
    }

    /// Read a bounded regular file at relative path `rel` strictly inside this
    /// pinned directory handle without following links or junctions (used for
    /// optional `icon_svg` during pinned inspection).
    pub(super) fn read_rel_file_bounded(&self, rel: &str, max_bytes: usize) -> Option<Vec<u8>> {
        let (dirs, file_name) = split_rel_parts(rel).ok()?;
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            unix_nofollow::read_rel_file_bounded_with_mode_nofollow_checked(
                self.root.as_fd(),
                &dirs,
                file_name,
                max_bytes,
                "file too large",
            )
            .ok()
            .map(|(bytes, _)| bytes)
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            win_nofollow::read_rel_file_bounded_nofollow_checked(
                self.root.as_handle(),
                &dirs,
                file_name,
                max_bytes,
                "file too large",
            )
            .ok()
        }
    }

    /// Read direct regular child file `name` strictly relative to this pinned
    /// directory handle without following symlinks or NTFS junctions. Returns
    /// `Ok(None)` when the file does not exist.
    pub fn read_file_in_root(&self, name: &str) -> Result<Option<Vec<u8>>, String> {
        validate_component(name, "file name")?;
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let name_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(name))
                .map_err(|e| e.to_string())?;
            match unix_nofollow::openat_file_with_mode_nofollow(self.root.as_fd(), &name_cstr) {
                Ok((mut file, _)) => {
                    let mut bytes = Vec::new();
                    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                    Ok(Some(bytes))
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(err.to_string()),
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(name));
            match win_nofollow::open_child_file_nofollow(self.root.as_handle(), &name_u16) {
                Ok(mut file) => {
                    let mut bytes = Vec::new();
                    file.read_to_end(&mut bytes).map_err(|e| e.to_string())?;
                    Ok(Some(bytes))
                }
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(None),
                Err(err) => Err(err.to_string()),
            }
        }
    }

    /// Open a direct child real directory strictly relative to this pinned root
    /// without following symlinks or NTFS junctions.
    pub fn open_child_dir(&self, child: &str) -> Result<Self, OpenChildDirError> {
        validate_component(child, "child directory").map_err(OpenChildDirError::Invalid)?;
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let child_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(child))
                .map_err(|e| OpenChildDirError::Invalid(e.to_string()))?;
            let child_fd = match unix_nofollow::openat_dir_nofollow_classified(
                self.root.as_fd(),
                &child_cstr,
            ) {
                Ok(unix_nofollow::OpenChildDir::RealDir(fd)) => fd,
                Ok(unix_nofollow::OpenChildDir::NotFound) => {
                    return Err(OpenChildDirError::NotFound);
                }
                Ok(unix_nofollow::OpenChildDir::NotDirOrLink) => {
                    return Err(OpenChildDirError::NotDirOrLink);
                }
                Err(err) => return Err(OpenChildDirError::Io(err)),
            };
            let child_id =
                unix_nofollow::fd_identity(child_fd.as_fd()).map_err(OpenChildDirError::Io)?;
            Ok(Self {
                root: std::sync::Arc::new(child_fd),
                root_identity: child_id,
            })
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let child_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(child));
            let child_h = match win_nofollow::open_child_dir_nofollow_classified(
                self.root.as_handle(),
                &child_u16,
            ) {
                Ok(win_nofollow::OpenChildDir::RealDir(h)) => h,
                Ok(win_nofollow::OpenChildDir::NotFound) => {
                    return Err(OpenChildDirError::NotFound);
                }
                Ok(win_nofollow::OpenChildDir::NotDirOrReparse) => {
                    return Err(OpenChildDirError::NotDirOrLink);
                }
                Err(err) => return Err(OpenChildDirError::Io(err)),
            };
            let child_id =
                win_nofollow::handle_identity(child_h.as_handle()).map_err(OpenChildDirError::Io)?;
            Ok(Self {
                root: child_h,
                root_identity: child_id,
            })
        }
    }

    /// Read `zeron-plugin.json` and hash every non-dot regular file strictly
    /// relative to this pinned plugin directory handle without reopening any
    /// pathname or following any symlink/junction, preserving transient vs
    /// permanent error classification.
    pub(super) fn read_plugin_for_signing(&self) -> Result<(Vec<u8>, FileHashes), CacheVerifyError> {
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            fn walk_sign_fd(
                dir_fd: std::os::fd::BorrowedFd<'_>,
                prefix: &str,
                depth: usize,
                manifest: &mut Option<Vec<u8>>,
                files: &mut FileHashes,
                total_bytes: &mut u64,
            ) -> Result<(), CacheVerifyError> {
                if depth > MAX_SNAPSHOT_DEPTH {
                    return Err(CacheVerifyError::Invalid(
                        "Its folder is nested too deeply".into(),
                    ));
                }
                unix_nofollow::for_each_dir_entry_fd(dir_fd, |cname| {
                    let name = cname
                        .to_str()
                        .map_err(|_| {
                            CacheVerifyError::Invalid(
                                "It has a file whose name isn't valid text".into(),
                            )
                        })?;
                    if name.starts_with('.') {
                        return Ok(());
                    }
                    let rel = if prefix.is_empty() {
                        name.to_owned()
                    } else {
                        format!("{prefix}/{name}")
                    };
                    let st = unix_nofollow::lstat_at(dir_fd, cname)
                        .map_err(CacheVerifyError::from_io)?;
                    let kind = st.st_mode as u32 & libc::S_IFMT as u32;
                    if kind == libc::S_IFLNK as u32 {
                        return Err(CacheVerifyError::Invalid(super::files::LINK_ERROR.into()));
                    }
                    if kind == libc::S_IFDIR as u32 {
                        let sub = unix_nofollow::openat_dir_nofollow(dir_fd, cname)
                            .map_err(CacheVerifyError::from_io)?;
                        walk_sign_fd(sub.as_fd(), &rel, depth + 1, manifest, files, total_bytes)?;
                    } else if kind == libc::S_IFREG as u32 {
                        let (mut file, _) =
                            unix_nofollow::openat_file_with_mode_nofollow(dir_fd, cname)
                                .map_err(CacheVerifyError::from_io)?;
                        if rel == MANIFEST_FILE {
                            let bytes = read_bounded_checked(
                                &mut file,
                                MAX_MANIFEST_BYTES,
                                "Its zeron-plugin.json can't be read",
                            )?;
                            *manifest = Some(bytes);
                        } else {
                            if files.len() >= super::files::MAX_FILES {
                                return Err(CacheVerifyError::Invalid(format!(
                                    "It has more than {} files",
                                    super::files::MAX_FILES
                                )));
                            }
                            let digest = hash_file_bounded_checked(
                                &mut file,
                                total_bytes,
                                super::files::MAX_BYTES,
                            )?;
                            files.insert(rel, digest);
                        }
                    }
                    Ok(())
                })
            }
            let mut manifest = None;
            let mut files = FileHashes::new();
            let mut total_bytes = 0u64;
            walk_sign_fd(
                self.root.as_fd(),
                "",
                0,
                &mut manifest,
                &mut files,
                &mut total_bytes,
            )?;
            let manifest_bytes = manifest
                .ok_or_else(|| CacheVerifyError::Invalid("It has no zeron-plugin.json".into()))?;
            Ok((manifest_bytes, files))
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            fn walk_sign_handle(
                dir: std::os::windows::io::BorrowedHandle<'_>,
                prefix: &str,
                depth: usize,
                manifest: &mut Option<Vec<u8>>,
                files: &mut FileHashes,
                total_bytes: &mut u64,
            ) -> Result<(), CacheVerifyError> {
                if depth > MAX_SNAPSHOT_DEPTH {
                    return Err(CacheVerifyError::Invalid(
                        "Its folder is nested too deeply".into(),
                    ));
                }
                win_nofollow::for_each_dir_entry_handle(dir, |name_u16, attrs| {
                    let name = String::from_utf16(name_u16).map_err(|_| {
                        CacheVerifyError::Invalid(
                            "It has a file whose name isn't valid text".into(),
                        )
                    })?;
                    if name.starts_with('.') {
                        return Ok(());
                    }
                    if (attrs & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT)
                        != 0
                    {
                        return Err(CacheVerifyError::Invalid(super::files::LINK_ERROR.into()));
                    }
                    let rel = if prefix.is_empty() {
                        name
                    } else {
                        format!("{prefix}/{name}")
                    };
                    if (attrs & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY)
                        != 0
                    {
                        let sub = match win_nofollow::open_child_dir_nofollow_classified(
                            dir, name_u16,
                        )
                        .map_err(CacheVerifyError::from_io)?
                        {
                            win_nofollow::OpenChildDir::RealDir(h) => h,
                            _ => {
                                return Err(CacheVerifyError::Invalid(
                                    super::files::LINK_ERROR.into(),
                                ));
                            }
                        };
                        walk_sign_handle(
                            sub.as_handle(),
                            &rel,
                            depth + 1,
                            manifest,
                            files,
                            total_bytes,
                        )?;
                    } else {
                        let mut file = win_nofollow::open_child_file_nofollow(dir, name_u16)
                            .map_err(CacheVerifyError::from_io)?;
                        if rel == MANIFEST_FILE {
                            let bytes = read_bounded_checked(
                                &mut file,
                                MAX_MANIFEST_BYTES,
                                "Its zeron-plugin.json can't be read",
                            )?;
                            *manifest = Some(bytes);
                        } else {
                            if files.len() >= super::files::MAX_FILES {
                                return Err(CacheVerifyError::Invalid(format!(
                                    "It has more than {} files",
                                    super::files::MAX_FILES
                                )));
                            }
                            let digest = hash_file_bounded_checked(
                                &mut file,
                                total_bytes,
                                super::files::MAX_BYTES,
                            )?;
                            files.insert(rel, digest);
                        }
                    }
                    Ok(())
                })
            }
            let mut manifest = None;
            let mut files = FileHashes::new();
            let mut total_bytes = 0u64;
            walk_sign_handle(
                self.root.as_handle(),
                "",
                0,
                &mut manifest,
                &mut files,
                &mut total_bytes,
            )?;
            let manifest_bytes = manifest
                .ok_or_else(|| CacheVerifyError::Invalid("It has no zeron-plugin.json".into()))?;
            Ok((manifest_bytes, files))
        }
    }

    /// OS directory identity pinned by this handle.
    pub fn identity(&self) -> DirIdentity {
        self.root_identity
    }

    /// Classify whether `path` currently resolves (without following links) to
    /// the exact same real directory object pinned by this handle.
    pub fn check_root_path(&self, path: &Path) -> RootPathMatch {
        match dir_identity_nofollow(path) {
            Ok(id) if id == self.root_identity => RootPathMatch::Matches,
            Ok(_) => RootPathMatch::DifferentRoot,
            Err(_) => RootPathMatch::Indeterminate,
        }
    }

    /// Whether `path` currently resolves (without following links) to the exact
    /// same real directory object pinned by this handle.
    pub fn root_matches_path(&self, path: &Path) -> bool {
        self.check_root_path(path) == RootPathMatch::Matches
    }

    /// Whether direct child `child` is currently absent inside this pinned root.
    pub fn child_missing(&self, child: &str) -> Result<bool, String> {
        validate_component(child, "child directory")?;
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let child_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(child))
                .map_err(|e| e.to_string())?;
            match unix_nofollow::lstat_at(self.root.as_fd(), &child_cstr) {
                Ok(_) => Ok(false),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(true),
                Err(err) => Err(err.to_string()),
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let child_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(child));
            match win_nofollow::open_child_dir_nofollow_classified(self.root.as_handle(), &child_u16) {
                Ok(win_nofollow::OpenChildDir::NotFound) => Ok(true),
                Ok(_) => Ok(false),
                Err(err) => Err(err.to_string()),
            }
        }
    }

    /// Flush this pinned root directory's metadata on Unix so preceding renames
    /// and unlinks are durably ordered across power loss.
    pub fn sync_root(&self) -> Result<(), String> {
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            unix_nofollow::sync_dir_fd(self.root.as_fd()).map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        {
            Ok(())
        }
    }

    /// Whether direct entry `name` exists (without following links) inside this
    /// pinned root handle.
    pub fn file_exists_in_root(&self, name: &str) -> Result<bool, String> {
        validate_component(name, "file name")?;
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let name_cstr =
                unix_nofollow::cstr_name(std::ffi::OsStr::new(name)).map_err(|e| e.to_string())?;
            match unix_nofollow::lstat_at(self.root.as_fd(), &name_cstr) {
                Ok(_) => Ok(true),
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => Ok(false),
                Err(err) => Err(err.to_string()),
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(name));
            match win_nofollow::open_child_dir_nofollow_classified(self.root.as_handle(), &name_u16)
            {
                Ok(win_nofollow::OpenChildDir::NotFound) => Ok(false),
                Ok(_) => Ok(true),
                Err(err) => Err(err.to_string()),
            }
        }
    }

    /// Atomically write a private file (`0o600` on Unix) directly inside the
    /// pinned `root` handle without reopening any pathname, syncing both the
    /// file and the pinned directory entry before returning.
    pub fn write_private_in_root(&self, name: &str, bytes: &[u8]) -> Result<(), String> {
        self.write_file_in_root_mode_io(name, bytes, 0o600)
            .map_err(|e| e.to_string())
    }

    /// Atomically write a regular file (`0o644` on Unix) directly inside the
    /// pinned `root` handle without reopening any pathname, preserving the raw
    /// `std::io::Error` so callers can classify transient OS errors.
    pub fn write_regular_in_root_io(&self, name: &str, bytes: &[u8]) -> std::io::Result<()> {
        self.write_file_in_root_mode_io(name, bytes, 0o644)
    }

    fn write_file_in_root_mode_io(
        &self,
        name: &str,
        bytes: &[u8],
        #[cfg_attr(not(unix), allow(unused_variables))] unix_mode: u32,
    ) -> std::io::Result<()> {
        validate_component(name, "file name")
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidInput, err))?;
        let temp_name = format!(".{name}.tmp-{}", crate::new_id());
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let temp_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(&temp_name))?;
            let name_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(name))?;
            let mut created_temp = false;
            let mut renamed = false;
            let res = (|| -> std::io::Result<()> {
                unix_nofollow::create_temp_file_mode_at(
                    self.root.as_fd(),
                    &temp_cstr,
                    bytes,
                    unix_mode as libc::mode_t,
                    true,
                    &mut created_temp,
                )?;
                unix_nofollow::rename_at(self.root.as_fd(), &temp_cstr, &name_cstr)?;
                renamed = true;
                unix_nofollow::sync_dir_fd(self.root.as_fd())
            })();
            if res.is_err() && created_temp && !renamed {
                let _ = unix_nofollow::unlink_non_dir_at(self.root.as_fd(), &temp_cstr);
            }
            res
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let temp_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(&temp_name));
            let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(name));
            let res = (|| -> std::io::Result<()> {
                let file_h = win_nofollow::create_private_file_for_rename(
                    self.root.as_handle(),
                    &temp_u16,
                    bytes,
                )?;
                win_nofollow::rename_open_handle(
                    file_h.as_handle(),
                    self.root.as_handle(),
                    &name_u16,
                    true,
                )
            })();
            if res.is_err() {
                let _ = win_nofollow::delete_child_non_dir_or_reparse(
                    self.root.as_handle(),
                    &temp_u16,
                );
            }
            res
        }
    }

    /// Unlink a non-directory file `name` directly inside this pinned root
    /// handle (returns `Ok(())` if already missing) and syncs the directory.
    pub fn unlink_file_in_root(&self, name: &str) -> Result<(), String> {
        validate_component(name, "file name")?;
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let name_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(name))
                .map_err(|e| e.to_string())?;
            unix_nofollow::unlink_non_dir_at(self.root.as_fd(), &name_cstr)
                .map_err(|e| e.to_string())?;
            unix_nofollow::sync_dir_fd(self.root.as_fd()).map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let name_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(name));
            win_nofollow::delete_child_non_dir_or_reparse(self.root.as_handle(), &name_u16)
                .map_err(|e| e.to_string())
        }
    }

    pub fn remove_files_in_child_dir(&self, child_dir: &str, names: &[String]) {
        let Ok(child) = self.open_child_dir(child_dir) else {
            return;
        };
        for name in names {
            let _ = child.unlink_file_in_root(name);
        }
    }

    pub fn has_unexpected_dotfiles_or_empty_dirs(
        &self,
        allowed_root_dotfile: &str,
    ) -> Result<bool, String> {
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            fn walk_fd(
                dir_fd: std::os::fd::BorrowedFd<'_>,
                depth: usize,
                allowed_root_dotfile: &str,
                seen_entries: &mut usize,
            ) -> Result<bool, String> {
                if depth > MAX_SNAPSHOT_DEPTH {
                    return Ok(true);
                }
                let mut entries: Vec<std::ffi::CString> = Vec::new();
                unix_nofollow::for_each_dir_entry_fd(dir_fd, |cname| {
                    *seen_entries = seen_entries.saturating_add(1);
                    if *seen_entries > MAX_SNAPSHOT_ENTRIES {
                        return Err(CacheVerifyError::Invalid("too many entries".into()));
                    }
                    entries.push(cname.to_owned());
                    Ok(())
                })
                .map_err(|_| "folder couldn't be read".to_string())?;
                if depth > 0 && entries.is_empty() {
                    return Ok(true);
                }
                for cname in entries {
                    let Some(name) = cname.to_str().ok() else {
                        return Ok(true);
                    };
                    if name.starts_with('.') {
                        if depth == 0 && name == allowed_root_dotfile {
                            continue;
                        }
                        return Ok(true);
                    }
                    let st = unix_nofollow::lstat_at(dir_fd, &cname).map_err(|e| e.to_string())?;
                    if unix_nofollow::stat_is_dir(&st) {
                        let sub = unix_nofollow::openat_dir_nofollow(dir_fd, &cname)
                            .map_err(|e| e.to_string())?;
                        if walk_fd(sub.as_fd(), depth + 1, allowed_root_dotfile, seen_entries)? {
                            return Ok(true);
                        }
                    }
                }
                Ok(false)
            }
            let mut seen_entries = 0usize;
            walk_fd(self.root.as_fd(), 0, allowed_root_dotfile, &mut seen_entries)
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            fn walk_handle(
                dir: std::os::windows::io::BorrowedHandle<'_>,
                depth: usize,
                allowed_root_dotfile: &str,
                seen_entries: &mut usize,
            ) -> Result<bool, String> {
                if depth > MAX_SNAPSHOT_DEPTH {
                    return Ok(true);
                }
                let mut entries: Vec<(Vec<u16>, u32)> = Vec::new();
                win_nofollow::for_each_dir_entry_handle(dir, |name_u16, attrs| {
                    *seen_entries = seen_entries.saturating_add(1);
                    if *seen_entries > MAX_SNAPSHOT_ENTRIES {
                        return Err(CacheVerifyError::Invalid("too many entries".into()));
                    }
                    entries.push((name_u16.to_vec(), attrs));
                    Ok(())
                })
                .map_err(|_| "folder couldn't be read".to_string())?;
                if depth > 0 && entries.is_empty() {
                    return Ok(true);
                }
                for (name_u16, attrs) in entries {
                    let Ok(name) = String::from_utf16(&name_u16) else {
                        return Ok(true);
                    };
                    if name.starts_with('.') {
                        if depth == 0 && name == allowed_root_dotfile {
                            continue;
                        }
                        return Ok(true);
                    }
                    if (attrs
                        & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_REPARSE_POINT)
                        != 0
                    {
                        return Ok(true);
                    }
                    if (attrs & windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_DIRECTORY)
                        != 0
                    {
                        match win_nofollow::open_child_dir_nofollow_classified(dir, &name_u16)
                            .map_err(|e| e.to_string())?
                        {
                            win_nofollow::OpenChildDir::RealDir(sub) => {
                                if walk_handle(
                                    sub.as_handle(),
                                    depth + 1,
                                    allowed_root_dotfile,
                                    seen_entries,
                                )? {
                                    return Ok(true);
                                }
                            }
                            win_nofollow::OpenChildDir::NotDirOrReparse
                            | win_nofollow::OpenChildDir::NotFound => return Ok(true),
                        }
                    }
                }
                Ok(false)
            }
            let mut seen_entries = 0usize;
            walk_handle(
                self.root.as_handle(),
                0,
                allowed_root_dotfile,
                &mut seen_entries,
            )
        }
    }

    pub fn move_child_dir_to_subdir_if_identity(
        &self,
        child: &str,
        expected: DirIdentity,
        subdir: &str,
        dest_name: &str,
    ) -> Result<bool, String> {
        validate_component(child, "plugin folder name")?;
        validate_component(subdir, "directory name")?;
        validate_component(dest_name, "destination folder name")?;
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let child_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(child))
                .map_err(|e| e.to_string())?;
            let subdir_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(subdir))
                .map_err(|e| e.to_string())?;
            let dest_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(dest_name))
                .map_err(|e| e.to_string())?;
            let child_fd = match unix_nofollow::openat_dir_nofollow(self.root.as_fd(), &child_cstr) {
                Ok(fd) => fd,
                Err(e)
                    if e.kind() == std::io::ErrorKind::NotFound
                        || matches!(e.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR)) =>
                {
                    return Ok(false);
                }
                Err(e) => return Err(e.to_string()),
            };
            let live_id = unix_nofollow::fd_identity(child_fd.as_fd()).map_err(|e| e.to_string())?;
            if live_id != expected {
                return Ok(false);
            }
            let sub_fd = unix_nofollow::ensure_child_dir_nofollow(self.root.as_fd(), &subdir_cstr)
                .map_err(|e| e.to_string())?;
            match unix_nofollow::rename_noreplace_between_dirs(
                self.root.as_fd(),
                &child_cstr,
                sub_fd.as_fd(),
                &dest_cstr,
            ) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
                Err(e) => return Err(e.to_string()),
            }
            drop(child_fd);
            let moved_id =
                unix_nofollow::lstat_identity(sub_fd.as_fd(), &dest_cstr).map_err(|e| e.to_string())?;
            if moved_id != expected {
                let _ = unix_nofollow::rename_noreplace_between_dirs(
                    sub_fd.as_fd(),
                    &dest_cstr,
                    self.root.as_fd(),
                    &child_cstr,
                );
                return Ok(false);
            }
            let _ = unix_nofollow::sync_dir_fd(sub_fd.as_fd());
            let _ = unix_nofollow::sync_dir_fd(self.root.as_fd());
            Ok(true)
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let child_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(child));
            let subdir_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(subdir));
            let dest_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(dest_name));
            let sub_h =
                win_nofollow::ensure_child_dir_nofollow(self.root.as_handle(), &subdir_u16)
                    .map_err(|e| e.to_string())?;
            win_nofollow::rename_child_dir_between_if_identity(
                self.root.as_handle(),
                &child_u16,
                expected,
                sub_h.as_handle(),
                &dest_u16,
            )
            .map_err(|e| e.to_string())
        }
    }

    pub fn move_subdir_entry_to_child(
        &self,
        subdir: &str,
        src_name: &str,
        child: &str,
    ) -> Result<(), String> {
        validate_component(subdir, "directory name")?;
        validate_component(src_name, "source folder name")?;
        validate_component(child, "plugin folder name")?;
        let sub = self
            .open_child_dir(subdir)
            .map_err(|_| "Couldn't open staging folder".to_string())?;
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let src_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(src_name))
                .map_err(|e| e.to_string())?;
            let child_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(child))
                .map_err(|e| e.to_string())?;
            unix_nofollow::rename_noreplace_between_dirs(
                sub.root.as_fd(),
                &src_cstr,
                self.root.as_fd(),
                &child_cstr,
            )
            .map_err(|e| e.to_string())?;
            let _ = unix_nofollow::sync_dir_fd(self.root.as_fd());
            let _ = unix_nofollow::sync_dir_fd(sub.root.as_fd());
            Ok(())
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let src_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(src_name));
            let child_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(child));
            win_nofollow::rename_child_dir_between(
                sub.root.as_handle(),
                &src_u16,
                self.root.as_handle(),
                &child_u16,
            )
            .map_err(|e| e.to_string())
        }
    }

    pub fn remove_child_dir(&self, child: &str) -> Result<(), String> {
        validate_component(child, "folder name")?;
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let child_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(child))
                .map_err(|e| e.to_string())?;
            unix_nofollow::remove_at_nofollow(self.root.as_fd(), &child_cstr)
                .map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let child_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(child));
            win_nofollow::remove_child_nofollow(self.root.as_handle(), &child_u16)
                .map_err(|e| e.to_string())
        }
    }

    pub fn remove_subdir_entry(&self, subdir: &str, name: &str) {
        if let Ok(sub) = self.open_child_dir(subdir) {
            let _ = sub.remove_child_dir(name);
        }
    }
}

/// Handle to a private staged directory tree (`.new-<child>-<id>`) inside a
/// verified real root, pinning BOTH the open `root` handle and the private
/// staging directory handle plus its OS directory identity (`temp_identity`):
/// - On Windows, [`Self::cleanup`] deletes ONLY the exact files and empty
///   subdirectories created by THIS operation via verified open kernel handles
///   (`delete_open_handle`, zero name-resolution TOCTOU).
/// - On Unix, POSIX `unlinkat` cannot atomically verify an inode before
///   unlinking, so [`Self::cleanup`] leaves the private dot-prefixed staging
///   residue untouched rather than risking unlinking a replaced entry.
/// - [`Self::publish`] atomically renames the private staging directory to
///   `child` with no-replace semantics (`RENAME_EXCL` / `RENAME_NOREPLACE` /
///   `ReplaceIfExists = 0`).
/// Live handle to a freshly published plugin directory alongside its pinned
/// parent `root`, allowing post-commit cleanup of the hidden publish marker
/// strictly inside the exact published directory handle after
/// `.state.json.rollback` has been durably cleared.
pub struct PublishedDir {
    root: PinnedRoot,
    #[cfg(unix)]
    dir_handle: std::os::fd::OwnedFd,
    #[cfg(windows)]
    dir_handle: std::os::windows::io::OwnedHandle,
    #[cfg(windows)]
    publish_token_id: Option<DirIdentity>,
}

impl PublishedDir {
    pub fn root(&self) -> &PinnedRoot {
        &self.root
    }

    /// Best-effort remove the hidden per-transaction publish marker strictly
    /// inside this exact published directory handle.
    pub fn clear_publish_token(&self) {
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            if let Ok(token_cstr) =
                unix_nofollow::cstr_name(std::ffi::OsStr::new(PUBLISH_TOKEN_FILE))
            {
                let _ = unix_nofollow::unlink_non_dir_at(self.dir_handle.as_fd(), &token_cstr);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            if let Some(file_id) = self.publish_token_id {
                let token_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(PUBLISH_TOKEN_FILE));
                let _ = win_nofollow::delete_child_with_id(
                    self.dir_handle.as_handle(),
                    &token_u16,
                    file_id,
                    false,
                );
            }
        }
    }
}

pub struct StagedDirTree {
    root: PinnedRoot,
    #[cfg(unix)]
    temp_name: String,
    child: String,
    #[cfg(unix)]
    temp_handle: std::os::fd::OwnedFd,
    #[cfg(windows)]
    temp_handle: std::os::windows::io::OwnedHandle,
    temp_identity: DirIdentity,
    /// Exact subdirectories created inside `temp_handle` by this operation, in
    /// creation order (shallowest first), each pinned to its OS identity.
    #[cfg(windows)]
    created_dirs: Vec<(Vec<String>, DirIdentity)>,
    /// Exact files created inside `temp_handle` by this operation, each pinned
    /// to its OS identity (`(vol, idx)` on Windows).
    #[cfg(windows)]
    created_files: Vec<(Vec<String>, String, DirIdentity)>,
    #[cfg(windows)]
    publish_token_id: Option<DirIdentity>,
}

impl StagedDirTree {
    pub fn root(&self) -> &PinnedRoot {
        &self.root
    }

    pub fn temp_identity(&self) -> DirIdentity {
        self.temp_identity
    }

    pub fn target_missing(&self) -> Result<bool, String> {
        self.root.child_missing(&self.child)
    }

    /// Write the hidden per-transaction publish marker strictly inside the
    /// staged directory handle and sync both the file and staged directory
    /// before the rollback journal is persisted.
    pub fn write_publish_token(&mut self, token: &str) -> Result<(), String> {
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let token_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(PUBLISH_TOKEN_FILE))
                .map_err(|e| e.to_string())?;
            unix_nofollow::create_file_mode_at(
                self.temp_handle.as_fd(),
                &token_cstr,
                token.as_bytes(),
                0o600,
                true,
            )
            .map_err(|e| e.to_string())?;
            unix_nofollow::sync_dir_fd(self.temp_handle.as_fd()).map_err(|e| e.to_string())
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let token_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(PUBLISH_TOKEN_FILE));
            let file_id = win_nofollow::create_writable_file_child_with_id(
                self.temp_handle.as_handle(),
                &token_u16,
                token.as_bytes(),
            )
            .map_err(|e| e.to_string())?;
            self.created_files
                .push((Vec::new(), PUBLISH_TOKEN_FILE.to_owned(), file_id));
            self.publish_token_id = Some(file_id);
            Ok(())
        }
    }

    #[cfg(all(test, unix))]
    pub(crate) fn temp_name(&self) -> &str {
        &self.temp_name
    }

    /// Atomically publish the private staging directory to `self.child` inside
    /// `self.root` with strict no-replace semantics (never replacing an
    /// existing file, symlink, or empty directory). On failure, returns `self`
    /// so the caller can restore `.state.json` and invoke [`Self::cleanup`].
    pub fn publish(self) -> Result<PublishedDir, (Self, CreateDirTreeError)> {
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let temp_cstr = match unix_nofollow::cstr_name(std::ffi::OsStr::new(&self.temp_name)) {
                Ok(c) => c,
                Err(err) => return Err((self, CreateDirTreeError::Failed(err.to_string()))),
            };
            let child_cstr = match unix_nofollow::cstr_name(std::ffi::OsStr::new(&self.child)) {
                Ok(c) => c,
                Err(err) => return Err((self, CreateDirTreeError::Failed(err.to_string()))),
            };
            if unix_nofollow::lstat_identity(self.root.root.as_fd(), &temp_cstr).ok()
                != Some(self.temp_identity)
            {
                return Err((
                    self,
                    CreateDirTreeError::Failed("staged directory changed before publish".into()),
                ));
            }
            match unix_nofollow::rename_noreplace_at(
                self.root.root.as_fd(),
                &temp_cstr,
                &child_cstr,
            ) {
                Ok(()) => {
                    if unix_nofollow::lstat_identity(self.root.root.as_fd(), &child_cstr).ok()
                        == Some(self.temp_identity)
                    {
                        Ok(PublishedDir {
                            root: self.root,
                            dir_handle: self.temp_handle,
                        })
                    } else {
                        Err((
                            self,
                            CreateDirTreeError::Failed(
                                "published directory identity mismatch".into(),
                            ),
                        ))
                    }
                }
                Err(err)
                    if err.kind() == std::io::ErrorKind::AlreadyExists
                        || err.raw_os_error() == Some(libc::ENOTEMPTY) =>
                {
                    Err((self, CreateDirTreeError::AlreadyExists))
                }
                Err(err) => Err((self, CreateDirTreeError::Failed(err.to_string()))),
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let child_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(&self.child));
            match win_nofollow::rename_open_handle(
                self.temp_handle.as_handle(),
                self.root.root.as_handle(),
                &child_u16,
                false,
            ) {
                Ok(()) => Ok(PublishedDir {
                    root: self.root,
                    dir_handle: self.temp_handle,
                    publish_token_id: self.publish_token_id,
                }),
                Err(err) if err.kind() == std::io::ErrorKind::AlreadyExists => {
                    Err((self, CreateDirTreeError::AlreadyExists))
                }
                Err(err) => Err((self, CreateDirTreeError::Failed(err.to_string()))),
            }
        }
    }

    /// Clean up the private staging directory when exact handle-based deletion
    /// is guaranteed (Windows `delete_open_handle`); on Unix, POSIX `unlinkat`
    /// resolves names without atomic inode checks, so we leave the private
    /// dot-prefixed `.new-<child>-<id>` residue untouched rather than risking
    /// deleting a replaced entry.
    pub fn cleanup(self) {
        #[cfg(unix)]
        {
            let _ = self;
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let open_verified_subdir =
                |dirs: &[String]| -> Option<std::os::windows::io::OwnedHandle> {
                    let mut cur: Option<std::os::windows::io::OwnedHandle> = None;
                    let mut prefix: Vec<String> = Vec::with_capacity(dirs.len());
                    for part in dirs {
                        prefix.push(part.clone());
                        let expected_id = self
                            .created_dirs
                            .iter()
                            .find(|(p, _)| p == &prefix)
                            .map(|(_, id)| *id)?;
                        let parent_ref = cur
                            .as_ref()
                            .map_or(self.temp_handle.as_handle(), |h| h.as_handle());
                        let part_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(part));
                        let next = match win_nofollow::open_child_dir_nofollow_classified(
                            parent_ref, &part_u16,
                        ) {
                            Ok(win_nofollow::OpenChildDir::RealDir(h)) => h,
                            _ => return None,
                        };
                        if win_nofollow::handle_identity(next.as_handle()).ok() != Some(expected_id)
                        {
                            return None;
                        }
                        cur = Some(next);
                    }
                    cur
                };
            for (dirs, file_name, file_id) in &self.created_files {
                let parent_owned = if dirs.is_empty() {
                    None
                } else {
                    let Some(h) = open_verified_subdir(dirs) else {
                        continue;
                    };
                    Some(h)
                };
                let parent_ref = parent_owned
                    .as_ref()
                    .map_or(self.temp_handle.as_handle(), |h| h.as_handle());
                let file_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(file_name));
                let _ = win_nofollow::delete_child_with_id(parent_ref, &file_u16, *file_id, false);
            }
            for (dirs, dir_id) in self.created_dirs.iter().rev() {
                let Some((last, parent_dirs)) = dirs.split_last() else {
                    continue;
                };
                let parent_owned = if parent_dirs.is_empty() {
                    None
                } else {
                    let Some(h) = open_verified_subdir(parent_dirs) else {
                        continue;
                    };
                    Some(h)
                };
                let parent_ref = parent_owned
                    .as_ref()
                    .map_or(self.temp_handle.as_handle(), |h| h.as_handle());
                let last_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(last));
                let _ = win_nofollow::delete_child_with_id(parent_ref, &last_u16, *dir_id, true);
            }
            let _ = win_nofollow::delete_open_handle(self.temp_handle, 0);
        }
    }
}

/// Error returned by [`stage_dir_tree_nofollow`] and [`create_dir_tree_nofollow`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CreateDirTreeError {
    RootUnavailable,
    AlreadyExists,
    Failed(String),
}

/// Stage a brand-new child directory tree inside a private `.new-<child>-<id>`
/// directory relative to a verified nofollow handle on `root_dir`, without yet
/// publishing `child`. Syncs staged files and directories on Unix so recovery
/// after a power loss sees durable manifest contents if published.
pub fn stage_dir_tree_nofollow(
    root_dir: &Path,
    child: &str,
    files: &[(&str, &[u8])],
) -> Result<StagedDirTree, CreateDirTreeError> {
    validate_component(child, "child directory").map_err(CreateDirTreeError::Failed)?;
    let mut parsed: Vec<(Vec<&str>, &str, &[u8])> = Vec::with_capacity(files.len());
    for (rel, bytes) in files {
        let (dirs, file_name) = split_rel_parts(rel).map_err(CreateDirTreeError::Failed)?;
        parsed.push((dirs, file_name, bytes));
    }
    let temp_name = format!(".new-{child}-{}", crate::new_id());

    #[cfg(unix)]
    {
        use std::collections::HashMap;
        use std::os::fd::AsFd as _;
        let root_fd = unix_nofollow::open_dir_nofollow(root_dir)
            .map_err(|_| CreateDirTreeError::RootUnavailable)?;
        let root_identity = unix_nofollow::fd_identity(root_fd.as_fd())
            .map_err(|_| CreateDirTreeError::RootUnavailable)?;
        let child_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(child))
            .map_err(|e| CreateDirTreeError::Failed(e.to_string()))?;
        if unix_nofollow::lstat_at(root_fd.as_fd(), &child_cstr).is_ok() {
            return Err(CreateDirTreeError::AlreadyExists);
        }
        let temp_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(&temp_name))
            .map_err(|e| CreateDirTreeError::Failed(e.to_string()))?;
        match unix_nofollow::mkdir_excl_at(root_fd.as_fd(), &temp_cstr) {
            Ok(()) => {}
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(CreateDirTreeError::RootUnavailable);
            }
            Err(err) => return Err(CreateDirTreeError::Failed(err.to_string())),
        }
        // Open the newly created private staging directory without following
        // symlinks and confirm it is completely empty before writing anything.
        // Never unlink on failure: if another directory replaced `temp_name`
        // between `mkdirat` and `openat`, we leave it untouched.
        let temp_fd = unix_nofollow::openat_dir_nofollow(root_fd.as_fd(), &temp_cstr)
            .map_err(|err| CreateDirTreeError::Failed(err.to_string()))?;
        let temp_identity = unix_nofollow::fd_identity(temp_fd.as_fd())
            .map_err(|err| CreateDirTreeError::Failed(err.to_string()))?;
        if !unix_nofollow::list_dir_fd(temp_fd.as_fd()).is_ok_and(|entries| entries.is_empty()) {
            return Err(CreateDirTreeError::Failed(
                "private staging directory was not empty".into(),
            ));
        }
        let staged = StagedDirTree {
            root: PinnedRoot {
                root: std::sync::Arc::new(root_fd),
                root_identity,
            },
            temp_name,
            child: child.to_owned(),
            temp_handle: temp_fd,
            temp_identity,
        };
        let mut dir_handles: HashMap<Vec<String>, std::os::fd::OwnedFd> = HashMap::new();
        let write_result = (|| -> std::io::Result<()> {
            for (dirs, file_name, bytes) in parsed {
                let mut path_so_far: Vec<String> = Vec::with_capacity(dirs.len());
                for dir in dirs {
                    let parent_ref = if path_so_far.is_empty() {
                        staged.temp_handle.as_fd()
                    } else {
                        dir_handles[&path_so_far].as_fd()
                    };
                    path_so_far.push(dir.to_owned());
                    if !dir_handles.contains_key(&path_so_far) {
                        let dir_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(dir))?;
                        unix_nofollow::mkdir_excl_at(parent_ref, &dir_cstr)?;
                        let next = unix_nofollow::openat_dir_nofollow(parent_ref, &dir_cstr)?;
                        if !unix_nofollow::list_dir_fd(next.as_fd())
                            .is_ok_and(|entries| entries.is_empty())
                        {
                            return Err(std::io::Error::other(
                                "staged subdirectory was not empty",
                            ));
                        }
                        dir_handles.insert(path_so_far.clone(), next);
                    }
                }
                let parent_ref = if path_so_far.is_empty() {
                    staged.temp_handle.as_fd()
                } else {
                    dir_handles[&path_so_far].as_fd()
                };
                let file_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(file_name))?;
                unix_nofollow::create_file_mode_at(parent_ref, &file_cstr, bytes, 0o644, true)?;
            }
            for sub_fd in dir_handles.values() {
                unix_nofollow::sync_dir_fd(sub_fd.as_fd())?;
            }
            unix_nofollow::sync_dir_fd(staged.temp_handle.as_fd())
        })();
        drop(dir_handles);
        if let Err(err) = write_result {
            staged.cleanup();
            return Err(CreateDirTreeError::Failed(err.to_string()));
        }
        Ok(staged)
    }
    #[cfg(windows)]
    {
        use std::collections::HashMap;
        use std::os::windows::io::AsHandle as _;
        let root_h = win_nofollow::open_dir_nofollow(root_dir)
            .map_err(|_| CreateDirTreeError::RootUnavailable)?;
        let root_identity = win_nofollow::handle_identity(root_h.as_handle())
            .map_err(|_| CreateDirTreeError::RootUnavailable)?;
        let child_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(child));
        match win_nofollow::open_child_dir_nofollow_classified(root_h.as_handle(), &child_u16) {
            Ok(win_nofollow::OpenChildDir::NotFound) => {}
            Ok(_) => return Err(CreateDirTreeError::AlreadyExists),
            Err(_) => {}
        }
        let temp_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(&temp_name));
        let temp_h = match win_nofollow::create_child_dir_for_rename(root_h.as_handle(), &temp_u16)
        {
            Ok(h) => h,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                return Err(CreateDirTreeError::RootUnavailable);
            }
            Err(err) => return Err(CreateDirTreeError::Failed(err.to_string())),
        };
        let temp_identity = match win_nofollow::handle_identity(temp_h.as_handle()) {
            Ok(id) => id,
            Err(err) => {
                let _ = win_nofollow::delete_open_handle(temp_h, 0);
                return Err(CreateDirTreeError::Failed(err.to_string()));
            }
        };
        let mut staged = StagedDirTree {
            root: PinnedRoot {
                root: root_h,
                root_identity,
            },
            child: child.to_owned(),
            temp_handle: temp_h,
            temp_identity,
            created_dirs: Vec::new(),
            created_files: Vec::new(),
            publish_token_id: None,
        };
        let mut dir_handles: HashMap<Vec<String>, std::os::windows::io::OwnedHandle> =
            HashMap::new();
        let write_result = (|| -> std::io::Result<()> {
            for (dirs, file_name, bytes) in parsed {
                let mut path_so_far: Vec<String> = Vec::with_capacity(dirs.len());
                for dir in dirs {
                    let parent_ref = if path_so_far.is_empty() {
                        staged.temp_handle.as_handle()
                    } else {
                        dir_handles[&path_so_far].as_handle()
                    };
                    path_so_far.push(dir.to_owned());
                    if !dir_handles.contains_key(&path_so_far) {
                        let dir_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(dir));
                        let next = win_nofollow::create_child_dir_nofollow(parent_ref, &dir_u16)?;
                        let next_id = win_nofollow::handle_identity(next.as_handle())?;
                        staged.created_dirs.push((path_so_far.clone(), next_id));
                        dir_handles.insert(path_so_far.clone(), next);
                    }
                }
                let parent_ref = if path_so_far.is_empty() {
                    staged.temp_handle.as_handle()
                } else {
                    dir_handles[&path_so_far].as_handle()
                };
                let file_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(file_name));
                let file_id =
                    win_nofollow::create_writable_file_child_with_id(parent_ref, &file_u16, bytes)?;
                staged
                    .created_files
                    .push((path_so_far, file_name.to_owned(), file_id));
            }
            Ok(())
        })();
        drop(dir_handles);
        if let Err(err) = write_result {
            staged.cleanup();
            return Err(CreateDirTreeError::Failed(err.to_string()));
        }
        Ok(staged)
    }
}

/// Create, populate, and atomically publish a brand-new child directory `child`
/// inside an ALREADY-EXISTING real `root_dir`, strictly via
/// [`stage_dir_tree_nofollow`] + [`StagedDirTree::publish`].
pub fn create_dir_tree_nofollow(
    root_dir: &Path,
    child: &str,
    files: &[(&str, &[u8])],
) -> Result<(), CreateDirTreeError> {
    let staged = stage_dir_tree_nofollow(root_dir, child, files)?;
    match staged.publish() {
        Ok(_root) => Ok(()),
        Err((staged, err)) => {
            staged.cleanup();
            Err(err)
        }
    }
}

/// Make `<id>/<hash16>/` from the plugin's folder unless it's already there.
/// Copies into a temp dir strictly relative to held directory handles, verifies
/// the completed temp dir through that same handle, and publishes it via a
/// handle-relative rename: a snapshot is never modified once it exists.
pub fn ensure(
    plugins_dir: &Path,
    id: &str,
    source: &Path,
    hash: &str,
    manifest_bytes: &[u8],
    files: &FileHashes,
) -> Result<PathBuf, String> {
    ensure_checked(plugins_dir, id, source, hash, manifest_bytes, files)
        .map_err(EnsureError::into_string)
}

/// Like [`ensure`], returning [`EnsureError::Transient`] when verification or
/// snapshot creation fails due to a transient OS read/lock error so callers can
/// schedule a bounded retry rescan.
pub fn ensure_checked(
    plugins_dir: &Path,
    id: &str,
    source: &Path,
    hash: &str,
    manifest_bytes: &[u8],
    files: &FileHashes,
) -> Result<PathBuf, EnsureError> {
    ensure_checked_with_handles(None, plugins_dir, id, None, source, hash, manifest_bytes, files)
}

/// Like [`ensure_checked`], operating strictly through the already-pinned
/// `plugins_root` handle (and `source_pinned` when supplied, for user plugins)
/// without reopening `plugins_dir` or the plugin source folder by pathname.
#[allow(clippy::too_many_arguments)]
pub fn ensure_checked_in_pinned(
    plugins_root: &PinnedRoot,
    plugins_dir: &Path,
    id: &str,
    source_pinned: Option<&PinnedRoot>,
    source: &Path,
    hash: &str,
    manifest_bytes: &[u8],
    files: &FileHashes,
) -> Result<PathBuf, EnsureError> {
    ensure_checked_with_handles(
        Some(plugins_root),
        plugins_dir,
        id,
        source_pinned,
        source,
        hash,
        manifest_bytes,
        files,
    )
}

#[allow(clippy::too_many_arguments)]
fn ensure_checked_with_handles(
    plugins_root: Option<&PinnedRoot>,
    plugins_dir: &Path,
    id: &str,
    source_pinned: Option<&PinnedRoot>,
    source: &Path,
    hash: &str,
    manifest_bytes: &[u8],
    files: &FileHashes,
) -> Result<PathBuf, EnsureError> {
    let hash_dir = &hash[..hash.len().min(16)];
    validate_component(id, "plugin id").map_err(EnsureError::Failed)?;
    validate_component(hash_dir, "snapshot hash").map_err(EnsureError::Failed)?;
    let target = snapshot_dir(plugins_dir, id, hash);
    let temp_name = format!(".tmp-{}", crate::new_id());

    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let loaded_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(LOADED_DIR))
            .map_err(|e| EnsureError::Failed(e.to_string()))?;
        let id_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(id))
            .map_err(|e| EnsureError::Failed(e.to_string()))?;
        let hash_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(hash_dir))
            .map_err(|e| EnsureError::Failed(e.to_string()))?;
        let temp_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(&temp_name))
            .map_err(|e| EnsureError::Failed(e.to_string()))?;
        let manifest_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(MANIFEST_FILE))
            .map_err(|e| EnsureError::Failed(e.to_string()))?;

        let owned_plugins_fd;
        let plugins_fd = match plugins_root {
            Some(root) => root.root.as_fd(),
            None => {
                owned_plugins_fd =
                    unix_nofollow::open_dir_nofollow(plugins_dir).map_err(EnsureError::from_io)?;
                owned_plugins_fd.as_fd()
            }
        };
        let loaded_fd = unix_nofollow::ensure_child_dir_nofollow(plugins_fd, &loaded_cstr)
            .map_err(EnsureError::from_io)?;
        let id_fd = unix_nofollow::ensure_child_dir_nofollow(loaded_fd.as_fd(), &id_cstr)
            .map_err(EnsureError::from_io)?;

        match unix_nofollow::openat_dir_nofollow_classified(id_fd.as_fd(), &hash_cstr)
            .map_err(EnsureError::from_io)?
        {
            unix_nofollow::OpenChildDir::RealDir(existing) => {
                let verify_res = match source_pinned {
                    Some(src) => unix_nofollow::verify_fd_with_source_exec_fd(
                        existing.as_fd(),
                        src.root.as_fd(),
                        manifest_bytes,
                        files,
                    ),
                    None => unix_nofollow::verify_fd_with_source_exec(
                        existing.as_fd(),
                        source,
                        manifest_bytes,
                        files,
                    ),
                };
                match verify_res {
                    Ok(()) => return Ok(target),
                    Err(CacheVerifyError::Transient(why)) => {
                        // Withhold the snapshot path for this scan WITHOUT
                        // deleting/quarantining the cached directory so it can
                        // recover once the transient read lock clears.
                        return Err(EnsureError::Transient(why));
                    }
                    Err(CacheVerifyError::Invalid(why)) => {
                        tracing::warn!(plugin = %id, %why, "plugins: a snapshot didn't match what it should hold; made again");
                        drop(existing);
                        unix_nofollow::remove_or_quarantine_at_nofollow(id_fd.as_fd(), &hash_cstr)
                            .map_err(EnsureError::from_io)?;
                    }
                }
            }
            unix_nofollow::OpenChildDir::NotDirOrLink => {
                unix_nofollow::unlink_non_dir_at(id_fd.as_fd(), &hash_cstr)
                    .map_err(EnsureError::from_io)?;
            }
            unix_nofollow::OpenChildDir::NotFound => {}
        }

        let owned_source_fd;
        let source_fd = match source_pinned {
            Some(src) => src.root.as_fd(),
            None => {
                owned_source_fd =
                    unix_nofollow::open_dir_nofollow(source).map_err(EnsureError::from_io)?;
                owned_source_fd.as_fd()
            }
        };
        let result = (|| -> Result<(), EnsureError> {
            unix_nofollow::mkdir_at(id_fd.as_fd(), &temp_cstr).map_err(EnsureError::from_io)?;
            let temp_fd = unix_nofollow::openat_dir_nofollow(id_fd.as_fd(), &temp_cstr)
                .map_err(EnsureError::from_io)?;
            let mut copied_bytes = 0u64;
            let mut expected_exec_modes: HashMap<String, u32> = HashMap::with_capacity(files.len());
            for (rel, expected) in files {
                let _ = zeron_plugin_guard::path::join(source, rel).map_err(EnsureError::Failed)?;
                let (dirs, file_name) = split_rel_parts(rel).map_err(EnsureError::Failed)?;
                let remaining = MAX_SNAPSHOT_BYTES.saturating_sub(copied_bytes);
                let (bytes, src_mode) =
                    unix_nofollow::read_rel_file_bounded_with_mode_nofollow_checked(
                        source_fd,
                        &dirs,
                        file_name,
                        remaining.min(usize::MAX as u64) as usize,
                        "snapshot exceeds size limit",
                    )?;
                copied_bytes = copied_bytes.saturating_add(bytes.len() as u64);
                if &sha256_hex(&bytes) != expected {
                    return Err(EnsureError::Failed(format!(
                        "{rel} changed while it was copied"
                    )));
                }
                let file_cstr = unix_nofollow::cstr_name(std::ffi::OsStr::new(file_name))
                    .map_err(|e| EnsureError::Failed(e.to_string()))?;
                if dirs.is_empty() {
                    unix_nofollow::create_file_readonly_with_source_mode_at(
                        temp_fd.as_fd(),
                        &file_cstr,
                        &bytes,
                        src_mode,
                    )
                    .map_err(EnsureError::from_io)?;
                } else {
                    let sub_fd = unix_nofollow::ensure_rel_dir_at(temp_fd.as_fd(), &dirs)
                        .map_err(EnsureError::from_io)?;
                    unix_nofollow::create_file_readonly_with_source_mode_at(
                        sub_fd.as_fd(),
                        &file_cstr,
                        &bytes,
                        src_mode,
                    )
                    .map_err(EnsureError::from_io)?;
                }
                expected_exec_modes.insert(rel.clone(), src_mode & 0o111);
            }
            if manifest_bytes.len() > MAX_MANIFEST_BYTES {
                return Err(EnsureError::Failed("manifest exceeds size limit".into()));
            }
            unix_nofollow::create_file_readonly_at(temp_fd.as_fd(), &manifest_cstr, manifest_bytes)
                .map_err(EnsureError::from_io)?;
            // Verify the exact staged directory handle (contents, inventory,
            // AND Unix execute bits) before publishing it, and hold `temp_fd`
            // open through publication so we can verify that the published
            // `<hash16>` entry has the exact same `(dev, ino)` identity.
            unix_nofollow::verify_fd_with_expected_exec(
                temp_fd.as_fd(),
                manifest_bytes,
                files,
                &expected_exec_modes,
            )
            .map_err(EnsureError::from)?;
            let temp_id =
                unix_nofollow::fd_identity(temp_fd.as_fd()).map_err(EnsureError::from_io)?;
            if unix_nofollow::lstat_identity(id_fd.as_fd(), &temp_cstr)
                .map_err(EnsureError::from_io)?
                != temp_id
            {
                return Err(EnsureError::Failed(
                    "staged snapshot directory changed before publish".into(),
                ));
            }
            match unix_nofollow::rename_at(id_fd.as_fd(), &temp_cstr, &hash_cstr) {
                Ok(()) => {
                    let published_fd = unix_nofollow::openat_dir_nofollow(id_fd.as_fd(), &hash_cstr)
                        .map_err(EnsureError::from_io)?;
                    let published_id = unix_nofollow::fd_identity(published_fd.as_fd())
                        .map_err(EnsureError::from_io)?;
                    drop(temp_fd);
                    if published_id != temp_id {
                        return Err(EnsureError::Failed(
                            "published snapshot identity changed".into(),
                        ));
                    }
                    Ok(())
                }
                // Another rescan made it first (and it's a real dir under `id_fd`
                // holding exactly the signed files and matching execute bits).
                Err(rename_err) => {
                    drop(temp_fd);
                    match unix_nofollow::openat_dir_nofollow_classified(id_fd.as_fd(), &hash_cstr) {
                        Ok(unix_nofollow::OpenChildDir::RealDir(existing)) => {
                            match unix_nofollow::verify_fd_with_expected_exec(
                                existing.as_fd(),
                                manifest_bytes,
                                files,
                                &expected_exec_modes,
                            ) {
                                Ok(()) => {
                                    let _ =
                                        unix_nofollow::remove_at_nofollow(id_fd.as_fd(), &temp_cstr);
                                    Ok(())
                                }
                                Err(CacheVerifyError::Transient(why)) => {
                                    Err(EnsureError::Transient(why))
                                }
                                Err(CacheVerifyError::Invalid(_)) => {
                                    Err(EnsureError::from_io_or(rename_err, || {
                                        "couldn't publish snapshot".into()
                                    }))
                                }
                            }
                        }
                        Err(err) if zeron_update::is_transient_io_error(&err) => {
                            Err(EnsureError::Transient(err.to_string()))
                        }
                        _ => Err(EnsureError::from_io_or(rename_err, || {
                            "couldn't publish snapshot".into()
                        })),
                    }
                }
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
        let manifest_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(MANIFEST_FILE));

        let owned_plugins_h;
        let plugins_dir_h = match plugins_root {
            Some(root) => root.root.as_handle(),
            None => {
                owned_plugins_h =
                    win_nofollow::open_dir_nofollow(plugins_dir).map_err(EnsureError::from_io)?;
                owned_plugins_h.as_handle()
            }
        };
        let loaded_dir_h =
            win_nofollow::ensure_child_dir_nofollow(plugins_dir_h, &loaded_u16)
                .map_err(EnsureError::from_io)?;
        let id_dir_h = win_nofollow::ensure_child_dir_nofollow(loaded_dir_h.as_handle(), &id_u16)
            .map_err(EnsureError::from_io)?;

        match win_nofollow::open_child_dir_nofollow_classified(id_dir_h.as_handle(), &hash_u16)
            .map_err(EnsureError::from_io)?
        {
            win_nofollow::OpenChildDir::RealDir(existing) => {
                match win_nofollow::verify_handle_checked(
                    existing.as_handle(),
                    manifest_bytes,
                    files,
                ) {
                    Ok(()) => return Ok(target),
                    Err(CacheVerifyError::Transient(why)) => {
                        return Err(EnsureError::Transient(why));
                    }
                    Err(CacheVerifyError::Invalid(why)) => {
                        tracing::warn!(plugin = %id, %why, "plugins: a snapshot didn't match what it should hold; made again");
                        drop(existing);
                        win_nofollow::remove_or_quarantine_child_nofollow(
                            id_dir_h.as_handle(),
                            &hash_u16,
                        )
                        .map_err(EnsureError::from_io)?;
                    }
                }
            }
            win_nofollow::OpenChildDir::NotDirOrReparse => {
                win_nofollow::delete_child_non_dir_or_reparse(id_dir_h.as_handle(), &hash_u16)
                    .map_err(EnsureError::from_io)?;
            }
            win_nofollow::OpenChildDir::NotFound => {}
        }

        let owned_source_h;
        let source_dir_h = match source_pinned {
            Some(src) => src.root.as_handle(),
            None => {
                owned_source_h =
                    win_nofollow::open_dir_nofollow(source).map_err(EnsureError::from_io)?;
                owned_source_h.as_handle()
            }
        };
        let result = (|| -> Result<(), EnsureError> {
            let temp_dir_h = win_nofollow::create_child_dir_for_rename(
                id_dir_h.as_handle(),
                &temp_u16,
            )
            .map_err(EnsureError::from_io)?;
            let mut copied_bytes = 0u64;
            for (rel, expected) in files {
                let _ = zeron_plugin_guard::path::join(source, rel).map_err(EnsureError::Failed)?;
                let (dirs, file_name) = split_rel_parts(rel).map_err(EnsureError::Failed)?;
                let remaining = MAX_SNAPSHOT_BYTES.saturating_sub(copied_bytes);
                let bytes = win_nofollow::read_rel_file_bounded_nofollow_checked(
                    source_dir_h,
                    &dirs,
                    file_name,
                    remaining.min(usize::MAX as u64) as usize,
                    "snapshot exceeds size limit",
                )?;
                copied_bytes = copied_bytes.saturating_add(bytes.len() as u64);
                if &sha256_hex(&bytes) != expected {
                    return Err(EnsureError::Failed(format!(
                        "{rel} changed while it was copied"
                    )));
                }
                let file_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(file_name));
                if dirs.is_empty() {
                    win_nofollow::create_file_readonly_child(
                        temp_dir_h.as_handle(),
                        &file_u16,
                        &bytes,
                    )
                    .map_err(EnsureError::from_io)?;
                } else {
                    let sub_h = win_nofollow::ensure_rel_dir_handle(temp_dir_h.as_handle(), &dirs)
                        .map_err(EnsureError::from_io)?;
                    win_nofollow::create_file_readonly_child(sub_h.as_handle(), &file_u16, &bytes)
                        .map_err(EnsureError::from_io)?;
                }
            }
            if manifest_bytes.len() > MAX_MANIFEST_BYTES {
                return Err(EnsureError::Failed("manifest exceeds size limit".into()));
            }
            win_nofollow::create_file_readonly_child(
                temp_dir_h.as_handle(),
                &manifest_u16,
                manifest_bytes,
            )
            .map_err(EnsureError::from_io)?;
            // Verify the exact staged directory handle before publishing it.
            win_nofollow::verify_handle_checked(temp_dir_h.as_handle(), manifest_bytes, files)
                .map_err(EnsureError::from)?;
            let temp_id = win_nofollow::handle_identity(temp_dir_h.as_handle())
                .map_err(EnsureError::from_io)?;
            // Publish THAT SAME open directory handle relative to `id_dir_h` and
            // confirm the published entry resolves to the exact same file index.
            match win_nofollow::rename_open_handle(
                temp_dir_h.as_handle(),
                id_dir_h.as_handle(),
                &hash_u16,
                false,
            ) {
                Ok(()) => {
                    let published = match win_nofollow::open_child_dir_nofollow_classified(
                        id_dir_h.as_handle(),
                        &hash_u16,
                    )
                    .map_err(EnsureError::from_io)?
                    {
                        win_nofollow::OpenChildDir::RealDir(h) => h,
                        _ => {
                            return Err(EnsureError::Failed(
                                "published snapshot isn't a real folder".into(),
                            ));
                        }
                    };
                    let published_id = win_nofollow::handle_identity(published.as_handle())
                        .map_err(EnsureError::from_io)?;
                    drop(temp_dir_h);
                    if published_id != temp_id {
                        return Err(EnsureError::Failed(
                            "published snapshot identity changed".into(),
                        ));
                    }
                    Ok(())
                }
                // Another rescan made it first (and it's a real dir under `id_dir_h`
                // holding exactly the signed files).
                Err(rename_err) => {
                    drop(temp_dir_h);
                    match win_nofollow::open_child_dir_nofollow_classified(
                        id_dir_h.as_handle(),
                        &hash_u16,
                    ) {
                        Ok(win_nofollow::OpenChildDir::RealDir(existing)) => {
                            match win_nofollow::verify_handle_checked(
                                existing.as_handle(),
                                manifest_bytes,
                                files,
                            ) {
                                Ok(()) => {
                                    let _ = win_nofollow::remove_child_nofollow(
                                        id_dir_h.as_handle(),
                                        &temp_u16,
                                    );
                                    Ok(())
                                }
                                Err(CacheVerifyError::Transient(why)) => {
                                    Err(EnsureError::Transient(why))
                                }
                                Err(CacheVerifyError::Invalid(_)) => {
                                    Err(EnsureError::from_io_or(rename_err, || {
                                        "couldn't publish snapshot".into()
                                    }))
                                }
                            }
                        }
                        Err(err) if zeron_update::is_transient_io_error(&err) => {
                            Err(EnsureError::Transient(err.to_string()))
                        }
                        _ => Err(EnsureError::from_io_or(rename_err, || {
                            "couldn't publish snapshot".into()
                        })),
                    }
                }
            }
        })();
        if result.is_err() {
            let _ = win_nofollow::remove_child_nofollow(id_dir_h.as_handle(), &temp_u16);
        }
        result.map(|()| target)
    }
}

/// Parse `<plugins_dir>/.loaded/<id>/<hash16>` and validate each component so
/// even standalone `verify`/`verify_hash` descend strictly handle-by-handle
/// from `plugins_dir` → `.loaded` → `<id>` → `<hash16>` without following any
/// symlink or junction at `.loaded`, `<id>`, or `<hash16>`.
fn split_snapshot_path(dir: &Path) -> Result<(&Path, &str, &str), String> {
    let hash_dir = dir
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "snapshot path has no valid hash folder".to_string())?;
    let id_path = dir
        .parent()
        .ok_or_else(|| "snapshot path has no plugin folder".to_string())?;
    let id = id_path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| "snapshot path has no valid plugin id".to_string())?;
    let loaded_path = id_path
        .parent()
        .ok_or_else(|| "snapshot path has no .loaded parent".to_string())?;
    if loaded_path.file_name().and_then(|n| n.to_str()) != Some(LOADED_DIR) {
        return Err("snapshot path isn't inside .loaded".into());
    }
    let plugins_dir = loaded_path
        .parent()
        .ok_or_else(|| "snapshot path has no plugins root".to_string())?;
    validate_component(id, "plugin id")?;
    validate_component(hash_dir, "snapshot hash")?;
    Ok((plugins_dir, id, hash_dir))
}

/// Whether the snapshot at `dir` (`<plugins>/.loaded/<id>/<hash16>`) holds
/// exactly `files` (each its hash) and `manifest_bytes`, with no link or dot
/// entry anywhere in `.loaded`, `<id>`, `<hash16>`, or its contents.
pub fn verify(dir: &Path, manifest_bytes: &[u8], files: &FileHashes) -> Result<(), String> {
    let (plugins_dir, id, hash_dir) = split_snapshot_path(dir)?;
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let snap_fd = unix_nofollow::open_snapshot_under(plugins_dir, id, hash_dir)?;
        unix_nofollow::verify_fd(snap_fd.as_fd(), manifest_bytes, files)
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let snap_h = win_nofollow::open_snapshot_under(plugins_dir, id, hash_dir)?;
        win_nofollow::verify_handle(snap_h.as_handle(), manifest_bytes, files)
    }
}

/// Whether the snapshot at `dir` (`<plugins>/.loaded/<id>/<hash16>`) is still
/// the version whose content hash is `hash`, returning an anchored
/// [`VerifiedSnapshot`] handle.
pub fn verify_hash(dir: &Path, hash: &str) -> Result<VerifiedSnapshot, String> {
    let (plugins_dir, id, hash_dir) = split_snapshot_path(dir)?;
    if hash_dir != &hash[..hash.len().min(16)] {
        return Err("snapshot folder doesn't match hash".into());
    }
    verify_hash_under(plugins_dir, id, hash)
}

/// Descend handle-by-handle from `plugins_dir` → `.loaded` → `<id>` →
/// `<hash16>` without following any symlink or Windows junction at `.loaded`,
/// `<id>`, `<hash16>`, or inside the snapshot (R25), incrementally hash every
/// file within the plugin size/count budget, verify `content_hash == hash`,
/// and return an anchored [`VerifiedSnapshot`] whose held handle and verified
/// per-file hashes bind every subsequent `.luau` load.
pub fn verify_hash_under(
    plugins_dir: &Path,
    id: &str,
    hash: &str,
) -> Result<VerifiedSnapshot, String> {
    let hash_dir = &hash[..hash.len().min(16)];
    validate_component(id, "plugin id")?;
    validate_component(hash_dir, "snapshot hash")?;
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let snap_fd = unix_nofollow::open_snapshot_under(plugins_dir, id, hash_dir)?;
        let mut walked = WalkedSnapshot::default();
        unix_nofollow::walk_fd(snap_fd.as_fd(), "", 0, &mut walked)
            .map_err(CacheVerifyError::into_string)?;
        let files = check_verified_hash_walk(walked, hash)?;
        Ok(VerifiedSnapshot { dir: snap_fd, files })
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let snap_h = win_nofollow::open_snapshot_under(plugins_dir, id, hash_dir)?;
        let mut walked = WalkedSnapshot::default();
        win_nofollow::walk_handle(snap_h.as_handle(), "", 0, &mut walked)
            .map_err(CacheVerifyError::into_string)?;
        let files = check_verified_hash_walk(walked, hash)?;
        Ok(VerifiedSnapshot { dir: snap_h, files })
    }
}

/// Remove `<plugins>/.loaded/<id>/<hash16>` strictly handle-by-handle from
/// `plugins_dir` without ever following a symlink or junction at `.loaded`,
/// `<id>`, or `<hash16>` (R25). If `.loaded` or `<id>` is not a real
/// directory, does nothing (leaving the next `ensure`/`sweep` to handle it
/// safely).
pub fn remove_under(plugins_dir: &Path, id: &str, hash: &str) {
    let hash_dir = &hash[..hash.len().min(16)];
    if validate_component(id, "plugin id").is_err()
        || validate_component(hash_dir, "snapshot hash").is_err()
    {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::fd::AsFd as _;
        let Ok(loaded_cstr) = unix_nofollow::cstr_name(std::ffi::OsStr::new(LOADED_DIR)) else {
            return;
        };
        let Ok(id_cstr) = unix_nofollow::cstr_name(std::ffi::OsStr::new(id)) else {
            return;
        };
        let Ok(hash_cstr) = unix_nofollow::cstr_name(std::ffi::OsStr::new(hash_dir)) else {
            return;
        };
        let Ok(plugins_fd) = unix_nofollow::open_dir_nofollow(plugins_dir) else {
            return;
        };
        let Ok(loaded_fd) = unix_nofollow::openat_dir_nofollow(plugins_fd.as_fd(), &loaded_cstr)
        else {
            return;
        };
        let Ok(id_fd) = unix_nofollow::openat_dir_nofollow(loaded_fd.as_fd(), &id_cstr) else {
            return;
        };
        let _ = unix_nofollow::remove_at_nofollow(id_fd.as_fd(), &hash_cstr);
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsHandle as _;
        let loaded_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(LOADED_DIR));
        let id_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(id));
        let hash_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(hash_dir));
        let Ok(plugins_h) = win_nofollow::open_dir_nofollow(plugins_dir) else {
            return;
        };
        let Ok(win_nofollow::OpenChildDir::RealDir(loaded_h)) =
            win_nofollow::open_child_dir_nofollow_classified(plugins_h.as_handle(), &loaded_u16)
        else {
            return;
        };
        let Ok(win_nofollow::OpenChildDir::RealDir(id_h)) =
            win_nofollow::open_child_dir_nofollow_classified(loaded_h.as_handle(), &id_u16)
        else {
            return;
        };
        let _ = win_nofollow::remove_child_nofollow(id_h.as_handle(), &hash_u16);
    }
}

#[cfg(unix)]
mod unix_nofollow {
    use std::ffi::{CStr, CString, OsStr};
    use std::io::{self, Write as _};
    use std::os::fd::{AsFd as _, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    use super::{
        CacheVerifyError, DirIdentity, EnsureError, FileHashes, LOADED_DIR, MANIFEST_FILE,
        MAX_MANIFEST_BYTES, MAX_REMOVE_DEPTH, MAX_REMOVE_ENTRIES, MAX_SNAPSHOT_BYTES,
        MAX_SNAPSHOT_DEPTH, MAX_SNAPSHOT_ENTRIES, MAX_SNAPSHOT_FILES, REMOVE_BATCH_SIZE,
        WalkedSnapshot, check_verified_walk, hash_file_bounded_checked, read_bounded_checked,
        split_rel_parts,
    };

    fn clear_errno() {
        #[cfg(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos",
            target_os = "watchos",
            target_os = "visionos",
            target_os = "freebsd"
        ))]
        // SAFETY: returns this thread's `errno` location.
        unsafe {
            *libc::__error() = 0;
        }
        #[cfg(any(target_os = "netbsd", target_os = "openbsd", target_os = "android"))]
        // SAFETY: returns this thread's `errno` location.
        unsafe {
            *libc::__errno() = 0;
        }
        #[cfg(any(
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "emscripten",
            target_os = "hurd",
            target_os = "redox"
        ))]
        // SAFETY: returns this thread's `errno` location.
        unsafe {
            *libc::__errno_location() = 0;
        }
        #[cfg(not(any(
            target_os = "macos",
            target_os = "ios",
            target_os = "tvos",
            target_os = "watchos",
            target_os = "visionos",
            target_os = "freebsd",
            target_os = "netbsd",
            target_os = "openbsd",
            target_os = "android",
            target_os = "linux",
            target_os = "dragonfly",
            target_os = "emscripten",
            target_os = "hurd",
            target_os = "redox"
        )))]
        compile_error!("unsupported Unix target for clear_errno");
    }

    pub(super) fn fd_identity(fd: BorrowedFd<'_>) -> io::Result<DirIdentity> {
        let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: `fd` is valid and `st` is writable.
        if unsafe { libc::fstat(fd.as_raw_fd(), st.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fstat` initialized `st` on success.
        let st = unsafe { st.assume_init() };
        Ok(DirIdentity {
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
        })
    }

    pub(super) fn lstat_identity(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<DirIdentity> {
        let st = lstat_at(dir_fd, name)?;
        Ok(DirIdentity {
            dev: st.st_dev as u64,
            ino: st.st_ino as u64,
        })
    }

    pub(super) fn open_snapshot_under(
        plugins_dir: &Path,
        id: &str,
        hash_dir: &str,
    ) -> Result<OwnedFd, String> {
        let loaded_cstr = cstr_name(OsStr::new(LOADED_DIR)).map_err(|e| e.to_string())?;
        let id_cstr = cstr_name(OsStr::new(id)).map_err(|e| e.to_string())?;
        let hash_cstr = cstr_name(OsStr::new(hash_dir)).map_err(|e| e.to_string())?;
        let plugins_fd = open_dir_nofollow(plugins_dir).map_err(|e| e.to_string())?;
        let loaded_fd = openat_dir_nofollow(plugins_fd.as_fd(), &loaded_cstr)
            .map_err(|e| e.to_string())?;
        let id_fd = openat_dir_nofollow(loaded_fd.as_fd(), &id_cstr)
            .map_err(|e| e.to_string())?;
        openat_dir_nofollow(id_fd.as_fd(), &hash_cstr).map_err(|e| e.to_string())
    }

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

    pub(super) fn openat_file_with_mode_nofollow(
        dir_fd: BorrowedFd<'_>,
        name: &CStr,
    ) -> io::Result<(std::fs::File, u32)> {
        // `O_NONBLOCK` prevents blocking forever if a snapshot file was
        // replaced by a FIFO/named pipe before `fstat` rejects non-regular files.
        let flags = libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;
        // SAFETY: `dir_fd` is valid and `name` is NUL-terminated.
        let fd = unsafe { libc::openat(dir_fd.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fd` is a newly opened owned descriptor.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut st = std::mem::MaybeUninit::<libc::stat>::zeroed();
        // SAFETY: `owned` is valid and `st` is writable.
        if unsafe { libc::fstat(owned.as_raw_fd(), st.as_mut_ptr()) } != 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `fstat` initialized `st` on success.
        let st = unsafe { st.assume_init() };
        if (st.st_mode as u32 & libc::S_IFMT as u32) != libc::S_IFREG as u32 {
            return Err(io::Error::other("not a regular file"));
        }
        // SAFETY: clear `O_NONBLOCK` now that we know `owned` is a regular file.
        unsafe {
            let cur = libc::fcntl(owned.as_raw_fd(), libc::F_GETFL);
            if cur >= 0 {
                let _ = libc::fcntl(owned.as_raw_fd(), libc::F_SETFL, cur & !libc::O_NONBLOCK);
            }
        }
        Ok((std::fs::File::from(owned), (st.st_mode as u32) & 0o777))
    }

    /// Flush directory metadata to disk (`fsync(dir_fd)`) so preceding file
    /// renames and unlinks are durably ordered across power loss. Propagates
    /// every OS error (including `EINVAL`/`ENOTSUP`) rather than falsely
    /// reporting durability on filesystems that reject directory sync.
    pub(super) fn sync_dir_fd(dir_fd: BorrowedFd<'_>) -> io::Result<()> {
        // SAFETY: `dir_fd` is a valid open directory descriptor.
        if unsafe { libc::fsync(dir_fd.as_raw_fd()) } == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Create a new exclusive (`O_CREAT | O_EXCL | O_NOFOLLOW`) file inside
    /// `dir_fd`, setting `*created = true` immediately upon successful `openat`
    /// so callers managing randomized temporary files can unlink the file if
    /// `write_all`, `sync_all`, or `fchmod` subsequently fails (e.g. `ENOSPC`).
    pub(super) fn create_temp_file_mode_at(
        dir_fd: BorrowedFd<'_>,
        name: &CStr,
        bytes: &[u8],
        mode: libc::mode_t,
        sync: bool,
        created: &mut bool,
    ) -> io::Result<()> {
        let flags = libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
        // SAFETY: `dir_fd` is valid and `name` is NUL-terminated.
        let fd = unsafe { libc::openat(dir_fd.as_raw_fd(), name.as_ptr(), flags, mode as libc::c_uint) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        *created = true;
        // SAFETY: `fd` is a newly created owned descriptor.
        let owned = unsafe { OwnedFd::from_raw_fd(fd) };
        let mut file = std::fs::File::from(owned);
        file.write_all(bytes)?;
        if sync {
            file.sync_all()?;
        }
        // SAFETY: enforce mode bits on the created fd regardless of umask.
        if unsafe { libc::fchmod(file.as_raw_fd(), mode) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    pub(super) fn create_file_mode_at(
        dir_fd: BorrowedFd<'_>,
        name: &CStr,
        bytes: &[u8],
        mode: libc::mode_t,
        sync: bool,
    ) -> io::Result<()> {
        let mut created = false;
        create_temp_file_mode_at(dir_fd, name, bytes, mode, sync, &mut created)
    }

    pub(super) fn create_file_readonly_at(
        dir_fd: BorrowedFd<'_>,
        name: &CStr,
        bytes: &[u8],
    ) -> io::Result<()> {
        create_file_mode_at(dir_fd, name, bytes, 0o444, false)
    }

    /// Create a read-only snapshot file preserving the opened source file's
    /// execute bits (`0o111`) while stripping all write and special bits.
    pub(super) fn create_file_readonly_with_source_mode_at(
        dir_fd: BorrowedFd<'_>,
        name: &CStr,
        bytes: &[u8],
        source_mode: u32,
    ) -> io::Result<()> {
        let mode = ((source_mode & 0o111) | 0o444) as libc::mode_t;
        create_file_mode_at(dir_fd, name, bytes, mode, false)
    }

    /// Create/open each subdirectory component in `dirs` strictly relative to
    /// `root_fd`, refusing symlinks or non-directories.
    pub(super) fn ensure_rel_dir_at(root_fd: BorrowedFd<'_>, dirs: &[&str]) -> io::Result<OwnedFd> {
        let mut current: Option<OwnedFd> = None;
        for part in dirs {
            let cpart = cstr_name(OsStr::new(part))?;
            let parent = current.as_ref().map_or(root_fd, |fd| fd.as_fd());
            mkdir_at(parent, &cpart)?;
            let next = openat_dir_nofollow(parent, &cpart)?;
            current = Some(next);
        }
        current.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty directory path"))
    }

    /// Read a regular file at `dirs/file_name` relative to `source_fd` without
    /// following any symlink at any component, enforcing `max_bytes` and
    /// returning both its bytes and its `fstat` permission mode (`st_mode & 0o777`).
    pub(super) fn read_rel_file_bounded_with_mode_nofollow_checked(
        source_fd: BorrowedFd<'_>,
        dirs: &[&str],
        file_name: &str,
        max_bytes: usize,
        too_big_msg: &str,
    ) -> Result<(Vec<u8>, u32), EnsureError> {
        let mut current: Option<OwnedFd> = None;
        for part in dirs {
            let cpart = cstr_name(OsStr::new(part))
                .map_err(|e| EnsureError::Failed(e.to_string()))?;
            let parent = current.as_ref().map_or(source_fd, |fd| fd.as_fd());
            let next = openat_dir_nofollow(parent, &cpart)
                .map_err(|err| EnsureError::from_io_or(err, || format!("{file_name} changed")))?;
            current = Some(next);
        }
        let parent = current.as_ref().map_or(source_fd, |fd| fd.as_fd());
        let cfile = cstr_name(OsStr::new(file_name))
            .map_err(|e| EnsureError::Failed(e.to_string()))?;
        let (mut file, mode) = openat_file_with_mode_nofollow(parent, &cfile)
            .map_err(|err| EnsureError::from_io_or(err, || format!("{file_name} changed")))?;
        let bytes = read_bounded_checked(&mut file, max_bytes, too_big_msg)
            .map_err(EnsureError::from)?;
        Ok((bytes, mode))
    }

    pub(super) fn read_rel_file_bounded_with_mode_nofollow(
        source_fd: BorrowedFd<'_>,
        dirs: &[&str],
        file_name: &str,
        max_bytes: usize,
        too_big_msg: &str,
    ) -> Result<(Vec<u8>, u32), String> {
        read_rel_file_bounded_with_mode_nofollow_checked(
            source_fd,
            dirs,
            file_name,
            max_bytes,
            too_big_msg,
        )
        .map_err(EnsureError::into_string)
    }

    pub(super) fn read_rel_file_bounded_nofollow(
        source_fd: BorrowedFd<'_>,
        dirs: &[&str],
        file_name: &str,
        max_bytes: usize,
        too_big_msg: &str,
    ) -> Result<Vec<u8>, String> {
        read_rel_file_bounded_with_mode_nofollow(source_fd, dirs, file_name, max_bytes, too_big_msg)
            .map(|(bytes, _)| bytes)
    }

    fn rel_file_exec_bits_checked(
        source_fd: BorrowedFd<'_>,
        dirs: &[&str],
        file_name: &str,
    ) -> Result<Option<u32>, String> {
        let mut current: Option<OwnedFd> = None;
        for part in dirs {
            let cpart = cstr_name(OsStr::new(part)).map_err(|e| e.to_string())?;
            let parent = current.as_ref().map_or(source_fd, |fd| fd.as_fd());
            let next = match openat_dir_nofollow(parent, &cpart) {
                Ok(fd) => fd,
                Err(err)
                    if err.kind() == io::ErrorKind::NotFound
                        || zeron_update::is_transient_io_error(&err) =>
                {
                    return Ok(None);
                }
                Err(_) => return Err(format!("{file_name} changed")),
            };
            current = Some(next);
        }
        let parent = current.as_ref().map_or(source_fd, |fd| fd.as_fd());
        let cfile = cstr_name(OsStr::new(file_name)).map_err(|e| e.to_string())?;
        match openat_file_with_mode_nofollow(parent, &cfile) {
            Ok((_, mode)) => Ok(Some(mode & 0o111)),
            Err(err)
                if err.kind() == io::ErrorKind::NotFound
                    || zeron_update::is_transient_io_error(&err) =>
            {
                Ok(None)
            }
            Err(_) => Err(format!("{file_name} changed")),
        }
    }

    /// Walk `dir_fd` strictly via `*at` calls without ever following symlinks,
    /// streaming directory entries one by one and enforcing recursion depth,
    /// total entry count, file count, and total byte budgets before allocating
    /// or descending.
    pub(super) fn walk_fd(
        dir_fd: BorrowedFd<'_>,
        prefix: &str,
        depth: usize,
        out: &mut WalkedSnapshot,
    ) -> Result<(), CacheVerifyError> {
        if depth > MAX_SNAPSHOT_DEPTH {
            return Err(CacheVerifyError::Invalid(
                "snapshot directory depth exceeds limit".into(),
            ));
        }
        for_each_dir_entry_fd(dir_fd, |cname| {
            out.entries_seen = out.entries_seen.saturating_add(1);
            if out.entries_seen > MAX_SNAPSHOT_ENTRIES {
                return Err(CacheVerifyError::Invalid("too many files".into()));
            }
            let name = cname
                .to_str()
                .map_err(|_| CacheVerifyError::Invalid("a name that isn't text".to_string()))?;
            let rel = if prefix.is_empty() {
                name.to_owned()
            } else {
                format!("{prefix}/{name}")
            };
            if name.starts_with('.') {
                return Err(CacheVerifyError::Invalid(format!("{rel} isn't part of it")));
            }
            let st = lstat_at(dir_fd, cname).map_err(CacheVerifyError::from_io)?;
            let kind = st.st_mode as u32 & libc::S_IFMT as u32;
            if kind == libc::S_IFLNK as u32 {
                return Err(CacheVerifyError::Invalid(format!("{rel} isn't part of it")));
            }
            if kind == libc::S_IFDIR as u32 {
                if depth >= MAX_SNAPSHOT_DEPTH {
                    return Err(CacheVerifyError::Invalid(
                        "snapshot directory depth exceeds limit".into(),
                    ));
                }
                let sub = openat_dir_nofollow(dir_fd, cname).map_err(CacheVerifyError::from_io)?;
                walk_fd(sub.as_fd(), &rel, depth + 1, out)?;
            } else if kind == libc::S_IFREG as u32 {
                let (mut file, mode) =
                    openat_file_with_mode_nofollow(dir_fd, cname).map_err(CacheVerifyError::from_io)?;
                if rel == MANIFEST_FILE {
                    let bytes = read_bounded_checked(
                        &mut file,
                        MAX_MANIFEST_BYTES,
                        "manifest exceeds size limit",
                    )?;
                    out.manifest = Some(bytes);
                } else {
                    if out.files.len() >= MAX_SNAPSHOT_FILES {
                        return Err(CacheVerifyError::Invalid("too many files".into()));
                    }
                    let digest = hash_file_bounded_checked(
                        &mut file,
                        &mut out.total_bytes,
                        MAX_SNAPSHOT_BYTES,
                    )?;
                    out.file_exec_modes.insert(rel.clone(), mode & 0o111);
                    out.files.insert(rel, digest);
                }
            } else {
                return Err(CacheVerifyError::Invalid(format!("{rel} isn't a file")));
            }
            Ok(())
        })
    }

    pub(super) fn verify_fd(
        dir_fd: BorrowedFd<'_>,
        manifest_bytes: &[u8],
        files: &FileHashes,
    ) -> Result<(), String> {
        let mut walked = WalkedSnapshot::default();
        walk_fd(dir_fd, "", 0, &mut walked).map_err(CacheVerifyError::into_string)?;
        check_verified_walk(walked, manifest_bytes, files)
    }

    /// Verify a staged snapshot's files AND confirm that every file's Unix
    /// execute bits (`0o111`) match `expected_exec_modes` before publishing.
    pub(super) fn verify_fd_with_expected_exec(
        dir_fd: BorrowedFd<'_>,
        manifest_bytes: &[u8],
        files: &FileHashes,
        expected_exec_modes: &std::collections::HashMap<String, u32>,
    ) -> Result<(), CacheVerifyError> {
        let mut walked = WalkedSnapshot::default();
        walk_fd(dir_fd, "", 0, &mut walked)?;
        let exec_modes = std::mem::take(&mut walked.file_exec_modes);
        check_verified_walk(walked, manifest_bytes, files).map_err(CacheVerifyError::Invalid)?;
        for (rel, want_exec) in expected_exec_modes {
            let got_exec = exec_modes.get(rel).copied().unwrap_or(0);
            if got_exec != *want_exec {
                return Err(CacheVerifyError::Invalid(format!(
                    "{rel} execute permissions did not match staged mode"
                )));
            }
        }
        Ok(())
    }

    /// Verify a cached snapshot's files AND confirm that every readable source
    /// file's Unix execute bits (`0o111`) still match (so a snapshot cached
    /// before execute-bit preservation is automatically rebuilt), while:
    /// - returning `CacheVerifyError::Transient` if reading the cached snapshot
    ///   itself hits a transient OS error (preserving the cached directory), and
    /// - preserving an already-verified cached snapshot (`Ok(())`) if reading
    ///   the source hits a transient OS error (`EACCES`/`EMFILE`/`NotFound`).
    pub(super) fn verify_fd_with_source_exec(
        dir_fd: BorrowedFd<'_>,
        source: &Path,
        manifest_bytes: &[u8],
        files: &FileHashes,
    ) -> Result<(), CacheVerifyError> {
        let mut walked = WalkedSnapshot::default();
        walk_fd(dir_fd, "", 0, &mut walked)?;
        let exec_modes = std::mem::take(&mut walked.file_exec_modes);
        check_verified_walk(walked, manifest_bytes, files).map_err(CacheVerifyError::Invalid)?;
        let source_fd = match open_dir_nofollow(source) {
            Ok(fd) => fd,
            Err(err)
                if err.kind() == io::ErrorKind::NotFound
                    || zeron_update::is_transient_io_error(&err) =>
            {
                return Ok(());
            }
            Err(err) => return Err(CacheVerifyError::Invalid(err.to_string())),
        };
        verify_source_exec_bits_against_fd(source_fd.as_fd(), &exec_modes, files)
    }

    pub(super) fn verify_fd_with_source_exec_fd(
        dir_fd: BorrowedFd<'_>,
        source_fd: BorrowedFd<'_>,
        manifest_bytes: &[u8],
        files: &FileHashes,
    ) -> Result<(), CacheVerifyError> {
        let mut walked = WalkedSnapshot::default();
        walk_fd(dir_fd, "", 0, &mut walked)?;
        let exec_modes = std::mem::take(&mut walked.file_exec_modes);
        check_verified_walk(walked, manifest_bytes, files).map_err(CacheVerifyError::Invalid)?;
        verify_source_exec_bits_against_fd(source_fd, &exec_modes, files)
    }

    fn verify_source_exec_bits_against_fd(
        source_fd: BorrowedFd<'_>,
        exec_modes: &std::collections::HashMap<String, u32>,
        files: &FileHashes,
    ) -> Result<(), CacheVerifyError> {
        for rel in files.keys() {
            let (dirs, file_name) = split_rel_parts(rel).map_err(CacheVerifyError::Invalid)?;
            let Some(want_exec) = rel_file_exec_bits_checked(source_fd, &dirs, file_name)
                .map_err(CacheVerifyError::Invalid)?
            else {
                // Indeterminate/transient source read error: preserve the
                // content-verified cached snapshot rather than deleting it and
                // failing to rebuild from an unreadable source.
                continue;
            };
            let got_exec = exec_modes.get(rel).copied().unwrap_or(0);
            if got_exec != want_exec {
                return Err(CacheVerifyError::Invalid(format!(
                    "{rel} execute permissions changed"
                )));
            }
        }
        Ok(())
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

    pub(super) fn mkdir_excl_at(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<()> {
        // SAFETY: `dir_fd` is valid and `name` is NUL-terminated.
        let rc = unsafe { libc::mkdirat(dir_fd.as_raw_fd(), name.as_ptr(), 0o755) };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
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
        rename_between_dirs(dir_fd, from, dir_fd, to)
    }

    pub(super) fn rename_between_dirs(
        from_dir: BorrowedFd<'_>,
        from: &CStr,
        to_dir: BorrowedFd<'_>,
        to: &CStr,
    ) -> io::Result<()> {
        // SAFETY: `from_dir` and `to_dir` are valid directory fds and `from`/`to` are NUL-terminated.
        let rc = unsafe {
            libc::renameat(
                from_dir.as_raw_fd(),
                from.as_ptr(),
                to_dir.as_raw_fd(),
                to.as_ptr(),
            )
        };
        if rc == 0 {
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }

    /// Rename `from` inside `from_dir` to `to` inside `to_dir` without replacing
    /// an existing destination (`RENAME_EXCL` on macOS, `RENAME_NOREPLACE` on Linux).
    pub(super) fn rename_noreplace_between_dirs(
        from_dir: BorrowedFd<'_>,
        from: &CStr,
        to_dir: BorrowedFd<'_>,
        to: &CStr,
    ) -> io::Result<()> {
        #[cfg(target_os = "macos")]
        {
            // SAFETY: `from_dir`/`to_dir` are open and `from`/`to` are NUL-terminated.
            let rc = unsafe {
                libc::renameatx_np(
                    from_dir.as_raw_fd(),
                    from.as_ptr(),
                    to_dir.as_raw_fd(),
                    to.as_ptr(),
                    libc::RENAME_EXCL,
                )
            };
            if rc == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        #[cfg(target_os = "linux")]
        {
            // SAFETY: `from_dir`/`to_dir` are open and `from`/`to` are NUL-terminated.
            let rc = unsafe {
                libc::renameat2(
                    from_dir.as_raw_fd(),
                    from.as_ptr(),
                    to_dir.as_raw_fd(),
                    to.as_ptr(),
                    libc::RENAME_NOREPLACE,
                )
            };
            if rc == 0 {
                Ok(())
            } else {
                Err(io::Error::last_os_error())
            }
        }
        #[cfg(not(any(target_os = "macos", target_os = "linux")))]
        {
            let _ = (from_dir, from, to_dir, to);
            Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "atomic no-replace rename is unsupported on this platform",
            ))
        }
    }

    /// Rename `from` to `to` directly inside `dir_fd` without replacing an
    /// existing destination (`RENAME_EXCL` on macOS, `RENAME_NOREPLACE` on Linux).
    pub(super) fn rename_noreplace_at(
        dir_fd: BorrowedFd<'_>,
        from: &CStr,
        to: &CStr,
    ) -> io::Result<()> {
        rename_noreplace_between_dirs(dir_fd, from, dir_fd, to)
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

    struct DirGuard(*mut libc::DIR);

    impl Drop for DirGuard {
        fn drop(&mut self) {
            // SAFETY: `self.0` is a valid open `DIR*` owned by this guard.
            unsafe { libc::closedir(self.0) };
        }
    }

    /// Stream non-`.`/`..` entry names directly from an already-opened directory
    /// fd, stopping early if `visit` returns `Err` and propagating `readdir`
    /// I/O errors rather than treating them as EOF.
    pub(super) fn for_each_dir_entry_fd(
        dir_fd: BorrowedFd<'_>,
        mut visit: impl FnMut(&CStr) -> Result<(), CacheVerifyError>,
    ) -> Result<(), CacheVerifyError> {
        // SAFETY: dup `dir_fd` so `fdopendir`/`closedir` owns its own handle.
        let dup = unsafe { libc::fcntl(dir_fd.as_raw_fd(), libc::F_DUPFD_CLOEXEC, 0) };
        if dup < 0 {
            return Err(CacheVerifyError::from_io(io::Error::last_os_error()));
        }
        // SAFETY: rewind the duplicated directory stream before reading.
        unsafe { libc::lseek(dup, 0, libc::SEEK_SET) };
        // SAFETY: `dup` is a valid directory descriptor; on error we close it.
        let dirp = unsafe { libc::fdopendir(dup) };
        if dirp.is_null() {
            let err = io::Error::last_os_error();
            unsafe { libc::close(dup) };
            return Err(CacheVerifyError::from_io(err));
        }
        let _guard = DirGuard(dirp);
        loop {
            clear_errno();
            // SAFETY: `dirp` is a valid open `DIR*` kept alive by `_guard`.
            let ent = unsafe { libc::readdir(dirp) };
            if ent.is_null() {
                let err = io::Error::last_os_error();
                if err.raw_os_error().is_some_and(|code| code != 0) {
                    return Err(CacheVerifyError::from_io(err));
                }
                break;
            }
            // SAFETY: `d_name` is a NUL-terminated C string within `dirent`.
            let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            if name.to_bytes() != b"." && name.to_bytes() != b".." {
                visit(name)?;
            }
        }
        Ok(())
    }

    /// Read all non-`.`/`..` entry names from an already-opened directory fd,
    /// propagating `readdir` I/O errors rather than treating them as EOF.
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
            clear_errno();
            // SAFETY: `dirp` is a valid open `DIR*`.
            let ent = unsafe { libc::readdir(dirp) };
            if ent.is_null() {
                let err = io::Error::last_os_error();
                if err.raw_os_error().is_some_and(|code| code != 0) {
                    // SAFETY: closes `dirp` and its underlying `dup` descriptor.
                    unsafe { libc::closedir(dirp) };
                    return Err(err);
                }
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

    /// Read at most `max_entries` non-`.`/`..` names from an open directory fd
    /// so recursive deletion never allocates unbounded memory on wide trees.
    fn list_dir_fd_batch(dir_fd: BorrowedFd<'_>, max_entries: usize) -> io::Result<Vec<CString>> {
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
        let _guard = DirGuard(dirp);
        let mut names = Vec::with_capacity(max_entries.min(64));
        while names.len() < max_entries {
            clear_errno();
            // SAFETY: `dirp` is a valid open `DIR*` kept alive by `_guard`.
            let ent = unsafe { libc::readdir(dirp) };
            if ent.is_null() {
                let err = io::Error::last_os_error();
                if err.raw_os_error().is_some_and(|code| code != 0) {
                    return Err(err);
                }
                break;
            }
            // SAFETY: `d_name` is a NUL-terminated C string within `dirent`.
            let name = unsafe { CStr::from_ptr((*ent).d_name.as_ptr()) };
            if name.to_bytes() != b"." && name.to_bytes() != b".." {
                names.push(name.to_owned());
            }
        }
        Ok(names)
    }

    /// Bounded recursive removal under `dir_fd` without ever following a
    /// symlink (R25), streaming directory children in fixed-size batches and
    /// enforcing depth and total-entry budgets.
    fn remove_at_nofollow_bounded(
        dir_fd: BorrowedFd<'_>,
        name: &CStr,
        depth: usize,
        removed: &mut usize,
    ) -> io::Result<()> {
        if depth > MAX_REMOVE_DEPTH {
            return Err(io::Error::other("snapshot directory depth exceeds removal budget"));
        }
        *removed = removed.saturating_add(1);
        if *removed > MAX_REMOVE_ENTRIES {
            return Err(io::Error::other("snapshot directory entries exceed removal budget"));
        }
        let st = match lstat_at(dir_fd, name) {
            Ok(st) => st,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        if !stat_is_dir(&st) {
            return unlink_non_dir_at(dir_fd, name);
        }
        let child_fd = match openat_dir_nofollow(dir_fd, name) {
            Ok(fd) => fd,
            // Swapped to a symlink or non-dir between lstat and openat: unlink
            // the link itself rather than following it.
            Err(e) if matches!(e.raw_os_error(), Some(libc::ELOOP) | Some(libc::ENOTDIR)) => {
                return unlink_non_dir_at(dir_fd, name);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(e),
        };
        loop {
            let batch = list_dir_fd_batch(child_fd.as_fd(), REMOVE_BATCH_SIZE)?;
            if batch.is_empty() {
                break;
            }
            for entry in batch {
                remove_at_nofollow_bounded(child_fd.as_fd(), &entry, depth + 1, removed)?;
            }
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

    pub(super) fn remove_at_nofollow(dir_fd: BorrowedFd<'_>, name: &CStr) -> io::Result<()> {
        let mut removed = 0usize;
        remove_at_nofollow_bounded(dir_fd, name, 0, &mut removed)
    }

    /// Remove an invalid snapshot within bounded depth/entry limits; if it
    /// exceeds the budget (or cannot be emptied inline), atomically quarantine
    /// it via a handle-relative rename inside `dir_fd` so snapshot publication
    /// never exhausts memory/FDs or stalls `scan_lock`.
    pub(super) fn remove_or_quarantine_at_nofollow(
        dir_fd: BorrowedFd<'_>,
        name: &CStr,
    ) -> io::Result<()> {
        match remove_at_nofollow(dir_fd, name) {
            Ok(()) => Ok(()),
            Err(err) => {
                let quarantine = format!(".broken-{}", crate::new_id());
                let quarantine_cstr = cstr_name(OsStr::new(&quarantine))?;
                match rename_at(dir_fd, name, &quarantine_cstr) {
                    Ok(()) => Ok(()),
                    Err(_) => Err(err),
                }
            }
        }
    }

    pub(super) fn unlink_dir_at(dir_fd: BorrowedFd<'_>, name: &CStr) {
        // SAFETY: valid `dir_fd` and NUL-terminated `name`.
        let _ = unsafe { libc::unlinkat(dir_fd.as_raw_fd(), name.as_ptr(), libc::AT_REMOVEDIR) };
    }
}

#[cfg(windows)]
mod win_nofollow {
    use std::ffi::OsStr;
    use std::io::{self, Write as _};
    use std::os::windows::ffi::OsStrExt as _;
    use std::os::windows::io::{
        AsHandle as _, AsRawHandle as _, BorrowedHandle, FromRawHandle as _, OwnedHandle,
    };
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
        FILE_READ_ATTRIBUTES, FILE_READ_DATA, FILE_SHARE_DELETE, FILE_SHARE_READ,
        FILE_SHARE_WRITE, FILE_WRITE_ATTRIBUTES, FILE_WRITE_DATA, FileBasicInfo,
        FileDispositionInfo, FileDispositionInfoEx, FileIdBothDirectoryInfo,
        FileIdBothDirectoryRestartInfo, GetFileInformationByHandle, GetFileInformationByHandleEx,
        OPEN_EXISTING, SYNCHRONIZE, SetFileInformationByHandle,
    };

    use super::{
        CacheVerifyError, DirIdentity, EnsureError, FileHashes, LOADED_DIR, MANIFEST_FILE,
        MAX_MANIFEST_BYTES, MAX_REMOVE_DEPTH, MAX_REMOVE_ENTRIES, MAX_SNAPSHOT_BYTES,
        MAX_SNAPSHOT_DEPTH, MAX_SNAPSHOT_ENTRIES, MAX_SNAPSHOT_FILES, REMOVE_BATCH_SIZE,
        WalkedSnapshot, check_verified_walk, hash_file_bounded_checked, read_bounded_checked,
    };

    const OBJ_DONT_REPARSE: u32 = 0x0000_1000;
    const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
    const FILE_CREATE: u32 = 0x0000_0002;
    const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
    const FILE_NON_DIRECTORY_FILE: u32 = 0x0000_0040;
    const FILE_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_RENAME_INFORMATION_CLASS: u32 = 10;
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

    #[repr(C)]
    struct FileRenameInformation {
        replace_if_exists: u8,
        root_directory: HANDLE,
        file_name_length: u32,
        file_name: [u16; 1],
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
        fn NtSetInformationFile(
            file_handle: HANDLE,
            io_status_block: *mut IoStatusBlock,
            file_information: *const core::ffi::c_void,
            length: u32,
            file_information_class: u32,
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
        pub(super) name: Option<String>,
        pub(super) attrs: u32,
        pub(super) reparse_tag: u32,
        pub(super) mtime: Option<SystemTime>,
    }

    const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
    const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

    pub(super) fn encode_name(name: &OsStr) -> Vec<u16> {
        name.encode_wide().collect()
    }

    pub(super) fn attrs_is_real_dir(attrs: u32) -> bool {
        (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0
    }

    pub(super) fn attrs_is_dir_or_link(attrs: u32, reparse_tag: u32) -> bool {
        (attrs & FILE_ATTRIBUTE_DIRECTORY) != 0
            || ((attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0
                && matches!(
                    reparse_tag,
                    IO_REPARSE_TAG_SYMLINK | IO_REPARSE_TAG_MOUNT_POINT
                ))
    }

    fn attrs_is_real_file(attrs: u32) -> bool {
        (attrs & FILE_ATTRIBUTE_DIRECTORY) == 0 && (attrs & FILE_ATTRIBUTE_REPARSE_POINT) == 0
    }

    fn handle_file_info(handle: BorrowedHandle<'_>) -> io::Result<BY_HANDLE_FILE_INFORMATION> {
        let mut info = std::mem::MaybeUninit::<BY_HANDLE_FILE_INFORMATION>::zeroed();
        // SAFETY: `handle` is valid and `info` is writable.
        let ok = unsafe { GetFileInformationByHandle(handle.as_raw_handle(), info.as_mut_ptr()) };
        if ok == 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: `GetFileInformationByHandle` initialized `info` on success.
        Ok(unsafe { info.assume_init() })
    }

    fn handle_attrs(handle: BorrowedHandle<'_>) -> io::Result<u32> {
        Ok(handle_file_info(handle)?.dwFileAttributes)
    }

    pub(super) fn handle_identity(handle: BorrowedHandle<'_>) -> io::Result<DirIdentity> {
        let info = handle_file_info(handle)?;
        Ok(DirIdentity {
            volume_serial: info.dwVolumeSerialNumber,
            index_high: info.nFileIndexHigh,
            index_low: info.nFileIndexLow,
        })
    }

    pub(super) fn open_snapshot_under(
        plugins_dir: &Path,
        id: &str,
        hash_dir: &str,
    ) -> Result<OwnedHandle, String> {
        let loaded_u16 = encode_name(OsStr::new(LOADED_DIR));
        let id_u16 = encode_name(OsStr::new(id));
        let hash_u16 = encode_name(OsStr::new(hash_dir));
        let plugins_h = open_dir_nofollow(plugins_dir).map_err(|e| e.to_string())?;
        let loaded_h = match open_child_dir_nofollow_classified(plugins_h.as_handle(), &loaded_u16)
            .map_err(|e| e.to_string())?
        {
            OpenChildDir::RealDir(h) => h,
            _ => return Err("snapshot root isn't a real folder".into()),
        };
        let id_h = match open_child_dir_nofollow_classified(loaded_h.as_handle(), &id_u16)
            .map_err(|e| e.to_string())?
        {
            OpenChildDir::RealDir(h) => h,
            _ => return Err("plugin snapshot folder isn't a real folder".into()),
        };
        match open_child_dir_nofollow_classified(id_h.as_handle(), &hash_u16)
            .map_err(|e| e.to_string())?
        {
            OpenChildDir::RealDir(h) => Ok(h),
            _ => Err("snapshot isn't a real folder".into()),
        }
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

    fn create_child_nofollow(
        parent: BorrowedHandle<'_>,
        name: &[u16],
        access: u32,
        file_attributes: u32,
        create_options: u32,
    ) -> io::Result<OwnedHandle> {
        static ATTRS: AtomicU32 = AtomicU32::new(OBJ_DONT_REPARSE);
        let byte_len = validate_child_name(name)?;
        let uname = UnicodeString {
            length: byte_len,
            maximum_length: byte_len,
            buffer: name.as_ptr() as *mut u16,
        };
        let share = FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE;
        let options = FILE_OPEN_REPARSE_POINT | create_options;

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
                    file_attributes,
                    share,
                    FILE_CREATE,
                    options,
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
        match try_create(cur) {
            Err(STATUS_INVALID_PARAMETER) if cur == OBJ_DONT_REPARSE => {
                ATTRS.store(0, Ordering::Relaxed);
                try_create(0)
            }
            other => other,
        }
        .map_err(ntstatus_to_io_error)
    }

    /// Create child directory `name` strictly inside `parent` via `NtCreateFile`.
    pub(super) fn create_child_dir_nofollow(
        parent: BorrowedHandle<'_>,
        name: &[u16],
    ) -> io::Result<OwnedHandle> {
        let handle = create_child_nofollow(
            parent,
            name,
            FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_ATTRIBUTE_DIRECTORY,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )?;
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_dir(attrs) {
            return Err(io::Error::other("created child is not a real directory"));
        }
        Ok(handle)
    }

    /// Create a temp child directory with `DELETE` access so the exact same
    /// verified handle can be published atomically via `NtSetInformationFile`.
    pub(super) fn create_child_dir_for_rename(
        parent: BorrowedHandle<'_>,
        name: &[u16],
    ) -> io::Result<OwnedHandle> {
        let handle = create_child_nofollow(
            parent,
            name,
            DELETE | FILE_LIST_DIRECTORY | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_ATTRIBUTE_DIRECTORY,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )?;
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_dir(attrs) {
            return Err(io::Error::other("created child is not a real directory"));
        }
        Ok(handle)
    }

    /// Atomically rename an already-open file or directory handle (`handle`) to
    /// single-component name `to_name` inside `target_parent` (`RootDirectory`)
    /// without resolving any pathname. Retries briefly on transient sharing /
    /// access locks (e.g. Windows Defender scanning newly created files).
    pub(super) fn rename_open_handle(
        handle: BorrowedHandle<'_>,
        target_parent: BorrowedHandle<'_>,
        to_name: &[u16],
        replace_if_exists: bool,
    ) -> io::Result<()> {
        let byte_len = validate_child_name(to_name)?;
        let name_offset = std::mem::offset_of!(FileRenameInformation, file_name);
        let info_len = (name_offset + (byte_len as usize))
            .max(std::mem::size_of::<FileRenameInformation>());
        let words = info_len.div_ceil(std::mem::size_of::<u64>());
        let mut buf = vec![0u64; words];
        // SAFETY: `buf` is 8-byte aligned and sized to hold `FileRenameInformation` + `to_name`.
        unsafe {
            let hdr = buf.as_mut_ptr() as *mut FileRenameInformation;
            (*hdr).replace_if_exists = u8::from(replace_if_exists);
            (*hdr).root_directory = target_parent.as_raw_handle();
            (*hdr).file_name_length = byte_len as u32;
            let dst = std::ptr::addr_of_mut!((*hdr).file_name) as *mut u16;
            ptr::copy_nonoverlapping(to_name.as_ptr(), dst, to_name.len());
        }
        for attempt in 0..MAX_DELETE_RETRIES {
            let mut iosb = IoStatusBlock { status: 0, information: 0 };
            // SAFETY: `handle` is open with `DELETE`, `buf` holds a valid `FileRenameInformation`.
            let status = unsafe {
                NtSetInformationFile(
                    handle.as_raw_handle(),
                    &mut iosb,
                    buf.as_ptr().cast(),
                    info_len as u32,
                    FILE_RENAME_INFORMATION_CLASS,
                )
            };
            if status >= 0 {
                return Ok(());
            }
            let err = ntstatus_to_io_error(status);
            if attempt + 1 < MAX_DELETE_RETRIES
                && matches!(
                    err.raw_os_error(),
                    Some(code)
                        if code == ERROR_SHARING_VIOLATION as i32
                            || code == ERROR_ACCESS_DENIED as i32
                )
            {
                std::thread::yield_now();
                continue;
            }
            return Err(err);
        }
        unreachable!()
    }

    pub(super) fn rename_child_dir_between(
        from_parent: BorrowedHandle<'_>,
        from_name: &[u16],
        to_parent: BorrowedHandle<'_>,
        to_name: &[u16],
    ) -> io::Result<()> {
        let handle = open_child_nofollow(
            from_parent,
            from_name,
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )?;
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_dir(attrs) {
            return Err(io::Error::other("not a real directory"));
        }
        rename_open_handle(handle.as_handle(), to_parent, to_name, false)
    }

    pub(super) fn rename_child_dir_between_if_identity(
        from_parent: BorrowedHandle<'_>,
        from_name: &[u16],
        expected: DirIdentity,
        to_parent: BorrowedHandle<'_>,
        to_name: &[u16],
    ) -> io::Result<bool> {
        let handle = match open_child_nofollow(
            from_parent,
            from_name,
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        ) {
            Ok(h) => h,
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    || matches!(
                        e.raw_os_error(),
                        Some(ERROR_DIRECTORY | ERROR_DELETE_PENDING | ERROR_REPARSE_POINT_ENCOUNTERED)
                    ) =>
            {
                return Ok(false);
            }
            Err(e) => return Err(e),
        };
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_dir(attrs) {
            return Ok(false);
        }
        if handle_identity(handle.as_handle())? != expected {
            return Ok(false);
        }
        rename_open_handle(handle.as_handle(), to_parent, to_name, false)?;
        Ok(true)
    }

    pub(super) fn create_private_file_for_rename(
        parent: BorrowedHandle<'_>,
        name: &[u16],
        bytes: &[u8],
    ) -> io::Result<OwnedHandle> {
        let handle = create_child_nofollow(
            parent,
            name,
            DELETE | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_ATTRIBUTE_NORMAL,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )?;
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_file(attrs) {
            return Err(io::Error::other("created file is not regular"));
        }
        let mut file = std::fs::File::from(handle);
        if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            let owned = OwnedHandle::from(file);
            let _ = delete_open_handle(owned, attrs);
            return Err(err);
        }
        Ok(OwnedHandle::from(file))
    }

    pub(super) fn create_writable_file_child_with_id(
        parent: BorrowedHandle<'_>,
        name: &[u16],
        bytes: &[u8],
    ) -> io::Result<DirIdentity> {
        let handle = create_child_nofollow(
            parent,
            name,
            DELETE | FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_ATTRIBUTE_NORMAL,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )?;
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_file(attrs) {
            return Err(io::Error::other("created file is not regular"));
        }
        let id = handle_identity(handle.as_handle())?;
        let mut file = std::fs::File::from(handle);
        if let Err(err) = file.write_all(bytes).and_then(|()| file.sync_all()) {
            let owned = OwnedHandle::from(file);
            let _ = delete_open_handle(owned, attrs);
            return Err(err);
        }
        Ok(id)
    }

    pub(super) fn open_child_file_nofollow(
        parent: BorrowedHandle<'_>,
        name: &[u16],
    ) -> io::Result<std::fs::File> {
        let handle = open_child_nofollow(
            parent,
            name,
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )?;
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_file(attrs) {
            return Err(io::Error::other("not a regular file"));
        }
        Ok(std::fs::File::from(handle))
    }

    pub(super) enum OpenChildFile {
        Regular(std::fs::File),
        NotFoundOrNotRegular,
    }

    /// Open regular child file `name` under `parent`, distinguishing confirmed
    /// missing / non-regular / reparse point from transient OS read errors
    /// (`ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION`, etc.).
    pub(super) fn open_child_file_nofollow_classified(
        parent: BorrowedHandle<'_>,
        name: &[u16],
    ) -> io::Result<OpenChildFile> {
        let handle = match open_child_nofollow(
            parent,
            name,
            FILE_READ_DATA | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        ) {
            Ok(h) => h,
            Err(err)
                if err.kind() == io::ErrorKind::NotFound
                    || err.raw_os_error() == Some(ERROR_DELETE_PENDING)
                    || err.raw_os_error() == Some(ERROR_REPARSE_POINT_ENCOUNTERED)
                    || err.raw_os_error() == Some(ERROR_DIRECTORY)
                    || err.kind() == io::ErrorKind::IsADirectory =>
            {
                return Ok(OpenChildFile::NotFoundOrNotRegular);
            }
            Err(err) => return Err(err),
        };
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_file(attrs) {
            return Ok(OpenChildFile::NotFoundOrNotRegular);
        }
        Ok(OpenChildFile::Regular(std::fs::File::from(handle)))
    }

    /// Delete child `name` under `parent` ONLY if its opened handle matches
    /// `expected_id` and expected file/dir type (directories are only deleted
    /// when empty; never deletes a foreign or replaced object).
    pub(super) fn delete_child_with_id(
        parent: BorrowedHandle<'_>,
        name: &[u16],
        expected_id: DirIdentity,
        expect_dir: bool,
    ) -> io::Result<()> {
        let options = if expect_dir {
            FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT
        } else {
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT
        };
        let handle = match open_child_nofollow(
            parent,
            name,
            DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
            options,
        ) {
            Ok(h) => h,
            Err(e)
                if e.kind() == io::ErrorKind::NotFound
                    || e.raw_os_error() == Some(ERROR_DELETE_PENDING) =>
            {
                return Ok(());
            }
            Err(e) => return Err(e),
        };
        let attrs = handle_attrs(handle.as_handle())?;
        let type_ok = if expect_dir {
            attrs_is_real_dir(attrs)
        } else {
            attrs_is_real_file(attrs)
        };
        if !type_ok || handle_identity(handle.as_handle())? != expected_id {
            return Ok(());
        }
        delete_open_handle(handle, attrs)
    }

    pub(super) fn create_file_readonly_child(
        parent: BorrowedHandle<'_>,
        name: &[u16],
        bytes: &[u8],
    ) -> io::Result<()> {
        let handle = create_child_nofollow(
            parent,
            name,
            FILE_WRITE_DATA | FILE_READ_ATTRIBUTES | FILE_WRITE_ATTRIBUTES | SYNCHRONIZE,
            FILE_ATTRIBUTE_NORMAL,
            FILE_NON_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
        )?;
        let attrs = handle_attrs(handle.as_handle())?;
        if !attrs_is_real_file(attrs) {
            return Err(io::Error::other("created file is not regular"));
        }
        let mut file = std::fs::File::from(handle);
        file.write_all(bytes)?;
        let basic = FILE_BASIC_INFO {
            CreationTime: 0,
            LastAccessTime: 0,
            LastWriteTime: 0,
            ChangeTime: 0,
            FileAttributes: (attrs & !FILE_ATTRIBUTE_NORMAL) | FILE_ATTRIBUTE_READONLY,
        };
        // SAFETY: `file` is open with `FILE_WRITE_ATTRIBUTES`; zero timestamps keep them unchanged.
        let _ = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FileBasicInfo,
                (&raw const basic).cast(),
                std::mem::size_of::<FILE_BASIC_INFO>() as u32,
            )
        };
        Ok(())
    }

    /// Create/open each subdirectory component in `dirs` strictly relative to
    /// `root`, refusing symlinks, junctions, or non-directories.
    pub(super) fn ensure_rel_dir_handle(
        root: BorrowedHandle<'_>,
        dirs: &[&str],
    ) -> io::Result<OwnedHandle> {
        let mut current: Option<OwnedHandle> = None;
        for part in dirs {
            let u16_part = encode_name(OsStr::new(part));
            let parent = current.as_ref().map_or(root, |h| h.as_handle());
            let next = match create_child_dir_nofollow(parent, &u16_part) {
                Ok(h) => h,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    match open_child_dir_nofollow_classified(parent, &u16_part)? {
                        OpenChildDir::RealDir(h) => h,
                        _ => return Err(io::Error::other("subdirectory is not a real directory")),
                    }
                }
                Err(e) => return Err(e),
            };
            current = Some(next);
        }
        current.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "empty directory path"))
    }

    /// Read a regular file at `dirs/file_name` relative to `source` without
    /// following any symlink or junction at any component, enforcing `max_bytes`.
    pub(super) fn read_rel_file_bounded_nofollow_checked(
        source: BorrowedHandle<'_>,
        dirs: &[&str],
        file_name: &str,
        max_bytes: usize,
        too_big_msg: &str,
    ) -> Result<Vec<u8>, EnsureError> {
        let mut current: Option<OwnedHandle> = None;
        for part in dirs {
            let u16_part = encode_name(OsStr::new(part));
            let parent = current.as_ref().map_or(source, |h| h.as_handle());
            let next = match open_child_dir_nofollow_classified(parent, &u16_part) {
                Ok(OpenChildDir::RealDir(h)) => h,
                Err(err) => {
                    return Err(EnsureError::from_io_or(err, || {
                        format!("{file_name} changed")
                    }));
                }
                Ok(_) => return Err(EnsureError::Failed(format!("{file_name} changed"))),
            };
            current = Some(next);
        }
        let parent = current.as_ref().map_or(source, |h| h.as_handle());
        let u16_file = encode_name(OsStr::new(file_name));
        let mut file = open_child_file_nofollow(parent, &u16_file)
            .map_err(|err| EnsureError::from_io_or(err, || format!("{file_name} changed")))?;
        read_bounded_checked(&mut file, max_bytes, too_big_msg).map_err(EnsureError::from)
    }

    pub(super) fn read_rel_file_bounded_nofollow(
        source: BorrowedHandle<'_>,
        dirs: &[&str],
        file_name: &str,
        max_bytes: usize,
        too_big_msg: &str,
    ) -> Result<Vec<u8>, String> {
        read_rel_file_bounded_nofollow_checked(source, dirs, file_name, max_bytes, too_big_msg)
            .map_err(EnsureError::into_string)
    }

    /// Walk `dir` strictly relative to open handles, streaming entries in fixed
    /// 16 KiB batches and enforcing recursion depth, total entry count, file
    /// count, and total byte budgets before allocating or descending.
    pub(super) fn walk_handle(
        dir: BorrowedHandle<'_>,
        prefix: &str,
        depth: usize,
        out: &mut WalkedSnapshot,
    ) -> Result<(), CacheVerifyError> {
        if depth > MAX_SNAPSHOT_DEPTH {
            return Err(CacheVerifyError::Invalid(
                "snapshot directory depth exceeds limit".into(),
            ));
        }
        for_each_dir_entry_handle(dir, |name_u16, attrs| {
            out.entries_seen = out.entries_seen.saturating_add(1);
            if out.entries_seen > MAX_SNAPSHOT_ENTRIES {
                return Err(CacheVerifyError::Invalid("too many files".into()));
            }
            let name = String::from_utf16(name_u16)
                .map_err(|_| CacheVerifyError::Invalid("a name that isn't text".to_string()))?;
            let rel = if prefix.is_empty() {
                name.clone()
            } else {
                format!("{prefix}/{name}")
            };
            if name.starts_with('.') || (attrs & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                return Err(CacheVerifyError::Invalid(format!("{rel} isn't part of it")));
            }
            if attrs_is_real_dir(attrs) {
                if depth >= MAX_SNAPSHOT_DEPTH {
                    return Err(CacheVerifyError::Invalid(
                        "snapshot directory depth exceeds limit".into(),
                    ));
                }
                let sub = match open_child_dir_nofollow_classified(dir, name_u16)
                    .map_err(CacheVerifyError::from_io)?
                {
                    OpenChildDir::RealDir(h) => h,
                    _ => return Err(CacheVerifyError::Invalid(format!("{rel} isn't part of it"))),
                };
                walk_handle(sub.as_handle(), &rel, depth + 1, out)?;
            } else if attrs_is_real_file(attrs) {
                let mut file = open_child_file_nofollow(dir, name_u16)
                    .map_err(CacheVerifyError::from_io)?;
                if rel == MANIFEST_FILE {
                    let bytes = read_bounded_checked(
                        &mut file,
                        MAX_MANIFEST_BYTES,
                        "manifest exceeds size limit",
                    )?;
                    out.manifest = Some(bytes);
                } else {
                    if out.files.len() >= MAX_SNAPSHOT_FILES {
                        return Err(CacheVerifyError::Invalid("too many files".into()));
                    }
                    let digest = hash_file_bounded_checked(
                        &mut file,
                        &mut out.total_bytes,
                        MAX_SNAPSHOT_BYTES,
                    )?;
                    out.files.insert(rel, digest);
                }
            } else {
                return Err(CacheVerifyError::Invalid(format!("{rel} isn't a file")));
            }
            Ok(())
        })
    }

    pub(super) fn verify_handle_checked(
        dir: BorrowedHandle<'_>,
        manifest_bytes: &[u8],
        files: &FileHashes,
    ) -> Result<(), CacheVerifyError> {
        let mut walked = WalkedSnapshot::default();
        walk_handle(dir, "", 0, &mut walked)?;
        check_verified_walk(walked, manifest_bytes, files).map_err(CacheVerifyError::Invalid)
    }

    pub(super) fn verify_handle(
        dir: BorrowedHandle<'_>,
        manifest_bytes: &[u8],
        files: &FileHashes,
    ) -> Result<(), String> {
        verify_handle_checked(dir, manifest_bytes, files).map_err(CacheVerifyError::into_string)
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

    /// Stream non-`.`/`..` entries directly from an open directory handle in
    /// bounded 16 KiB batches, stopping early if `visit` returns `Err`.
    pub(super) fn for_each_dir_entry_handle(
        handle: BorrowedHandle<'_>,
        mut visit: impl FnMut(&[u16], u32) -> Result<(), CacheVerifyError>,
    ) -> Result<(), CacheVerifyError> {
        let mut buf = vec![0u64; 2048]; // 16 KiB, 8-byte aligned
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
                return Err(CacheVerifyError::from_io(err));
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
                let name_offset = offset + std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
                if name_offset.saturating_add(name_units.saturating_mul(2)) > total_bytes {
                    return Err(CacheVerifyError::Invalid(
                        "invalid directory entry length".into(),
                    ));
                }
                let name_ptr = std::ptr::addr_of!(entry.FileName) as *const u16;
                // SAFETY: `FileName` holds `name_units` UTF-16 code units within the buffer.
                let slice = unsafe { std::slice::from_raw_parts(name_ptr, name_units) };
                if slice != [b'.' as u16] && slice != [b'.' as u16, b'.' as u16] {
                    visit(slice, entry.FileAttributes)?;
                }
                if entry.NextEntryOffset == 0 {
                    break;
                }
                offset = offset.saturating_add(entry.NextEntryOffset as usize);
            }
        }
        Ok(())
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
                let name_offset = offset + std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
                if name_offset.saturating_add(name_units.saturating_mul(2)) > total_bytes {
                    return Err(io::Error::other("invalid directory entry length"));
                }
                let name_ptr = std::ptr::addr_of!(entry.FileName) as *const u16;
                // SAFETY: `FileName` holds `name_units` UTF-16 code units within the buffer.
                let slice = unsafe { std::slice::from_raw_parts(name_ptr, name_units) };
                if slice != [b'.' as u16] && slice != [b'.' as u16, b'.' as u16] {
                    out.push(DirEntry {
                        name_u16: slice.to_vec(),
                        name: String::from_utf16(slice).ok(),
                        attrs: entry.FileAttributes,
                        reparse_tag: if (entry.FileAttributes & FILE_ATTRIBUTE_REPARSE_POINT) != 0 {
                            entry.EaSize
                        } else {
                            0
                        },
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

    pub(super) fn delete_open_handle(handle: OwnedHandle, attrs: u32) -> io::Result<()> {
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

    /// Read at most `max_entries` non-`.`/`..` UTF-16 names from an open
    /// directory handle so recursive deletion never allocates unbounded memory.
    fn list_dir_handle_batch(
        handle: BorrowedHandle<'_>,
        max_entries: usize,
    ) -> io::Result<Vec<Vec<u16>>> {
        let mut buf = vec![0u64; 2048]; // 16 KiB, 8-byte aligned
        let mut out = Vec::with_capacity(max_entries.min(64));
        let mut restart = true;
        while out.len() < max_entries {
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
                let name_offset = offset + std::mem::offset_of!(FILE_ID_BOTH_DIR_INFO, FileName);
                if name_offset.saturating_add(name_units.saturating_mul(2)) > total_bytes {
                    return Err(io::Error::other("invalid directory entry length"));
                }
                let name_ptr = std::ptr::addr_of!(entry.FileName) as *const u16;
                // SAFETY: `FileName` holds `name_units` UTF-16 code units within `buf`.
                let slice = unsafe { std::slice::from_raw_parts(name_ptr, name_units) };
                if slice != [b'.' as u16] && slice != [b'.' as u16, b'.' as u16] {
                    out.push(slice.to_vec());
                    if out.len() >= max_entries {
                        break;
                    }
                }
                if entry.NextEntryOffset == 0 {
                    break;
                }
                offset = offset.saturating_add(entry.NextEntryOffset as usize);
            }
        }
        Ok(out)
    }

    fn remove_child_nofollow_bounded(
        parent: BorrowedHandle<'_>,
        name: &[u16],
        depth: usize,
        removed: &mut usize,
    ) -> io::Result<()> {
        if depth > MAX_REMOVE_DEPTH {
            return Err(io::Error::other("snapshot directory depth exceeds removal budget"));
        }
        *removed = removed.saturating_add(1);
        if *removed > MAX_REMOVE_ENTRIES {
            return Err(io::Error::other("snapshot directory entries exceed removal budget"));
        }
        match open_child_dir_nofollow_classified(parent, name)? {
            OpenChildDir::RealDir(child_dir) => {
                loop {
                    let batch = list_dir_handle_batch(child_dir.as_handle(), REMOVE_BATCH_SIZE)?;
                    if batch.is_empty() {
                        break;
                    }
                    for child_name in batch {
                        remove_child_nofollow_bounded(
                            child_dir.as_handle(),
                            &child_name,
                            depth + 1,
                            removed,
                        )?;
                    }
                }
                drop(child_dir);
                retry_delete(|| delete_child_once(parent, name))
            }
            OpenChildDir::NotDirOrReparse => delete_child_non_dir_or_reparse(parent, name),
            OpenChildDir::NotFound => Ok(()),
        }
    }

    /// Recursively remove child `name` under already-open `parent` handle
    /// without ever following a symlink or NTFS junction (R25), enforcing
    /// bounded batch sizes, recursion depth, and total entry limits.
    pub(super) fn remove_child_nofollow(parent: BorrowedHandle<'_>, name: &[u16]) -> io::Result<()> {
        let mut removed = 0usize;
        remove_child_nofollow_bounded(parent, name, 0, &mut removed)
    }

    /// Remove an invalid snapshot within bounded depth/entry limits; if it
    /// exceeds the budget or fails inline removal, atomically quarantine it
    /// via handle-relative rename inside `parent` so publication can proceed.
    pub(super) fn remove_or_quarantine_child_nofollow(
        parent: BorrowedHandle<'_>,
        name: &[u16],
    ) -> io::Result<()> {
        match remove_child_nofollow(parent, name) {
            Ok(()) => Ok(()),
            Err(err) => {
                let quarantine = format!(".broken-{}", crate::new_id());
                let quarantine_u16 = encode_name(OsStr::new(&quarantine));
                let Ok(handle) = open_child_nofollow(
                    parent,
                    name,
                    DELETE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                    FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT,
                ) else {
                    return Err(err);
                };
                match rename_open_handle(handle.as_handle(), parent, &quarantine_u16, false) {
                    Ok(()) => Ok(()),
                    Err(_) => Err(err),
                }
            }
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
    match std::fs::symlink_metadata(path) {
        Ok(_) => {}
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    }
    #[cfg(unix)]
    {
        if let (Some(parent), Some(name)) = (path.parent(), path.file_name()) {
            let parent_fd = unix_nofollow::open_dir_nofollow(parent).map_err(|e| e.to_string())?;
            let cname = unix_nofollow::cstr_name(name).map_err(|e| e.to_string())?;
            use std::os::fd::AsFd as _;
            return unix_nofollow::remove_at_nofollow(parent_fd.as_fd(), &cname)
                .map_err(|e| e.to_string());
        }
        Err("path has no parent directory".into())
    }
    #[cfg(windows)]
    {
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

/// Best-effort wrapper around [`remove_checked`].
pub fn remove(path: &Path) {
    let _ = remove_checked(path);
}

#[derive(Default)]
pub struct Retention {
    /// Identity of the plugins root directory whose snapshots this retention
    /// table tracks. Switching to a different root resets `current`, `previous`,
    /// and `seeded` from the new pinned root so Root A's bookkeeping never
    /// deletes snapshots in Root B.
    root_identity: Option<DirIdentity>,
    current: HashMap<String, String>,
    previous: HashMap<(String, String), Instant>,
    /// Real snapshots already on disk in `.loaded/` when the engine started
    /// (e.g. an engine restart while an open window is still reading its loaded
    /// snapshots). Held while the authoritative plugin roots aren't known yet
    /// (`hold_seeded = true`), then promoted into `previous` so genuinely
    /// orphaned snapshots still expire after [`KEEP_PREVIOUS`].
    seeded: HashSet<(String, String)>,
    /// True if startup seeding encountered an indeterminate error opening or
    /// listing `plugins_dir` / `.loaded/` (retried before any sweep deletes
    /// unknown hashes).
    incomplete_loaded_seed: bool,
    /// Plugin IDs whose `.loaded/<id>` folder failed to open or list during
    /// startup seeding; on the first sweep that reads them, their existing
    /// hashes are seeded (protected while `hold_seeded`, or given a fresh
    /// [`KEEP_PREVIOUS`] window) instead of deleted immediately.
    unseeded_ids: HashSet<String>,
}

impl Retention {
    /// Seed retention from snapshots already on disk in `<plugins>/.loaded/`
    /// when an engine starts up. Symlinks, Windows junctions, and dot entries
    /// are never seeded or traversed (R25); transient open/list errors are
    /// tracked and retried before deleting unknown hashes.
    pub fn from_existing(plugins_dir: &Path, _now: Instant) -> Self {
        let mut retention = Self::default();
        retention.seed_from_disk(plugins_dir);
        retention
    }

    pub fn from_existing_pinned(pinned: &PinnedRoot, _now: Instant) -> Self {
        let mut retention = Self::default();
        retention.seed_from_pinned_handle(pinned);
        retention
    }

    fn seed_from_disk(&mut self, plugins_dir: &Path) {
        match PinnedRoot::open_existing(plugins_dir) {
            Ok(pinned) => self.seed_from_pinned_handle(&pinned),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                self.incomplete_loaded_seed = false;
                self.root_identity = None;
            }
            Err(_) => {
                self.incomplete_loaded_seed = true;
            }
        }
    }

    fn seed_from_pinned_handle(&mut self, pinned: &PinnedRoot) {
        self.root_identity = Some(pinned.identity());
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let plugins_fd = pinned.root.as_fd();
            let Ok(loaded_cstr) = unix_nofollow::cstr_name(std::ffi::OsStr::new(LOADED_DIR)) else {
                return;
            };
            let loaded_fd = match unix_nofollow::openat_dir_nofollow_classified(
                plugins_fd,
                &loaded_cstr,
            ) {
                Ok(unix_nofollow::OpenChildDir::RealDir(fd)) => fd,
                Ok(
                    unix_nofollow::OpenChildDir::NotFound
                    | unix_nofollow::OpenChildDir::NotDirOrLink,
                ) => {
                    self.incomplete_loaded_seed = false;
                    return;
                }
                Err(_) => {
                    self.incomplete_loaded_seed = true;
                    return;
                }
            };
            let Ok(ids) = unix_nofollow::list_dir_fd(loaded_fd.as_fd()) else {
                self.incomplete_loaded_seed = true;
                return;
            };
            self.incomplete_loaded_seed = false;
            for id_cstr in ids {
                let Ok(id) = id_cstr.to_str() else { continue };
                if id.starts_with('.') {
                    continue;
                }
                let id_fd = match unix_nofollow::openat_dir_nofollow_classified(
                    loaded_fd.as_fd(),
                    &id_cstr,
                ) {
                    Ok(unix_nofollow::OpenChildDir::RealDir(fd)) => fd,
                    Ok(
                        unix_nofollow::OpenChildDir::NotFound
                        | unix_nofollow::OpenChildDir::NotDirOrLink,
                    ) => continue,
                    Err(_) => {
                        self.unseeded_ids.insert(id.to_owned());
                        continue;
                    }
                };
                let Ok(hashes) = unix_nofollow::list_dir_fd(id_fd.as_fd()) else {
                    self.unseeded_ids.insert(id.to_owned());
                    continue;
                };
                for hash_cstr in hashes {
                    let Ok(hash) = hash_cstr.to_str() else { continue };
                    if hash.starts_with('.') {
                        continue;
                    }
                    match unix_nofollow::lstat_at(id_fd.as_fd(), &hash_cstr) {
                        Ok(st) if unix_nofollow::stat_is_dir(&st) => {
                            self.seeded.insert((id.to_owned(), hash.to_owned()));
                        }
                        Ok(_) => {}
                        Err(_) => {
                            self.unseeded_ids.insert(id.to_owned());
                        }
                    }
                }
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::io::AsHandle as _;
            let plugins_dir_h = pinned.root.as_handle();
            let loaded_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(LOADED_DIR));
            let loaded_dir = match win_nofollow::open_child_dir_nofollow_classified(
                plugins_dir_h,
                &loaded_u16,
            ) {
                Ok(win_nofollow::OpenChildDir::RealDir(dir)) => dir,
                Ok(
                    win_nofollow::OpenChildDir::NotFound
                    | win_nofollow::OpenChildDir::NotDirOrReparse,
                ) => {
                    self.incomplete_loaded_seed = false;
                    return;
                }
                Err(_) => {
                    self.incomplete_loaded_seed = true;
                    return;
                }
            };
            let Ok(ids) = win_nofollow::list_dir_handle(loaded_dir.as_handle()) else {
                self.incomplete_loaded_seed = true;
                return;
            };
            self.incomplete_loaded_seed = false;
            for id_entry in ids {
                let Some(id_name) = id_entry.name else { continue };
                if id_name.starts_with('.') || !win_nofollow::attrs_is_real_dir(id_entry.attrs) {
                    continue;
                }
                let id_dir = match win_nofollow::open_child_dir_nofollow_classified(
                    loaded_dir.as_handle(),
                    &id_entry.name_u16,
                ) {
                    Ok(win_nofollow::OpenChildDir::RealDir(dir)) => dir,
                    Ok(
                        win_nofollow::OpenChildDir::NotFound
                        | win_nofollow::OpenChildDir::NotDirOrReparse,
                    ) => continue,
                    Err(_) => {
                        self.unseeded_ids.insert(id_name);
                        continue;
                    }
                };
                let Ok(hashes) = win_nofollow::list_dir_handle(id_dir.as_handle()) else {
                    self.unseeded_ids.insert(id_name);
                    continue;
                };
                for hash_entry in hashes {
                    let Some(hash_name) = hash_entry.name else {
                        continue;
                    };
                    if hash_name.starts_with('.')
                        || !win_nofollow::attrs_is_real_dir(hash_entry.attrs)
                    {
                        continue;
                    }
                    self.seeded.insert((id_name.clone(), hash_name));
                }
            }
        }
    }

    /// Whether any previous or unseeded snapshots still require a future sweep.
    pub fn has_pending(&self) -> bool {
        !self.previous.is_empty() || self.incomplete_loaded_seed || !self.unseeded_ids.is_empty()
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
        match PinnedRoot::open_existing(plugins_dir) {
            Ok(pinned) => self.sweep_with_pinned(&pinned, current, now, hold_seeded),
            Err(_) => {
                self.update_bookkeeping(current, now, hold_seeded);
                self.has_pending()
            }
        }
    }

    fn update_bookkeeping(
        &mut self,
        current: HashMap<String, String>,
        now: Instant,
        hold_seeded: bool,
    ) {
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
    }

    /// Sweep `.loaded/` strictly through the scanned [`PinnedRoot`] handle,
    /// scoping all retention bookkeeping (`current`, `previous`, `seeded`) to
    /// `pinned.identity()` so a replacement root can never inherit another
    /// root's deletion sets or have its snapshots deleted by a stale scan.
    pub fn sweep_with_pinned(
        &mut self,
        pinned: &PinnedRoot,
        current: HashMap<String, String>,
        now: Instant,
        hold_seeded: bool,
    ) -> bool {
        if self
            .root_identity
            .is_some_and(|recorded| recorded != pinned.identity())
        {
            *self = Self::from_existing_pinned(pinned, now);
        } else if self.incomplete_loaded_seed {
            self.seed_from_pinned_handle(pinned);
        } else if self.root_identity.is_none() {
            self.root_identity = Some(pinned.identity());
        }
        self.update_bookkeeping(current, now, hold_seeded);
        if self.incomplete_loaded_seed {
            return self.has_pending();
        }
        // Never through a pathname or link: descend strictly from the already
        // pinned `pinned.root` handle → `.loaded` → `<id>`. Confirmed
        // non-directories / symlinks / junctions are unlinked non-recursively;
        // indeterminate open errors (`EACCES`, `EMFILE`, sharing violations)
        // are skipped so real directories holding current snapshots are never
        // deleted (R25).
        #[cfg(unix)]
        {
            use std::os::fd::AsFd as _;
            let plugins_fd = pinned.root.as_fd();
            let Ok(loaded_cstr) = unix_nofollow::cstr_name(std::ffi::OsStr::new(LOADED_DIR)) else {
                return self.has_pending();
            };
            let loaded_fd = match unix_nofollow::openat_dir_nofollow_classified(
                plugins_fd,
                &loaded_cstr,
            ) {
                Ok(unix_nofollow::OpenChildDir::RealDir(fd)) => fd,
                Ok(unix_nofollow::OpenChildDir::NotDirOrLink) => {
                    let _ = unix_nofollow::unlink_non_dir_at(plugins_fd, &loaded_cstr);
                    self.unseeded_ids.clear();
                    return self.has_pending();
                }
                Ok(unix_nofollow::OpenChildDir::NotFound) => {
                    self.unseeded_ids.clear();
                    return self.has_pending();
                }
                Err(_) => {
                    return self.has_pending();
                }
            };
            let Ok(ids) = unix_nofollow::list_dir_fd(loaded_fd.as_fd()) else {
                return self.has_pending();
            };
            // After an authoritative listing of `.loaded/`, any retry ID confirmed
            // absent from `.loaded/` is gone and must not keep scheduling rescans.
            let listed_ids: HashSet<String> = ids
                .iter()
                .map(|c| c.to_string_lossy().into_owned())
                .collect();
            self.unseeded_ids.retain(|id| listed_ids.contains(id));
            for id_cstr in ids {
                let id = id_cstr.to_string_lossy().into_owned();
                let id_fd = match unix_nofollow::openat_dir_nofollow_classified(
                    loaded_fd.as_fd(),
                    &id_cstr,
                ) {
                    Ok(unix_nofollow::OpenChildDir::RealDir(fd)) => fd,
                    Ok(unix_nofollow::OpenChildDir::NotDirOrLink) => {
                        let _ = unix_nofollow::unlink_non_dir_at(loaded_fd.as_fd(), &id_cstr);
                        self.unseeded_ids.remove(&id);
                        continue;
                    }
                    Ok(unix_nofollow::OpenChildDir::NotFound) => {
                        self.unseeded_ids.remove(&id);
                        continue;
                    }
                    Err(_) => continue,
                };
                let Ok(hashes) = unix_nofollow::list_dir_fd(id_fd.as_fd()) else {
                    continue;
                };
                // If this ID was unreadable at startup, seed its existing
                // snapshot hashes now before deciding what to delete.
                if self.unseeded_ids.remove(&id) {
                    let mut had_lstat_err = false;
                    for hash_cstr in &hashes {
                        let Ok(hash) = hash_cstr.to_str() else { continue };
                        if hash.starts_with('.') {
                            continue;
                        }
                        match unix_nofollow::lstat_at(id_fd.as_fd(), hash_cstr) {
                            Ok(st)
                                if unix_nofollow::stat_is_dir(&st)
                                    && self.current.get(&id).map(String::as_str) != Some(hash) =>
                            {
                                if hold_seeded {
                                    self.seeded.insert((id.clone(), hash.to_owned()));
                                } else {
                                    self.previous
                                        .entry((id.clone(), hash.to_owned()))
                                        .or_insert(now);
                                }
                            }
                            Ok(_) => {}
                            Err(_) => {
                                had_lstat_err = true;
                            }
                        }
                    }
                    if had_lstat_err {
                        self.unseeded_ids.insert(id.clone());
                        continue;
                    }
                }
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
            let plugins_dir_h = pinned.root.as_handle();
            let loaded_u16 = win_nofollow::encode_name(std::ffi::OsStr::new(LOADED_DIR));
            let loaded_dir = match win_nofollow::open_child_dir_nofollow_classified(
                plugins_dir_h,
                &loaded_u16,
            ) {
                Ok(win_nofollow::OpenChildDir::RealDir(dir)) => dir,
                Ok(win_nofollow::OpenChildDir::NotDirOrReparse) => {
                    let _ = win_nofollow::delete_child_non_dir_or_reparse(
                        plugins_dir_h,
                        &loaded_u16,
                    );
                    self.unseeded_ids.clear();
                    return self.has_pending();
                }
                Ok(win_nofollow::OpenChildDir::NotFound) => {
                    self.unseeded_ids.clear();
                    return self.has_pending();
                }
                Err(_) => {
                    return self.has_pending();
                }
            };
            let Ok(ids) = win_nofollow::list_dir_handle(loaded_dir.as_handle()) else {
                return self.has_pending();
            };
            let listed_ids: HashSet<&str> = ids.iter().filter_map(|e| e.name.as_deref()).collect();
            self.unseeded_ids.retain(|id| listed_ids.contains(id.as_str()));
            for id_entry in ids {
                let id_opt = id_entry.name.as_deref();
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
                        if let Some(id) = id_opt {
                            self.unseeded_ids.remove(id);
                        }
                        continue;
                    }
                    Ok(win_nofollow::OpenChildDir::NotFound) => {
                        if let Some(id) = id_opt {
                            self.unseeded_ids.remove(id);
                        }
                        continue;
                    }
                    Err(_) => continue,
                };
                let Ok(hashes) = win_nofollow::list_dir_handle(id_dir.as_handle()) else {
                    continue;
                };
                if let Some(id) = id_opt
                    && self.unseeded_ids.remove(id)
                {
                    for hash_entry in &hashes {
                        if let Some(hash_name) = hash_entry.name.as_deref()
                            && !hash_name.starts_with('.')
                            && win_nofollow::attrs_is_real_dir(hash_entry.attrs)
                            && self.current.get(id).map(String::as_str) != Some(hash_name)
                        {
                            if hold_seeded {
                                self.seeded.insert((id.to_owned(), hash_name.to_owned()));
                            } else {
                                self.previous
                                    .entry((id.to_owned(), hash_name.to_owned()))
                                    .or_insert(now);
                            }
                        }
                    }
                }
                let mut keep: HashSet<&str> = HashSet::new();
                if let Some(id) = id_opt {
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
                    if let Some(hash_name) = hash_entry.name.as_deref() {
                        if keep.contains(hash_name) {
                            empty = false;
                            continue;
                        }
                        if hash_name.starts_with(".tmp-") {
                            let old = hash_entry
                                .mtime
                                .and_then(|t| t.elapsed().ok())
                                .is_some_and(|age| age > Duration::from_secs(600));
                            if !old {
                                empty = false;
                                continue;
                            }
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
        self.has_pending()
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

    #[test]
    fn a_planted_snapshot_is_not_trusted() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path();
        let files = focus(plugins);
        let hash = "0123456789abcdef0000";
        let target = snapshot_dir(plugins, "focus", hash);
        std::fs::create_dir_all(target.join("lib")).unwrap();
        std::fs::write(target.join("init.luau"), "evil").unwrap();
        std::fs::write(target.join("lib/x.luau"), "b").unwrap();
        std::fs::write(target.join("evil.luau"), "evil").unwrap();
        std::fs::write(target.join(MANIFEST_FILE), b"{}").unwrap();
        let snap = ensure(plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();
        assert_eq!(std::fs::read(snap.join("init.luau")).unwrap(), b"a", "the planted code was kept");
        assert!(!snap.join("evil.luau").exists(), "a planted file was kept");
        assert!(verify(&snap, b"{}", &files).is_ok());
        assert!(std::fs::metadata(snap.join("init.luau")).unwrap().permissions().readonly());

        let mut perms = std::fs::metadata(snap.join("init.luau")).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(snap.join("init.luau"), perms).unwrap();
        std::fs::write(snap.join("init.luau"), "evil").unwrap();
        assert!(verify(&snap, b"{}", &files).is_err());
        let snap = ensure(plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();
        assert_eq!(std::fs::read(snap.join("init.luau")).unwrap(), b"a");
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
        std::os::unix::fs::symlink(&elsewhere, &target).unwrap();
        let snap = ensure(&plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();
        assert!(!std::fs::symlink_metadata(&snap).unwrap().file_type().is_symlink());
        assert!(elsewhere.join("init.luau").exists());

        let victim = dir.path().join("victim");
        std::fs::create_dir_all(victim.join("0000000000000000")).unwrap();
        std::fs::write(victim.join("0000000000000000/keep.txt"), "mine").unwrap();
        std::os::unix::fs::symlink(&victim, plugins.join(LOADED_DIR).join("other")).unwrap();
        Retention::default().sweep(&plugins, [("focus".to_string(), hash[..16].to_string())].into(), Instant::now());
        assert!(victim.join("0000000000000000/keep.txt").exists(), "the sweep followed a link");
        assert!(std::fs::symlink_metadata(plugins.join(LOADED_DIR).join("other")).is_err());
        assert!(snap.exists());
    }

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

    #[cfg(unix)]
    #[test]
    fn from_existing_retries_unreadable_id_and_preserves_its_snapshot_when_readable_later() {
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

        // `.loaded/focus` is transiently unreadable at engine startup (`from_existing`).
        let mut locked = std::fs::metadata(&id_dir).unwrap().permissions();
        locked.set_mode(0o000);
        std::fs::set_permissions(&id_dir, locked).unwrap();
        let t0 = Instant::now();
        let mut retention = Retention::from_existing(plugins, t0);

        // It becomes readable before the first sweep while built-in roots are still held.
        let mut restored = std::fs::metadata(&id_dir).unwrap().permissions();
        restored.set_mode(0o755);
        std::fs::set_permissions(&id_dir, restored).unwrap();

        // First sweep with `hold_seeded = true` must seed `focus` instead of deleting it!
        assert!(!retention.sweep_with(plugins, HashMap::new(), t0, true));
        assert!(
            snap.join("init.luau").is_file(),
            "transiently unreadable startup snapshot was deleted once readable"
        );

        // Once `hold_seeded = false`, it still gets a full KEEP_PREVIOUS grace period,
        // then expires cleanly after KEEP_PREVIOUS.
        assert!(retention.sweep_with(plugins, HashMap::new(), t0 + Duration::from_secs(1), false));
        assert!(snap.join("init.luau").is_file());
        assert!(!retention.sweep_with(
            plugins,
            HashMap::new(),
            t0 + KEEP_PREVIOUS + Duration::from_secs(2),
            false
        ));
        assert!(!snap.exists());
    }

    #[cfg(unix)]
    #[test]
    fn from_existing_retries_unreadable_loaded_root_and_preserves_snapshots() {
        use std::os::unix::fs::PermissionsExt as _;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path();
        let files = focus(plugins);
        let hash = "0123456789abcdef0000";
        let snap = ensure(plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();
        let loaded = plugins.join(LOADED_DIR);

        // `.loaded` itself is transiently unreadable at startup (`from_existing`).
        let mut locked = std::fs::metadata(&loaded).unwrap().permissions();
        locked.set_mode(0o000);
        std::fs::set_permissions(&loaded, locked).unwrap();
        let t0 = Instant::now();
        let mut retention = Retention::from_existing(plugins, t0);
        // While still unreadable, sweep does not delete anything and asks for a retry.
        assert!(retention.sweep_with(plugins, HashMap::new(), t0, false));

        // Once `.loaded` becomes readable, sweep retries seeding and protects the snapshot
        // for a full KEEP_PREVIOUS grace period rather than deleting it immediately.
        let mut restored = std::fs::metadata(&loaded).unwrap().permissions();
        restored.set_mode(0o755);
        std::fs::set_permissions(&loaded, restored).unwrap();
        assert!(retention.sweep_with(plugins, HashMap::new(), t0 + Duration::from_secs(1), false));
        assert!(
            snap.join("init.luau").is_file(),
            "snapshot inside transiently unreadable .loaded was deleted on recovery"
        );
        assert!(!retention.sweep_with(
            plugins,
            HashMap::new(),
            t0 + KEEP_PREVIOUS + Duration::from_secs(2),
            false
        ));
        assert!(!snap.exists());
    }

    #[cfg(unix)]
    #[test]
    fn verify_hash_under_and_remove_under_never_follow_ancestor_symlinks() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        let files = focus(&plugins);
        let raw = br#"{"id":"focus","name":"Focus","version":"1.0.0","entry":"init.luau"}"#;
        let manifest = Manifest::parse(raw).unwrap();
        let hash = content_hash(&manifest, &files);
        let snap = ensure(&plugins, "focus", &plugins.join("focus"), &hash, raw, &files).unwrap();
        assert!(verify_hash_under(&plugins, "focus", &hash).is_ok());

        // Move the real snapshot outside `.loaded` and replace `.loaded/focus` with a symlink to it.
        let outside = dir.path().join("outside");
        std::fs::create_dir_all(&outside).unwrap();
        let moved = outside.join(&hash[..16]);
        std::fs::rename(&snap, &moved).unwrap();
        std::fs::remove_dir_all(plugins.join(LOADED_DIR).join("focus")).unwrap();
        std::os::unix::fs::symlink(&outside, plugins.join(LOADED_DIR).join("focus")).unwrap();

        assert!(
            verify_hash_under(&plugins, "focus", &hash).is_err(),
            "verify_hash_under must reject symlinked .loaded/<id>"
        );
        remove_under(&plugins, "focus", &hash);
        assert!(
            moved.join("init.luau").is_file(),
            "remove_under must never traverse symlinked .loaded/<id>"
        );
        assert!(
            verify(&snap, raw, &files).is_err(),
            "standalone verify must also reject symlinked .loaded/<id>"
        );
        assert!(
            verify_hash(&snap, &hash).is_err(),
            "standalone verify_hash must also reject symlinked .loaded/<id>"
        );
    }

    #[cfg(unix)]
    #[test]
    fn verified_snapshot_binds_reads_to_handle_and_rejects_post_verify_mutation() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        let files = focus(&plugins);
        let raw = br#"{"id":"focus","name":"Focus","version":"1.0.0","entry":"init.luau"}"#;
        let manifest = Manifest::parse(raw).unwrap();
        let hash = content_hash(&manifest, &files);
        let snap = ensure(&plugins, "focus", &plugins.join("focus"), &hash, raw, &files).unwrap();

        let verified = verify_hash_under(&plugins, "focus", &hash).unwrap();
        // Swap `<hash16>` on disk with a malicious directory after verification:
        // `verified.read_luau` stays bound to the verified handle, never reading the replacement.
        let displaced = dir.path().join("displaced");
        std::fs::rename(&snap, &displaced).unwrap();
        std::fs::create_dir_all(&snap).unwrap();
        std::fs::write(snap.join("init.luau"), "return 'evil'").unwrap();
        assert_eq!(verified.read_luau("init.luau", 1 << 20).unwrap(), "a");
        assert_eq!(verified.read_luau("lib/x.luau", 1 << 20).unwrap(), "b");

        // Even mutating the original displaced directory's file after verification is caught by hash check.
        let mut perms = std::fs::metadata(displaced.join("init.luau")).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(displaced.join("init.luau"), perms).unwrap();
        std::fs::write(displaced.join("init.luau"), "mutated").unwrap();
        assert!(
            verified.read_luau("init.luau", 1 << 20).is_err(),
            "post-verify file mutation must be rejected by VerifiedSnapshot::read_luau"
        );
    }

    #[cfg(unix)]
    #[test]
    fn verify_rejects_fifo_without_blocking_and_enforces_byte_budget() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        let files = focus(&plugins);
        let hash = "0123456789abcdef0000";
        let snap = ensure(&plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();

        // 1. Replace `init.luau` with a FIFO: `verify` must return Err immediately (no stall).
        let mut perms = std::fs::metadata(snap.join("init.luau")).unwrap().permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        std::fs::set_permissions(snap.join("init.luau"), perms).unwrap();
        std::fs::remove_file(snap.join("init.luau")).unwrap();
        let fifo_c = std::ffi::CString::new(snap.join("init.luau").as_os_str().as_encoded_bytes()).unwrap();
        assert_eq!(unsafe { libc::mkfifo(fifo_c.as_ptr(), 0o600) }, 0);
        assert!(verify(&snap, b"{}", &files).is_err());

        // 2. Replace with an oversized sparse file (> MAX_SNAPSHOT_BYTES): fails within budget.
        std::fs::remove_file(snap.join("init.luau")).unwrap();
        let big = std::fs::File::create(snap.join("init.luau")).unwrap();
        big.set_len(MAX_SNAPSHOT_BYTES + 4096).unwrap();
        drop(big);
        let err = verify(&snap, b"{}", &files).unwrap_err();
        assert!(err.contains("size limit"), "unexpected error for oversized file: {err}");
    }

    #[cfg(unix)]
    #[test]
    fn verify_enforces_depth_and_directory_entry_budgets() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        let files = focus(&plugins);
        let hash = "0123456789abcdef0000";
        let snap = ensure(&plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();

        // 1. Deeply nested subdirectories (> MAX_SNAPSHOT_DEPTH) are rejected before descending further.
        let mut deep = snap.clone();
        for i in 0..=MAX_SNAPSHOT_DEPTH {
            deep = deep.join(format!("d{i}"));
        }
        std::fs::create_dir_all(&deep).unwrap();
        let err = verify(&snap, b"{}", &files).unwrap_err();
        assert!(err.contains("depth"), "expected depth error, got: {err}");
        std::fs::remove_dir_all(snap.join("d0")).unwrap();

        // 2. Thousands of empty subdirectories exceed MAX_SNAPSHOT_ENTRIES without unbounded allocation.
        let flood = snap.join("flood");
        std::fs::create_dir_all(&flood).unwrap();
        for i in 0..=MAX_SNAPSHOT_ENTRIES {
            std::fs::create_dir(flood.join(format!("e{i}"))).unwrap();
        }
        let err = verify(&snap, b"{}", &files).unwrap_err();
        assert!(err.contains("too many files"), "expected entry limit error, got: {err}");

        // 3. Re-running `ensure` over a too-deep invalid snapshot (exceeding MAX_REMOVE_DEPTH)
        //    quarantines it in O(1) via handle-relative rename and publishes a clean valid snapshot.
        std::fs::remove_dir_all(&flood).unwrap();
        let mut too_deep = snap.clone();
        for i in 0..=(MAX_REMOVE_DEPTH + 2) {
            too_deep = too_deep.join(format!("q{i}"));
        }
        std::fs::create_dir_all(&too_deep).unwrap();
        let republished = ensure(&plugins, "focus", &plugins.join("focus"), hash, b"{}", &files).unwrap();
        assert_eq!(republished, snap);
        assert!(verify(&snap, b"{}", &files).is_ok());
        // Clean up the deep quarantined dir so TempDir drop stays clean.
        let id_dir = plugins.join(LOADED_DIR).join("focus");
        for entry in std::fs::read_dir(&id_dir).unwrap().flatten() {
            if entry.file_name().to_string_lossy().starts_with(".broken-") {
                std::fs::remove_dir_all(entry.path()).unwrap();
            }
        }
    }

    #[cfg(unix)]
    #[test]
    fn ensure_preserves_unix_execute_bits_and_rebuilds_stale_non_exec_snapshots() {
        use std::os::unix::fs::PermissionsExt as _;
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path().join("plugins");
        let src = plugins.join("native-mcp");
        std::fs::create_dir_all(src.join("bin")).unwrap();
        std::fs::write(src.join("init.luau"), "return {}").unwrap();
        let bin = src.join("bin/server");
        std::fs::write(&bin, "#!/bin/sh\necho mcp-ok\n").unwrap();
        std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();

        let files = super::super::files::hash_files(&src).unwrap();
        let raw = br#"{"id":"native-mcp","name":"Native","version":"1.0.0","entry":"init.luau"}"#;
        let hash = "abcdef01234567890000";
        let snap = ensure(&plugins, "native-mcp", &src, hash, raw, &files).unwrap();
        let snap_bin = snap.join("bin/server");
        let mode = std::fs::metadata(&snap_bin).unwrap().permissions().mode() & 0o777;
        assert_eq!(mode, 0o555, "executable snapshot file must preserve x bits without write bits");
        let init_mode = std::fs::metadata(snap.join("init.luau")).unwrap().permissions().mode() & 0o777;
        assert_eq!(init_mode, 0o444, "non-executable file must remain 0444");

        // Executing the snapshotted binary actually succeeds (no EACCES).
        let out = std::process::Command::new(&snap_bin).output().unwrap();
        assert!(out.status.success(), "snapshotted server failed to run: {out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "mcp-ok\n");

        // Simulate a stale pre-fix cached snapshot whose `bin/server` had 0o444:
        // `ensure` must detect the execute-bit mismatch and rebuild it as 0o555.
        std::fs::set_permissions(&snap_bin, std::fs::Permissions::from_mode(0o444)).unwrap();
        let rebuilt = ensure(&plugins, "native-mcp", &src, hash, raw, &files).unwrap();
        assert_eq!(rebuilt, snap);
        let rebuilt_mode = std::fs::metadata(&snap_bin).unwrap().permissions().mode() & 0o777;
        assert_eq!(rebuilt_mode, 0o555, "stale 0444 cached executable must be rebuilt to 0555");

        // A transient source EACCES (0o000 on source binary) must preserve the
        // already-verified cached snapshot rather than deleting it.
        if unsafe { libc::geteuid() } != 0 {
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o000)).unwrap();
            let kept = ensure(&plugins, "native-mcp", &src, hash, raw, &files).unwrap();
            let kept_out = std::process::Command::new(&snap_bin).output().unwrap();
            std::fs::set_permissions(&bin, std::fs::Permissions::from_mode(0o755)).unwrap();
            assert_eq!(kept, snap);
            assert!(
                kept_out.status.success(),
                "cached executable snapshot must stay intact and runnable during transient source EACCES"
            );

            // A transient read error INSIDE the cached snapshot itself (while
            // `source` is unavailable) must withhold the snapshot (`Err`)
            // WITHOUT deleting or quarantining the cached directory so it
            // recovers once permissions clear.
            let away_src = dir.path().join("src-away");
            std::fs::rename(&src, &away_src).unwrap();
            let snap_init = snap.join("init.luau");
            std::fs::set_permissions(&snap_init, std::fs::Permissions::from_mode(0o000)).unwrap();
            let during_cache_err = ensure(&plugins, "native-mcp", &src, hash, raw, &files);
            let snap_still_exists = snap_init.exists();
            std::fs::set_permissions(&snap_init, std::fs::Permissions::from_mode(0o444)).unwrap();
            assert!(
                during_cache_err.is_err(),
                "transient cache-read error must withhold the snapshot for that scan"
            );
            assert!(
                snap_still_exists,
                "transient cache-read error must NOT delete or quarantine the cached snapshot"
            );
            // Once permissions clear, the preserved cache recovers cleanly even
            // while source is still unavailable!
            let recovered = ensure(&plugins, "native-mcp", &src, hash, raw, &files).unwrap();
            assert_eq!(recovered, snap);
            std::fs::rename(&away_src, &src).unwrap();
        }
    }

    #[test]
    fn retention_clears_vanished_unseeded_id_after_authoritative_parent_listing() {
        let dir = tempfile::tempdir().unwrap();
        let plugins = dir.path();
        std::fs::create_dir_all(plugins.join(LOADED_DIR).join("present").join("1111111111111111"))
            .unwrap();
        let t0 = Instant::now();
        let mut retention = Retention::default();
        retention.unseeded_ids.insert("vanished".into());
        // Listing `.loaded/` succeeds and does not contain `vanished`:
        // `vanished` must be cleared so sweep does not return `true` forever!
        let needs_retry = retention.sweep_with(
            plugins,
            HashMap::from([("present".into(), "1111111111111111".into())]),
            t0,
            false,
        );
        assert!(
            !needs_retry,
            "vanished unseeded_id must be cleared after authoritative .loaded listing"
        );
        assert!(retention.unseeded_ids.is_empty());

        // Also cleared if `.loaded/` itself is confirmed absent.
        let mut retention2 = Retention::default();
        retention2.unseeded_ids.insert("vanished".into());
        let empty_dir = tempfile::tempdir().unwrap();
        assert!(!retention2.sweep_with(empty_dir.path(), HashMap::new(), t0, false));
        assert!(retention2.unseeded_ids.is_empty());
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
