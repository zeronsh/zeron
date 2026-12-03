use std::ops::Range;

use unicode_segmentation::UnicodeSegmentation;

use crate::analysis::{BRK_ALLOWED, BRK_HANG_ONLY, BRK_MANDATORY, BRK_SOFT_HYPHEN};
use crate::prepare::{
    F_BREAKABLE, F_DYN_H, F_DYN_W, F_LEAD, Hot, InlineBox, P_TAB, Piece, Prepared, line_growth,
    utf16_len,
};

pub const LINE_FIT_EPSILON: f32 = 0.0002;

const NONE: u32 = u32::MAX;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Cursor {
    pub segment: usize,
    pub grapheme: usize,
}

impl Cursor {
    pub const START: Cursor = Cursor {
        segment: 0,
        grapheme: 0,
    };
}

#[derive(Clone, Debug, PartialEq)]
pub struct LineRange {
    pub start: Cursor,
    pub end: Cursor,
    pub range: Range<usize>,
    pub width: f32,
    pub hyphenated: bool,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct LineStats {
    pub line_count: usize,
    pub max_line_width: f32,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Line {
    pub range: Range<usize>,
    pub width: f32,
    pub hyphenated: bool,
    pub fragments: Vec<Fragment>,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Fragment {
    pub range: Range<usize>,
    pub utf16: Range<usize>,
    pub span: usize,
    pub x: f32,
    pub width: f32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Pos {
    seg: u32,
    unit: u32,
}

impl Pos {
    const START: Pos = Pos { seg: 0, unit: 0 };
}

impl From<Pos> for Cursor {
    fn from(p: Pos) -> Self {
        Cursor {
            segment: p.seg as usize,
            grapheme: p.unit as usize,
        }
    }
}

#[derive(Clone, Copy, Debug)]
struct Step {
    next: Pos,
    width: f32,
    hyphenated: bool,
    end_seg: u32,
}

#[inline]
fn fit_limit(max_width: f32) -> f64 {
    if max_width.is_nan() {
        f64::INFINITY
    } else {
        max_width.max(0.0) as f64 + LINE_FIT_EPSILON as f64
    }
}

#[inline]
pub(crate) fn tab_advance(stop: f32, x: f32, tab_size: u8) -> f32 {
    if stop <= 0.0 {
        return 0.0;
    }
    let mut d = stop - x.rem_euclid(stop);
    if d < stop / (2.0 * tab_size.max(1) as f32) {
        d += stop;
    }
    d
}

impl Prepared {
    #[inline]
    fn content_adv(&self, i: usize, h: Hot, x0: f32) -> f32 {
        if h.flags & F_DYN_W == 0 {
            h.width
        } else {
            self.pieces_adv(self.content_run(i).as_slice(), x0)
        }
    }

    #[inline]
    fn hang_adv(&self, i: usize, x0: f32) -> f32 {
        let h = self.hot[i];
        if h.flags & F_DYN_H == 0 {
            h.hang
        } else {
            self.pieces_adv(self.hang_run(i).as_slice(), x0)
        }
    }

    fn pieces_adv(&self, pieces: &[Piece], x0: f32) -> f32 {
        let mut x = x0;
        for p in pieces {
            x += if p.kind == P_TAB {
                tab_advance(p.width, x, self.tab_size)
            } else {
                p.width
            };
        }
        x - x0
    }

    fn fit_units(
        &self,
        i: usize,
        from: u32,
        x0: f64,
        fit: f64,
        force_first: bool,
    ) -> (f64, Option<u32>) {
        let c = &self.cold[i];
        let mut x = x0;
        let mut placed = !force_first;
        if self.hot[i].flags & F_DYN_W == 0 {
            let us = &self.units[c.units as usize..(c.units + c.n_units) as usize];
            for (k, &u) in us.iter().enumerate().skip(from as usize) {
                let nx = x + u as f64;
                if placed && nx > fit && u != 0.0 {
                    return (x, Some(k as u32));
                }
                x = nx;
                placed = true;
            }
        } else {
            let run = self.content_run(i);
            for p in run.as_slice() {
                if p.unit0 + p.n_units <= from {
                    continue;
                }
                for k in from.max(p.unit0)..p.unit0 + p.n_units {
                    let a = if p.kind == P_TAB {
                        tab_advance(p.width, x as f32, self.tab_size) as f64
                    } else {
                        self.units[(c.units + k) as usize] as f64
                    };
                    if placed && x + a > fit && a != 0.0 {
                        return (x, Some(k));
                    }
                    x += a;
                    placed = true;
                }
            }
        }
        (x, None)
    }

    fn step(&self, start: Pos, fit: f64) -> Option<Step> {
        let hot = self.hot.as_slice();
        let n = hot.len();
        let mut i = start.seg as usize;
        if i >= n {
            return None;
        }
        let wrap = self.wrap;
        let mut unit = start.unit;
        let mut x = 0.0f64;
        let mut last = usize::MAX;
        let mut brk = usize::MAX;
        let mut brk_w = 0.0f64;
        let mut brk_hy = false;
        let reshaped = unit == 0 && hot[i].flags & F_LEAD != 0;
        let tail = |k: usize| {
            if reshaped {
                self.cold[k].tail as f64
            } else {
                0.0
            }
        };
        let end_after = |seg: usize, width: f64, hyphenated: bool| Step {
            next: Pos {
                seg: seg as u32 + 1,
                unit: 0,
            },
            width: width as f32,
            hyphenated,
            end_seg: seg as u32,
        };
        let end_inside = |seg: usize, unit: u32, width: f64| Step {
            next: Pos {
                seg: seg as u32,
                unit,
            },
            width: width as f32,
            hyphenated: false,
            end_seg: NONE,
        };
        loop {
            let h = hot[i];
            if last == usize::MAX {
                let split = unit > 0
                    || (wrap
                        && h.flags & F_BREAKABLE != 0
                        && self.content_adv(i, h, 0.0) as f64 - tail(i) > fit);
                if split {
                    let (nx, rest) = self.fit_units(i, unit, 0.0, fit, true);
                    if let Some(u) = rest {
                        return Some(end_inside(i, u, nx));
                    }
                    x = nx;
                    unit = 0;
                } else {
                    x = self.content_adv(i, h, 0.0) as f64;
                }
            } else {
                let mut base = x + self.hang_adv(last, x as f32) as f64;
                if h.flags & F_LEAD != 0 {
                    base += self.cold[i].lead as f64;
                }
                let cand = base + self.content_adv(i, h, base as f32) as f64;
                if wrap && cand - tail(i) > fit {
                    if brk != usize::MAX {
                        return Some(end_after(brk, brk_w, brk_hy));
                    }
                    if hot[last].brk == BRK_SOFT_HYPHEN {
                        let x = x - tail(last);
                        let hy = !(self.anywhere && x <= fit);
                        let w = if hy {
                            x + self.cold[last].hyphen as f64
                        } else {
                            x
                        };
                        return Some(end_after(last, w, hy));
                    }
                    if self.anywhere && h.flags & F_BREAKABLE != 0 && x <= fit {
                        if let (nx, Some(u)) = self.fit_units(i, 0, base, fit, false)
                            && u > 0
                        {
                            return Some(end_inside(i, u, nx));
                        }
                    }
                    return Some(end_after(last, x - tail(last), false));
                }
                x = cand;
            }
            last = i;
            let xe = x - tail(i);
            match h.brk {
                BRK_MANDATORY => return Some(end_after(i, xe, false)),
                BRK_ALLOWED => {
                    if xe <= fit {
                        brk = i;
                        brk_w = xe;
                        brk_hy = false;
                    }
                }
                BRK_HANG_ONLY => {
                    if wrap && xe <= fit && x + self.hang_adv(i, x as f32) as f64 > fit {
                        return Some(end_after(i, xe, false));
                    }
                }
                _ => {
                    let w = xe + self.cold[i].hyphen as f64;
                    if w <= fit {
                        brk = i;
                        brk_w = w;
                        brk_hy = true;
                    }
                }
            }
            i += 1;
            if i >= n {
                return Some(Step {
                    next: Pos {
                        seg: n as u32,
                        unit: 0,
                    },
                    width: x as f32,
                    hyphenated: false,
                    end_seg: last as u32,
                });
            }
        }
    }

    pub fn line_count(&self, max_width: f32) -> usize {
        let fit = fit_limit(max_width);
        let mut pos = Pos::START;
        let mut n = 0;
        while let Some(s) = self.step(pos, fit) {
            n += 1;
            pos = s.next;
        }
        n
    }

    pub fn stats(&self, max_width: f32) -> LineStats {
        let fit = fit_limit(max_width);
        let mut pos = Pos::START;
        let mut stats = LineStats::default();
        while let Some(s) = self.step(pos, fit) {
            stats.line_count += 1;
            stats.max_line_width = stats.max_line_width.max(s.width);
            pos = s.next;
        }
        stats
    }

    pub fn height(&self, max_width: f32, lh: f32, base: f32) -> f32 {
        if !self.boxes {
            return self.line_count(max_width) as f32 * lh;
        }
        let fit = fit_limit(max_width);
        let mut loc = Locator::new();
        let mut pos = Pos::START;
        let mut h = 0.0f32;
        while let Some(s) = self.step(pos, fit) {
            let range = self.line_bytes(pos, &s, &mut loc);
            let (above, below) = line_growth(self.range_box_extents(range), lh, base);
            h += lh + above + below;
            pos = s.next;
        }
        h
    }

    pub fn line_box_extents(&self, line: &Line) -> Option<(f32, f32)> {
        if !self.boxes {
            return None;
        }
        max_extents(
            line.fragments
                .iter()
                .filter_map(|f| self.spans.get(f.span)?.inline_box),
        )
    }

    pub fn line_range_box_extents(&self, line: &LineRange) -> Option<(f32, f32)> {
        if !self.boxes {
            return None;
        }
        self.range_box_extents(line.range.clone())
    }

    fn range_box_extents(&self, range: Range<usize>) -> Option<(f32, f32)> {
        let first = self.spans.partition_point(|s| s.range.end <= range.start);
        max_extents(
            self.spans[first..]
                .iter()
                .take_while(|s| s.range.start < range.end)
                .filter(|s| !s.range.is_empty())
                .filter_map(|s| s.inline_box),
        )
    }

    pub fn walk_lines(&self, max_width: f32, mut f: impl FnMut(&LineRange)) {
        let fit = fit_limit(max_width);
        let mut loc = Locator::new();
        let mut pos = Pos::START;
        while let Some(s) = self.step(pos, fit) {
            f(&LineRange {
                start: pos.into(),
                end: s.next.into(),
                range: self.line_bytes(pos, &s, &mut loc),
                width: s.width,
                hyphenated: s.hyphenated,
            });
            pos = s.next;
        }
    }

    pub fn layout_next_line(&self, start: Cursor, max_width: f32) -> Option<LineRange> {
        let n = self.hot.len();
        let mut pos = Pos {
            seg: start.segment.min(n) as u32,
            unit: start.grapheme.min(u32::MAX as usize) as u32,
        };
        if (pos.seg as usize) < n && pos.unit > 0 {
            let c = &self.cold[pos.seg as usize];
            if self.hot[pos.seg as usize].flags & F_BREAKABLE == 0 || pos.unit >= c.n_units {
                pos = Pos {
                    seg: pos.seg + 1,
                    unit: 0,
                };
            }
        }
        let s = self.step(pos, fit_limit(max_width))?;
        Some(LineRange {
            start: pos.into(),
            end: s.next.into(),
            range: self.line_bytes(pos, &s, &mut Locator::new()),
            width: s.width,
            hyphenated: s.hyphenated,
        })
    }

    pub fn lines(&self, max_width: f32) -> Vec<Line> {
        let fit = fit_limit(max_width);
        let mut out = Vec::new();
        let mut loc = Locator::new();
        let mut u16c = Utf16Cursor::default();
        let mut pos = Pos::START;
        while let Some(s) = self.step(pos, fit) {
            let range = self.line_bytes(pos, &s, &mut loc);
            let fragments = self.fragments(pos, &s, &range, &mut u16c);
            out.push(Line {
                range,
                width: s.width,
                hyphenated: s.hyphenated,
                fragments,
            });
            pos = s.next;
        }
        out
    }

    pub fn min_content_width(&self) -> f32 {
        if !self.wrap {
            return self.max_content_width();
        }
        let mut m = 0.0f32;
        for (i, &h) in self.hot.iter().enumerate() {
            let c = &self.cold[i];
            let hyphen = if h.brk == BRK_SOFT_HYPHEN {
                c.hyphen
            } else {
                0.0
            };
            let w = if h.flags & F_BREAKABLE != 0 {
                let us = &self.units[c.units as usize..(c.units + c.n_units) as usize];
                let widest = us.iter().copied().fold(0.0, f32::max);
                widest.max(us.last().copied().unwrap_or(0.0) + hyphen)
            } else {
                self.content_adv(i, h, 0.0) + hyphen
            };
            m = m.max(w);
        }
        m
    }

    pub fn max_content_width(&self) -> f32 {
        self.stats(f32::INFINITY).max_line_width
    }

    fn line_bytes(&self, start: Pos, s: &Step, loc: &mut Locator) -> Range<usize> {
        let a = self.pos_byte(start, loc);
        let b = if s.end_seg != NONE {
            self.cold[s.end_seg as usize].content_end as usize
        } else {
            self.pos_byte(s.next, loc)
        };
        a..b
    }

    fn pos_byte(&self, p: Pos, loc: &mut Locator) -> usize {
        if (p.seg as usize) >= self.cold.len() {
            self.text.len()
        } else if p.unit == 0 {
            self.cold[p.seg as usize].start as usize
        } else {
            loc.locate(self, p.seg as usize, p.unit)
        }
    }

    fn fragments(
        &self,
        start: Pos,
        s: &Step,
        bytes: &Range<usize>,
        u16c: &mut Utf16Cursor,
    ) -> Vec<Fragment> {
        let mut fb = FragBuilder {
            p: self,
            u16c,
            out: Vec::new(),
            cur: None,
        };
        let (last, split) = if s.end_seg != NONE {
            (s.end_seg as usize, None)
        } else {
            (s.next.seg as usize, Some(s.next.unit))
        };
        let reshaped = start.unit == 0 && self.hot[start.seg as usize].flags & F_LEAD != 0;
        let mut lx = 0.0f64;
        for seg in start.seg as usize..=last {
            let h = self.hot[seg];
            let c = &self.cold[seg];
            let from = if seg == start.seg as usize {
                start.unit
            } else {
                0
            };
            let to = if seg == last { split } else { None };
            let lead = if seg != start.seg as usize && h.flags & F_LEAD != 0 {
                c.lead
            } else {
                0.0
            };
            lx += lead as f64;
            let tail = if reshaped && seg == last && to.is_none() {
                c.tail
            } else {
                0.0
            };
            let run = self.content_run(seg);
            let pieces = run.as_slice();
            if from == 0 && to.is_none() {
                let x0 = lx as f32;
                let mut x = x0;
                for (k, piece) in pieces.iter().enumerate() {
                    let tab = piece.kind == P_TAB;
                    let adv = if tab {
                        tab_advance(piece.width, x, self.tab_size)
                    } else {
                        piece.width
                    };
                    let (mut px, mut pw) = (x, adv);
                    if k == 0 {
                        px -= lead;
                        pw += lead;
                    }
                    if k + 1 == pieces.len() {
                        pw -= tail;
                    }
                    fb.piece(
                        piece.span,
                        piece.start as usize,
                        piece.end as usize,
                        px,
                        pw,
                        tab,
                    );
                    x += adv;
                }
                let adv = if h.flags & F_DYN_W != 0 {
                    x - x0
                } else {
                    h.width
                };
                lx += adv as f64;
            } else {
                let lo = if from == 0 {
                    c.start as usize
                } else {
                    bytes.start
                };
                let hi = if to.is_some() {
                    bytes.end
                } else {
                    c.content_end as usize
                };
                let to_u = to.unwrap_or(c.n_units);
                let first = pieces.partition_point(|p| (p.end as usize) <= lo);
                let mut x = lx;
                let mut lead = lead;
                for piece in &pieces[first..] {
                    if piece.start as usize >= hi {
                        break;
                    }
                    let u0 = piece.unit0.max(from);
                    let u1 = (piece.unit0 + piece.n_units).min(to_u);
                    let a = (piece.start as usize).max(lo);
                    let b = (piece.end as usize).min(hi);
                    let px = x;
                    let tab = piece.kind == P_TAB;
                    for k in u0..u1 {
                        x += if tab {
                            tab_advance(piece.width, x as f32, self.tab_size) as f64
                        } else {
                            self.units[(c.units + k) as usize] as f64
                        };
                    }
                    let l = std::mem::take(&mut lead);
                    fb.piece(piece.span, a, b, px as f32 - l, (x - px) as f32 + l, tab);
                }
                lx = x;
            }
            if seg != last {
                let hx0 = lx as f32;
                let mut x = hx0;
                for piece in self.hang_run(seg).as_slice() {
                    let tab = piece.kind == P_TAB;
                    let adv = if tab {
                        tab_advance(piece.width, x, self.tab_size)
                    } else {
                        piece.width
                    };
                    fb.piece(
                        piece.span,
                        piece.start as usize,
                        piece.end as usize,
                        x,
                        adv,
                        tab,
                    );
                    x += adv;
                }
                let adv = if h.flags & F_DYN_H != 0 {
                    x - hx0
                } else {
                    h.hang
                };
                lx += adv as f64;
            }
        }
        fb.finish()
    }
}

fn max_extents(boxes: impl Iterator<Item = InlineBox>) -> Option<(f32, f32)> {
    boxes.fold(None, |m, b| {
        let (a, d) = m.unwrap_or((f32::NEG_INFINITY, f32::NEG_INFINITY));
        Some((a.max(b.ascent), d.max(b.descent)))
    })
}

struct Locator {
    seg: usize,
    piece: usize,
    unit: u32,
    byte: usize,
}

impl Locator {
    fn new() -> Self {
        Self {
            seg: usize::MAX,
            piece: 0,
            unit: 0,
            byte: 0,
        }
    }

    fn locate(&mut self, p: &Prepared, seg: usize, unit: u32) -> usize {
        let run = p.content_run(seg);
        let pieces = run.as_slice();
        if self.seg != seg || self.unit > unit {
            self.seg = seg;
            self.piece = 0;
            self.unit = 0;
            self.byte = p.cold[seg].start as usize;
        }
        while self.piece + 1 < pieces.len() {
            let pc = &pieces[self.piece];
            if unit < pc.unit0 + pc.n_units {
                break;
            }
            self.piece += 1;
            self.unit = pieces[self.piece].unit0;
            self.byte = pieces[self.piece].start as usize;
        }
        let pc = &pieces[self.piece];
        if self.unit < unit {
            let k = (unit - self.unit) as usize;
            let s = &p.text[self.byte..pc.end as usize];
            let adv = if p.ascii {
                k.min(s.len())
            } else {
                s.grapheme_indices(true).nth(k).map_or(s.len(), |(o, _)| o)
            };
            self.byte += adv;
            self.unit = unit;
        }
        self.byte
    }
}

#[derive(Default)]
struct Utf16Cursor {
    byte: usize,
    unit: usize,
}

impl Utf16Cursor {
    fn at(&mut self, p: &Prepared, byte: usize) -> usize {
        if p.ascii {
            return byte;
        }
        if byte < self.byte {
            self.byte = 0;
            self.unit = 0;
        }
        self.unit += utf16_len(&p.text.as_bytes()[self.byte..byte]);
        self.byte = byte;
        self.unit
    }
}

struct FragBuilder<'a> {
    p: &'a Prepared,
    u16c: &'a mut Utf16Cursor,
    out: Vec<Fragment>,
    cur: Option<(Fragment, bool)>,
}

impl FragBuilder<'_> {
    fn piece(&mut self, span: u32, a: usize, b: usize, x: f32, width: f32, tab: bool) {
        if let Some((cur, cur_tab)) = self.cur.as_mut()
            && !tab
            && !*cur_tab
            && cur.span == span as usize
            && cur.range.end == a
        {
            cur.range.end = b;
            cur.width = x + width - cur.x;
        } else {
            self.flush();
            self.cur = Some((
                Fragment {
                    range: a..b,
                    utf16: 0..0,
                    span: span as usize,
                    x,
                    width,
                },
                tab,
            ));
        }
    }

    fn flush(&mut self) {
        if let Some((mut f, _)) = self.cur.take() {
            let a = self.u16c.at(self.p, f.range.start);
            let b = self.u16c.at(self.p, f.range.end);
            f.utf16 = a..b;
            self.out.push(f);
        }
    }

    fn finish(mut self) -> Vec<Fragment> {
        self.flush();
        self.out
    }
}
