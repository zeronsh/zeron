use crate::unicode::Variant;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Class {
    Ord,
    Op,
    Bin,
    Rel,
    Open,
    Close,
    Punct,
    Inner,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub(crate) enum Style {
    Display,
    Text,
    Script,
    ScriptScript,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) enum Dim {
    Em(f32),
    Mu(f32),
}

pub(crate) type List = Vec<Node>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Align {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum ArrayKind {
    Matrix,
    Small,
    Cases { display: bool },
    Aligned,
    Gathered,
    Array,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Array {
    pub kind: ArrayKind,
    pub cols: Vec<Align>,
    pub rows: Vec<Vec<List>>,
    pub gaps: Vec<f32>,
    pub left: Option<char>,
    pub right: Option<char>,
}

#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Node {
    Char {
        ch: char,
        class: Class,
        variant: Variant,
        at: u32,
    },
    Group {
        body: List,
        class: Option<Class>,
    },
    Scripts {
        base: Box<Node>,
        sup: Option<List>,
        sub: Option<List>,
    },
    LargeOp {
        ch: char,
        default_limits: bool,
        limits: Option<bool>,
        at: u32,
    },
    NamedOp {
        name: String,
        default_limits: bool,
        limits: Option<bool>,
    },
    Frac {
        num: List,
        den: List,
        bar: bool,
        style: Option<Style>,
        delims: Option<(Option<char>, Option<char>)>,
    },
    Sqrt {
        index: Option<List>,
        body: List,
    },
    LeftRight {
        left: Option<char>,
        right: Option<char>,
        body: List,
    },
    Middle(Option<char>),
    Big {
        delim: Option<char>,
        size: u8,
        class: Class,
    },
    Accent {
        ch: char,
        wide: bool,
        body: List,
    },
    Line {
        over: bool,
        body: List,
    },
    Brace {
        over: bool,
        body: List,
    },
    Stack {
        base: List,
        over: Option<List>,
        under: Option<List>,
    },
    XArrow {
        ch: char,
        over: List,
        under: Option<List>,
    },
    Space(Dim),
    Style(Style),
    Text {
        text: String,
        variant: crate::unicode::Variant,
        at: u32,
    },
    Phantom {
        body: List,
        width: bool,
        height: bool,
    },
    Boxed(List),
    Not(Box<Node>),
    Array(Array),
}

impl Node {
    pub(crate) fn group(body: List) -> Node {
        Node::Group { body, class: None }
    }
}
