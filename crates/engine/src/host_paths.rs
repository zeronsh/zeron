//! Gate for absolute host paths read outside any workspace root
//! (`GetPathsMetadata`, `ReadHostFile` — see
//! `docs/transcript-browser-links.md`).
//!
//! Like t3code's `serverInternalPaths`: no user-path blocklist — `~/.ssh` or
//! `.env` are readable after an explicit click — but Zeron's own state is
//! never served: everything in the engine data dir (credentials under
//! `cloud/`, the sqlite DBs, device/account state, `plugins/`) except the
//! real user workspace roots it may hold (`repos/`, `scratch/`, and the
//! effective worktree root when it resolves inside the data dir) and the
//! templates folder (`templates/`, the Luau interface copies a person
//! edits and a reply names, read-only after a click). The dot folders under
//! `templates/` (`.pending/`, `.removed/`, `.updates/`, `.active.by.json`…)
//! are open on purpose: they hold only signed packages and metadata, no
//! credentials. `/proc` of this process and `/dev/fd` are blocked. Network
//! paths (`//host`, `\\host`, `/\…`, `\/…`) are rejected outright.
//!
//! TOCTOU note for callers (`ReadHostFile`): a dangling symlink resolves
//! lexically here, so the returned path is not fully canonical in that case.
//! Readers must open the file first, re-resolve the opened path (e.g. via
//! `/proc/self/fd` or `fstat`), and refuse anything that is not a regular
//! file — otherwise `/dev/zero`, `/dev/urandom`, or a FIFO would hang or
//! stream forever.

use std::path::{Component, Path, PathBuf};

use crate::repos::{self, Repos};

/// Why an absolute host path may not be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HostPathRejection {
    /// `//host/share`, `\\host\share` (any `/`\`\` mix): network shares are
    /// never opened.
    Network,
    /// Zeron-internal state/credentials/DB, this process's `/proc`, `/dev/fd`.
    Internal,
    /// Not an absolute path after `~` expansion (caller contract violation).
    NotAbsolute,
}

impl HostPathRejection {
    /// RPC error code (`ReadHostFile`: `blocked` | `network_path`).
    pub fn code(self) -> &'static str {
        match self {
            Self::Network => zeron_rpc::capability_errors::HOST_FILE_NETWORK_PATH,
            Self::Internal | Self::NotAbsolute => {
                zeron_rpc::capability_errors::HOST_FILE_BLOCKED
            }
        }
    }
}

/// Blocking policy for workspace-independent host paths: the engine data dir
/// plus the real user workspace roots, which may live inside it.
#[derive(Debug, Clone)]
pub struct HostPathPolicy {
    data_dir: PathBuf,
    user_roots: Vec<PathBuf>,
}

impl HostPathPolicy {
    /// `user_roots`: folders that hold user workspaces rather than Zeron
    /// state — pass the real locations, never hardcoded names. Only roots
    /// strictly inside the data dir are kept: a root outside it opens
    /// nothing extra (blocking applies within the data dir only), and one
    /// equal to or containing it (`~`, `/`, `ZERON_WORKTREES_DIR=$HOME`)
    /// must never unblock Zeron state.
    pub fn new(data_dir: &Path, user_roots: impl IntoIterator<Item = PathBuf>) -> Self {
        let data_dir = canonicalize_lenient(data_dir);
        Self {
            user_roots: user_roots
                .into_iter()
                .map(|root| canonicalize_lenient(&root))
                .filter(|root| root.starts_with(&data_dir) && *root != data_dir)
                .collect(),
            data_dir,
        }
    }

    /// Policy for this host's engine: clones/created repos, projectless
    /// scratch folders, the effective worktree root (custom or default,
    /// `ZERON_WORKTREES_DIR` override already applied by `Repos`) and the
    /// templates folder (`<data>/templates`, the plugin manager's own
    /// `TEMPLATES_DIR`): a person's template files are theirs to read after
    /// a click. `plugins/` and every other folder in the data dir stay
    /// blocked.
    pub fn from_repos(repos: &Repos) -> Self {
        let data_dir = repos.data_dir();
        let worktrees = PathBuf::from(repos.worktree_settings().effective_directory);
        Self::new(
            data_dir,
            [
                data_dir.join("repos"),
                repos.scratch_root(),
                worktrees,
                data_dir.join(crate::plugins::TEMPLATES_DIR),
            ],
        )
    }

    /// Validate an absolute host path (`~/` allowed) for
    /// workspace-independent reads, returning the canonical path (symlinks
    /// resolved when it exists).
    pub fn resolve(&self, written: &str) -> Result<PathBuf, HostPathRejection> {
        if written.starts_with("//")
            || written.starts_with("\\\\")
            || written.starts_with("\\/")
            || written.starts_with("/\\")
        {
            return Err(HostPathRejection::Network);
        }
        if written.contains('\0') {
            return Err(HostPathRejection::Internal);
        }
        let expanded = repos::expand_home(written).map_err(|_| HostPathRejection::NotAbsolute)?;
        let path = PathBuf::from(&expanded);
        if !path.is_absolute() {
            return Err(HostPathRejection::NotAbsolute);
        }
        // Check before canonicalizing too: on Linux `/dev/fd` resolves away.
        if is_dev_fd(&path) {
            return Err(HostPathRejection::Internal);
        }
        let canonical = canonicalize_lenient(&path);
        if is_dev_fd(&canonical) || is_proc_pid(&canonical) {
            return Err(HostPathRejection::Internal);
        }
        if let Some(rejection) = windows_device_kind(&canonical) {
            return Err(rejection);
        }
        if canonical.starts_with(&self.data_dir) {
            // Everything in the data dir is Zeron state except the real user
            // workspace roots (repos clones, scratch folders, worktrees).
            let in_user_root = self
                .user_roots
                .iter()
                .any(|root| canonical.starts_with(root));
            if !in_user_root {
                return Err(HostPathRejection::Internal);
            }
        }
        Ok(canonical)
    }
}

/// `GetPathsMetadata`: stat each
/// written path through the policy, same order; `None` for anything missing,
/// blocked, or a network path — the batch itself never fails on one bad entry.
pub fn metadata_of(
    policy: &HostPathPolicy,
    written: &str,
) -> Option<zeron_proto::HostPathMetadata> {
    let canonical = policy.resolve(written).ok()?;
    let metadata = std::fs::symlink_metadata(&canonical).ok()?;
    // A dangling symlink canonicalizes lexically, and a symlink can appear in
    // the resolve→stat race: never describe the link itself as a file.
    if metadata.file_type().is_symlink() {
        return None;
    }
    let kind = if metadata.is_file() {
        zeron_proto::HostPathKind::File
    } else if metadata.is_dir() {
        zeron_proto::HostPathKind::Directory
    } else {
        zeron_proto::HostPathKind::Other
    };
    let size = metadata.is_file().then_some(metadata.len());
    let mime = if metadata.is_file() {
        mime_by_ext(&canonical)
    } else {
        None
    };
    Some(zeron_proto::HostPathMetadata {
        kind,
        size,
        mime,
    })
}

/// Why reading a host file failed. `code()` is the stable
/// machine-readable error the wire contract promises; `Io` is an ordinary
/// failure without one.
#[derive(Debug)]
pub enum HostFileError {
    NotFound,
    /// Over the 8 MiB preview ceiling (`MAX_PREVIEW_FILE_BYTES`), or, for
    /// `ReadHostFileChunk`, the 10 MiB bytes ceiling.
    TooLarge,
    /// A folder, FIFO, device or symlink where `ReadHostFileChunk` needs a
    /// regular file (`ReadHostFile` answers these in its reply instead).
    NotAFile,
    Rejected(HostPathRejection),
    Io(String),
}

impl From<HostFileError> for zeron_rpc::RpcError {
    /// The contract cases become stable capability codes; anything
    /// else is an ordinary failure.
    fn from(error: HostFileError) -> Self {
        use zeron_rpc::RpcError;
        match error {
            HostFileError::NotFound => {
                RpcError::Capability(zeron_rpc::capability_errors::HOST_FILE_NOT_FOUND.into())
            }
            HostFileError::TooLarge => {
                RpcError::Capability(zeron_rpc::capability_errors::HOST_FILE_TOO_LARGE.into())
            }
            HostFileError::NotAFile => {
                RpcError::Capability(zeron_rpc::capability_errors::HOST_FILE_NOT_A_FILE.into())
            }
            HostFileError::Rejected(rejection) => {
                RpcError::Capability(rejection.code().into())
            }
            HostFileError::Io(message) => RpcError::Failed(message),
        }
    }
}

const CHANGED_MESSAGE: &str = "file changed while it was being read; retry";

/// `ReadHostFile`: read one absolute host path through the policy,
/// independent of any workspace. Same result shape as `ReadWorkspaceFile`,
/// always read-only — `OutsideWorkspace` when no more specific reason
/// applies.
///
/// TOCTOU posture (module note): bytes ship only when the *open handle* is
/// the same file — dev/ino, length, mtime — as the `lstat` before and
/// after the read, and the written path still resolves to the same
/// canonical path afterwards. A last component raced into a symlink into
/// `<data_dir>/cloud/…` and back opens a different inode and is refused; a
/// FIFO or `/dev/zero` swapped in neither blocks nor streams because
/// `bounded_file` proves the regular-file kind on the handle and the read
/// is bounded (an over-limit file is `too_large`, never a truncated read).
/// A concurrent modification gets one retry, like `read_file_blocking`.
/// Residual gap (accepted, low risk): an intermediate *directory* raced by
/// rename exchange can relocate the subtree so the same canonical string
/// briefly names another file between the final lstat and the client's use
/// of the bytes — that needs write access to the victim's directories, in
/// which case the file was already within reach.
pub fn read_file(
    policy: &HostPathPolicy,
    written: &str,
) -> Result<zeron_proto::WorkspaceFileText, HostFileError> {
    for attempt in 0..2 {
        match read_file_once(policy, written) {
            Err(HostFileError::Io(message)) if message == CHANGED_MESSAGE && attempt == 0 => {
                continue;
            }
            result => return result,
        }
    }
    unreachable!("read retry loop always returns")
}

fn read_file_once(
    policy: &HostPathPolicy,
    written: &str,
) -> Result<zeron_proto::WorkspaceFileText, HostFileError> {
    use zeron_proto::WorkspaceReadOnlyReason;
    let canonical = policy.resolve(written).map_err(HostFileError::Rejected)?;
    let wire_path = canonical.to_string_lossy().into_owned();
    let before = match std::fs::symlink_metadata(&canonical) {
        Ok(metadata) => metadata,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || error.kind() == std::io::ErrorKind::NotADirectory =>
        {
            return Err(HostFileError::NotFound);
        }
        Err(error) => return Err(HostFileError::Io(error.to_string())),
    };
    // A dangling symlink canonicalizes lexically, so the link itself is
    // still on disk here: never read through it (TOCTOU note).
    if before.file_type().is_symlink() {
        return Ok(crate::workspace_files::non_text_file(
            wire_path,
            &before,
            WorkspaceReadOnlyReason::Symlink,
        ));
    }
    if !before.is_file() {
        return Ok(crate::workspace_files::non_text_file(
            wire_path,
            &before,
            WorkspaceReadOnlyReason::NotRegularFile,
        ));
    }
    if before.len() > crate::workspace_files::MAX_PREVIEW_FILE_BYTES {
        return Err(HostFileError::TooLarge);
    }
    let (bytes, opened) = match open_matching(&canonical, &before) {
        Ok(pair) => pair,
        // The path was swapped for a FIFO/device between check and open.
        Err(OpenMatchError::NotRegular) => {
            return Ok(crate::workspace_files::non_text_file(
                wire_path,
                &before,
                WorkspaceReadOnlyReason::NotRegularFile,
            ));
        }
        Err(OpenMatchError::Read(error)) => return Err(error),
    };
    let after = std::fs::symlink_metadata(&canonical)
        .map_err(|error| HostFileError::Io(error.to_string()))?;
    if !crate::workspace_files::same_file_revision(&before, &after)
        || bytes.len() as u64 != after.len()
    {
        return Err(HostFileError::Io(CHANGED_MESSAGE.into()));
    }
    // The written path must still resolve to what was read: the inode
    // checks catch a component raced into a symlink and back, and this
    // re-resolve catches the canonical target itself having moved. Resolving
    // to the same string is not enough — confirm it still names the open
    // handle's inode.
    match policy.resolve(written) {
        Ok(again) if again == canonical => {
            let current = std::fs::symlink_metadata(&again)
                .map_err(|error| HostFileError::Io(error.to_string()))?;
            if !crate::workspace_files::same_file_revision(&opened, &current) {
                return Err(HostFileError::Io(CHANGED_MESSAGE.into()));
            }
        }
        Ok(_) => return Err(HostFileError::Io(CHANGED_MESSAGE.into())),
        Err(rejection) => return Err(HostFileError::Rejected(rejection)),
    }
    let mut file = crate::workspace_files::classify_file_text(wire_path, bytes, &after);
    if file.read_only_reason.is_none() {
        file.read_only_reason = Some(WorkspaceReadOnlyReason::OutsideWorkspace);
    }
    Ok(file)
}

/// `ReadHostFileChunk`: one chunk of a host file's bytes
/// ([`zeron_proto::HOST_FILE_CHUNK_BYTES`] from `offset`), through the same
/// path gate and the same open-handle checks as [`read_file`]. Stateless:
/// every chunk resolves, opens and verifies the file again, so a file that
/// changes between chunks shows as a different `revision` (and one that is
/// swapped mid-chunk is refused, as `read_file` refuses it).
///
/// A regular file only (`not_a_file` for a folder, FIFO, device or
/// symlink), at most [`zeron_proto::HOST_FILE_BYTES_MAX`] (`too_large`
/// above it, from the first chunk on). `offset` past the end gives an empty
/// last chunk.
pub fn read_file_chunk(
    policy: &HostPathPolicy,
    written: &str,
    offset: u64,
) -> Result<zeron_proto::HostFileChunk, HostFileError> {
    for attempt in 0..2 {
        match read_file_chunk_once(policy, written, offset) {
            Err(HostFileError::Io(message)) if message == CHANGED_MESSAGE && attempt == 0 => {
                continue;
            }
            result => return result,
        }
    }
    unreachable!("read retry loop always returns")
}

fn read_file_chunk_once(
    policy: &HostPathPolicy,
    written: &str,
    offset: u64,
) -> Result<zeron_proto::HostFileChunk, HostFileError> {
    use base64::Engine as _;
    use std::io::{Read, Seek, SeekFrom};
    let max = zeron_proto::HOST_FILE_BYTES_MAX as u64;
    let changed = || HostFileError::Io(CHANGED_MESSAGE.into());
    let io = |error: std::io::Error| HostFileError::Io(error.to_string());
    let canonical = policy.resolve(written).map_err(HostFileError::Rejected)?;
    let before = match std::fs::symlink_metadata(&canonical) {
        Ok(metadata) => metadata,
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || error.kind() == std::io::ErrorKind::NotADirectory =>
        {
            return Err(HostFileError::NotFound);
        }
        Err(error) => return Err(io(error)),
    };
    // A dangling symlink canonicalizes lexically (module note): the link
    // itself is on disk here, and is never read through.
    if before.file_type().is_symlink() || !before.is_file() {
        return Err(HostFileError::NotAFile);
    }
    if before.len() > max {
        return Err(HostFileError::TooLarge);
    }
    let (mut file, opened) = open_verified(&canonical, &before, max)?;
    let size = opened.len();
    // The first bytes say what a picture is, wherever the chunk starts.
    let mut head = Vec::with_capacity(12);
    (&mut file).take(12).read_to_end(&mut head).map_err(io)?;
    let start = offset.min(size);
    let end = start
        .saturating_add(zeron_proto::HOST_FILE_CHUNK_BYTES as u64)
        .min(size);
    file.seek(SeekFrom::Start(start)).map_err(io)?;
    let mut bytes = Vec::with_capacity((end - start) as usize);
    (&mut file)
        .take(end - start)
        .read_to_end(&mut bytes)
        .map_err(io)?;
    if bytes.len() as u64 != end - start {
        return Err(changed());
    }
    let handle_after = file.metadata().map_err(io)?;
    let after = std::fs::symlink_metadata(&canonical).map_err(io)?;
    if !crate::workspace_files::same_file_revision(&opened, &handle_after)
        || !crate::workspace_files::same_file_revision(&opened, &after)
    {
        return Err(changed());
    }
    // As `read_file_once`: the written path must still resolve to the file
    // that was read, and still be allowed to.
    match policy.resolve(written) {
        Ok(again) if again == canonical => {
            let current = std::fs::symlink_metadata(&again).map_err(io)?;
            if !crate::workspace_files::same_file_revision(&opened, &current) {
                return Err(changed());
            }
        }
        Ok(_) => return Err(changed()),
        Err(rejection) => return Err(HostFileError::Rejected(rejection)),
    }
    Ok(zeron_proto::HostFileChunk {
        name: canonical
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
        mime_type: bytes_mime(&canonical, &head),
        data: base64::engine::general_purpose::STANDARD.encode(&bytes),
        size,
        revision: revision_of(&opened),
        next_offset: end,
        done: end >= size,
    })
}

/// Open `canonical` for a chunked read, refusing unless the open handle is
/// the file `before` (an `lstat`) described: a regular file, within `max`,
/// same dev/ino, length and mtime. The handle is what the chunk is read
/// from, so a path component raced into a symlink to a credential after the
/// `lstat` opens a different inode and is refused.
fn open_verified(
    canonical: &Path,
    before: &std::fs::Metadata,
    max: u64,
) -> Result<(std::fs::File, std::fs::Metadata), HostFileError> {
    let file = match zeron_harness::bounded_file::open(canonical, max) {
        Ok((file, _)) => file,
        // Swapped for a FIFO/device between check and open.
        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
            return Err(HostFileError::NotAFile);
        }
        Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
            return Err(HostFileError::TooLarge);
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || error.kind() == std::io::ErrorKind::NotADirectory =>
        {
            return Err(HostFileError::NotFound);
        }
        Err(error) => return Err(HostFileError::Io(error.to_string())),
    };
    let opened = file
        .metadata()
        .map_err(|error| HostFileError::Io(error.to_string()))?;
    if !crate::workspace_files::same_file_revision(before, &opened) {
        return Err(HostFileError::Io(CHANGED_MESSAGE.into()));
    }
    Ok((file, opened))
}

/// The opaque `revision` of a file's chunks: a hash of what
/// `same_file_revision` compares — device and inode where there are any,
/// length and modification time. A different file of the same length and
/// time (`cp -p`, `touch -r`, an atomic rename) is another revision, so a
/// reader restarts instead of joining two files.
fn revision_of(metadata: &std::fs::Metadata) -> String {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    metadata.len().hash(&mut hasher);
    metadata
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|since| since.as_nanos())
        .hash(&mut hasher);
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        (metadata.dev(), metadata.ino()).hash(&mut hasher);
    }
    format!("{}-{:016x}", metadata.len(), hasher.finish())
}

/// A file's MIME as served with its bytes. A PNG, JPEG, GIF or WebP is
/// known by its first bytes, whatever it is called; a name that claims one
/// of those and is not (`logo.png` of zeros) is `application/octet-stream`,
/// so nobody tries to draw it. Every other type is the extension's, if it
/// has a known one.
fn bytes_mime(path: &Path, head: &[u8]) -> String {
    const OPAQUE: &str = "application/octet-stream";
    if let Some((_, mime)) = crate::uploads::raster_signature(head) {
        return mime.into();
    }
    match mime_by_ext(path) {
        Some(mime) if matches!(mime.as_str(), "image/png" | "image/jpeg" | "image/gif" | "image/webp") => {
            OPAQUE.into()
        }
        Some(mime) => mime,
        None => OPAQUE.into(),
    }
}

#[derive(Debug)]
enum OpenMatchError {
    /// A FIFO/device/other non-regular file at open time.
    NotRegular,
    Read(HostFileError),
}

/// Open `canonical` and read it, refusing unless the open handle is the
/// same file `before` described (dev/ino, length, mtime) — the check that
/// catches a path component raced into a symlink to a credential and back.
fn open_matching(
    canonical: &Path,
    before: &std::fs::Metadata,
) -> Result<(Vec<u8>, std::fs::Metadata), OpenMatchError> {
    use std::io::Read;
    let max = crate::workspace_files::MAX_PREVIEW_FILE_BYTES;
    let (mut file, _) = match zeron_harness::bounded_file::open(canonical, max) {
        Ok(pair) => pair,
        Err(error) if error.kind() == std::io::ErrorKind::InvalidInput => {
            return Err(OpenMatchError::NotRegular);
        }
        Err(error) if error.kind() == std::io::ErrorKind::FileTooLarge => {
            return Err(OpenMatchError::Read(HostFileError::TooLarge));
        }
        Err(error)
            if error.kind() == std::io::ErrorKind::NotFound
                || error.kind() == std::io::ErrorKind::NotADirectory =>
        {
            return Err(OpenMatchError::Read(HostFileError::NotFound));
        }
        Err(error) => {
            return Err(OpenMatchError::Read(HostFileError::Io(error.to_string())));
        }
    };
    let opened = file
        .metadata()
        .map_err(|error| OpenMatchError::Read(HostFileError::Io(error.to_string())))?;
    if !crate::workspace_files::same_file_revision(before, &opened) {
        return Err(OpenMatchError::Read(HostFileError::Io(
            CHANGED_MESSAGE.into(),
        )));
    }
    let mut bytes = Vec::new();
    (&mut file)
        .take(max.saturating_add(1))
        .read_to_end(&mut bytes)
        .map_err(|error| OpenMatchError::Read(HostFileError::Io(error.to_string())))?;
    if bytes.len() as u64 > max {
        return Err(OpenMatchError::Read(HostFileError::TooLarge));
    }
    let handle_after = file
        .metadata()
        .map_err(|error| OpenMatchError::Read(HostFileError::Io(error.to_string())))?;
    if !crate::workspace_files::same_file_revision(&opened, &handle_after) {
        return Err(OpenMatchError::Read(HostFileError::Io(
            CHANGED_MESSAGE.into(),
        )));
    }
    Ok((bytes, opened))
}

/// MIME for the file kinds a transcript link may preview inline. Not a
/// blocklist: absent just means the client falls back to extension handling.
fn mime_by_ext(path: &Path) -> Option<String> {
    let mime = match path.extension()?.to_str()?.to_ascii_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "bmp" => "image/bmp",
        "tif" | "tiff" => "image/tiff",
        "avif" => "image/avif",
        "heic" => "image/heic",
        "ico" => "image/x-icon",
        "json" => "application/json",
        "md" | "markdown" => "text/markdown",
        "pdf" => "application/pdf",
        "txt" | "log" => "text/plain",
        _ => return None,
    };
    Some(mime.into())
}

/// `/dev/fd`: reading it would expose the engine's own open descriptors.
fn is_dev_fd(path: &Path) -> bool {
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return false;
    }
    matches!(
        components.next(),
        Some(Component::Normal(name)) if name == "dev"
    ) && matches!(
        components.next(),
        Some(Component::Normal(name)) if name == "fd"
    )
}

/// This host's `/proc` pid entries: `/proc/self`, `/proc/thread-self` (where
/// `/dev/fd` ends up on Linux), and **any** numeric `/proc/<pid>` — engine
/// threads have their own tids, and a child agent process's `environ` holds
/// the same credentials. `environ`, `mem`, `maps`, `fd/…` are all internal.
fn is_proc_pid(path: &Path) -> bool {
    let mut components = path.components();
    if components.next() != Some(Component::RootDir) {
        return false;
    }
    if !matches!(components.next(), Some(Component::Normal(name)) if name == "proc") {
        return false;
    }
    let Some(Component::Normal(entry)) = components.next() else {
        return false;
    };
    entry == "self"
        || entry == "thread-self"
        || entry.to_str().is_some_and(|e| !e.is_empty() && e.bytes().all(|b| b.is_ascii_digit()))
}

/// On Windows, canonical UNC shares (`\\?\UNC\host\share`) are network
/// paths; `\\.\` names a local device (blocked as internal); `\\?\C:\…`
/// is an ordinary local path.
fn windows_device_kind(path: &Path) -> Option<HostPathRejection> {
    if !cfg!(windows) {
        return None;
    }
    let text = path.to_string_lossy();
    if text.starts_with(r"\\?\UNC\") {
        return Some(HostPathRejection::Network);
    }
    if text.starts_with(r"\\.\") {
        return Some(HostPathRejection::Internal);
    }
    None
}

/// `std::fs::canonicalize` when the path exists; otherwise canonicalize the
/// deepest existing ancestor (so symlinks like `/var` → `/private/var` still
/// resolve) and re-append the rest with `.`/`..` handled lexically.
fn canonicalize_lenient(path: &Path) -> PathBuf {
    if let Ok(canonical) = std::fs::canonicalize(path) {
        return canonical;
    }
    let mut rest = Vec::new();
    let mut cursor = path;
    while let Some(parent) = cursor.parent() {
        if let Ok(canonical) = std::fs::canonicalize(cursor) {
            let mut out = canonical;
            for component in rest.iter().rev() {
                match component {
                    Component::CurDir => {}
                    Component::ParentDir => {
                        out.pop();
                    }
                    other => out.push(other.as_os_str()),
                }
            }
            return out;
        }
        rest.push(cursor.components().next_back().unwrap_or(Component::CurDir));
        cursor = parent;
    }
    path.to_path_buf()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn data_dir() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }

    fn policy(dir: &Path) -> HostPathPolicy {
        HostPathPolicy::new(
            dir,
            [dir.join("repos"), dir.join("scratch"), dir.join("worktrees")],
        )
    }

    #[test]
    fn network_paths_rejected() {
        let dir = data_dir();
        let policy = policy(dir.path());
        for written in [
            "//host/share/file.txt",
            "\\\\host\\share\\file.txt",
            "\\/host/share",
            "/\\host/share",
        ] {
            assert_eq!(
                policy.resolve(written),
                Err(HostPathRejection::Network),
                "{written}"
            );
        }
    }

    #[test]
    fn engine_state_and_credentials_blocked() {
        let dir = data_dir();
        let cloud = dir.path().join("cloud");
        std::fs::create_dir_all(&cloud).unwrap();
        std::fs::write(dir.path().join("docs.sqlite3"), b"x").unwrap();
        std::fs::write(cloud.join("git-credentials"), b"x").unwrap();
        let policy = policy(dir.path());
        for path in [
            dir.path().join("docs.sqlite3"),
            dir.path().join("pull-requests.sqlite3-wal"),
            dir.path().join("repos.json"),
            cloud.join("git-credentials"),
            cloud.join("codex-home").join("auth.json"),
            dir.path().to_path_buf(),
        ] {
            let written = path.to_string_lossy().into_owned();
            assert_eq!(
                policy.resolve(&written),
                Err(HostPathRejection::Internal),
                "{written}"
            );
        }
    }

    #[test]
    fn user_workspaces_in_data_dir_allowed() {
        let dir = data_dir();
        let policy = policy(dir.path());
        for file in [
            dir.path().join("repos").join("repo").join("src/a.rs"),
            dir.path().join("scratch").join("chat").join("notes.md"),
            // The default worktree root (~/.zeron/worktrees) sits inside the
            // default data dir: files there are user workspaces.
            dir.path().join("worktrees").join("repo").join("wt").join("x.rs"),
        ] {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, b"x").unwrap();
            let written = file.to_string_lossy().into_owned();
            assert!(policy.resolve(&written).is_ok(), "{written}");
        }
    }

    /// The policy `from_repos` builds: the user roots plus the templates
    /// folder, named by the plugin manager's constant.
    fn policy_with_templates(dir: &Path) -> HostPathPolicy {
        HostPathPolicy::new(
            dir,
            [
                dir.join("repos"),
                dir.join("scratch"),
                dir.join("worktrees"),
                dir.join(crate::plugins::TEMPLATES_DIR),
            ],
        )
    }

    #[test]
    fn templates_folder_readable_rest_of_state_blocked() {
        let dir = data_dir();
        let policy = policy_with_templates(dir.path());
        let manifest = dir.path().join("templates/zeron-bot/zeron-template.json");
        std::fs::create_dir_all(manifest.parent().unwrap()).unwrap();
        std::fs::write(&manifest, b"{}").unwrap();
        let written = manifest.to_string_lossy().into_owned();
        assert!(policy.resolve(&written).is_ok(), "{written}");
        assert!(metadata_of(&policy, &written).is_some());
        assert!(read_file(&policy, &written).is_ok());
        // A missing file under templates is not_found, not blocked.
        let missing = dir.path().join("templates/zeron-bot/app.luau");
        assert!(policy.resolve(&missing.to_string_lossy()).is_ok());

        let plugin = dir.path().join("plugins/p/plugin.json");
        std::fs::create_dir_all(plugin.parent().unwrap()).unwrap();
        std::fs::write(&plugin, b"{}").unwrap();
        std::fs::create_dir_all(dir.path().join("logs")).unwrap();
        std::fs::write(dir.path().join("ipc-token"), b"secret").unwrap();
        std::fs::write(dir.path().join("pull-requests.sqlite3"), b"x").unwrap();
        std::fs::write(dir.path().join("logs/engine.log"), b"x").unwrap();
        for path in [
            plugin,
            dir.path().join("ipc-token"),
            dir.path().join("pull-requests.sqlite3"),
            dir.path().join("logs/engine.log"),
            dir.path().join("template-exports/x.zeron-template"),
            dir.path().to_path_buf(),
        ] {
            let written = path.to_string_lossy().into_owned();
            assert_eq!(
                policy.resolve(&written),
                Err(HostPathRejection::Internal),
                "{written}"
            );
            assert!(metadata_of(&policy, &written).is_none(), "{written}");
            assert!(
                matches!(
                    read_file(&policy, &written),
                    Err(HostFileError::Rejected(HostPathRejection::Internal))
                ),
                "{written}"
            );
        }
    }

    #[cfg(unix)]
    #[test]
    fn symlink_out_of_templates_into_state_blocked() {
        let dir = data_dir();
        let policy = policy_with_templates(dir.path());
        std::fs::write(dir.path().join("ipc-token"), b"secret").unwrap();
        std::fs::create_dir_all(dir.path().join("cloud")).unwrap();
        std::fs::write(dir.path().join("cloud/git-credentials"), b"x").unwrap();
        let templates = dir.path().join("templates");
        std::fs::create_dir_all(&templates).unwrap();
        // templates/evil → ../ipc-token, templates/evil-dir → ../cloud
        std::os::unix::fs::symlink("../ipc-token", templates.join("evil")).unwrap();
        std::os::unix::fs::symlink("../cloud", templates.join("evil-dir")).unwrap();
        for path in [
            templates.join("evil"),
            templates.join("evil-dir/git-credentials"),
        ] {
            let written = path.to_string_lossy().into_owned();
            assert_eq!(
                policy.resolve(&written),
                Err(HostPathRejection::Internal),
                "{written}"
            );
            assert!(metadata_of(&policy, &written).is_none(), "{written}");
            assert!(
                matches!(
                    read_file(&policy, &written),
                    Err(HostFileError::Rejected(HostPathRejection::Internal))
                ),
                "{written}"
            );
        }
    }

    #[test]
    fn custom_worktree_root_inside_data_dir_allowed() {
        let dir = data_dir();
        // A custom worktree location inside the data dir is still a user root.
        let custom = dir.path().join("custom-wt");
        let policy = HostPathPolicy::new(
            dir.path(),
            [dir.path().join("repos"), dir.path().join("scratch"), custom.clone()],
        );
        let file = custom.join("repo").join("wt").join("x.rs");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"x").unwrap();
        assert!(policy.resolve(&file.to_string_lossy()).is_ok());
        // …while its sibling state stays blocked.
        std::fs::write(dir.path().join("repos.json"), b"[]").unwrap();
        assert_eq!(
            policy.resolve(&dir.path().join("repos.json").to_string_lossy()),
            Err(HostPathRejection::Internal)
        );
    }

    #[test]
    fn user_root_outside_or_equal_to_data_dir_never_unblocks_state() {
        let dir = data_dir();
        let cloud = dir.path().join("cloud");
        std::fs::create_dir_all(&cloud).unwrap();
        std::fs::write(cloud.join("git-credentials"), b"x").unwrap();
        let credentials = cloud.join("git-credentials").to_string_lossy().into_owned();
        // Misconfigured/edge roots (`~`, `/`, the data dir itself) are dropped.
        for root in [
            dir.path().parent().unwrap().to_path_buf(),
            dir.path().to_path_buf(),
            PathBuf::from("/"),
        ] {
            let policy = HostPathPolicy::new(dir.path(), [root.clone()]);
            assert_eq!(
                policy.resolve(&credentials),
                Err(HostPathRejection::Internal),
                "root {}",
                root.display()
            );
        }
    }

    #[test]
    fn ssh_and_env_not_blocked() {
        let dir = data_dir();
        let policy = policy(dir.path());
        // `~/` expands; `~/.ssh/x` is a user file, never blocked.
        let resolved = policy.resolve("~/.ssh/x").unwrap();
        assert!(resolved.ends_with(".ssh/x"), "{}", resolved.display());
        let home = repos::home_dir().join(".env");
        assert!(policy.resolve(&home.to_string_lossy()).is_ok());
    }

    #[test]
    fn dev_fd_blocked() {
        let dir = data_dir();
        let policy = policy(dir.path());
        assert_eq!(
            policy.resolve("/dev/fd/3"),
            Err(HostPathRejection::Internal)
        );
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn proc_self_blocked() {
        let dir = data_dir();
        let policy = policy(dir.path());
        let pid = std::process::id().to_string();
        // An engine thread's own tid must not slip through `/proc/<tid>`.
        let tid = std::fs::read_link("/proc/thread-self")
            .ok()
            .and_then(|target| target.file_name().map(|n| n.to_string_lossy().into_owned()))
            .unwrap_or_default();
        let mut blocked = vec![
            "/proc/self/environ".to_string(),
            "/proc/self/fd/1".to_string(),
            "/proc/thread-self/maps".to_string(),
            format!("/proc/{pid}/environ"),
            format!("/proc/{pid}/mem"),
        ];
        if !tid.is_empty() {
            blocked.push(format!("/proc/{tid}/environ"));
        }
        for written in blocked {
            assert_eq!(
                policy.resolve(&written),
                Err(HostPathRejection::Internal),
                "{written}"
            );
        }
    }

    #[test]
    fn relative_path_rejected() {
        let dir = data_dir();
        assert_eq!(
            policy(dir.path()).resolve("src/a.rs"),
            Err(HostPathRejection::NotAbsolute)
        );
    }

    #[test]
    fn symlink_into_state_dir_blocked() {
        let dir = data_dir();
        let cloud = dir.path().join("cloud");
        std::fs::create_dir_all(&cloud).unwrap();
        std::fs::write(cloud.join("git-credentials"), b"x").unwrap();
        // A link outside the data dir pointing into it still canonicalizes in.
        let outside = tempfile::tempdir().unwrap();
        let link = outside.path().join("innocent");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&cloud, &link).unwrap();
        #[cfg(unix)]
        assert_eq!(
            policy(dir.path()).resolve(&link.join("git-credentials").to_string_lossy()),
            Err(HostPathRejection::Internal)
        );
    }

    #[test]
    fn dot_segments_normalized_for_missing_files() {
        let dir = data_dir();
        let written = format!("{}/../docs.sqlite3", dir.path().join("sub").display());
        assert_eq!(
            policy(dir.path()).resolve(&written),
            Err(HostPathRejection::Internal)
        );
    }

    #[test]
    fn metadata_of_reports_kind_size_mime() {
        let dir = data_dir();
        let policy = policy(dir.path());
        let file = dir.path().join("repos/r/note.md");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"hello").unwrap();
        let meta = metadata_of(&policy, &file.to_string_lossy()).unwrap();
        assert_eq!(meta.kind, zeron_proto::HostPathKind::File);
        assert_eq!(meta.size, Some(5));
        assert_eq!(meta.mime.as_deref(), Some("text/markdown"));
        let dir_meta = metadata_of(&policy, &file.parent().unwrap().to_string_lossy()).unwrap();
        assert_eq!(dir_meta.kind, zeron_proto::HostPathKind::Directory);
        assert_eq!(dir_meta.size, None);
    }

    #[test]
    fn metadata_of_nulls_missing_blocked_network() {
        let dir = data_dir();
        let policy = policy(dir.path());
        let missing = dir.path().join("repos/r/nope.rs");
        std::fs::create_dir_all(missing.parent().unwrap()).unwrap();
        assert!(metadata_of(&policy, &missing.to_string_lossy()).is_none());
        std::fs::write(dir.path().join("docs.sqlite3"), b"x").unwrap();
        assert!(metadata_of(&policy, &dir.path().join("docs.sqlite3").to_string_lossy()).is_none());
        assert!(metadata_of(&policy, "//host/share/x").is_none());
        assert!(metadata_of(&policy, "/dev/fd/3").is_none());
        // A dangling symlink is null, never "other".
        #[cfg(unix)]
        {
            let link_dir = dir.path().join("repos/r");
            std::fs::create_dir_all(&link_dir).unwrap();
            let link = link_dir.join("dangling");
            std::os::unix::fs::symlink(link_dir.join("gone"), &link).unwrap();
            assert!(metadata_of(&policy, &link.to_string_lossy()).is_none());
        }
    }

    #[test]
    fn rejection_codes() {
        use zeron_rpc::capability_errors;
        assert_eq!(
            HostPathRejection::Network.code(),
            capability_errors::HOST_FILE_NETWORK_PATH
        );
        assert_eq!(
            HostPathRejection::Internal.code(),
            capability_errors::HOST_FILE_BLOCKED
        );
        assert_eq!(
            HostPathRejection::NotAbsolute.code(),
            capability_errors::HOST_FILE_BLOCKED
        );
    }

    #[cfg(unix)]
    #[test]
    fn read_refuses_an_inode_swapped_between_lstat_and_open() {
        let dir = data_dir();
        let policy = policy(dir.path());
        let file = dir.path().join("repos/r/note.md");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"one").unwrap();
        let canonical = policy.resolve(&file.to_string_lossy()).unwrap();
        let before = std::fs::symlink_metadata(&canonical).unwrap();
        // The path is replaced between the caller's lstat and the open: the
        // open handle names a different inode and must not ship its bytes.
        // Rename the old file aside rather than removing it so its inode
        // cannot be recycled for the replacement (ext4/tmpfs reuse).
        std::fs::rename(&canonical, file.parent().unwrap().join("aside.md")).unwrap();
        std::fs::write(&canonical, b"two").unwrap();
        let error = open_matching(&canonical, &before).unwrap_err();
        assert!(
            matches!(&error, OpenMatchError::Read(HostFileError::Io(message)) if message == CHANGED_MESSAGE),
            "{error:?}"
        );
        // Sanity: without the swap the same file opens and reads.
        let before = std::fs::symlink_metadata(&canonical).unwrap();
        let (bytes, _) = open_matching(&canonical, &before).unwrap();
        assert_eq!(bytes, b"two");
    }

    #[test]
    fn read_file_maps_io_shapes() {
        let dir = data_dir();
        let policy = policy(dir.path());
        let file = dir.path().join("repos/r/note.md");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"hello").unwrap();
        let read = read_file(&policy, &file.to_string_lossy()).unwrap();
        assert_eq!(read.text.as_deref(), Some("hello"));
        assert_eq!(
            read.read_only_reason,
            Some(zeron_proto::WorkspaceReadOnlyReason::OutsideWorkspace)
        );
        // A path component that is a file, not a directory: ENOTDIR reads as
        // `not_found`, and a plain missing file likewise.
        for written in [
            format!("{}/inner", file.display()),
            dir.path().join("repos/r/gone.md").to_string_lossy().into_owned(),
        ] {
            assert!(
                matches!(read_file(&policy, &written), Err(HostFileError::NotFound)),
                "{written}"
            );
        }
    }

    fn chunk_policy_and_file(bytes: &[u8]) -> (tempfile::TempDir, HostPathPolicy, PathBuf) {
        let dir = data_dir();
        let policy = policy(dir.path());
        let file = dir.path().join("repos/r/pic.bin");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, bytes).unwrap();
        (dir, policy, file)
    }

    fn decoded(chunk: &zeron_proto::HostFileChunk) -> Vec<u8> {
        use base64::Engine as _;
        base64::engine::general_purpose::STANDARD
            .decode(&chunk.data)
            .unwrap()
    }

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR";

    #[test]
    fn a_file_comes_in_chunks_that_join_to_its_bytes() {
        let chunk_bytes = zeron_proto::HOST_FILE_CHUNK_BYTES;
        let mut bytes = PNG.to_vec();
        bytes.extend((0..chunk_bytes * 2 + 17).map(|at| (at % 251) as u8));
        let (_dir, policy, file) = chunk_policy_and_file(&bytes);
        let written = file.to_string_lossy();
        let mut joined = Vec::new();
        let mut offset = 0;
        let mut calls = 0;
        let revision = loop {
            let chunk = read_file_chunk(&policy, &written, offset).unwrap();
            calls += 1;
            assert_eq!(chunk.size, bytes.len() as u64);
            assert_eq!(chunk.name, "pic.bin");
            // The first bytes decide, not the name, on every chunk.
            assert_eq!(chunk.mime_type, "image/png");
            assert!(decoded(&chunk).len() <= chunk_bytes);
            joined.extend(decoded(&chunk));
            assert_eq!(chunk.next_offset, joined.len() as u64);
            if chunk.done {
                break chunk.revision;
            }
            offset = chunk.next_offset;
        };
        assert_eq!(joined, bytes);
        assert_eq!(calls, 3);
        // The same file has the same revision whichever chunk is asked.
        assert_eq!(
            read_file_chunk(&policy, &written, 0).unwrap().revision,
            revision
        );
        // Another offset reads from there: a chunk may be asked again.
        let middle = read_file_chunk(&policy, &written, 5).unwrap();
        assert_eq!(decoded(&middle), bytes[5..5 + chunk_bytes]);
        // Past the end: an empty last chunk, never an error.
        let past = read_file_chunk(&policy, &written, u64::MAX).unwrap();
        assert!(past.done && past.data.is_empty());
        assert_eq!(past.next_offset, bytes.len() as u64);
        // A file that changed has another revision.
        std::fs::write(&file, b"short").unwrap();
        let changed = read_file_chunk(&policy, &written, 0).unwrap();
        assert_ne!(changed.revision, revision);
        assert_eq!(decoded(&changed), b"short");
        assert!(changed.done);
    }

    #[cfg(unix)]
    #[test]
    fn another_file_of_the_same_size_and_time_is_another_revision() {
        let (dir, policy, file) = chunk_policy_and_file(b"one");
        let written = file.to_string_lossy();
        let first = read_file_chunk(&policy, &written, 0).unwrap().revision;
        // `cp -p` / `touch -r` and an atomic rename: same length, same mtime.
        let other = dir.path().join("repos/r/other.bin");
        std::fs::write(&other, b"two").unwrap();
        let mtime = std::fs::metadata(&file).unwrap().modified().unwrap();
        std::fs::File::options()
            .write(true)
            .open(&other)
            .unwrap()
            .set_modified(mtime)
            .unwrap();
        std::fs::rename(&other, &file).unwrap();
        let second = read_file_chunk(&policy, &written, 0).unwrap();
        assert_eq!(decoded(&second), b"two");
        assert_ne!(second.revision, first);
        // And the same file keeps its revision.
        assert_eq!(read_file_chunk(&policy, &written, 0).unwrap().revision, second.revision);
    }

    #[test]
    fn an_empty_file_is_one_empty_chunk() {
        let (_dir, policy, file) = chunk_policy_and_file(b"");
        let chunk = read_file_chunk(&policy, &file.to_string_lossy(), 0).unwrap();
        assert!(chunk.done && chunk.data.is_empty() && chunk.size == 0);
        assert_eq!(chunk.mime_type, "application/octet-stream");
    }

    #[test]
    fn the_cap_is_the_picture_ceiling_and_refuses_from_the_first_chunk() {
        let (_dir, policy, file) = chunk_policy_and_file(b"");
        let max = zeron_proto::HOST_FILE_BYTES_MAX as u64;
        assert_eq!(max, zeron_proto::IMAGE_MAX_BYTES as u64);
        // Exactly at the cap is served; one more byte is not (sparse files:
        // no disk is written).
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(max)
            .unwrap();
        let last = read_file_chunk(&policy, &file.to_string_lossy(), max - 1).unwrap();
        assert!(last.done);
        assert_eq!(last.size, max);
        std::fs::OpenOptions::new()
            .write(true)
            .open(&file)
            .unwrap()
            .set_len(max + 1)
            .unwrap();
        for offset in [0, max] {
            let error = read_file_chunk(&policy, &file.to_string_lossy(), offset).unwrap_err();
            assert!(matches!(error, HostFileError::TooLarge), "{error:?}");
        }
        let rpc: zeron_rpc::RpcError = HostFileError::TooLarge.into();
        assert!(matches!(rpc, zeron_rpc::RpcError::Capability(code) if code == "too_large"));
    }

    #[test]
    fn the_mime_is_the_bytes_for_pictures_and_the_extension_for_the_rest() {
        let dir = data_dir();
        let policy = policy(dir.path());
        let mime_of = |name: &str, bytes: &[u8]| {
            let file = dir.path().join("repos/r").join(name);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(&file, bytes).unwrap();
            read_file_chunk(&policy, &file.to_string_lossy(), 0)
                .unwrap()
                .mime_type
        };
        let jpeg: &[u8] = b"\xff\xd8\xff\xe0\0\x10JFIF";
        let gif: &[u8] = b"GIF89a\x01\0\x01\0";
        let webp: &[u8] = b"RIFF\x04\0\0\0WEBPVP8 ";
        assert_eq!(mime_of("a.png", PNG), "image/png");
        assert_eq!(mime_of("a.jpg", jpeg), "image/jpeg");
        assert_eq!(mime_of("a.gif", gif), "image/gif");
        assert_eq!(mime_of("a.webp", webp), "image/webp");
        // No extension, or the wrong one: the bytes say.
        assert_eq!(mime_of("noext", PNG), "image/png");
        assert_eq!(mime_of("a.png", jpeg), "image/jpeg");
        // A name that claims a picture the bytes are not.
        assert_eq!(mime_of("logo.png", &[0; 64]), "application/octet-stream");
        assert_eq!(mime_of("a.JPEG", b"not a jpeg"), "application/octet-stream");
        // Types with no signature here keep their extension's.
        assert_eq!(mime_of("a.svg", b"<svg/>"), "image/svg+xml");
        assert_eq!(mime_of("a.pdf", b"%PDF-1.7"), "application/pdf");
        assert_eq!(mime_of("a.txt", b"hi"), "text/plain");
        assert_eq!(mime_of("a.weird", b"hi"), "application/octet-stream");
    }

    #[test]
    fn a_chunk_goes_through_the_path_gate() {
        let dir = data_dir();
        let policy = policy(dir.path());
        let state = dir.path().join("cloud/credentials.json");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, b"{\"token\":\"secret\"}").unwrap();
        let rejected = |written: &str| match read_file_chunk(&policy, written, 0) {
            Err(HostFileError::Rejected(rejection)) => rejection,
            other => panic!("{written}: {other:?}"),
        };
        assert_eq!(rejected(&state.to_string_lossy()), HostPathRejection::Internal);
        assert_eq!(rejected("//host/share/x"), HostPathRejection::Network);
        assert_eq!(rejected("\\\\host\\share\\x"), HostPathRejection::Network);
        assert_eq!(rejected("relative/pic.png"), HostPathRejection::NotAbsolute);
        assert_eq!(rejected("/dev/fd/0"), HostPathRejection::Internal);
        // The wire codes are `ReadHostFile`'s.
        for (error, code) in [
            (HostFileError::Rejected(HostPathRejection::Internal), "blocked"),
            (HostFileError::Rejected(HostPathRejection::Network), "network_path"),
            (HostFileError::NotFound, "not_found"),
            (HostFileError::NotAFile, "not_a_file"),
        ] {
            let rpc: zeron_rpc::RpcError = error.into();
            assert!(matches!(&rpc, zeron_rpc::RpcError::Capability(c) if c == code), "{rpc}");
        }
        // A user's workspace inside the data dir is open, as for `ReadHostFile`.
        let open = dir.path().join("repos/r/a.png");
        std::fs::create_dir_all(open.parent().unwrap()).unwrap();
        std::fs::write(&open, PNG).unwrap();
        assert!(read_file_chunk(&policy, &open.to_string_lossy(), 0).is_ok());
        // Missing, and a path through a file.
        assert!(matches!(
            read_file_chunk(&policy, &dir.path().join("repos/r/gone.png").to_string_lossy(), 0),
            Err(HostFileError::NotFound)
        ));
        assert!(matches!(
            read_file_chunk(&policy, &format!("{}/inner", open.display()), 0),
            Err(HostFileError::NotFound)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_chunk_never_reads_through_a_link_into_zerons_state() {
        let dir = data_dir();
        let policy = policy(dir.path());
        let state = dir.path().join("cloud/credentials.json");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, b"secret").unwrap();
        std::fs::create_dir_all(dir.path().join("repos/r")).unwrap();
        // The file is a link to the state; so is a folder on the way.
        let file_link = dir.path().join("repos/r/pic.png");
        std::os::unix::fs::symlink(&state, &file_link).unwrap();
        let folder_link = dir.path().join("repos/r/dir");
        std::os::unix::fs::symlink(state.parent().unwrap(), &folder_link).unwrap();
        for written in [
            file_link.to_string_lossy().into_owned(),
            folder_link.join("credentials.json").to_string_lossy().into_owned(),
        ] {
            assert!(
                matches!(
                    read_file_chunk(&policy, &written, 0),
                    Err(HostFileError::Rejected(HostPathRejection::Internal))
                ),
                "{written}"
            );
        }
        // A link to an ordinary file elsewhere resolves and reads.
        let elsewhere = tempfile::tempdir().unwrap();
        let target = elsewhere.path().join("t.png");
        std::fs::write(&target, PNG).unwrap();
        let link = dir.path().join("repos/r/ok.png");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let chunk = read_file_chunk(&policy, &link.to_string_lossy(), 0).unwrap();
        assert_eq!(chunk.name, "t.png");
        assert_eq!(decoded(&chunk), PNG);
    }

    #[cfg(unix)]
    #[test]
    fn a_chunk_refuses_an_inode_swapped_between_lstat_and_open() {
        let dir = data_dir();
        let policy = policy(dir.path());
        let file = dir.path().join("repos/r/pic.png");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"one").unwrap();
        let canonical = policy.resolve(&file.to_string_lossy()).unwrap();
        let before = std::fs::symlink_metadata(&canonical).unwrap();
        let max = zeron_proto::HOST_FILE_BYTES_MAX as u64;
        // Sanity: without the swap the handle opens.
        assert!(open_verified(&canonical, &before, max).is_ok());
        // Replaced after the lstat (the old file renamed aside so its inode
        // is not recycled): the handle names another inode, so nothing is
        // read from it.
        std::fs::rename(&canonical, file.parent().unwrap().join("aside.png")).unwrap();
        std::fs::write(&canonical, b"two").unwrap();
        let error = open_verified(&canonical, &before, max).unwrap_err();
        assert!(
            matches!(&error, HostFileError::Io(message) if message == CHANGED_MESSAGE),
            "{error:?}"
        );
        // Swapped for a link to Zeron's state: opens the state's inode, which
        // is not `before`'s, so it is refused as well.
        let state = dir.path().join("cloud/credentials.json");
        std::fs::create_dir_all(state.parent().unwrap()).unwrap();
        std::fs::write(&state, b"secret").unwrap();
        let before = std::fs::symlink_metadata(&canonical).unwrap();
        std::fs::remove_file(&canonical).unwrap();
        std::os::unix::fs::symlink(&state, &canonical).unwrap();
        let error = open_verified(&canonical, &before, max).unwrap_err();
        assert!(
            matches!(&error, HostFileError::Io(message) if message == CHANGED_MESSAGE),
            "{error:?}"
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_folder_a_fifo_and_a_dangling_link_are_not_files_and_never_hang() {
        let dir = data_dir();
        let policy = policy(dir.path());
        let root = dir.path().join("repos/r");
        std::fs::create_dir_all(&root).unwrap();
        let fifo = root.join("fifo");
        let c_path = std::ffi::CString::new(fifo.as_os_str().as_encoded_bytes()).unwrap();
        // SAFETY: a valid NUL-terminated path.
        assert_eq!(unsafe { libc::mkfifo(c_path.as_ptr(), 0o600) }, 0);
        let dangling = root.join("dangling");
        std::os::unix::fs::symlink(root.join("gone"), &dangling).unwrap();
        for path in [root.clone(), fifo, dangling] {
            let started = std::time::Instant::now();
            let error = read_file_chunk(&policy, &path.to_string_lossy(), 0).unwrap_err();
            assert!(matches!(error, HostFileError::NotAFile), "{}: {error:?}", path.display());
            assert!(started.elapsed() < std::time::Duration::from_secs(5));
        }
    }
}
