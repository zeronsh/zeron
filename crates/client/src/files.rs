//! Reading what a reply names, from the phone: file metadata and file text
//! of the device hosting a chat.
//!
//! Four host RPCs, all forwarded to the chat's device like any other:
//! `GetPathsMetadata` (is it there, and what is it), `ReadWorkspaceFile` (a
//! file inside the chat's root), `ReadHostFile` (an absolute path, read
//! only, independent of any workspace) and `ReadHostFileChunk` (the same
//! path gate, the file's bytes: [`Client::read_file_bytes`]).
//!
//! # Anchoring
//!
//! A link's path arrives as the transcript wrote it (`LinkKind::File` in
//! `zeron-mobile`): the layout knows no root, so every absolute path reads
//! `outside`, and `~/x` / `../x` are kept as written. This module anchors the
//! path to the chat's own folder (`Chat.cwd`) and picks the RPC:
//!
//! - relative, staying inside the folder (`src/a.rs`, `./a.rs`) ⇒
//!   `ReadWorkspaceFile`: the host resolves it from the chat's root;
//! - absolute **inside** the chat's folder ⇒ also `ReadWorkspaceFile`, as the
//!   path relative to it. More exact than `outside` (it *is* in the root), and
//!   the only read that works on a host older than `ReadHostFile`;
//! - a path the workspace read refuses because of a symlink (the file, or a
//!   folder on the way, is one) is read again by its absolute path with
//!   `ReadHostFile`, which resolves it;
//! - anything else (absolute elsewhere, `~/x`, `../x`) ⇒ `ReadHostFile`, with
//!   `../x` and bare relatives made absolute against the folder first.
//!
//! The comparison is lexical: the phone cannot canonicalize. A folder reached
//! through a symlink makes an in-root absolute path read `outside`, which is
//! harmless — `ReadHostFile` serves it all the same.

use base64::Engine as _;
use serde::de::DeserializeOwned;
use zeron_proto::{
    GetPathsMetadataRequest, GetPathsMetadataResult, HOST_FILE_BYTES_MAX, HostFileChunk,
    HostPathKind, MAX_GET_PATHS_METADATA, ReadHostFileChunkRequest, ReadHostFileRequest,
    ReadWorkspaceFileRequest, WorkspaceFileText, WorkspaceReadOnlyReason, WorkspaceTarget,
};
use zeron_rpc::capability_errors as codes;
use zeron_rpc::methods;

use crate::client::Client;
use crate::error::ClientError;

/// What a path is on the host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PathKind {
    File,
    Directory,
    /// A socket, FIFO, device, …: present, not viewable.
    Other,
}

/// One path that exists on the host (`GetPathsMetadata`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PathMeta {
    pub kind: PathKind,
    /// Length of a regular file; `None` for anything else.
    pub size: Option<u64>,
}

/// A file the host read.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileRead {
    /// The text (LF line endings, BOM dropped). `None` when the host could
    /// not give text — see `binary`.
    pub text: Option<String>,
    /// There is no text because the file is binary or not UTF-8.
    pub binary: bool,
    /// The host cut the text short. The engine reads whole files or refuses
    /// ([`FileError::TooLarge`]), so today this is always `false`; it carries
    /// the host's flag for a host that starts truncating.
    pub truncated: bool,
}

/// A file's bytes, read whole ([`Client::read_file_bytes`]).
#[derive(Clone, PartialEq, Eq)]
pub struct FileBytes {
    pub bytes: Vec<u8>,
    /// `type/subtype`, as the host says it: a PNG, JPEG, GIF or WebP by its
    /// first bytes (so a `logo.png` of zeros is not an image), anything else
    /// by its name, `application/octet-stream` when neither knows.
    pub mime: String,
    /// The file's own name (the last part of its resolved path).
    pub name: String,
    /// Length of the file; always `bytes.len()`.
    pub size: u64,
}

impl std::fmt::Debug for FileBytes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileBytes")
            .field("bytes", &format_args!("{} bytes", self.bytes.len()))
            .field("mime", &self.mime)
            .field("name", &self.name)
            .field("size", &self.size)
            .finish()
    }
}

impl FileBytes {
    /// Whether the viewer can draw it: a PNG, JPEG, GIF or WebP (the host
    /// has checked the bytes, not just the name).
    pub fn is_image(&self) -> bool {
        is_image_mime(&self.mime)
    }
}

/// The picture types the host names from a file's first bytes.
pub fn is_image_mime(mime: &str) -> bool {
    matches!(mime, "image/png" | "image/jpeg" | "image/gif" | "image/webp")
}

/// Why a file could not be read or described.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum FileError {
    /// No such file (or the chat's folder is gone).
    #[error("no such file")]
    NotFound,
    /// Over the host's ceiling: 8 MiB for text, 10 MiB for bytes.
    #[error("the file is too large to preview")]
    TooLarge,
    /// The host refuses to serve it: Zeron's own state, or a file its
    /// operating system won't let the engine read.
    #[error("the host does not serve this file")]
    Blocked,
    /// A network share (`//host/share`): never opened.
    #[error("network paths are not opened")]
    NetworkPath,
    /// The chat's computer cannot be reached.
    #[error("the chat's computer is offline")]
    Offline,
    /// A folder, FIFO, device or dangling symlink — present, not a file.
    #[error("not a regular file")]
    NotAFile,
    /// The host predates the method (`UnknownMethod`).
    #[error("the chat's computer needs a newer Zeron to read this")]
    Unsupported,
    #[error("{0}")]
    Other(String),
}

impl FileError {
    /// A failed host call, in the file vocabulary. The host's own refusals
    /// come back as [`ClientError::host_failure`] text: the stable codes of
    /// `ReadHostFile`, and the one message `ReadWorkspaceFile` has for a
    /// missing file (the engine gives that error no code).
    fn of(method: &str, error: ClientError) -> Self {
        if let Some(code) = error.host_failure_of(method) {
            let by_path = matches!(
                method,
                methods::READ_HOST_FILE | methods::READ_HOST_FILE_CHUNK
            );
            let known = match code {
                codes::HOST_FILE_NOT_FOUND if by_path => Some(Self::NotFound),
                "file not found" if method == methods::READ_WORKSPACE_FILE => {
                    Some(Self::NotFound)
                }
                codes::HOST_FILE_TOO_LARGE if by_path => Some(Self::TooLarge),
                codes::HOST_FILE_BLOCKED if by_path => Some(Self::Blocked),
                "file escaped workspace" if method == methods::READ_WORKSPACE_FILE => {
                    Some(Self::Blocked)
                }
                codes::HOST_FILE_NETWORK_PATH if by_path => Some(Self::NetworkPath),
                codes::HOST_FILE_NOT_A_FILE if method == methods::READ_HOST_FILE_CHUNK => {
                    Some(Self::NotAFile)
                }
                _ => None,
            };
            return known.unwrap_or_else(|| Self::Other(code.to_owned()));
        }
        match error {
            ClientError::HostUnavailable(_) | ClientError::Network(_) => Self::Offline,
            ClientError::Unsupported(_) => Self::Unsupported,
            other => Self::Other(other.to_string()),
        }
    }
}

impl Client {
    /// What each of `paths` is on the device hosting `chat_id`, in order;
    /// `None` for one that is missing, blocked, a network share — or that
    /// cannot be anchored (a relative path in a chat with no known folder).
    /// Relative paths are taken from the chat's folder, `~/x` from the host's
    /// home. Any number of paths: the host takes 64 at a time.
    pub async fn paths_metadata(
        &self,
        chat_id: &str,
        paths: &[String],
    ) -> Result<Vec<Option<PathMeta>>, FileError> {
        let (device, cwd) = self.chat_files_host(chat_id)?;
        let mut found: Vec<Option<PathMeta>> = vec![None; paths.len()];
        let asked: Vec<(usize, String)> = paths
            .iter()
            .enumerate()
            .filter_map(|(at, path)| Some((at, resolve(cwd.as_deref(), path).ok()?.absolute)))
            .collect();
        for batch in asked.chunks(MAX_GET_PATHS_METADATA) {
            let request = GetPathsMetadataRequest {
                paths: batch.iter().map(|(_, path)| path.clone()).collect(),
            };
            let result: GetPathsMetadataResult = self
                .files_call(&device, methods::GET_PATHS_METADATA, &request)
                .await?;
            if result.entries.len() != batch.len() {
                return Err(FileError::Other(
                    "the host answered with the wrong number of entries".into(),
                ));
            }
            for ((at, _), entry) in batch.iter().zip(result.entries) {
                found[*at] = entry.map(|entry| PathMeta {
                    kind: match entry.kind {
                        HostPathKind::File => PathKind::File,
                        HostPathKind::Directory => PathKind::Directory,
                        HostPathKind::Other => PathKind::Other,
                    },
                    size: entry.size,
                });
            }
        }
        Ok(found)
    }

    /// The text of `path` (as a link wrote it) on the device hosting
    /// `chat_id`, read-only. `outside` is the link's own flag (`LinkKind::File`):
    /// `false` takes `path` as relative to the chat's folder and asks the
    /// host for it there, needing no folder here; `true` anchors it first —
    /// see the module note — and reads inside the folder or on the host.
    pub async fn read_file(
        &self,
        chat_id: &str,
        path: &str,
        outside: bool,
    ) -> Result<FileRead, FileError> {
        let (device, cwd) = self.chat_files_host(chat_id)?;
        match anchor(cwd.as_deref(), path, outside)? {
            Anchor::Workspace(relative) => {
                let request = ReadWorkspaceFileRequest {
                    target: WorkspaceTarget {
                        chat_id: Some(chat_id.to_owned()),
                        space_id: None,
                        checkout_path: None,
                    },
                    path: relative,
                };
                let read: Result<WorkspaceFileText, ClientError> = self
                    .host_call(&device, methods::READ_WORKSPACE_FILE, &request)
                    .await;
                let through_a_link = match &read {
                    Ok(file) => file.read_only_reason == Some(WorkspaceReadOnlyReason::Symlink),
                    Err(error) => {
                        error.host_failure_of(methods::READ_WORKSPACE_FILE)
                            == Some(TRAVERSES_SYMLINK)
                    }
                };
                // A workspace read refuses a symlink (the last component, or
                // one on the way) and says so; the host's own read resolves
                // it. Only the absolute path can ask that, so a path we
                // can't make absolute keeps the workspace answer.
                if through_a_link && let Ok(resolved) = resolve(cwd.as_deref(), path) {
                    return self.read_host(&device, resolved.absolute).await;
                }
                match read {
                    Ok(file) => classify(file),
                    Err(error) => Err(FileError::of(methods::READ_WORKSPACE_FILE, error)),
                }
            }
            Anchor::Host(absolute) => self.read_host(&device, absolute).await,
        }
    }

    /// The bytes of `path` (as a link wrote it) on the device hosting
    /// `chat_id`, whole, at most 10 MiB — for an image to draw or a file to
    /// save. `path` and `outside` are `read_file`'s, and the path is anchored
    /// the same way; only the read differs: always the host's own
    /// (`ReadHostFileChunk`, by the absolute path, a symlink followed), so a
    /// relative path needs the chat's folder (`FileError::Other` when it is
    /// not known). Errors are `read_file`'s kinds: `NotFound`, `TooLarge`
    /// (over 10 MiB), `Blocked`, `NetworkPath`, `Offline`, `NotAFile` (a
    /// folder, FIFO, device, dangling link), `Unsupported` (a host older
    /// than the call).
    ///
    /// Chunks of about 384 KiB, one call each. A file that changes while it
    /// is read is read again from the start, once.
    pub async fn read_file_bytes(
        &self,
        chat_id: &str,
        path: &str,
        _outside: bool,
    ) -> Result<FileBytes, FileError> {
        let (device, cwd) = self.chat_files_host(chat_id)?;
        // Anchored as `read_file` does; the host read takes the whole path.
        let absolute = resolve(cwd.as_deref(), path)?.absolute;
        for attempt in 0..2 {
            match self.read_chunks(&device, &absolute).await {
                Err(FileError::Other(message)) if message == CHANGED && attempt == 0 => {}
                result => return result,
            }
        }
        Err(FileError::Other(CHANGED.into()))
    }

    async fn read_chunks(&self, device: &str, absolute: &str) -> Result<FileBytes, FileError> {
        let bad = |what: &str| FileError::Other(format!("the host sent a bad chunk: {what}"));
        let mut bytes: Vec<u8> = Vec::new();
        let mut first: Option<HostFileChunk> = None;
        // Whole file at the biggest chunk, plus the empty one past the end.
        let most = HOST_FILE_BYTES_MAX / zeron_proto::HOST_FILE_CHUNK_BYTES + 2;
        for _ in 0..most {
            let request = ReadHostFileChunkRequest {
                path: absolute.to_owned(),
                offset: bytes.len() as u64,
            };
            let chunk: HostFileChunk = self
                .files_call(device, methods::READ_HOST_FILE_CHUNK, &request)
                .await?;
            if chunk.size > HOST_FILE_BYTES_MAX as u64 {
                return Err(FileError::TooLarge);
            }
            if let Some(first) = &first
                && (first.revision != chunk.revision || first.size != chunk.size)
            {
                return Err(FileError::Other(CHANGED.into()));
            }
            let data = base64::engine::general_purpose::STANDARD
                .decode(&chunk.data)
                .map_err(|_| bad("not base64"))?;
            if chunk.next_offset != bytes.len() as u64 + data.len() as u64 {
                return Err(bad("it does not continue where the last ended"));
            }
            if data.is_empty() && !chunk.done {
                return Err(bad("empty, and not the last"));
            }
            bytes.extend_from_slice(&data);
            if bytes.len() as u64 > chunk.size {
                return Err(bad("more than the file's size"));
            }
            let done = chunk.done;
            let first = first.get_or_insert(chunk);
            if done {
                if bytes.len() as u64 != first.size {
                    return Err(FileError::Other(CHANGED.into()));
                }
                return Ok(FileBytes {
                    size: first.size,
                    mime: std::mem::take(&mut first.mime_type),
                    name: std::mem::take(&mut first.name),
                    bytes,
                });
            }
        }
        Err(bad("it never ends"))
    }

    async fn read_host(&self, device: &str, absolute: String) -> Result<FileRead, FileError> {
        let request = ReadHostFileRequest { path: absolute };
        let file: WorkspaceFileText = self
            .files_call(device, methods::READ_HOST_FILE, &request)
            .await?;
        classify(file)
    }

    /// The device hosting `chat_id` and the folder it works in.
    pub(crate) fn chat_files_host(&self, chat_id: &str) -> Result<(String, Option<String>), FileError> {
        let chat = self
            .inner
            .workspace
            .chat(chat_id)
            .ok_or_else(|| FileError::Other(format!("unknown chat {chat_id}")))?;
        Ok((
            chat.device_id,
            chat_folder(chat.cwd, chat.space_id.is_some()),
        ))
    }

    pub(crate) async fn files_call<T: DeserializeOwned>(
        &self,
        device: &str,
        method: &str,
        request: &impl serde::Serialize,
    ) -> Result<T, FileError> {
        self.host_call(device, method, request)
            .await
            .map_err(|error| FileError::of(method, error))
    }

    pub(crate) async fn host_call<T: DeserializeOwned>(
        &self,
        device: &str,
        method: &str,
        request: &impl serde::Serialize,
    ) -> Result<T, ClientError> {
        let params =
            serde_json::to_value(request).map_err(|e| ClientError::Internal(e.to_string()))?;
        let reply = self.inner.host_rpc(device, method, params).await?;
        serde_json::from_value(reply)
            .map_err(|e| ClientError::host_failure(method, &format!("unreadable reply: {e}")))
    }
}

/// What a chunked read says when the file changed under it.
const CHANGED: &str = "the file changed while it was being read";

/// `ReadWorkspaceFile`'s failure for a path with a symlink before its last
/// component (the engine gives it no code).
const TRAVERSES_SYMLINK: &str = "path traverses a symlink";

/// The folder a chat works in, as the engine reads it: a chat with no project
/// and no folder works in the host's home (`resolve_chat_cwd`'s `~`).
fn chat_folder(cwd: Option<String>, has_project: bool) -> Option<String> {
    cwd.or_else(|| (!has_project).then(|| "~".to_owned()))
}

/// What the host's reply means for a viewer: text, "no text", or why not.
fn classify(file: WorkspaceFileText) -> Result<FileRead, FileError> {
    match (file.read_only_reason, &file.text) {
        (Some(WorkspaceReadOnlyReason::NotRegularFile | WorkspaceReadOnlyReason::Symlink), _) => {
            Err(FileError::NotAFile)
        }
        (Some(WorkspaceReadOnlyReason::PermissionDenied), None) => Err(FileError::Blocked),
        // Over the preview ceiling: `ReadWorkspaceFile` says so in the reply
        // (no text, `truncated`) where `ReadHostFile` fails with a code.
        (Some(WorkspaceReadOnlyReason::TooLarge), None) => Err(FileError::TooLarge),
        _ => Ok(FileRead {
            binary: file.text.is_none(),
            text: file.text,
            truncated: file.truncated,
        }),
    }
}

// ── anchoring ──────────────────────────────────────────────────────────────

#[derive(Debug, PartialEq, Eq)]
enum Anchor {
    /// Relative to the chat's root: `ReadWorkspaceFile`.
    Workspace(String),
    /// Absolute (`~/` allowed): `ReadHostFile`.
    Host(String),
}

#[derive(Debug, PartialEq, Eq)]
struct Resolved {
    /// Absolute (`/…`, or `~/…` for the host's home), `.`/`..` folded.
    absolute: String,
    /// The same path relative to the chat's folder, when it is inside it
    /// (never empty: the folder itself is not "inside" itself).
    inside: Option<String>,
}

/// Choose the RPC and the path it takes. See the module note.
///
/// Not handled (the phone can't know): a projectless chat's scratch folder
/// `~/.zeron/scratch/<name>` when the host keeps its data elsewhere
/// (`ZERON_DATA_DIR`) — such a folder reads as the home-relative path it
/// names, so a path inside it goes to the host read rather than the root
/// read, which still works — and Windows paths (`C:\…`), which are neither
/// absolute nor relative here and reach the workspace read as a relative
/// name the host refuses.
fn anchor(cwd: Option<&str>, path: &str, outside: bool) -> Result<Anchor, FileError> {
    if !outside && let Some(relative) = bare_relative(path) {
        return Ok(Anchor::Workspace(relative));
    }
    let resolved = resolve(cwd, path)?;
    Ok(match resolved.inside {
        Some(relative) => Anchor::Workspace(relative),
        None => Anchor::Host(resolved.absolute),
    })
}

/// `src/a.rs` / `./a.rs` as `src/a.rs` / `a.rs`: a relative path that never
/// leaves the folder it is relative to. `None` for anything else.
fn bare_relative(path: &str) -> Option<String> {
    if path.starts_with(['/', '\\']) || path == "~" || path.starts_with("~/") {
        return None;
    }
    let mut kept: Vec<&str> = Vec::new();
    for segment in path.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                kept.pop()?;
            }
            name => kept.push(name),
        }
    }
    (!kept.is_empty()).then(|| kept.join("/"))
}

/// A path the phone can name without the host: `/…` or home-relative `~/…`.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Rooted {
    home: bool,
    segments: Vec<String>,
}

impl Rooted {
    /// `None` for a relative path.
    fn parse(path: &str) -> Option<Result<Self, FileError>> {
        let (home, rest) = if path == "~" {
            (true, "")
        } else if let Some(rest) = path.strip_prefix("~/") {
            (true, rest)
        } else if let Some(rest) = path.strip_prefix('/') {
            (false, rest)
        } else {
            return None;
        };
        let mut rooted = Self {
            home,
            segments: Vec::new(),
        };
        Some(rooted.push(rest).map(|()| rooted))
    }

    /// Append `relative`, folding `.` and `..` (above `/` stays at `/`).
    fn push(&mut self, relative: &str) -> Result<(), FileError> {
        for segment in relative.split('/') {
            match segment {
                "" | "." => {}
                ".." => {
                    if self.segments.pop().is_none() && self.home {
                        return Err(FileError::Other("the path leaves the home folder".into()));
                    }
                }
                name => self.segments.push(name.to_owned()),
            }
        }
        Ok(())
    }

    fn render(&self) -> String {
        match (self.home, self.segments.is_empty()) {
            (true, true) => "~".into(),
            (true, false) => format!("~/{}", self.segments.join("/")),
            (false, true) => "/".into(),
            (false, false) => format!("/{}", self.segments.join("/")),
        }
    }

    /// `self` relative to `base`, when strictly inside it.
    fn within(&self, base: &Self) -> Option<String> {
        if self.home != base.home {
            return None;
        }
        let rest = self.segments.strip_prefix(base.segments.as_slice())?;
        (!rest.is_empty()).then(|| rest.join("/"))
    }
}

/// `//host/share` and friends: handed to the host as written, which refuses
/// them by name. Folding them like paths would turn a share into `/host/…`.
fn is_network(path: &str) -> bool {
    ["//", "\\\\", "\\/", "/\\"]
        .iter()
        .any(|prefix| path.starts_with(prefix))
}

fn resolve(cwd: Option<&str>, path: &str) -> Result<Resolved, FileError> {
    if is_network(path) {
        return Ok(Resolved {
            absolute: path.to_owned(),
            inside: None,
        });
    }
    let base = cwd.map(str::trim).and_then(Rooted::parse).transpose()?;
    let absolute = match Rooted::parse(path) {
        Some(rooted) => rooted?,
        None => {
            let mut joined = base
                .clone()
                .ok_or_else(|| FileError::Other("this chat's folder is not known".into()))?;
            joined.push(path)?;
            joined
        }
    };
    let inside = base.as_ref().and_then(|base| absolute.within(base));
    Ok(Resolved {
        absolute: absolute.render(),
        inside,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ws(path: &str) -> Anchor {
        Anchor::Workspace(path.into())
    }

    fn host(path: &str) -> Anchor {
        Anchor::Host(path.into())
    }

    const CWD: Option<&str> = Some("/Users/dev/zeron");

    #[test]
    fn a_relative_path_reads_in_the_root_without_knowing_the_folder() {
        assert_eq!(anchor(None, "src/a.rs", false), Ok(ws("src/a.rs")));
        assert_eq!(anchor(None, "./src//a.rs", false), Ok(ws("src/a.rs")));
        assert_eq!(anchor(CWD, "a/../b.rs", false), Ok(ws("b.rs")));
    }

    #[test]
    fn an_absolute_path_inside_the_folder_reads_in_the_root() {
        assert_eq!(
            anchor(CWD, "/Users/dev/zeron/crates/a.rs", true),
            Ok(ws("crates/a.rs"))
        );
        // Written with dots, it is still the same file.
        assert_eq!(
            anchor(CWD, "/Users/dev/zeron/crates/../a.rs", true),
            Ok(ws("a.rs"))
        );
        // A trailing slash on the folder doesn't matter.
        assert_eq!(
            anchor(Some("/Users/dev/zeron/"), "/Users/dev/zeron/a.rs", true),
            Ok(ws("a.rs"))
        );
        // Not a lexical prefix: a sibling that shares a name prefix is outside.
        assert_eq!(
            anchor(CWD, "/Users/dev/zeron-ios/a.rs", true),
            Ok(host("/Users/dev/zeron-ios/a.rs"))
        );
    }

    #[test]
    fn an_absolute_path_elsewhere_reads_on_the_host() {
        assert_eq!(
            anchor(CWD, "/tmp/build.log", true),
            Ok(host("/tmp/build.log"))
        );
        assert_eq!(
            anchor(None, "/tmp/build.log", true),
            Ok(host("/tmp/build.log"))
        );
        // The folder itself is a path, not a file in it.
        assert_eq!(
            anchor(CWD, "/Users/dev/zeron", true),
            Ok(host("/Users/dev/zeron"))
        );
        // A path marked relative that is not: never sent to ReadWorkspaceFile.
        assert_eq!(anchor(CWD, "/tmp/x", false), Ok(host("/tmp/x")));
        assert_eq!(anchor(CWD, "~/x", false), Ok(host("~/x")));
    }

    #[test]
    fn dot_dot_and_bare_relatives_are_made_absolute_against_the_folder() {
        assert_eq!(
            anchor(CWD, "../notes/todo.md", true),
            Ok(host("/Users/dev/notes/todo.md"))
        );
        assert_eq!(anchor(CWD, "../../..", true), Ok(host("/")));
        assert_eq!(
            anchor(CWD, "../../../../etc/hosts", true),
            Ok(host("/etc/hosts"))
        );
        // `../zeron/a.rs` comes back into the folder: that is a root read.
        assert_eq!(anchor(CWD, "../zeron/a.rs", true), Ok(ws("a.rs")));
        assert_eq!(anchor(CWD, "src/a.rs", true), Ok(ws("src/a.rs")));
        // No folder, nothing to anchor to.
        assert!(matches!(
            anchor(None, "../x", true),
            Err(FileError::Other(_))
        ));
        assert!(matches!(anchor(None, "x", true), Err(FileError::Other(_))));
        assert!(matches!(
            anchor(None, "../x", false),
            Err(FileError::Other(_))
        ));
    }

    #[test]
    fn home_paths_stay_home_relative_for_the_host_to_expand() {
        assert_eq!(anchor(CWD, "~/notes.md", true), Ok(host("~/notes.md")));
        assert_eq!(anchor(CWD, "~/a/../notes.md", true), Ok(host("~/notes.md")));
        assert!(matches!(
            anchor(CWD, "~/..", true),
            Err(FileError::Other(_))
        ));
        // A projectless chat's folder is home-relative too (`~/.zeron/scratch/…`).
        let scratch = Some("~/.zeron/scratch/2026-11-30-ab12cd34");
        assert_eq!(
            anchor(scratch, "~/.zeron/scratch/2026-11-30-ab12cd34/a.md", true),
            Ok(ws("a.md"))
        );
        assert_eq!(
            anchor(scratch, "../b.md", true),
            Ok(host("~/.zeron/scratch/b.md"))
        );
        assert_eq!(
            anchor(scratch, "/Users/dev/a.md", true),
            Ok(host("/Users/dev/a.md"))
        );
        // A legacy projectless chat works in the home folder.
        assert_eq!(anchor(Some("~"), "~/a.md", true), Ok(ws("a.md")));
        assert_eq!(anchor(Some("~"), "b.md", true), Ok(ws("b.md")));
    }

    #[test]
    fn network_paths_reach_the_host_as_written() {
        for path in ["//server/share/a", "\\\\server\\share\\a"] {
            assert_eq!(anchor(CWD, path, true), Ok(host(path)));
            assert_eq!(anchor(CWD, path, false), Ok(host(path)));
        }
    }

    #[test]
    fn metadata_asks_for_the_absolute_path() {
        let asked = |path| resolve(CWD, path).map(|r| r.absolute);
        assert_eq!(asked("src/a.rs"), Ok("/Users/dev/zeron/src/a.rs".into()));
        assert_eq!(asked("./a.rs"), Ok("/Users/dev/zeron/a.rs".into()));
        assert_eq!(asked("../b.rs"), Ok("/Users/dev/b.rs".into()));
        assert_eq!(asked("/tmp/x"), Ok("/tmp/x".into()));
        assert_eq!(asked("~/x"), Ok("~/x".into()));
        assert!(resolve(None, "src/a.rs").is_err());
        assert_eq!(
            resolve(None, "/tmp/x").map(|r| r.absolute),
            Ok("/tmp/x".into())
        );
    }

    fn reply(text: Option<&str>, reason: Option<WorkspaceReadOnlyReason>) -> WorkspaceFileText {
        use zeron_proto::WorkspaceTextEncoding as E;
        WorkspaceFileText {
            checkout_id: String::new(),
            path: "a".into(),
            text: text.map(str::to_owned),
            content_hash: None,
            size: 3,
            modified_at: None,
            encoding: if text.is_some() { E::Utf8 } else { E::Binary },
            line_ending: None,
            read_only_reason: reason,
            truncated: false,
        }
    }

    #[test]
    fn replies_classify_for_the_viewer() {
        use WorkspaceReadOnlyReason as R;
        let text = classify(reply(Some("hi\n"), None)).unwrap();
        assert_eq!(
            (text.text.as_deref(), text.binary, text.truncated),
            (Some("hi\n"), false, false)
        );
        // Text a host marks read-only (outside the root, big, mixed endings) is text.
        for reason in [R::OutsideWorkspace, R::TooLarge, R::MixedLineEndings] {
            assert_eq!(
                classify(reply(Some("x"), Some(reason)))
                    .unwrap()
                    .text
                    .as_deref(),
                Some("x")
            );
        }
        for reason in [R::Binary, R::UnsupportedEncoding] {
            let read = classify(reply(None, Some(reason))).unwrap();
            assert!(read.binary && read.text.is_none());
        }
        assert_eq!(
            classify(reply(None, Some(R::NotRegularFile))),
            Err(FileError::NotAFile)
        );
        assert_eq!(
            classify(reply(None, Some(R::Symlink))),
            Err(FileError::NotAFile)
        );
        assert_eq!(
            classify(reply(None, Some(R::TooLarge))),
            Err(FileError::TooLarge)
        );
        assert_eq!(
            classify(reply(None, Some(R::PermissionDenied))),
            Err(FileError::Blocked)
        );
        let mut cut = reply(Some("ab"), None);
        cut.truncated = true;
        assert!(classify(cut).unwrap().truncated);
    }

    #[test]
    fn host_failures_map_to_file_errors() {
        let fail = |method: &str, message: &str| {
            FileError::of(method, ClientError::host_failure(method, message))
        };
        let host = methods::READ_HOST_FILE;
        let workspace = methods::READ_WORKSPACE_FILE;
        assert_eq!(fail(host, "not_found"), FileError::NotFound);
        assert_eq!(fail(host, "too_large"), FileError::TooLarge);
        assert_eq!(fail(host, "blocked"), FileError::Blocked);
        assert_eq!(fail(host, "network_path"), FileError::NetworkPath);
        assert_eq!(fail(workspace, "file not found"), FileError::NotFound);
        assert_eq!(
            fail(workspace, "file escaped workspace"),
            FileError::Blocked
        );
        // The bytes call has the same codes, and one more.
        let chunk = methods::READ_HOST_FILE_CHUNK;
        assert_eq!(fail(chunk, "not_found"), FileError::NotFound);
        assert_eq!(fail(chunk, "too_large"), FileError::TooLarge);
        assert_eq!(fail(chunk, "blocked"), FileError::Blocked);
        assert_eq!(fail(chunk, "network_path"), FileError::NetworkPath);
        assert_eq!(fail(chunk, "not_a_file"), FileError::NotAFile);
        assert_eq!(fail(host, "not_a_file"), FileError::Other("not_a_file".into()));
        assert_eq!(
            FileError::of(
                chunk,
                ClientError::Unsupported("ReadHostFileChunk on dev-mac".into())
            ),
            FileError::Unsupported
        );
        assert_eq!(
            FileError::of(chunk, ClientError::HostUnavailable("dev-mac".into())),
            FileError::Offline
        );
        // A code is read for its own method only.
        assert_eq!(
            fail(workspace, "not_found"),
            FileError::Other("not_found".into())
        );
        assert_eq!(
            fail(workspace, "bad params: path contains an invalid character"),
            FileError::Other("bad params: path contains an invalid character".into())
        );
        let call = |error| FileError::of(host, error);
        assert_eq!(
            call(ClientError::HostUnavailable("dev-mac".into())),
            FileError::Offline
        );
        assert_eq!(
            call(ClientError::Network("down".into())),
            FileError::Offline
        );
        assert_eq!(
            call(ClientError::Unsupported("ReadHostFile on dev-mac".into())),
            FileError::Unsupported
        );
        // Another method's failure is not this one's code.
        assert_eq!(
            call(ClientError::host_failure("Other", "not_found")),
            FileError::Other("host error: Other: not_found".into())
        );
    }

    #[test]
    fn only_the_four_pictures_the_host_names_from_bytes_are_images() {
        for mime in ["image/png", "image/jpeg", "image/gif", "image/webp"] {
            assert!(is_image_mime(mime), "{mime}");
        }
        // Named by extension only, or no picture at all.
        for mime in ["image/svg+xml", "image/bmp", "image/heic", "application/octet-stream", "text/plain", ""] {
            assert!(!is_image_mime(mime), "{mime}");
        }
    }

    #[test]
    fn a_chat_without_project_or_folder_works_in_the_home() {
        assert_eq!(chat_folder(None, false).as_deref(), Some("~"));
        assert_eq!(chat_folder(None, true), None);
        assert_eq!(chat_folder(Some("/a".into()), false).as_deref(), Some("/a"));
        // …so its relative paths anchor to the host's home.
        let home = chat_folder(None, false);
        assert_eq!(
            resolve(home.as_deref(), "notes/a.md").map(|r| r.absolute),
            Ok("~/notes/a.md".into())
        );
        assert_eq!(anchor(home.as_deref(), "~/a.md", true), Ok(ws("a.md")));
    }
}
