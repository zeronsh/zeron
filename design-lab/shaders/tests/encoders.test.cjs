'use strict';
const test = require('node:test');
const assert = require('node:assert/strict');
const zlib = require('zlib');
const png = require('../lib/png.cjs');
const { encodeGif } = require('../lib/gif.cjs');
const { quantizeRGBA } = require('../lib/quantize.cjs');
const { measure } = require('../render.cjs');

// Small PNG decoder for the formats the encoder writes (8-bit RGB, RGBA, indexed).
function decodePng(buf) {
  const h = png.readHeader(buf);
  let off = 8, idat = [], plte = null, trns = null;
  while (off < buf.length) {
    const len = buf.readUInt32BE(off), type = buf.toString('ascii', off + 4, off + 8);
    const data = buf.subarray(off + 8, off + 8 + len);
    assert.equal(buf.readUInt32BE(off + 8 + len), png.crc32(buf.subarray(off + 4, off + 8 + len)), 'crc ' + type);
    if (type === 'IDAT') idat.push(data);
    if (type === 'PLTE') plte = data;
    if (type === 'tRNS') trns = data;
    off += 12 + len;
  }
  const bpp = { 2: 3, 6: 4, 3: 1 }[h.colorType];
  const raw = zlib.inflateSync(Buffer.concat(idat));
  const stride = h.width * bpp, px = Buffer.alloc(stride * h.height);
  for (let y = 0; y < h.height; y++) {
    const f = raw[y * (stride + 1)];
    for (let i = 0; i < stride; i++) {
      const x = raw[y * (stride + 1) + 1 + i];
      const a = i >= bpp ? px[y * stride + i - bpp] : 0;
      const b = y ? px[(y - 1) * stride + i] : 0;
      const c = y && i >= bpp ? px[(y - 1) * stride + i - bpp] : 0;
      let p = 0;
      if (f === 1) p = a; else if (f === 2) p = b; else if (f === 3) p = (a + b) >> 1;
      else if (f === 4) { const q = a + b - c, pa = Math.abs(q - a), pb = Math.abs(q - b), pc = Math.abs(q - c); p = pa <= pb && pa <= pc ? a : pb <= pc ? b : c; }
      px[y * stride + i] = (x + p) & 0xff;
    }
  }
  const out = new Uint8Array(h.width * h.height * 4);
  for (let p = 0; p < h.width * h.height; p++) {
    if (bpp === 1) {
      const k = px[p];
      out.set([plte[k * 3], plte[k * 3 + 1], plte[k * 3 + 2], trns && k < trns.length ? trns[k] : 255], p * 4);
    } else out.set([px[p * bpp], px[p * bpp + 1], px[p * bpp + 2], bpp === 4 ? px[p * bpp + 3] : 255], p * 4);
  }
  return { ...h, rgba: out };
}

// Small GIF decoder: returns { width, height, frames: [{ indices, transparent }], palette, loop }.
function decodeGif(buf) {
  assert.equal(buf.toString('ascii', 0, 6), 'GIF89a');
  const width = buf.readUInt16LE(6), height = buf.readUInt16LE(8), flags = buf[10];
  const size = 1 << ((flags & 7) + 1);
  const palette = buf.subarray(13, 13 + size * 3);
  let off = 13 + size * 3, loop = false, gce = null;
  const frames = [];
  while (buf[off] !== 0x3b) {
    if (buf[off] === 0x21) {
      const label = buf[off + 1];
      if (label === 0xf9) gce = { transparent: buf[off + 3] & 1 ? buf[off + 6] : -1, disposal: (buf[off + 3] >> 2) & 7 };
      if (label === 0xff && buf.toString('ascii', off + 3, off + 14) === 'NETSCAPE2.0') loop = true;
      off += 2;
      while (buf[off]) off += buf[off] + 1;
      off++;
    } else if (buf[off] === 0x2c) {
      const minCode = buf[off + 10];
      off += 11;
      const parts = [];
      while (buf[off]) { parts.push(buf.subarray(off + 1, off + 1 + buf[off])); off += buf[off] + 1; }
      off++;
      frames.push({ indices: lzwDecode(Buffer.concat(parts), minCode, width * height), ...gce });
    } else throw new Error('bad block ' + buf[off]);
  }
  return { width, height, frames, palette, loop };
}

function lzwDecode(data, minCode, n) {
  const clear = 1 << minCode, eoi = clear + 1;
  let size = minCode + 1, dict = [], prev = null, bitPos = 0;
  const out = [];
  const reset = () => { dict = []; for (let i = 0; i < clear; i++) dict[i] = [i]; dict[clear] = []; dict[eoi] = []; size = minCode + 1; prev = null; };
  reset();
  while (out.length < n) {
    let code = 0;
    for (let b = 0; b < size; b++, bitPos++) code |= ((data[bitPos >> 3] >> (bitPos & 7)) & 1) << b;
    if (code === clear) { reset(); continue; }
    if (code === eoi) break;
    let entry;
    if (code < dict.length) entry = dict[code];
    else if (code === dict.length && prev) entry = [...prev, prev[0]];
    else throw new Error('bad code ' + code);
    out.push(...entry);
    if (prev) dict.push([...prev, entry[0]]);
    prev = entry;
    if (dict.length === (1 << size) && size < 12) size++;
  }
  return out;
}

function gradient(w, h, alpha) {
  const px = new Uint8Array(w * h * 4);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
    const i = (y * w + x) * 4;
    px[i] = (x * 255) / (w - 1); px[i + 1] = (y * 255) / (h - 1); px[i + 2] = ((x + y) * 7) & 255;
    px[i + 3] = alpha ? alpha(x, y) : 255;
  }
  return px;
}

test('truecolor PNG round-trips RGBA and drops alpha when opaque', () => {
  const rgba = gradient(37, 23, (x, y) => (x * 9 + y) & 255);
  const enc = png.encodeTruecolor(rgba, 37, 23);
  const dec = decodePng(enc);
  assert.equal(dec.colorType, 6);
  assert.deepEqual(Buffer.from(dec.rgba), Buffer.from(rgba));

  const opaque = gradient(40, 10);
  const dec2 = decodePng(png.encodeTruecolor(opaque, 40, 10));
  assert.equal(dec2.colorType, 2);
  assert.deepEqual(Buffer.from(dec2.rgba), Buffer.from(opaque));
});

test('indexed PNG keeps exact colors for small palettes, with tRNS alpha', () => {
  const w = 16, h = 8, rgba = new Uint8Array(w * h * 4);
  const colors = [[255, 0, 0, 255], [0, 255, 0, 128], [0, 0, 255, 0], [10, 20, 30, 255]];
  for (let p = 0; p < w * h; p++) rgba.set(colors[p % 4], p * 4);
  const q = quantizeRGBA(rgba, w, h, 256);
  const dec = decodePng(png.encodeIndexed(q.indices, q.palette, w, h));
  assert.equal(dec.colorType, 3);
  for (let p = 0; p < w * h; p++) {
    const want = colors[p % 4];
    for (let k = 0; k < 4; k++) assert.ok(Math.abs(dec.rgba[p * 4 + k] - want[k]) <= 16, `pixel ${p} channel ${k}`);
  }
});

test('quantizer never exceeds the color budget', () => {
  const rgba = gradient(64, 64);
  const q = quantizeRGBA(rgba, 64, 64, 256);
  assert.ok(q.palette.length / 4 <= 256);
  assert.equal(q.indices.length, 64 * 64);
});

test('GIF encodes looping frames with a transparent index', () => {
  const w = 20, h = 12;
  const frames = [0, 1, 2].map((k) => gradient(w, h, (x) => (x < 5 + k ? 0 : 255)));
  const { data, transparent } = encodeGif(frames, w, h, { delayMs: 100, dither: false });
  assert.equal(transparent, true);
  const g = decodeGif(data);
  assert.equal(g.width, w); assert.equal(g.height, h);
  assert.equal(g.loop, true);
  assert.equal(g.frames.length, 3);
  g.frames.forEach((f, k) => {
    assert.equal(f.indices.length, w * h);
    assert.equal(f.disposal, 2);
    for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
      const idx = f.indices[y * w + x];
      if (x < 5 + k) assert.equal(idx, f.transparent);
      else {
        assert.notEqual(idx, f.transparent);
        const i = (y * w + x) * 4;
        for (let c = 0; c < 3; c++) assert.ok(Math.abs(g.palette[idx * 3 + c] - frames[k][i + c]) <= 40);
      }
    }
  });
});

test('GIF LZW handles long inputs past the 4096-code table reset', () => {
  const w = 300, h = 200, frame = new Uint8Array(w * h * 4);
  let seed = 7;
  for (let i = 0; i < frame.length; i += 4) {
    seed = (seed * 1103515245 + 12345) >>> 0;
    frame.set([seed & 255, (seed >> 8) & 255, (seed >> 16) & 255, 255], i);
  }
  const g = decodeGif(encodeGif([frame], w, h, { dither: false }).data);
  assert.equal(g.frames.length, 1);
  assert.equal(g.frames[0].indices.length, w * h);
});

test('measure flags blank, faint and passthrough frames', () => {
  const n = 32 * 18;
  const empty = new Uint8Array(n * 4);
  assert.equal(measure(empty).blank, true);

  const faint = new Uint8Array(n * 4);
  for (let p = 0; p < n; p++) faint.set([p & 7, p & 7, p & 7, 12], p * 4);
  const f = measure(faint);
  assert.equal(f.blank, false); assert.equal(f.faint, true); assert.equal(f.weak, true);

  const img = gradient(32, 18);
  const m = measure(img);
  assert.equal(m.weak, false);
  const same = measure(img, img);
  assert.equal(same.passthrough, true); assert.equal(same.weak, true);
  const other = measure(img, gradient(32, 18, () => 255).map((v, i) => (i % 4 === 3 ? 255 : 255 - v)));
  assert.equal(other.passthrough, false);
});
