use std::sync::OnceLock;

use icu_properties::CodePointMapData;
use icu_properties::props::{GeneralCategory, LineBreak, Script};
use icu_segmenter::LineSegmenter;
use icu_segmenter::options::LineBreakOptions;
use unicode_segmentation::GraphemeCursor;

use crate::chars::{OBJECT_REPLACEMENT, SOFT_HYPHEN, is_hard_break};
use crate::{Span, WhiteSpace};

pub(crate) const BRK_MANDATORY: u8 = 0;
pub(crate) const BRK_ALLOWED: u8 = 1;
pub(crate) const BRK_SOFT_HYPHEN: u8 = 2;
pub(crate) const BRK_HANG_ONLY: u8 = 3;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct RawSeg {
    pub start: u32,
    pub content_end: u32,
    pub ws_end: u32,
    pub end: u32,
    pub brk: u8,
}

pub(crate) fn repair_spans(text: &str, spans: &[Span]) -> Option<Vec<Span>> {
    let len = text.len();
    let valid = !spans.is_empty()
        && spans[0].range.start == 0
        && spans.last().is_some_and(|s| s.range.end == len)
        && spans.windows(2).all(|w| w[0].range.end == w[1].range.start)
        && spans.iter().all(|s| {
            s.range.start <= s.range.end
                && text.is_char_boundary(s.range.start)
                && text.is_char_boundary(s.range.end)
        });
    if valid {
        return None;
    }
    let mut out = Vec::with_capacity(spans.len());
    let mut pos = 0usize;
    for s in spans {
        let mut end = s.range.end.clamp(pos, len);
        while !text.is_char_boundary(end) {
            end += 1;
        }
        let mut s = s.clone();
        s.range = pos..end;
        pos = end;
        out.push(s);
    }
    if let Some(last) = out.last_mut() {
        last.range.end = len;
    }
    Some(out)
}

fn needs_normalization(text: &str, mode: WhiteSpace) -> bool {
    let b = text.as_bytes();
    match mode {
        WhiteSpace::PreWrap | WhiteSpace::Pre => b.iter().any(|&c| c == b'\r' || c == 0x0C),
        WhiteSpace::Normal | WhiteSpace::PreLine => {
            if b.first() == Some(&b' ') || b.last() == Some(&b' ') {
                return true;
            }
            let pre_line = mode == WhiteSpace::PreLine;
            let mut prev = 0u8;
            for &c in b {
                match c {
                    b'\t' | b'\r' | 0x0C => return true,
                    b'\n' if !pre_line => return true,
                    b'\n' if prev == b' ' => return true,
                    b' ' if prev == b' ' || prev == b'\n' => return true,
                    _ => {}
                }
                prev = c;
            }
            false
        }
    }
}

struct Normalizer<'a> {
    out: String,
    spans: &'a mut [Span],
    cur: usize,
}

impl Normalizer<'_> {
    fn pop_space(&mut self) {
        debug_assert!(self.out.ends_with(' '));
        self.out.pop();
        let len = self.out.len();
        for s in self.spans[..=self.cur].iter_mut().rev() {
            if s.range.start <= len && s.range.end <= len {
                break;
            }
            s.range.start = s.range.start.min(len);
            s.range.end = s.range.end.min(len);
        }
    }
}

pub(crate) fn normalize(text: &str, spans: &[Span], mode: WhiteSpace) -> (String, Vec<Span>) {
    if !needs_normalization(text, mode) {
        return (text.to_owned(), spans.to_vec());
    }
    let mut new_spans = spans.to_vec();
    for s in &mut new_spans {
        s.range = usize::MAX..usize::MAX;
    }
    let mut n = Normalizer {
        out: String::with_capacity(text.len()),
        spans: &mut new_spans,
        cur: 0,
    };
    n.spans[0].range.start = 0;
    let mut in_ws = false;
    let mut chars = text.char_indices().peekable();
    while let Some((i, c)) = chars.next() {
        while n.cur + 1 < spans.len() && spans[n.cur].range.end <= i {
            let len = n.out.len();
            n.spans[n.cur].range.end = len;
            n.cur += 1;
            n.spans[n.cur].range.start = len;
        }
        match mode {
            WhiteSpace::Normal => match c {
                ' ' | '\t' | '\n' | '\r' | '\u{0C}' => {
                    if !in_ws && !n.out.is_empty() {
                        n.out.push(' ');
                    }
                    in_ws = true;
                }
                _ => {
                    n.out.push(c);
                    in_ws = false;
                }
            },
            WhiteSpace::PreLine => match c {
                ' ' | '\t' => {
                    if !in_ws && !n.out.is_empty() && !n.out.ends_with('\n') {
                        n.out.push(' ');
                    }
                    in_ws = true;
                }
                '\r' if chars.peek().is_some_and(|&(_, d)| d == '\n') => {}
                '\n' | '\r' | '\u{0C}' => {
                    if n.out.ends_with(' ') && in_ws {
                        n.pop_space();
                    }
                    n.out.push('\n');
                    in_ws = false;
                }
                _ => {
                    n.out.push(c);
                    in_ws = false;
                }
            },
            WhiteSpace::PreWrap | WhiteSpace::Pre => match c {
                '\r' if chars.peek().is_some_and(|&(_, d)| d == '\n') => {}
                '\r' | '\u{0C}' => n.out.push('\n'),
                _ => n.out.push(c),
            },
        }
    }
    if in_ws && n.out.ends_with(' ') && matches!(mode, WhiteSpace::Normal | WhiteSpace::PreLine) {
        n.pop_space();
    }
    let len = n.out.len();
    for s in n.spans[n.cur..].iter_mut() {
        if s.range.start == usize::MAX {
            s.range.start = len;
        }
        s.range.end = len;
    }
    (n.out, new_spans)
}

fn rule_segmenter() -> icu_segmenter::LineSegmenterBorrowed<'static> {
    static SEG: OnceLock<icu_segmenter::LineSegmenterBorrowed<'static>> = OnceLock::new();
    *SEG.get_or_init(|| LineSegmenter::new_17_for_non_complex_scripts(LineBreakOptions::default()))
}

fn dictionary_segmenter() -> icu_segmenter::LineSegmenterBorrowed<'static> {
    static SEG: OnceLock<icu_segmenter::LineSegmenterBorrowed<'static>> = OnceLock::new();
    *SEG.get_or_init(|| {
        let mut s = LineSegmenter::new_17_for_non_complex_scripts(LineBreakOptions::default());
        s.load_dictionary();
        s
    })
}

fn is_sa(c: char) -> bool {
    matches!(c as u32, 0x0E00..=0x0EFF | 0x1000..=0x109F | 0x1780..=0x17FF | 0x1950..=0x1AAF
        | 0xA9E0..=0xA9FF | 0xAA60..=0xAADF | 0x11700..=0x1174F)
        && CodePointMapData::<LineBreak>::new().get(c) == LineBreak::ComplexContext
}

#[inline]
fn stand_in(c: char) -> Option<char> {
    match c {
        '\u{2018}' | '\u{201C}' => Some('\u{2045}'),
        '\u{201D}' => Some('\u{2046}'),
        _ if is_sa(c) => Some(
            match (
                c.len_utf8() == 3,
                matches!(
                    CodePointMapData::<GeneralCategory>::new().get(c),
                    GeneralCategory::NonspacingMark | GeneralCategory::SpacingMark
                ),
            ) {
                (true, false) => '\u{2C00}',
                (false, false) => '\u{10400}',
                (true, true) => '\u{20D0}',
                (false, true) => '\u{1D167}',
            },
        ),
        _ => None,
    }
}

fn sa_script(c: char) -> u32 {
    match c as u32 {
        u @ 0x0E00..=0x0EFF => u >> 7,
        0x1000..=0x109F | 0xA9E0..=0xA9FF | 0xAA60..=0xAA7F => 1,
        0x1780..=0x17FF | 0x19E0..=0x19FF => 2,
        u => u >> 5,
    }
}

fn linebreaks(text: &str, out: &mut Vec<(u32, bool)>) {
    let start = out.len();
    let mandatory =
        |p: usize| p == text.len() || text[..p].chars().next_back().is_some_and(is_hard_break);
    let tailored = !text.is_ascii() && text.chars().any(|c| stand_in(c).is_some());
    if !tailored {
        out.extend(
            rule_segmenter()
                .segment_str(text)
                .filter(|&p| p > 0)
                .map(|p| (p as u32, mandatory(p))),
        );
        return;
    }
    let subst: String = text.chars().map(|c| stand_in(c).unwrap_or(c)).collect();
    debug_assert_eq!(subst.len(), text.len());
    out.extend(
        rule_segmenter()
            .segment_str(&subst)
            .filter(|&p| p > 0)
            .map(|p| (p as u32, mandatory(p))),
    );
    if !text.chars().any(is_sa) {
        return;
    }
    for p in dictionary_segmenter().segment_str(text) {
        if p == 0 || p >= text.len() {
            continue;
        }
        let before = text[..p].chars().next_back();
        let after = text[p..].chars().next();
        if let (Some(b), Some(a)) = (before, after)
            && is_sa(b)
            && is_sa(a)
            && sa_script(b) == sa_script(a)
        {
            out.push((p as u32, false));
        }
    }
    out[start..].sort_unstable_by_key(|b| b.0);
    let mut v: Vec<(u32, bool)> = out.drain(start..).collect();
    v.dedup_by_key(|b| b.0);
    out.extend(v);
}

pub(crate) fn break_opportunities(
    text: &str,
    spans: &[Span],
    mode: WhiteSpace,
    out: &mut Vec<(u32, bool)>,
) {
    out.clear();
    let len = text.len();
    if mode == WhiteSpace::Pre {
        for (i, c) in text.char_indices() {
            if is_hard_break(c) {
                out.push(((i + c.len_utf8()) as u32, true));
            }
        }
        if out.last().is_none_or(|&(p, _)| p as usize != len) {
            out.push((len as u32, true));
        }
        return;
    }

    let has_atomic = spans.iter().any(|s| s.atomic && !s.range.is_empty());
    if has_atomic {
        let mut sub = String::with_capacity(text.len());
        let mut repl: Vec<(usize, usize)> = Vec::new();
        for s in spans {
            if s.atomic && !s.range.is_empty() {
                sub.push(OBJECT_REPLACEMENT);
                repl.push((sub.len(), s.range.end));
            } else {
                sub.push_str(&text[s.range.clone()]);
            }
        }
        let (mut sub_base, mut orig_base) = (0usize, 0usize);
        let mut r = 0;
        let mut sub_breaks = Vec::new();
        linebreaks(&sub, &mut sub_breaks);
        for (p, mandatory) in sub_breaks {
            let p = p as usize;
            while r < repl.len() && repl[r].0 <= p {
                sub_base = repl[r].0;
                orig_base = repl[r].1;
                r += 1;
            }
            let orig = p - sub_base + orig_base;
            out.push((orig as u32, mandatory));
        }
    } else {
        linebreaks(text, out);
    }

    if !text.is_ascii() {
        let bytes = text.as_bytes();
        out.retain(|&(p, mandatory)| {
            let p = p as usize;
            if p == len || p == 0 || mandatory || (bytes[p - 1] < 0x80 && bytes[p] < 0x80) {
                return true;
            }
            GraphemeCursor::new(p, len, true)
                .is_boundary(text, 0)
                .unwrap_or(true)
        });
    }
    if out.last().is_none_or(|&(p, _)| p as usize != len) {
        out.push((len as u32, true));
    }
}

pub(crate) fn segments(
    text: &str,
    spans: &[Span],
    breaks: &[(u32, bool)],
    mode: WhiteSpace,
    out: &mut Vec<RawSeg>,
) {
    out.clear();
    let bytes = text.as_bytes();
    let is_ws = |b: u8| b == b' ' || (mode == WhiteSpace::PreWrap && b == b'\t');
    let in_atomic = |p: usize| {
        spans
            .iter()
            .any(|s| s.atomic && s.range.start < p && p < s.range.end)
    };
    let hangs = mode != WhiteSpace::Pre;
    let mut prev = 0u32;
    for &(end, mandatory) in breaks {
        if end <= prev {
            continue;
        }
        let mut ws_end = end;
        if mandatory
            && let Some(c) = text[prev as usize..end as usize].chars().next_back()
            && is_hard_break(c)
        {
            ws_end = end - c.len_utf8() as u32;
        }
        let mut content_end = ws_end;
        if hangs {
            while content_end > prev {
                let b = bytes[content_end as usize - 1];
                if is_ws(b) {
                    content_end -= 1;
                } else {
                    break;
                }
            }
        }
        let mut cur = prev;
        if hangs {
            let mut i = cur as usize + 1;
            while i < content_end as usize {
                if !is_ws(bytes[i]) || is_ws(bytes[i - 1]) {
                    i += 1;
                    continue;
                }
                let s = i;
                while i < content_end as usize && is_ws(bytes[i]) {
                    i += 1;
                }
                if i < content_end as usize
                    && !in_atomic(s)
                    && !in_atomic(i)
                    && (bytes[i] < 0x80
                        || GraphemeCursor::new(i, text.len(), true)
                            .is_boundary(text, 0)
                            .unwrap_or(false))
                {
                    out.push(RawSeg {
                        start: cur,
                        content_end: s as u32,
                        ws_end: i as u32,
                        end: i as u32,
                        brk: BRK_HANG_ONLY,
                    });
                    cur = i as u32;
                }
            }
        }
        let brk = if mandatory {
            BRK_MANDATORY
        } else if content_end == end
            && content_end > cur
            && text[..content_end as usize].ends_with(SOFT_HYPHEN)
        {
            BRK_SOFT_HYPHEN
        } else {
            BRK_ALLOWED
        };
        if content_end == cur
            && let Some(last) = out.last_mut()
            && last.brk != BRK_MANDATORY
        {
            last.ws_end = ws_end;
            last.end = end;
            last.brk = brk;
        } else {
            out.push(RawSeg {
                start: cur,
                content_end,
                ws_end,
                end,
                brk,
            });
        }
        prev = end;
    }
}

const PAIRED: [char; 34] = [
    '(', ')', '<', '>', '[', ']', '{', '}', '\u{AB}', '\u{BB}', '\u{2018}', '\u{2019}', '\u{201C}',
    '\u{201D}', '\u{2039}', '\u{203A}', '\u{3008}', '\u{3009}', '\u{300A}', '\u{300B}', '\u{300C}',
    '\u{300D}', '\u{300E}', '\u{300F}', '\u{3010}', '\u{3011}', '\u{3014}', '\u{3015}', '\u{3016}',
    '\u{3017}', '\u{3018}', '\u{3019}', '\u{301A}', '\u{301B}',
];

pub(crate) fn script_breaks(text: &str, foreign: impl Fn(usize, char) -> bool, out: &mut Vec<u32>) {
    out.clear();
    if text.is_ascii() {
        return;
    }
    let map = CodePointMapData::<Script>::new();
    let script = |c: char| {
        if c.is_ascii() {
            if c.is_ascii_alphabetic() {
                Script::Latin
            } else {
                Script::Common
            }
        } else {
            map.get(c)
        }
    };
    let neutral = |sc: Script| sc == Script::Common || sc == Script::Inherited;
    let mut first = None;
    let mixed = text.char_indices().any(|(i, c)| {
        if c.is_ascii() && !c.is_ascii_alphabetic() {
            return false;
        }
        if !c.is_ascii() && foreign(i, c) {
            return false;
        }
        let sc = script(c);
        if neutral(sc) {
            return false;
        }
        match first {
            None => {
                first = Some(sc);
                false
            }
            Some(f) => f != sc,
        }
    });
    if !mixed {
        return;
    }
    let mut run = Script::Common;
    let mut stack: Vec<(usize, Script)> = Vec::new();
    for (i, c) in text.char_indices() {
        if !c.is_ascii() && foreign(i, c) {
            run = Script::Common;
            stack.clear();
            continue;
        }
        let mut sc = script(c);
        let mut close = false;
        if let Some(k) = PAIRED.iter().position(|&p| p == c) {
            if k % 2 == 0 {
                stack.push((k, run));
            } else {
                if let Some(at) = stack.iter().rposition(|&(o, _)| o == k - 1) {
                    stack.truncate(at + 1);
                    sc = stack[at].1;
                    close = true;
                }
            }
        }
        if neutral(sc) || neutral(run) || sc == run {
            if neutral(run) && !neutral(sc) {
                run = sc;
                for e in stack.iter_mut() {
                    if neutral(e.1) {
                        e.1 = sc;
                    }
                }
            }
            if close {
                stack.pop();
            }
        } else {
            out.push(i as u32);
            run = sc;
            if close {
                stack.pop();
            }
        }
    }
}
