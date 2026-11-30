#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum ColorRole {
    Text,
    TextSecondary,
    TextTertiary,
    Link,
    Accent,
    Danger,
    Success,
    Warning,
    InlineCodeText,
    InlineCodeBackground,
    CodeText,
    CodeBackground,
    CodeBorder,
    QuoteBar,
    Rule,
    TableBorder,
    TableHeaderBackground,
    UserBubble,
    ChipBackground,
    SyntaxKeyword,
    SyntaxString,
    SyntaxComment,
    SyntaxNumber,
    SyntaxFunction,
    SyntaxType,
    SyntaxConstant,
    SyntaxVariable,
    SyntaxProperty,
    SyntaxOperator,
    SyntaxPunctuation,
    SyntaxTag,
    SyntaxAttribute,
    SyntaxEscape,
    TextFaint,
    TextSoft,
    ToolRail,
    ToolBadge,
    ToolWell,
    AgentCard,
    AgentCardBorder,
    AgentTile,
    DiffAddWash,
    DiffDelWash,
    DiffAddBar,
    DiffDelBar,
    DiffHunk,
    DangerWash,
    DangerSoft,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, uniffi::Enum)]
pub enum Decoration {
    #[default]
    None,
    Underline,
    Strikethrough,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TextRun {
    pub start: u32,
    pub len: u32,
    pub x: f32,
    pub baseline: f32,
    pub width: f32,
    pub style: u16,
    pub color: ColorRole,
    pub decoration: Decoration,
    pub scroller: Option<u32>,
    pub reveal_ms: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct GlyphPrim {
    pub font: u8,
    pub glyph: u16,
    pub x: f32,
    pub y: f32,
    pub size: f32,
    pub color: ColorRole,
    pub scroller: Option<u32>,
    pub start: u32,
}

#[uniffi::export]
pub fn math_font_data(index: u8) -> Vec<u8> {
    if index < zatex::bundled::FONTS {
        zatex::bundled::font_at(index).data().to_vec()
    } else {
        Vec::new()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, uniffi::Enum)]
pub enum MathFace {
    #[default]
    Fira,
    StixTwo,
    ComputerModern,
    Libertinus,
    Pagella,
    Euler,
}

impl From<MathFace> for zatex::bundled::Face {
    fn from(face: MathFace) -> Self {
        match face {
            MathFace::Fira => Self::Fira,
            MathFace::StixTwo => Self::StixTwo,
            MathFace::ComputerModern => Self::ComputerModern,
            MathFace::Libertinus => Self::Libertinus,
            MathFace::Pagella => Self::Pagella,
            MathFace::Euler => Self::Euler,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BoxStyle {
    Fill,
    Hairline,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct BoxPrim {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub radius: f32,
    pub style: BoxStyle,
    pub color: ColorRole,
    pub scroller: Option<u32>,
    pub start: Option<u32>,
}

/// What a link target is (plan §16.6): apps dispatch on this, never on the
/// URL string, and never hand a target to the OS.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum LinkKind {
    /// A validated web URL. Only `http(s)` opens in the in-app browser;
    /// `mailto:` goes to the system's mail composer (a target the OS can
    /// handle — never a dead link).
    Web { url: String },
    /// Another chat (`zeron-chat:<id>`, `zeron://open/chat/<id>`, a sender
    /// caption); `workspace` when the link names one.
    Chat { id: String, workspace: Option<String> },
    /// A file or folder (`zeron-file:`, `file://`, `sandbox:`, plain paths),
    /// `path` as written. It stays text until it is found: ask
    /// `CoreClient.paths_metadata(chatId, [path])` and, for a `File` entry,
    /// open the viewer on `CoreClient.read_file(chatId, path, outside)`;
    /// long-press copies `path`. `outside`: an absolute path, `~/x` or `../x`
    /// — the layout knows no root; `read_file` anchors the path to the chat's
    /// folder and reads it there or on the host.
    File { path: String, line: Option<u32>, end_line: Option<u32>, outside: bool },
    /// A loopback web URL — localhost of the machine running the agent,
    /// never of the phone (plan §14 M1).
    Localhost { port: u16, url: String },
    /// An image chip's upload, opened full size (`zeron-preview://image?ref=`).
    ImagePreview { reference: String },
    /// Not a usable link (`zeron://settings/…`, unknown schemes, invalid).
    Unknown,
}

/// Classify a link target (plan §16.6) with `zeron_proto::links`. Mobile does
/// not know the chat's root, so the parse context is empty: a bare relative
/// path is still a `File` (`outside = false`), an absolute one is `outside`
/// (no root to contain it). `./x` (also `././x`) is relative to root in a
/// chat (base_dir == root), so the prefix is stripped and the rest parses as
/// a bare relative path — anything it then parses to that is not a path is
/// `Unknown`. `~/x` and `../x` can't be anchored without a root; they stay
/// `File` with the path as written and `outside = true`.
pub(crate) fn link_kind(target: &str) -> LinkKind {
    // Mobile-specific targets, before the shared parse (which reads both as
    // unknown schemes): an image chip's upload and a sender caption's chat.
    if let Some(rest) = target.strip_prefix("zeron-preview://image?ref=")
        && let Some(reference) = percent_decode(rest)
    {
        return LinkKind::ImagePreview { reference };
    }
    if let Some(v) = target.strip_prefix("zeron-chat://open?").and_then(query_id)
        // Decode and validate exactly like any other chat link.
        && let Some((id, workspace)) = zeron_proto::links::chat::chat_id_of(&format!("zeron-chat:{v}"))
    {
        return LinkKind::Chat { id, workspace };
    }
    let target = target.trim_matches(|c| matches!(c, ' ' | '\t' | '\r' | '\n'));
    let mut stripped = target;
    while let Some(rest) = stripped.strip_prefix("./") {
        stripped = rest;
    }
    let ctx = zeron_proto::links::ParseContext {
        root: None,
        base_dir: None,
        doc: zeron_proto::links::Doc::Chat,
        source: zeron_proto::links::Source::Href,
    };
    let Some(link) = zeron_proto::links::parse(stripped, &ctx) else {
        return outside_file(stripped);
    };
    // A stripped `./` target is only ever a path: `./zeron-chat:abc` or
    // `./https://x.com` is not a link, whatever the remainder parses to.
    if stripped.len() != target.len() && link.kind != zeron_proto::links::LinkKind::Path {
        return LinkKind::Unknown;
    }
    use zeron_proto::links::LinkKind as K;
    match link.kind {
        K::Web => match zeron_proto::links::web::loopback_port(&link.raw) {
            Some(port) => LinkKind::Localhost { port, url: link.raw },
            None => LinkKind::Web { url: link.raw },
        },
        K::Chat { id, workspace } => LinkKind::Chat { id, workspace },
        K::Path | K::EditorFile => {
            let outside = link.absolute.is_some() && link.relative.is_none();
            LinkKind::File {
                path: link.absolute.or(link.relative).unwrap_or(link.written),
                line: link.line,
                end_line: link.end_line,
                outside,
            }
        }
        K::ZeronRoute | K::Unknown => LinkKind::Unknown,
    }
}

/// Classify one link target that is not a transcript row's link — a visual
/// control's, or a navigation inside the preview webview — so the app
/// dispatches it exactly like a tapped Markdown link (plan §16.6): by this
/// kind, never by the URL string.
#[uniffi::export]
pub fn classify_link(target: String) -> LinkKind {
    link_kind(&target)
}

/// `~/x` and `../x` can't be anchored without the chat's root, so the shared
/// parse rejects them; keep them as outside files (Copy path still works, and
/// `GetPathsMetadata` accepts `~/`). The position is split off the path,
/// which is percent-decoded; control characters, `\`, `?` and `…`/`...`
/// segments are rejected like `parse` does.
fn outside_file(target: &str) -> LinkKind {
    if !target.starts_with("~/") && !target.starts_with("../") {
        return LinkKind::Unknown;
    }
    use zeron_proto::links::position::Split;
    let (path, pos) = match zeron_proto::links::position::split(target) {
        Split::Invalid => return LinkKind::Unknown,
        Split::Plain(path) => (path, None),
        Split::At(path, pos) => (path, Some(pos)),
    };
    let owned = if path.contains('%') {
        let Some(decoded) = percent_decode(&path) else { return LinkKind::Unknown };
        decoded
    } else {
        path.to_string()
    };
    let path = owned.trim_end_matches('/');
    if path.is_empty()
        || path.contains('\\')
        || path.contains('?')
        || path.chars().any(char::is_control)
        || path.contains('…')
        || path.split('/').any(|seg| seg == "...")
    {
        return LinkKind::Unknown;
    }
    match pos {
        None => LinkKind::File { path: path.to_string(), line: None, end_line: None, outside: true },
        Some(pos) => LinkKind::File { path: path.to_string(), line: Some(pos.line), end_line: pos.end_line, outside: true },
    }
}

/// The `id` of a sender caption's `zeron-chat://open?id=<id>`.
fn query_id(query: &str) -> Option<String> {
    for pair in query.split('&') {
        if let Some(v) = pair.strip_prefix("id=")
            && !v.is_empty()
        {
            return Some(v.to_string());
        }
    }
    None
}

/// Strict percent-decoding (the encoding `rows.rs`'s `image_preview_link` writes).
fn percent_decode(raw: &str) -> Option<String> {
    let mut out = Vec::with_capacity(raw.len());
    let b = raw.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            if i + 3 > b.len() || !b[i + 1].is_ascii_hexdigit() || !b[i + 2].is_ascii_hexdigit() {
                return None;
            }
            out.push(u8::from_str_radix(&raw[i + 1..i + 3], 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LinkHit {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    /// The target as written — kept for compatibility; apps dispatch on `kind`.
    pub url: String,
    pub kind: LinkKind,
    pub scroller: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Scroller {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub content_width: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FadeEdge {
    Trailing,
    Bottom,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Fade {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub edge: FadeEdge,
    pub scroller: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum WidgetKind {
    CopyCode,
    Disclosure { expanded: bool },
    ToolStatus { running: bool, failed: bool },
    Image { reference: String },
    Working { since_ms: Option<i64>, streaming: bool },
    Spinner,
    Detail { title: String },
    Icon { name: String, color: ColorRole },
    Chevron { expanded: bool },
    ToolRail { trunk_x: f32, bend: f32, branch_end: f32, row_mid: f32, tops: Vec<f32>, heights: Vec<f32> },
    ToolToggle { detail: u64, open: bool },
    Shimmer,
    Visual { id: String },
    Action { action: String, label: String },
    Subagent { doc_id: Option<String>, title: String, running: bool, failed: bool },
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Widget {
    pub id: u32,
    pub kind: WidgetKind,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub payload: Option<String>,
    pub scroller: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RowDisplay {
    pub key: u64,
    pub version: u64,
    pub width: f32,
    pub height: f32,
    pub text: String,
    pub runs: Vec<TextRun>,
    pub glyphs: Vec<GlyphPrim>,
    pub boxes: Vec<BoxPrim>,
    pub links: Vec<LinkHit>,
    pub scrollers: Vec<Scroller>,
    pub widgets: Vec<Widget>,
    pub fades: Vec<Fade>,
    pub copy_text: String,
}

#[derive(Default)]
pub(crate) struct DisplayBuilder {
    pub text: String,
    utf16_len: u32,
    pub runs: Vec<TextRun>,
    pub glyphs: Vec<GlyphPrim>,
    pub boxes: Vec<BoxPrim>,
    pub links: Vec<LinkHit>,
    pub scrollers: Vec<Scroller>,
    pub widgets: Vec<Widget>,
    pub fades: Vec<Fade>,
    pub scroller: Option<u32>,
    next_widget: u32,
}

impl DisplayBuilder {
    pub fn push_text(&mut self, s: &str) -> u32 {
        let start = self.utf16_len;
        self.text.push_str(s);
        self.utf16_len += s.encode_utf16().count() as u32;
        start
    }

    pub fn fill(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: ColorRole) {
        self.boxes.push(BoxPrim {
            x,
            y,
            w,
            h,
            radius,
            style: BoxStyle::Fill,
            color,
            scroller: self.scroller,
            start: None,
        });
    }

    pub fn hairline(&mut self, x: f32, y: f32, w: f32, h: f32, radius: f32, color: ColorRole) {
        self.boxes.push(BoxPrim {
            x,
            y,
            w,
            h,
            radius,
            style: BoxStyle::Hairline,
            color,
            scroller: self.scroller,
            start: None,
        });
    }

    pub fn formula(&mut self, f: &zatex::Formula, x: f32, y: f32, scale: f32, color: ColorRole, start: u32) {
        for item in &f.items {
            match *item {
                zatex::Item::Glyph { font, glyph, x: gx, y: gy, size } => self.glyphs.push(GlyphPrim {
                    font,
                    glyph,
                    x: x + gx * scale,
                    y: y + gy * scale,
                    size: size * scale,
                    color,
                    scroller: self.scroller,
                    start,
                }),
                zatex::Item::Rule { x: rx, y: ry, width, height } => {
                    self.formula_fill(x + rx * scale, y + ry * scale, width * scale, height * scale, color, start)
                }
            }
        }
    }

    pub fn formula_fill(&mut self, x: f32, y: f32, w: f32, h: f32, color: ColorRole, start: u32) {
        self.fill(x, y, w, h, 0.0, color);
        if let Some(b) = self.boxes.last_mut() {
            b.start = Some(start);
        }
    }

    pub fn widget(
        &mut self,
        kind: WidgetKind,
        rect: (f32, f32, f32, f32),
        payload: Option<String>,
    ) -> u32 {
        let id = self.next_widget;
        self.next_widget += 1;
        self.widgets.push(Widget {
            id,
            kind,
            x: rect.0,
            y: rect.1,
            w: rect.2,
            h: rect.3,
            payload,
            scroller: self.scroller,
        });
        id
    }

    pub fn fade(&mut self, x: f32, y: f32, w: f32, h: f32, edge: FadeEdge) {
        self.fades.push(Fade {
            x,
            y,
            w,
            h,
            edge,
            scroller: self.scroller,
        });
    }

    pub fn begin_scroller(&mut self, x: f32, y: f32, w: f32, h: f32, content_width: f32) {
        self.scrollers.push(Scroller {
            x,
            y,
            w,
            h,
            content_width,
        });
        self.scroller = Some(self.scrollers.len() as u32 - 1);
    }

    pub fn end_scroller(&mut self) {
        self.scroller = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn link_kind_web() {
        assert_eq!(
            link_kind("https://example.com/a?x=1"),
            LinkKind::Web { url: "https://example.com/a?x=1".into() }
        );
        // `mailto:` stays `Web`; the app must hand it to the system's mail
        // composer, never to the in-app browser (which would crash).
        assert_eq!(link_kind("mailto:a@b.c"), LinkKind::Web { url: "mailto:a@b.c".into() });
    }

    #[test]
    fn classify_link_is_link_kind() {
        // A visual control's `http://localhost:3000` is the agent machine's
        // loopback, never the phone's: the app opens the preview for it.
        assert_eq!(
            classify_link("http://localhost:3000".into()),
            LinkKind::Localhost { port: 3000, url: "http://localhost:3000".into() }
        );
        // So is a preview host at the phone's proxy port (a page's own link).
        assert_eq!(
            classify_link("http://mac.proj.localhost:49152/a?b=1".into()),
            LinkKind::Localhost { port: 49152, url: "http://mac.proj.localhost:49152/a?b=1".into() }
        );
        assert_eq!(
            classify_link("https://example.com/".into()),
            LinkKind::Web { url: "https://example.com/".into() }
        );
        assert_eq!(classify_link("slack://x".into()), LinkKind::Unknown);
    }

    #[test]
    fn link_kind_localhost() {
        assert_eq!(
            link_kind("http://localhost:3000"),
            LinkKind::Localhost { port: 3000, url: "http://localhost:3000".into() }
        );
        assert_eq!(
            link_kind("http://127.0.0.1:8080/x"),
            LinkKind::Localhost { port: 8080, url: "http://127.0.0.1:8080/x".into() }
        );
        assert_eq!(
            link_kind("http://[::1]:3000"),
            LinkKind::Localhost { port: 3000, url: "http://[::1]:3000".into() }
        );
    }

    #[test]
    fn link_kind_chat() {
        assert_eq!(
            link_kind("zeron-chat:abc-123"),
            LinkKind::Chat { id: "abc-123".into(), workspace: None }
        );
        assert_eq!(
            link_kind("zeron://open/chat/abc?workspace=ws%201"),
            LinkKind::Chat { id: "abc".into(), workspace: Some("ws 1".into()) }
        );
        // A sender caption (`rows.rs` `OPEN_CHAT_SCHEME`).
        assert_eq!(
            link_kind("zeron-chat://open?id=abc-123"),
            LinkKind::Chat { id: "abc-123".into(), workspace: None }
        );
    }

    #[test]
    fn link_kind_file() {
        // Mention: relative, inside the (unknown) root.
        assert_eq!(
            link_kind("zeron-file:src/a.rs"),
            LinkKind::File { path: "src/a.rs".into(), line: None, end_line: None, outside: false }
        );
        // Bare relative path is still a file.
        assert_eq!(
            link_kind("src/a.rs:12"),
            LinkKind::File { path: "src/a.rs".into(), line: Some(12), end_line: None, outside: false }
        );
        // Absolute paths are outside (no root is known to contain them).
        assert_eq!(
            link_kind("/tmp/x.log"),
            LinkKind::File { path: "/tmp/x.log".into(), line: None, end_line: None, outside: true }
        );
        assert_eq!(
            link_kind("sandbox:/Users/me/x/a.rs#L3"),
            LinkKind::File { path: "/Users/me/x/a.rs".into(), line: Some(3), end_line: None, outside: true }
        );
        assert_eq!(
            link_kind("file:///tmp/x.rs:12-20"),
            LinkKind::File { path: "/tmp/x.rs".into(), line: Some(12), end_line: Some(20), outside: true }
        );
        // `./x` is relative to root in a chat: the prefix is stripped and the
        // rest parses as a bare relative path.
        assert_eq!(
            link_kind("./src/a.rs:12"),
            LinkKind::File { path: "src/a.rs".into(), line: Some(12), end_line: None, outside: false }
        );
        assert_eq!(
            link_kind("././b.rs"),
            LinkKind::File { path: "b.rs".into(), line: None, end_line: None, outside: false }
        );
        // `~/x` and `../x` can't be anchored without a root: outside files,
        // the path kept as written so Copy path works (`GetPathsMetadata`
        // accepts `~/`).
        assert_eq!(
            link_kind("~/notes.md#L4"),
            LinkKind::File { path: "~/notes.md".into(), line: Some(4), end_line: None, outside: true }
        );
        assert_eq!(
            link_kind("../b/c.rs:12-20"),
            LinkKind::File { path: "../b/c.rs".into(), line: Some(12), end_line: Some(20), outside: true }
        );
        // `../`/`~/` paths are percent-decoded like any other file target.
        assert_eq!(
            link_kind("../a%20b.rs"),
            LinkKind::File { path: "../a b.rs".into(), line: None, end_line: None, outside: true }
        );
        assert_eq!(link_kind("../a%zz.rs"), LinkKind::Unknown);
        assert_eq!(link_kind("../a\\b.rs"), LinkKind::Unknown);
        assert_eq!(link_kind("../a?x.rs"), LinkKind::Unknown);
        assert_eq!(link_kind("~/x/…/b.rs"), LinkKind::Unknown);
    }

    #[test]
    fn link_kind_image_preview() {
        assert_eq!(
            link_kind("zeron-preview://image?ref=%2Ftmp%2Fuploads%2Fab12-Image_1.png"),
            LinkKind::ImagePreview { reference: "/tmp/uploads/ab12-Image_1.png".into() }
        );
    }

    #[test]
    fn link_kind_unknown() {
        for t in [
            "zeron://settings/general",
            "slack://x",
            "vscode://file",
            // A web URL failing validation is not a link at all.
            "https://user:pass@example.com",
            "zeron-preview://image?ref=%zz",
        ] {
            assert_eq!(link_kind(t), LinkKind::Unknown, "{t}");
        }
        // An editor-file URL is the file pipeline, not Unknown.
        assert!(matches!(link_kind("vscode://file/tmp/a.rs:3"), LinkKind::File { .. }));
        // A `./`-prefixed target that strips to a non-path is not a link.
        assert_eq!(link_kind("./zeron-chat:abc"), LinkKind::Unknown);
        assert_eq!(link_kind("./https://x.com"), LinkKind::Unknown);
    }
}
