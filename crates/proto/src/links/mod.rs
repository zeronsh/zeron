//! Pure link detection/parsing shared by desktop (zgx) and mobile
//! (design: `docs/transcript-browser-links.md`).
//! No I/O, no filesystem: `resolve` decides over what the host's asks answer
//! (`apps/zgx/src/links.rs`, `crates/mobile`).

/// `cd` operands of exec tool commands, for agent-directory lookup.
pub mod cd;
/// Chat-link targets (`zeron-chat:<id>`, `zeron://open/chat/<id>`):
/// percent-decoded id + optional workspace.
pub mod chat;
/// Inline-code path candidate detection: `code_path_candidate`,
/// extension/extensionless/TLD lists, `bare_paths`.
pub mod detect;
pub mod parse;
pub mod position;
/// The resolver: L0–L6 over two asks (metadata, name search), the same for
/// desktop and mobile.
pub mod resolve;
/// Web link validation and classification: `validate`, `loopback_port`,
/// `classify`.
pub mod web;

pub use parse::{inside, is_home, parse, Doc, ParseContext, Source};

/// What a link target is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkKind {
    /// A file or folder, in or outside the chat's root.
    Path,
    /// Another chat, same workspace or not.
    Chat { id: String, workspace: Option<String> },
    /// `https?://` / `mailto:`.
    Web,
    /// `vscode://file/…`, `cursor://file/…`, `windsurf://file/…` — the file
    /// pipeline with an editor preference.
    EditorFile,
    /// `zeron://settings/…`, `zeron://notification/…` — routed inside the app.
    /// `zeron://open/chat/…` is `Chat`, not this.
    ZeronRoute,
    /// A target that is not a usable link.
    Unknown,
}

/// A parsed link target: `raw` as the agent wrote it, the line
/// position split off, the path percent-decoded and — when knowable without
/// I/O — made absolute. Pure data; the resolver decides existence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRef {
    /// As written (display, and what copy keeps).
    pub raw: String,
    pub kind: LinkKind,
    /// Path with the position split off, percent-decoded, trailing `/` removed.
    pub written: String,
    /// Known without lookup (`/…`, `~/…`, `file://`, `sandbox:`, `./`, `../`).
    pub absolute: Option<String>,
    /// Relative to `root`: `absolute` inside root, or a relative path as
    /// written. Empty string means the target is the root itself.
    pub relative: Option<String>,
    /// A bare relative path that may be rooted wrong — the resolver tries
    /// literal, stripped, agent dirs, then search.
    pub needs_lookup: bool,
    /// The target ends with `/`.
    pub dir: bool,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub end_line: Option<u32>,
}
