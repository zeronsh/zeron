
pub mod cd;
pub mod chat;
pub mod detect;
pub mod parse;
pub mod position;
pub mod resolve;
pub mod web;

pub use parse::{inside, is_home, parse, Doc, ParseContext, Source};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LinkKind {
    Path,
    Chat { id: String, workspace: Option<String> },
    Web,
    EditorFile,
    ZeronRoute,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkRef {
    pub raw: String,
    pub kind: LinkKind,
    pub written: String,
    pub absolute: Option<String>,
    pub relative: Option<String>,
    pub needs_lookup: bool,
    pub dir: bool,
    pub line: Option<u32>,
    pub column: Option<u32>,
    pub end_line: Option<u32>,
}
