mod ast;
#[cfg(feature = "bundled")]
pub mod bundled;
mod font;
mod layout;
mod parse;
mod symbols;
mod unicode;

#[cfg(test)]
mod tests;

use std::ops::Range;

pub use font::{FontError, MathFont, PathSink};

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Options {
    pub size: f32,
    pub display: bool,
    pub max_bytes: usize,
    pub max_depth: usize,
    pub max_items: usize,
    pub max_width: f32,
    pub max_height: f32,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            size: 16.0,
            display: false,
            max_bytes: 16 * 1024,
            max_depth: 64,
            max_items: 20_000,
            max_width: 2000.0,
            max_height: 200.0,
        }
    }
}

impl Options {
    pub fn inline(size: f32) -> Self {
        Self {
            size,
            ..Self::default()
        }
    }

    pub fn display(size: f32) -> Self {
        Self {
            size,
            display: true,
            ..Self::default()
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Item {
    Glyph {
        font: u8,
        glyph: u16,
        x: f32,
        y: f32,
        size: f32,
    },
    Rule {
        x: f32,
        y: f32,
        width: f32,
        height: f32,
    },
}

impl Item {
    fn shifted(self, dx: f32, dy: f32) -> Self {
        match self {
            Item::Glyph {
                font,
                glyph,
                x,
                y,
                size,
            } => Item::Glyph {
                font,
                glyph,
                x: x + dx,
                y: y + dy,
                size,
            },
            Item::Rule {
                x,
                y,
                width,
                height,
            } => Item::Rule {
                x: x + dx,
                y: y + dy,
                width,
                height,
            },
        }
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Formula {
    pub width: f32,
    pub ascent: f32,
    pub descent: f32,
    pub left: f32,
    pub right: f32,
    pub items: Vec<Item>,
}

impl Formula {
    pub fn height(&self) -> f32 {
        self.ascent + self.descent
    }

    pub fn span(&self) -> f32 {
        self.right - self.left
    }

    pub fn paint(&self, font: &MathFont, x: f32, y: f32, sink: &mut dyn PathSink) {
        for item in &self.items {
            match *item {
                Item::Glyph {
                    font: index,
                    glyph,
                    x: gx,
                    y: gy,
                    size,
                } => font.at(index).outline(glyph, size, x + gx, y + gy, sink),
                Item::Rule {
                    x: rx,
                    y: ry,
                    width,
                    height,
                } => {
                    let (l, t) = (x + rx, y + ry);
                    sink.move_to(l, t);
                    sink.line_to(l + width, t);
                    sink.line_to(l + width, t + height);
                    sink.line_to(l, t + height);
                    sink.close();
                }
            }
        }
    }

    pub fn to_svg(&self, font: &MathFont) -> String {
        struct Svg(String);
        impl PathSink for Svg {
            fn move_to(&mut self, x: f32, y: f32) {
                self.0.push_str(&format!("M{x:.2} {y:.2}"));
            }
            fn line_to(&mut self, x: f32, y: f32) {
                self.0.push_str(&format!("L{x:.2} {y:.2}"));
            }
            fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
                self.0.push_str(&format!("Q{x1:.2} {y1:.2} {x:.2} {y:.2}"));
            }
            fn cubic_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
                self.0
                    .push_str(&format!("C{x1:.2} {y1:.2} {x2:.2} {y2:.2} {x:.2} {y:.2}"));
            }
            fn close(&mut self) {
                self.0.push('Z');
            }
        }
        let mut path = Svg(String::new());
        self.paint(font, 0.0, self.ascent, &mut path);
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{w:.2}\" height=\"{h:.2}\" viewBox=\"0 0 {w:.2} {h:.2}\"><path d=\"{d}\"/></svg>",
            w = self.width,
            h = self.height(),
            d = path.0
        )
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Error {
    pub kind: ErrorKind,
    pub range: Range<usize>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum ErrorKind {
    UnknownCommand(String),
    UnknownEnvironment(String),
    Unexpected(String),
    Unsupported(String),
    MissingArgument,
    MissingBrace,
    MissingBracket,
    MissingRight,
    MissingEnd(String),
    MismatchedEnvironment {
        expected: String,
        found: String,
    },
    MissingDelimiter,
    BadDelimiter,
    BadDimension,
    DoubleScript,
    MissingGlyph(char),
    TooLong,
    TooDeep,
    TooLarge,
    BadSize,
    Internal,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind, range: Range<usize>) -> Self {
        Self { kind, range }
    }
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use ErrorKind::*;
        match &self.kind {
            UnknownCommand(name) => write!(f, "unknown command \\{name}"),
            UnknownEnvironment(name) => write!(f, "unknown environment {name}"),
            Unexpected(what) => write!(f, "unexpected {what}"),
            Unsupported(what) => write!(f, "unsupported: {what}"),
            MissingArgument => f.write_str("missing argument"),
            MissingBrace => f.write_str("missing }"),
            MissingBracket => f.write_str("missing ]"),
            MissingRight => f.write_str("\\left without \\right"),
            MissingEnd(name) => write!(f, "missing \\end{{{name}}}"),
            MismatchedEnvironment { expected, found } => {
                write!(f, "\\begin{{{expected}}} ended by \\end{{{found}}}")
            }
            MissingDelimiter => f.write_str("missing delimiter"),
            BadDelimiter => f.write_str("not a delimiter"),
            BadDimension => f.write_str("bad dimension"),
            DoubleScript => f.write_str("double superscript or subscript"),
            MissingGlyph(ch) => write!(f, "font has no glyph for {ch:?}"),
            TooLong => f.write_str("formula too long"),
            TooDeep => f.write_str("formula nested too deeply"),
            TooLarge => f.write_str("formula too large"),
            BadSize => f.write_str("font size must be positive and finite"),
            Internal => f.write_str("formula could not be laid out"),
        }?;
        write!(f, " at {}..{}", self.range.start, self.range.end)
    }
}

impl std::error::Error for Error {}

fn glyph_range(source: &str, start: usize, ch: char) -> Range<usize> {
    let token = token_at(source, start);
    let spelled = source
        .get(token.clone())
        .is_some_and(|t| t.starts_with('\\') || t.contains(ch));
    if start > 0 && spelled {
        return token;
    }
    match source.find(ch) {
        Some(i) => i..i + ch.len_utf8(),
        None if start > 0 => token,
        None => 0..source.len(),
    }
}

fn token_at(source: &str, start: usize) -> Range<usize> {
    let Some(rest) = source.get(start..) else {
        return start..start;
    };
    let mut chars = rest.chars();
    let len = match chars.next() {
        Some('\\') => {
            let name = &rest[1..];
            1 + match name.find(|c: char| !c.is_ascii_alphabetic()) {
                Some(0) => name.chars().next().map_or(0, char::len_utf8),
                Some(n) => n,
                None => name.len(),
            }
        }
        Some(c) => c.len_utf8(),
        None => 0,
    };
    start..start + len
}

pub fn layout(source: &str, font: &MathFont, options: &Options) -> Result<Formula, Error> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        lay_out(source, font, options)
    }))
    .unwrap_or_else(|_| Err(Error::new(ErrorKind::Internal, 0..source.len())))
}

fn lay_out(source: &str, font: &MathFont, options: &Options) -> Result<Formula, Error> {
    if source.len() > options.max_bytes {
        return Err(Error::new(ErrorKind::TooLong, 0..source.len()));
    }
    if !(options.size.is_finite() && options.size > 0.0) {
        return Err(Error::new(ErrorKind::BadSize, 0..0));
    }
    let nodes = parse::parse(source, options.max_depth)?;
    let style = if options.display {
        ast::Style::Display
    } else {
        ast::Style::Text
    };
    let max_items = options.max_items.min(64 + 8 * source.len());
    let mut ctx = layout::Ctx::new(font, options.size, max_items);
    let b = ctx.list(&nodes, layout::St::new(style)).map_err(|mut e| {
        match e.kind {
            ErrorKind::TooLarge => e.range = 0..source.len(),
            ErrorKind::MissingGlyph(ch) => e.range = glyph_range(source, e.range.start, ch),
            _ => {}
        }
        e
    })?;
    let (w, h) = (
        options.max_width * options.size,
        options.max_height * options.size,
    );
    if !(w.is_finite() && h.is_finite()) {
        return Err(Error::new(ErrorKind::TooLarge, 0..source.len()));
    }
    let ink = ink_bounds(&b.items, font);
    let ascent = b.h.max(ink.top);
    let descent = b.d.max(ink.bottom).max(-ascent);
    let left = ink.left.min(b.w).min(0.0);
    let right = ink.right.max(b.w).max(0.0);
    let budget = (4.0 + 2.0 * source.len() as f32) * options.size;
    let fits = b.w.abs() <= w && right - left <= w.min(budget) && ascent + descent <= h.min(budget);
    if !fits {
        return Err(Error::new(ErrorKind::TooLarge, 0..source.len()));
    }
    let mut items = b.items;
    items.shrink_to_fit();
    Ok(Formula {
        width: b.w,
        ascent,
        descent,
        left,
        right,
        items,
    })
}

struct Ink {
    left: f32,
    right: f32,
    top: f32,
    bottom: f32,
}

fn ink_bounds(items: &[Item], font: &MathFont) -> Ink {
    let mut ink = Ink {
        left: 0.0,
        right: 0.0,
        top: f32::NEG_INFINITY,
        bottom: f32::NEG_INFINITY,
    };
    let mut add = |left: f32, right: f32, top: f32, bottom: f32| {
        ink.left = ink.left.min(left);
        ink.right = ink.right.max(right);
        ink.top = ink.top.max(top);
        ink.bottom = ink.bottom.max(bottom);
    };
    for item in items {
        match *item {
            Item::Glyph {
                font: index,
                glyph,
                x,
                y,
                size,
            } => {
                let face = font.at(index);
                let m = face.metrics(glyph);
                let scale = size / face.upem();
                add(
                    x + m.x_min * scale,
                    x + m.x_max * scale,
                    m.height * scale - y,
                    m.depth * scale + y,
                );
            }
            Item::Rule {
                x,
                y,
                width,
                height,
            } => add(x.min(x + width), x.max(x + width), -y, y + height),
        }
    }
    ink
}
