//! The demo host's files: a small fixed disk answering the file RPCs
//! (`GetPathsMetadata`, `ReadWorkspaceFile`, `ReadHostFile`,
//! `ReadHostFileChunk` (a file's bytes), and the name
//! search `WarmWorkspaceSearch` / `SearchWorkspaceFiles` a link is looked for
//! by) with the engine's reply shapes and refusals
//! (crates/engine/src/{workspace_files,host_paths}.rs), so a transcript's
//! file links open offline.
//!
//! The search index is the disk under the chat's root, as the engine's is:
//! no links, nothing ignored (`target/`) or hidden (`.zeron/`), a folder
//! implied by a file's path a place of its own. The root
//! [`BUILDING_ROOT`] never finishes its first scan, for a link to show its
//! "still looking" state.
//! One disk for every demo host, since a phone only ever asks the chat's own
//! device. Folders are whatever the files' parents imply. The home folder is
//! `/Users/dev`; `~/.zeron/` is Zeron's own state, never served by path.

use zeron_proto::{
    GetPathsMetadataRequest, GetPathsMetadataResult, HostPathKind, HostPathMetadata,
    HOST_FILE_BYTES_MAX, HOST_FILE_CHUNK_BYTES, HostFileChunk, MAX_GET_PATHS_METADATA,
    ReadHostFileChunkRequest, ReadHostFileRequest, ReadWorkspaceFileRequest,
    SearchWorkspaceFilesRequest, WarmWorkspaceSearchRequest, WarmWorkspaceSearchResult,
    WorkspaceEntryKind, WorkspaceFileSearchMatch, WorkspaceFileText, WorkspaceLineEnding,
    WorkspaceReadOnlyReason, WorkspaceSearchIndexState, WorkspaceTextEncoding,
};
use zeron_rpc::{capability_errors as codes, methods};

use crate::client::ClientInner;
use crate::error::{ClientError, Result};

const HOME: &str = "/Users/dev";
/// A chat working here has an index still being built (never done).
const BUILDING_ROOT: &str = "/Users/dev/zeron-ios";
/// The engine's preview ceiling.
const MAX_PREVIEW_BYTES: u64 = 8 * 1024 * 1024;

enum Node {
    Text(&'static str),
    /// Holds a NUL: shown as binary (its bytes are zeros, and no picture).
    Binary(u64),
    /// A real PNG ([`screenshot_png`]): binary as text, a picture as bytes.
    Image,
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

const LONG_RS: &str = r#"//! Steps, one to a line: longer than a screen, so a link has to scroll.

/// Step 1.
fn step_1(x: u32) -> u32 {
    x + 1
}

/// Step 2.
fn step_2(x: u32) -> u32 {
    x + 2
}

/// Step 3.
fn step_3(x: u32) -> u32 {
    x + 3
}

/// Step 4.
fn step_4(x: u32) -> u32 {
    x + 4
}

/// Step 5.
fn step_5(x: u32) -> u32 {
    x + 5
}

/// Step 6.
fn step_6(x: u32) -> u32 {
    x + 6
}

/// Step 7.
fn step_7(x: u32) -> u32 {
    x + 7
}

/// Step 8.
fn step_8(x: u32) -> u32 {
    x + 8
}

/// Step 9.
fn step_9(x: u32) -> u32 {
    x + 9
}

/// Step 10.
fn step_10(x: u32) -> u32 {
    x + 10
}

/// Step 11.
fn step_11(x: u32) -> u32 {
    x + 11
}

/// Step 12.
fn step_12(x: u32) -> u32 {
    x + 12
}

/// Step 13.
fn step_13(x: u32) -> u32 {
    x + 13
}

/// Step 14.
fn step_14(x: u32) -> u32 {
    x + 14
}

/// Step 15.
fn step_15(x: u32) -> u32 {
    x + 15
}

/// Step 16.
fn step_16(x: u32) -> u32 {
    x + 16
}

/// Step 17.
fn step_17(x: u32) -> u32 {
    x + 17
}

/// Step 18.
fn step_18(x: u32) -> u32 {
    x + 18
}

/// Step 19.
fn step_19(x: u32) -> u32 {
    x + 19
}

/// Step 20.
fn step_20(x: u32) -> u32 {
    x + 20
}

/// Step 21.
fn step_21(x: u32) -> u32 {
    x + 21
}

/// Step 22.
fn step_22(x: u32) -> u32 {
    x + 22
}

/// Step 23.
fn step_23(x: u32) -> u32 {
    x + 23
}

/// Step 24.
fn step_24(x: u32) -> u32 {
    x + 24
}

/// Step 25.
fn step_25(x: u32) -> u32 {
    x + 25
}

/// Step 26.
fn step_26(x: u32) -> u32 {
    x + 26
}

/// Step 27.
fn step_27(x: u32) -> u32 {
    x + 27
}

/// Step 28.
fn step_28(x: u32) -> u32 {
    x + 28
}

/// Step 29.
fn step_29(x: u32) -> u32 {
    x + 29
}

/// Step 30.
fn step_30(x: u32) -> u32 {
    x + 30
}

/// Step 31.
fn step_31(x: u32) -> u32 {
    x + 31
}

/// Step 32.
fn step_32(x: u32) -> u32 {
    x + 32
}

/// Step 33.
fn step_33(x: u32) -> u32 {
    x + 33
}

/// Step 34.
fn step_34(x: u32) -> u32 {
    x + 34
}

/// Step 35.
fn step_35(x: u32) -> u32 {
    x + 35
}

/// Step 36.
fn step_36(x: u32) -> u32 {
    x + 36
}

/// Step 37.
fn step_37(x: u32) -> u32 {
    x + 37
}

/// Step 38.
fn step_38(x: u32) -> u32 {
    x + 38
}

/// Step 39.
fn step_39(x: u32) -> u32 {
    x + 39
}

/// Step 40.
fn step_40(x: u32) -> u32 {
    x + 40
}

/// Step 41.
fn step_41(x: u32) -> u32 {
    x + 41
}

/// Step 42.
fn step_42(x: u32) -> u32 {
    x + 42
}

/// Step 43.
fn step_43(x: u32) -> u32 {
    x + 43
}

/// Step 44.
fn step_44(x: u32) -> u32 {
    x + 44
}

/// Step 45.
fn step_45(x: u32) -> u32 {
    x + 45
}

/// Step 46.
fn step_46(x: u32) -> u32 {
    x + 46
}

/// Step 47.
fn step_47(x: u32) -> u32 {
    x + 47
}

/// Step 48.
fn step_48(x: u32) -> u32 {
    x + 48
}

/// Step 49.
fn step_49(x: u32) -> u32 {
    x + 49
}

/// Step 50.
fn step_50(x: u32) -> u32 {
    x + 50
}

/// Step 51.
fn step_51(x: u32) -> u32 {
    x + 51
}

/// Step 52.
fn step_52(x: u32) -> u32 {
    x + 52
}

/// Step 53.
fn step_53(x: u32) -> u32 {
    x + 53
}

/// Step 54.
fn step_54(x: u32) -> u32 {
    x + 54
}

/// Step 55.
fn step_55(x: u32) -> u32 {
    x + 55
}

/// Step 56.
fn step_56(x: u32) -> u32 {
    x + 56
}

/// Step 57.
fn step_57(x: u32) -> u32 {
    x + 57
}

/// Step 58.
fn step_58(x: u32) -> u32 {
    x + 58
}

/// Step 59.
fn step_59(x: u32) -> u32 {
    x + 59
}

/// Step 60.
fn step_60(x: u32) -> u32 {
    x + 60
}
"#;

/// Mixed line endings: `\r\n` on most lines, bare `\n` on two.
const MIXED_RS: &str = "// mixed endings\r\nfn one() -> u32 {\r\n    1\r\n}\nfn two() -> u32 {\n    2\r\n}\r\n";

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
    // A second `lib.rs`, so a name alone names two files.
    (
        "/Users/dev/zeron/crates/client/src/lib.rs",
        Node::Text("pub mod files;\n"),
    ),
    // A file longer than a screen, for landing on a line.
    ("/Users/dev/zeron/crates/mobile/src/long.rs", Node::Text(LONG_RS)),
    ("/Users/dev/zeron/crates/mobile/src/mixed.rs", Node::Text(MIXED_RS)),
    ("/Users/dev/zeron/assets/logo.png", Node::Binary(4096)),
    // A real picture, for the viewers to draw (`logo.png` stays no image).
    ("/Users/dev/zeron/assets/screenshot.png", Node::Image),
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
        Node::Image => screenshot_png().len() as u64,
        Node::DanglingLink | Node::Link(_) => 0,
    }
}

/// The demo picture: a 96 × 64 PNG, a few KB.
pub(crate) fn screenshot_png() -> &'static [u8] {
    static PNG: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();
    PNG.get_or_init(|| super::png::gradient(96, 64, 0))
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
        Node::Binary(_) | Node::Image => base(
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

/// Answer one of the file RPCs; `None` for any other method.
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
        methods::READ_HOST_FILE_CHUNK => {
            let request: ReadHostFileChunkRequest = params(method, value)?;
            json(&read_chunk(method, &request.path, request.offset)?)?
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
        methods::WARM_WORKSPACE_SEARCH => {
            let request: WarmWorkspaceSearchRequest = params(method, value)?;
            let root = root_of(client, method, &request.target.chat_id)?;
            json(&WarmWorkspaceSearchResult {
                state: if root == BUILDING_ROOT {
                    WorkspaceSearchIndexState::Building
                } else {
                    WorkspaceSearchIndexState::Ready
                },
            })?
        }
        methods::SEARCH_WORKSPACE_FILES => {
            let request: SearchWorkspaceFilesRequest = params(method, value)?;
            let root = root_of(client, method, &request.target.chat_id)?;
            json(&search_index(&root, &request.query, request.limit))?
        }
        _ => return Ok(None),
    }))
}

/// The folder the chat works in, as the engine reads it.
fn root_of(client: &ClientInner, method: &str, chat_id: &Option<String>) -> Result<String> {
    let chat = chat_id
        .as_deref()
        .and_then(|id| client.workspace.chat(id))
        .ok_or_else(|| ClientError::host_failure(method, "chat not found"))?;
    Ok(expand_home(chat.cwd.as_deref().unwrap_or("~")).trim_end_matches('/').to_owned())
}

/// What the root's index finds for `query`: the files and folders under it
/// whose name holds it (any case), by path. An index still being built has
/// nothing yet.
fn search_index(root: &str, query: &str, limit: Option<u16>) -> Vec<WorkspaceFileSearchMatch> {
    if root == BUILDING_ROOT {
        return Vec::new();
    }
    let prefix = format!("{root}/");
    let query = query.to_lowercase();
    let mut found: Vec<WorkspaceFileSearchMatch> = Vec::new();
    for (whole, node) in FILES {
        let Some(path) = whole.strip_prefix(&prefix) else { continue };
        if matches!(node, Node::DanglingLink | Node::Link(_)) {
            continue;
        }
        let names: Vec<&str> = path.split('/').collect();
        if names.iter().any(|n| *n == "target" || n.starts_with('.')) {
            continue;
        }
        for depth in 1..=names.len() {
            let kind = if depth == names.len() {
                WorkspaceEntryKind::File
            } else {
                WorkspaceEntryKind::Directory
            };
            let path = names[..depth].join("/");
            let name = names[depth - 1];
            if name.to_lowercase().contains(&query) && !found.iter().any(|m| m.path == path) {
                found.push(WorkspaceFileSearchMatch {
                    path,
                    name: name.to_owned(),
                    kind,
                    score: 0,
                });
            }
        }
    }
    found.truncate(limit.map_or(usize::MAX, usize::from));
    found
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

/// `ReadHostFileChunk`: the engine's read of a file's bytes, on the demo
/// disk. The same refusals as [`read_host`] (a link on the way is followed),
/// `not_a_file` for what is not a file, `too_large` over the bytes ceiling;
/// then the engine's chunking from `offset`. The bytes of a text file are
/// its text, of a binary one zeros, of an image the PNG.
fn read_chunk(method: &str, written: &str, offset: u64) -> Result<HostFileChunk> {
    use base64::Engine as _;
    let refuse = |code: &str| ClientError::host_failure(method, code);
    if written.starts_with("//") || written.starts_with("\\\\") {
        return Err(refuse(codes::HOST_FILE_NETWORK_PATH));
    }
    let path = expand_home(written);
    if !path.starts_with('/') || is_internal(&path) {
        return Err(refuse(codes::HOST_FILE_BLOCKED));
    }
    let Canonical::Path(path) = canonical(&path) else {
        return Err(refuse(codes::HOST_FILE_NOT_A_FILE));
    };
    if is_internal(&path) {
        return Err(refuse(codes::HOST_FILE_BLOCKED));
    }
    let node = match entry_at(&path) {
        None => return Err(refuse(codes::HOST_FILE_NOT_FOUND)),
        Some(Entry::Folder) => return Err(refuse(codes::HOST_FILE_NOT_A_FILE)),
        Some(Entry::File(node)) => node,
    };
    if size_of(node) > HOST_FILE_BYTES_MAX as u64 {
        return Err(refuse(codes::HOST_FILE_TOO_LARGE));
    }
    let (bytes, mime): (std::borrow::Cow<[u8]>, &str) = match node {
        Node::Text(text) => (
            text.as_bytes().into(),
            mime_of(&path).unwrap_or("application/octet-stream"),
        ),
        Node::Binary(size) => (vec![0; *size as usize].into(), "application/octet-stream"),
        Node::Image => (screenshot_png().into(), "image/png"),
        Node::Huge(_) | Node::DanglingLink | Node::Link(_) => {
            return Err(refuse(codes::HOST_FILE_NOT_A_FILE));
        }
    };
    let size = bytes.len() as u64;
    let start = offset.min(size);
    let end = (start + HOST_FILE_CHUNK_BYTES as u64).min(size);
    Ok(HostFileChunk {
        name: path.rsplit('/').next().unwrap_or_default().to_owned(),
        mime_type: mime.to_owned(),
        data: base64::engine::general_purpose::STANDARD.encode(&bytes[start as usize..end as usize]),
        size,
        revision: format!("{size}-demo"),
        next_offset: end,
        done: end >= size,
    })
}
