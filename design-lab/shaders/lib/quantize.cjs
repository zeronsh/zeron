'use strict';
// Median-cut color quantizer over a coarse RGBA histogram (5-5-5-4 bits).

const BITS = [5, 5, 5, 4];
const SHIFT = BITS.map((b) => 8 - b);
const BINS = 1 << (BITS[0] + BITS[1] + BITS[2] + BITS[3]);

function binOf(r, g, b, a) {
  return ((((r >> SHIFT[0]) << BITS[1] | (g >> SHIFT[1])) << BITS[2] | (b >> SHIFT[2])) << BITS[3]) | (a >> SHIFT[3]);
}

// Builds a histogram from one or more RGBA buffers. withAlpha=false forces alpha to 255.
function histogram(frames, { withAlpha = true, alphaCut = 0 } = {}) {
  const count = new Uint32Array(BINS);
  const sum = new Float64Array(BINS * 4);
  for (const px of frames) {
    for (let i = 0; i < px.length; i += 4) {
      let a = px[i + 3];
      if (a < alphaCut) continue; // handled as the transparent index
      if (!withAlpha) a = 255;
      const k = binOf(px[i], px[i + 1], px[i + 2], a);
      count[k]++;
      sum[k * 4] += px[i]; sum[k * 4 + 1] += px[i + 1]; sum[k * 4 + 2] += px[i + 2]; sum[k * 4 + 3] += a;
    }
  }
  const colors = [];
  for (let k = 0; k < BINS; k++) {
    const n = count[k];
    if (!n) continue;
    colors.push({ n, c: [sum[k * 4] / n, sum[k * 4 + 1] / n, sum[k * 4 + 2] / n, sum[k * 4 + 3] / n] });
  }
  return colors;
}

function boxStats(box) {
  const lo = [Infinity, Infinity, Infinity, Infinity], hi = [-Infinity, -Infinity, -Infinity, -Infinity];
  let n = 0;
  for (const e of box) {
    n += e.n;
    for (let j = 0; j < 4; j++) { if (e.c[j] < lo[j]) lo[j] = e.c[j]; if (e.c[j] > hi[j]) hi[j] = e.c[j]; }
  }
  let axis = 0, range = -1;
  for (let j = 0; j < 4; j++) if (hi[j] - lo[j] > range) { range = hi[j] - lo[j]; axis = j; }
  return { n, axis, range };
}

// Returns a palette as Uint8Array RGBA quadruples with at most maxColors entries.
function medianCut(colors, maxColors) {
  if (!colors.length) return new Uint8Array([0, 0, 0, 255]);
  let boxes = [{ items: colors, ...boxStats(colors) }];
  while (boxes.length < maxColors) {
    let pick = -1, score = 0;
    for (let i = 0; i < boxes.length; i++) {
      const b = boxes[i];
      if (b.items.length < 2) continue;
      const s = b.range * Math.sqrt(b.n);
      if (s > score) { score = s; pick = i; }
    }
    if (pick < 0) break;
    const b = boxes[pick];
    const ax = b.axis;
    b.items.sort((p, q) => p.c[ax] - q.c[ax]);
    let half = b.n / 2, acc = 0, cut = 1;
    for (let i = 0; i < b.items.length - 1; i++) {
      acc += b.items[i].n;
      if (acc >= half) { cut = i + 1; break; }
    }
    const left = b.items.slice(0, cut), right = b.items.slice(cut);
    boxes.splice(pick, 1, { items: left, ...boxStats(left) }, { items: right, ...boxStats(right) });
  }
  const pal = new Uint8Array(boxes.length * 4);
  boxes.forEach((b, i) => {
    const s = [0, 0, 0, 0];
    for (const e of b.items) for (let j = 0; j < 4; j++) s[j] += e.c[j] * e.n;
    for (let j = 0; j < 4; j++) pal[i * 4 + j] = Math.max(0, Math.min(255, Math.round(s[j] / b.n)));
  });
  return pal;
}

// Maps pixels to the nearest palette entry. Results are cached per histogram bin.
function makeMapper(palette, { withAlpha = true } = {}) {
  const n = palette.length / 4;
  const cache = new Int16Array(BINS).fill(-1);
  return (r, g, b, a) => {
    if (!withAlpha) a = 255;
    const k = binOf(r, g, b, a);
    let idx = cache[k];
    if (idx >= 0) return idx;
    let best = 0, bd = Infinity;
    for (let i = 0; i < n; i++) {
      const dr = palette[i * 4] - r, dg = palette[i * 4 + 1] - g, db = palette[i * 4 + 2] - b, da = palette[i * 4 + 3] - a;
      const d = dr * dr * 2 + dg * dg * 4 + db * db * 3 + da * da * 3;
      if (d < bd) { bd = d; best = i; }
    }
    cache[k] = best;
    return best;
  };
}

const BAYER4 = [0, 8, 2, 10, 12, 4, 14, 6, 3, 11, 1, 9, 15, 7, 13, 5].map((v) => (v + 0.5) / 16 - 0.5);

// Quantizes one RGBA image to an indexed image with an RGBA palette (for indexed PNG).
function quantizeRGBA(rgba, width, height, maxColors = 256) {
  const pal = medianCut(histogram([rgba]), maxColors);
  const map = makeMapper(pal);
  const idx = new Uint8Array(width * height);
  for (let p = 0, i = 0; p < idx.length; p++, i += 4) idx[p] = map(rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]);
  return { palette: pal, indices: idx };
}

module.exports = { histogram, medianCut, makeMapper, quantizeRGBA, BAYER4 };
