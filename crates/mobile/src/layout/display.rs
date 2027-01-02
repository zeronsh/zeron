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

#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum LinkKind {
    Web { url: String },
    Chat { id: String, workspace: Option<String> },
    File { path: String, line: Option<u32>, end_line: Option<u32>, outside: bool },
    Localhost { port: u16, url: String },
    ImagePreview { reference: String },
    Unknown,
}

pub(crate) fn link_kind(target: &str) -> LinkKind {
    if let Some(rest) = target.strip_prefix("zeron-preview://image?ref=")
        && let Some(reference) = percent_decode(rest)
    {
        return LinkKind::ImagePreview { reference };
    }
    if let Some(v) = target.strip_prefix("zeron-chat://open?").and_then(query_id)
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

#[uniffi::export]
pub fn classify_link(target: String) -> LinkKind {
    link_kind(&target)
}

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
        assert_eq!(link_kind("mailto:a@b.c"), LinkKind::Web { url: "mailto:a@b.c".into() });
    }

    #[test]
    fn classify_link_is_link_kind() {
        assert_eq!(
            classify_link("http://localhost:3000".into()),
            LinkKind::Localhost { port: 3000, url: "http://localhost:3000".into() }
        );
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
        assert_eq!(
            link_kind("zeron-chat://open?id=abc-123"),
            LinkKind::Chat { id: "abc-123".into(), workspace: None }
        );
    }

    #[test]
    fn link_kind_file() {
        assert_eq!(
            link_kind("zeron-file:src/a.rs"),
            LinkKind::File { path: "src/a.rs".into(), line: None, end_line: None, outside: false }
        );
        assert_eq!(
            link_kind("src/a.rs:12"),
            LinkKind::File { path: "src/a.rs".into(), line: Some(12), end_line: None, outside: false }
        );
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
        assert_eq!(
            link_kind("./src/a.rs:12"),
            LinkKind::File { path: "src/a.rs".into(), line: Some(12), end_line: None, outside: false }
        );
        assert_eq!(
            link_kind("././b.rs"),
            LinkKind::File { path: "b.rs".into(), line: None, end_line: None, outside: false }
        );
        assert_eq!(
            link_kind("~/notes.md#L4"),
            LinkKind::File { path: "~/notes.md".into(), line: Some(4), end_line: None, outside: true }
        );
        assert_eq!(
            link_kind("../b/c.rs:12-20"),
            LinkKind::File { path: "../b/c.rs".into(), line: Some(12), end_line: Some(20), outside: true }
        );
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
            "https://user:pass@example.com",
            "zeron-preview://image?ref=%zz",
        ] {
            assert_eq!(link_kind(t), LinkKind::Unknown, "{t}");
        }
        assert!(matches!(link_kind("vscode://file/tmp/a.rs:3"), LinkKind::File { .. }));
        assert_eq!(link_kind("./zeron-chat:abc"), LinkKind::Unknown);
        assert_eq!(link_kind("./https://x.com"), LinkKind::Unknown);
    }
}
