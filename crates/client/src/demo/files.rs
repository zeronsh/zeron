//! The demo host's files: a small fixed disk answering the three file RPCs
//! (`GetPathsMetadata`, `ReadWorkspaceFile`, `ReadHostFile`) with the engine's
//! reply shapes and refusals (crates/engine/src/{workspace_files,host_paths}.rs),
//! so a transcript's file links open offline.
//!
//! One disk for every demo host, since a phone only ever asks the chat's own
//! device. Folders are whatever the files' parents imply. The home folder is
//! `/Users/dev`; `~/.zeron/` is Zeron's own state, never served by path.

use zeron_proto::{
    GetPathsMetadataRequest, GetPathsMetadataResult, HostPathKind, HostPathMetadata,
    MAX_GET_PATHS_METADATA, ReadHostFileRequest, ReadWorkspaceFileRequest, WorkspaceFileText,
    WorkspaceLineEnding, WorkspaceReadOnlyReason, WorkspaceTextEncoding,
};
use zeron_rpc::{capability_errors as codes, methods};

use crate::client::ClientInner;
use crate::error::{ClientError, Result};

const HOME: &str = "/Users/dev";
/// The engine's preview ceiling.
const MAX_PREVIEW_BYTES: u64 = 8 * 1024 * 1024;

enum Node {
    Text(&'static str),
    /// Holds a NUL: shown as binary.
    Binary(u64),
    /// Bigger than the preview ceiling (never allocated).
    Huge(u64),
    /// Points at nothing.
    DanglingLink,
    /// Points at an absolute path on the disk.
    Link(&'static str),
}

const MARKDOWN_RS: &str = "\
//! Markdown to display rows.

use crate::layout::display::LinkKind;

/// Every href is classified once, here.
pub fn classify(target: &str) -> LinkKind {
    if let Some(url) = web(target) {
        return LinkKind::Web { url };
    }
    LinkKind::Unknown
}

fn web(target: &str) -> Option<String> {
    target.starts_with(\"https://\").then(|| target.to_owned())
}
";

const FILES: &[(&str, Node)] = &[
    (
        "/Users/dev/zeron/Cargo.toml",
        Node::Text("[workspace]\nmembers = [\"crates/*\"]\nresolver = \"3\"\n"),
    ),
    (
        "/Users/dev/zeron/README.md",
        Node::Text("# Zeron\n\nAgents, from anywhere.\n\n- `crates/mobile`: the phone's core\n"),
    ),
    (
        "/Users/dev/zeron/crates/mobile/src/layout/markdown.rs",
        Node::Text(MARKDOWN_RS),
    ),
    (
        "/Users/dev/zeron/crates/mobile/src/lib.rs",
        Node::Text("pub mod layout;\n"),
    ),
    // A file longer than a screen, for landing on a line.
    (
        "/Users/dev/zeron/crates/client/src/demo/png.rs",
        Node::Text(include_str!("png.rs")),
    ),
    ("/Users/dev/zeron/assets/logo.png", Node::Binary(4096)),
    (
        "/Users/dev/zeron/target/debug/zeron",
        Node::Huge(12 * 1024 * 1024),
    ),
    ("/Users/dev/zeron/docs/latest", Node::DanglingLink),
    // A live link to a file, and one to a folder: `CLAUDE.md` -> `README.md`.
    (
        "/Users/dev/zeron/CLAUDE.md",
        Node::Link("/Users/dev/zeron/README.md"),
    ),
    (
        "/Users/dev/zeron/mobile",
        Node::Link("/Users/dev/zeron/crates/mobile"),
    ),
    (
        "/Users/dev/zeron-ios/README.md",
        Node::Text("# Zeron iOS\n"),
    ),
    (
        "/Users/dev/notes/todo.md",
        Node::Text("# Todo\n\n- [ ] ship the viewer\n- [x] read files from the phone\n"),
    ),
    ("/Users/dev/Projects/blog/draft.md", Node::Text("# Draft\n")),
    (
        "/srv/deploys/edge/wrangler.toml",
        Node::Text("name = \"edge\"\n"),
    ),
    (
        "/tmp/build.log",
        Node::Text("compiling zeron-mobile\nerror[E0308]: mismatched types\n"),
    ),
    // Zeron's own state: listed on the disk, refused by path.
    ("/Users/dev/.zeron/cloud/credentials.json", Node::Text("{}")),
];

/// What a path is on the disk.
enum Entry {
    Folder,
    File(&'static Node),
}

fn entry_at(path: &str) -> Option<Entry> {
    if let Some((_, node)) = FILES.iter().find(|(file, _)| *file == path) {
        return Some(Entry::File(node));
    }
    let prefix = format!("{}/", path.trim_end_matches('/'));
    FILES
        .iter()
        .any(|(file, _)| file.starts_with(&prefix))
        .then_some(Entry::Folder)
}

/// A path with its links followed (the engine canonicalizes before it reads).
enum Canonical {
    Path(String),
    /// A link on the way (or at the end) leads nowhere.
    Dangling,
}

fn node_at(path: &str) -> Option<&'static Node> {
    FILES
        .iter()
        .find(|(file, _)| *file == path)
        .map(|(_, node)| node)
}

fn canonical(path: &str) -> Canonical {
    let mut current = String::new();
    for segment in path.split('/').filter(|s| !s.is_empty()) {
        current.push('/');
        current.push_str(segment);
        match node_at(&current) {
            Some(Node::Link(target)) => match canonical(target) {
                Canonical::Path(resolved) => current = resolved,
                Canonical::Dangling => return Canonical::Dangling,
            },
            Some(Node::DanglingLink) => return Canonical::Dangling,
            _ => {}
        }
    }
    Canonical::Path(current)
}

/// The first link on `path` (the whole path counts), and whether it is the
/// last component.
fn link_on(path: &str) -> Option<bool> {
    let mut current = String::new();
    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    for (at, segment) in segments.iter().enumerate() {
        current.push('/');
        current.push_str(segment);
        if matches!(node_at(&current), Some(Node::Link(_) | Node::DanglingLink)) {
            return Some(at + 1 == segments.len());
        }
    }
    None
}

fn is_internal(path: &str) -> bool {
    path == "/Users/dev/.zeron" || path.starts_with("/Users/dev/.zeron/")
}

fn size_of(node: &Node) -> u64 {
    match node {
        Node::Text(text) => text.len() as u64,
        Node::Binary(size) | Node::Huge(size) => *size,
        Node::DanglingLink | Node::Link(_) => 0,
    }
}

fn mime_of(path: &str) -> Option<&'static str> {
    match path.rsplit('.').next()? {
        "md" => Some("text/markdown"),
        "rs" | "log" => Some("text/plain"),
        "toml" => Some("application/toml"),
        "png" => Some("image/png"),
        _ => None,
    }
}

/// Fold `.` away and refuse `..` (the engine's relative grammar has neither).
fn join_workspace(cwd: &str, relative: &str) -> std::result::Result<String, &'static str> {
    if relative.is_empty() {
        return Err("path must not be empty");
    }
    if relative.contains(['\0', '\\', ':']) {
        return Err("path contains an invalid character");
    }
    if relative.starts_with('/') {
        return Err("path must be workspace-relative");
    }
    let mut path = cwd.trim_end_matches('/').to_owned();
    for segment in relative.split('/') {
        match segment {
            "" | "." | ".." => return Err("invalid file component"),
            name => {
                path.push('/');
                path.push_str(name);
            }
        }
    }
    Ok(path)
}

fn expand_home(path: &str) -> String {
    match path {
        "~" => HOME.to_owned(),
        _ => path
            .strip_prefix("~/")
            .map_or_else(|| path.to_owned(), |rest| format!("{HOME}/{rest}")),
    }
}

fn reply(path: &str, node: &Node, outside: bool) -> WorkspaceFileText {
    let base = |encoding, reason, text: Option<String>, truncated| WorkspaceFileText {
        checkout_id: String::new(),
        path: path.to_owned(),
        line_ending: text.as_ref().map(|t| {
            if t.contains('\n') {
                WorkspaceLineEnding::Lf
            } else {
                WorkspaceLineEnding::None
            }
        }),
        text,
        content_hash: None,
        size: 0,
        modified_at: None,
        encoding,
        read_only_reason: reason,
        truncated,
    };
    let mut file = match node {
        Node::Text(text) => base(
            WorkspaceTextEncoding::Utf8,
            outside.then_some(WorkspaceReadOnlyReason::OutsideWorkspace),
            Some((*text).to_owned()),
            false,
        ),
        Node::Binary(_) => base(
            WorkspaceTextEncoding::Binary,
            Some(WorkspaceReadOnlyReason::Binary),
            None,
            false,
        ),
        Node::Huge(_) => base(
            WorkspaceTextEncoding::Unsupported,
            Some(WorkspaceReadOnlyReason::TooLarge),
            None,
            true,
        ),
        Node::DanglingLink | Node::Link(_) => base(
            WorkspaceTextEncoding::Unsupported,
            Some(WorkspaceReadOnlyReason::Symlink),
            None,
            false,
        ),
    };
    file.size = size_of(node);
    file
}

fn not_a_file(path: &str) -> WorkspaceFileText {
    WorkspaceFileText {
        checkout_id: String::new(),
        path: path.to_owned(),
        text: None,
        content_hash: None,
        size: 0,
        modified_at: None,
        encoding: WorkspaceTextEncoding::Unsupported,
        line_ending: None,
        read_only_reason: Some(WorkspaceReadOnlyReason::NotRegularFile),
        truncated: false,
    }
}

fn json<T: serde::Serialize>(value: &T) -> Result<serde_json::Value> {
    serde_json::to_value(value).map_err(|e| ClientError::Internal(e.to_string()))
}

fn params<T: serde::de::DeserializeOwned>(method: &str, value: &serde_json::Value) -> Result<T> {
    serde_json::from_value(value.clone())
        .map_err(|e| ClientError::host_failure(method, &format!("bad params: {e}")))
}

/// Answer one of the three file RPCs; `None` for any other method.
pub(super) fn serve(
    client: &ClientInner,
    method: &str,
    value: &serde_json::Value,
) -> Result<Option<serde_json::Value>> {
    Ok(Some(match method {
        methods::GET_PATHS_METADATA => {
            let request: GetPathsMetadataRequest = params(method, value)?;
            if request.paths.is_empty() || request.paths.len() > MAX_GET_PATHS_METADATA {
                return Err(ClientError::host_failure(
                    method,
                    &format!("bad params: paths must hold 1..={MAX_GET_PATHS_METADATA} entries"),
                ));
            }
            json(&GetPathsMetadataResult {
                entries: request.paths.iter().map(|path| metadata_of(path)).collect(),
            })?
        }
        methods::READ_HOST_FILE => {
            let request: ReadHostFileRequest = params(method, value)?;
            json(&read_host(method, &request.path)?)?
        }
        methods::READ_WORKSPACE_FILE => {
            let request: ReadWorkspaceFileRequest = params(method, value)?;
            let chat = request
                .target
                .chat_id
                .as_deref()
                .and_then(|id| client.workspace.chat(id))
                .ok_or_else(|| ClientError::host_failure(method, "chat not found"))?;
            let cwd = expand_home(chat.cwd.as_deref().unwrap_or("~"));
            let path = join_workspace(&cwd, &request.path).map_err(|message| {
                ClientError::host_failure(method, &format!("bad params: {message}"))
            })?;
            let file = match link_on(&path) {
                // A link at the end is answered, one on the way refused.
                Some(true) => reply(&request.path, &Node::DanglingLink, false),
                Some(false) => {
                    return Err(ClientError::host_failure(
                        method,
                        "path traverses a symlink",
                    ));
                }
                None => match entry_at(&path) {
                    None => return Err(ClientError::host_failure(method, "file not found")),
                    Some(Entry::Folder) => not_a_file(&request.path),
                    Some(Entry::File(node)) => reply(&request.path, node, false),
                },
            };
            json(&file)?
        }
        _ => return Ok(None),
    }))
}

fn metadata_of(written: &str) -> Option<HostPathMetadata> {
    if written.starts_with("//") || written.starts_with("\\\\") {
        return None;
    }
    let path = expand_home(written);
    if !path.starts_with('/') {
        return None;
    }
    let Canonical::Path(path) = canonical(&path) else {
        return None;
    };
    if is_internal(&path) {
        return None;
    }
    Some(match entry_at(&path)? {
        Entry::Folder => HostPathMetadata {
            kind: HostPathKind::Directory,
            size: None,
            mime: None,
        },
        // A link is never described as a file.
        Entry::File(Node::DanglingLink | Node::Link(_)) => return None,
        Entry::File(node) => HostPathMetadata {
            kind: HostPathKind::File,
            size: Some(size_of(node)),
            mime: mime_of(&path).map(str::to_owned),
        },
    })
}

fn read_host(method: &str, written: &str) -> Result<WorkspaceFileText> {
    let refuse = |code: &str| ClientError::host_failure(method, code);
    if written.starts_with("//") || written.starts_with("\\\\") {
        return Err(refuse(codes::HOST_FILE_NETWORK_PATH));
    }
    let path = expand_home(written);
    if !path.starts_with('/') || is_internal(&path) {
        return Err(refuse(codes::HOST_FILE_BLOCKED));
    }
    let path = match canonical(&path) {
        Canonical::Path(resolved) => resolved,
        Canonical::Dangling => return Ok(reply(&path, &Node::DanglingLink, true)),
    };
    if is_internal(&path) {
        return Err(refuse(codes::HOST_FILE_BLOCKED));
    }
    match entry_at(&path) {
        None => Err(refuse(codes::HOST_FILE_NOT_FOUND)),
        Some(Entry::Folder) => Ok(not_a_file(&path)),
        Some(Entry::File(node)) if size_of(node) > MAX_PREVIEW_BYTES => {
            Err(refuse(codes::HOST_FILE_TOO_LARGE))
        }
        Some(Entry::File(node)) => Ok(reply(&path, node, true)),
    }
}
