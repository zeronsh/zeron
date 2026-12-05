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

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct LinkHit {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub url: String,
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
