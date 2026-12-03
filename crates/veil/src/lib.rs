mod caption;
pub use caption::{CAPTION_EXIT_MS, CaptionFrame, CaptionVeil, caption_tail};

use std::collections::HashMap;
use std::ops::Range;
use std::time::Instant;

pub const VEIL_EMA_SEED_MS: f32 = 160.0;
pub const VEIL_MIN_FADE_MS: f32 = 120.0;
pub const VEIL_MAX_FADE_MS: f32 = 400.0;
pub const VEIL_CURVE_POW: f32 = 1.6;
const VEIL_GAP_CLAMP_MS: f32 = 1000.0;

#[derive(Debug, Clone)]
struct Chunk {
    range: Range<usize>,
    started: Instant,
    duration_ms: f32,
}

pub type VeilSpan = (Range<usize>, f32);

pub fn veil_opacity(p: f32) -> f32 {
    1.0 - (1.0 - p.clamp(0.0, 1.0)).powf(VEIL_CURVE_POW)
}

pub fn veil_duration_ms(ema_ms: f32) -> f32 {
    (ema_ms * 3.0).clamp(VEIL_MIN_FADE_MS, VEIL_MAX_FADE_MS)
}

pub fn veil_boost(active_chunks: usize) -> f32 {
    1.0 + 0.3 * active_chunks.saturating_sub(2) as f32
}

pub fn veil_ema_next(ema_ms: f32, gap_ms: f32) -> f32 {
    ema_ms * 0.7 + gap_ms.min(VEIL_GAP_CLAMP_MS) * 0.3
}

#[derive(Debug)]
pub struct ElemVeil {
    prev: String,
    chunks: Vec<Chunk>,
    ema_ms: f32,
    last_append: Option<Instant>,
}

impl Default for ElemVeil {
    fn default() -> Self {
        Self {
            prev: String::new(),
            chunks: Vec::new(),
            ema_ms: VEIL_EMA_SEED_MS,
            last_append: None,
        }
    }
}

fn common_prefix(a: &str, b: &str) -> usize {
    let mut p = a
        .as_bytes()
        .iter()
        .zip(b.as_bytes())
        .take_while(|(x, y)| x == y)
        .count();
    while p > 0 && !b.is_char_boundary(p) {
        p -= 1;
    }
    p
}

impl ElemVeil {
    fn seed(&mut self, text: &str) {
        self.prev.clear();
        self.prev.push_str(text);
    }

    pub fn advance(&mut self, text: &str, now: Instant) -> Vec<VeilSpan> {
        if text != self.prev {
            let p = common_prefix(&self.prev, text);
            self.chunks.retain_mut(|c| {
                c.range.end = c.range.end.min(p);
                c.range.start < c.range.end
            });
            if text.len() > p {
                if let Some(last) = self.last_append {
                    let gap = now.saturating_duration_since(last).as_secs_f32() * 1000.0;
                    self.ema_ms = veil_ema_next(self.ema_ms, gap);
                }
                self.last_append = Some(now);
                self.chunks.push(Chunk {
                    range: p..text.len(),
                    started: now,
                    duration_ms: veil_duration_ms(self.ema_ms),
                });
            }
            self.prev.clear();
            self.prev.push_str(text);
        }
        let boost = veil_boost(self.chunks.len());
        self.chunks.retain(|c| {
            let elapsed = now.saturating_duration_since(c.started).as_secs_f32() * 1000.0;
            elapsed * boost < c.duration_ms
        });
        let boost = veil_boost(self.chunks.len());
        self.chunks
            .iter()
            .map(|c| {
                let elapsed = now.saturating_duration_since(c.started).as_secs_f32() * 1000.0;
                let progress = (elapsed * boost / c.duration_ms).clamp(0.0, 1.0);
                (c.range.clone(), veil_opacity(progress))
            })
            .collect()
    }

    pub fn is_fading(&self) -> bool {
        !self.chunks.is_empty()
    }
}

#[derive(Debug, Default)]
pub struct RowVeil {
    elems: HashMap<usize, ElemVeil>,
    seeding: bool,
}

impl RowVeil {
    pub fn seeded() -> Self {
        Self {
            elems: HashMap::new(),
            seeding: true,
        }
    }

    pub fn finish_seeding(&mut self) {
        self.seeding = false;
    }

    pub fn advance(&mut self, elem: usize, text: &str, now: Instant) -> Vec<VeilSpan> {
        if self.seeding && !self.elems.contains_key(&elem) {
            let mut baseline = ElemVeil::default();
            baseline.seed(text);
            self.elems.insert(elem, baseline);
            return Vec::new();
        }
        self.elems.entry(elem).or_default().advance(text, now)
    }

    pub fn is_fading(&self) -> bool {
        self.elems.values().any(ElemVeil::is_fading)
    }
}

pub fn slice_spans(spans: &[VeilSpan], start: usize, end: usize) -> Vec<VeilSpan> {
    spans
        .iter()
        .filter_map(|(r, a)| {
            let s = r.start.max(start);
            let e = r.end.min(end);
            (s < e).then(|| (s - start..e - start, *a))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    fn at(base: Instant, ms: u64) -> Instant {
        base + Duration::from_millis(ms)
    }

    #[test]
    fn first_text_fades_and_settles_once() {
        let t0 = Instant::now();
        let mut v = ElemVeil::default();
        let spans = v.advance("hello", t0);
        assert_eq!(spans, vec![(0..5, 0.0)]);
        let spans = v.advance("hello", at(t0, 250));
        assert_eq!(spans.len(), 1);
        assert!(spans[0].1 > 0.0 && spans[0].1 < 1.0);
        assert!(v.advance("hello", at(t0, 600)).is_empty());
        assert!(!v.is_fading());
        assert!(v.advance("hello", at(t0, 700)).is_empty());
    }

    #[test]
    fn appended_chunks_fade_concurrently_and_independently() {
        let t0 = Instant::now();
        let mut v = ElemVeil::default();
        v.advance("one ", t0);
        let spans = v.advance("one two ", at(t0, 100));
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].0, 0..4);
        assert_eq!(spans[1].0, 4..8);
        assert!(spans[0].1 > spans[1].1);
        let spans = v.advance("one two ", at(t0, 410));
        assert_eq!(spans.len(), 1);
        assert_eq!(spans[0].0, 4..8);
    }

    #[test]
    fn fade_constants_match_mugen_fade_painter() {
        assert_eq!(VEIL_EMA_SEED_MS, 160.0);
        assert_eq!(VEIL_MIN_FADE_MS, 120.0);
        assert_eq!(VEIL_MAX_FADE_MS, 400.0);
        assert_eq!(VEIL_CURVE_POW, 1.6);
        assert_eq!(veil_duration_ms(160.0), 400.0);
        assert_eq!(veil_duration_ms(30.0), 120.0);
        assert_eq!(veil_duration_ms(60.0), 180.0);
        assert_eq!(veil_ema_next(160.0, 100.0), 160.0 * 0.7 + 100.0 * 0.3);
        assert_eq!(veil_ema_next(160.0, 5000.0), 160.0 * 0.7 + 1000.0 * 0.3);
        assert_eq!(veil_boost(0), 1.0);
        assert_eq!(veil_boost(2), 1.0);
        assert!((veil_boost(3) - 1.3).abs() < 1e-6);
        assert!((veil_boost(5) - 1.9).abs() < 1e-6);
    }

    #[test]
    fn seeded_row_adopts_existing_text_without_fading() {
        let t0 = Instant::now();
        let mut row = RowVeil::seeded();
        assert!(row.advance(0, "already streamed text", t0).is_empty());
        assert!(row.advance(1, "second block", t0).is_empty());
        assert!(!row.is_fading());
        let spans = row.advance(0, "already streamed text plus", at(t0, 100));
        assert_eq!(spans, vec![(21..26, 0.0)]);
        row.finish_seeding();
        let spans = row.advance(2, "new block", at(t0, 200));
        assert_eq!(spans, vec![(0..9, 0.0)]);
    }

    #[test]
    fn default_row_veil_fades_first_text() {
        let t0 = Instant::now();
        let mut row = RowVeil::default();
        let spans = row.advance(0, "fresh", t0);
        assert_eq!(spans, vec![(0..5, 0.0)]);
    }

    #[test]
    fn faded_text_never_reanimates_on_append() {
        let t0 = Instant::now();
        let mut v = ElemVeil::default();
        v.advance("stable", t0);
        assert!(v.advance("stable", at(t0, 600)).is_empty());
        let spans = v.advance("stable more", at(t0, 700));
        assert_eq!(spans, vec![(6..11, 0.0)]);
    }

    #[test]
    fn non_append_rewrite_keeps_prefix_and_reveils_tail() {
        let t0 = Instant::now();
        let mut v = ElemVeil::default();
        v.advance("intro **bol", t0);
        let spans = v.advance("intro bold", at(t0, 100));
        assert_eq!(spans.len(), 2);
        assert_eq!(spans[0].0, 0..6);
        assert_eq!(spans[1].0, 6..10);
        assert!(spans[0].1 > spans[1].1);
    }

    #[test]
    fn common_prefix_respects_char_boundaries() {
        assert_eq!(common_prefix("é", "è"), 0);
        assert_eq!(common_prefix("abé", "abè"), 2);
        assert_eq!(common_prefix("same", "same"), 4);
    }

    #[test]
    fn veil_opacity_curve_endpoints() {
        assert_eq!(veil_opacity(0.0), 0.0);
        assert_eq!(veil_opacity(1.0), 1.0);
        let mid = veil_opacity(0.5);
        assert!(mid > 0.0 && mid < 1.0);
        assert!(mid > 0.5);
        assert!((mid - (1.0 - 0.5f32.powf(1.6))).abs() < 1e-6);
        assert!(veil_opacity(0.2) <= veil_opacity(0.4));
        assert_eq!(veil_opacity(-1.0), 0.0);
        assert_eq!(veil_opacity(2.0), 1.0);
    }

    #[test]
    fn slice_spans_shifts_to_local_offsets() {
        let spans = vec![(3..10, 0.4), (12..20, 0.1)];
        let local = slice_spans(&spans, 5, 15);
        assert_eq!(local, vec![(0..5, 0.4), (7..10, 0.1)]);
        assert!(slice_spans(&spans, 25, 30).is_empty());
    }

    #[test]
    fn row_veil_tracks_elements_independently() {
        let t0 = Instant::now();
        let mut row = RowVeil::default();
        row.advance(0, "para", t0);
        row.advance(2, "code", t0);
        assert!(row.is_fading());
        row.advance(0, "para", at(t0, 600));
        assert!(row.is_fading(), "elem 2 hasn't been advanced past its fade");
        row.advance(2, "code", at(t0, 600));
        assert!(!row.is_fading());
    }
}
