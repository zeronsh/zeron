'use strict';
// Minimal animated GIF89a encoder: global palette, LZW, looping, 1-bit transparency.

const { histogram, medianCut, makeMapper, BAYER4 } = require('./quantize.cjs');

function lzw(indices, minCodeSize) {
  const out = [];
  let cur = 0, nbits = 0;
  const emit = (code, size) => {
    cur |= code << nbits;
    nbits += size;
    while (nbits >= 8) { out.push(cur & 0xff); cur >>>= 8; nbits -= 8; }
  };
  const clear = 1 << minCodeSize, eoi = clear + 1;
  let size = minCodeSize + 1, next = eoi + 1;
  let dict = new Map();
  emit(clear, size);
  let prefix = indices[0];
  for (let i = 1; i < indices.length; i++) {
    const k = indices[i];
    const key = prefix * 256 + k;
    const hit = dict.get(key);
    if (hit !== undefined) { prefix = hit; continue; }
    emit(prefix, size);
    if (next < 4096) {
      dict.set(key, next++);
      if (next > (1 << size) && size < 12) size++;
    } else {
      emit(clear, size);
      dict = new Map();
      size = minCodeSize + 1;
      next = eoi + 1;
    }
    prefix = k;
  }
  emit(prefix, size);
  emit(eoi, size);
  if (nbits > 0) out.push(cur & 0xff);
  return Buffer.from(out);
}

function subBlocks(data) {
  const parts = [];
  for (let i = 0; i < data.length; i += 255) {
    const n = Math.min(255, data.length - i);
    parts.push(Buffer.from([n]), data.subarray(i, i + n));
  }
  parts.push(Buffer.from([0]));
  return Buffer.concat(parts);
}

/**
 * frames: array of RGBA Uint8Arrays (width*height*4). delayMs: per-frame delay.
 * Pixels with alpha below alphaCut become the transparent index; all others are drawn opaque.
 */
function encodeGif(frames, width, height, { delayMs = 66, alphaCut = 128, dither = true } = {}) {
  let transparent = false;
  for (const f of frames) {
    for (let i = 3; i < f.length; i += 4) if (f[i] < alphaCut) { transparent = true; break; }
    if (transparent) break;
  }
  const maxColors = transparent ? 255 : 256;
  const pal = medianCut(histogram(frames, { withAlpha: false, alphaCut: transparent ? alphaCut : 0 }), maxColors);
  const map = makeMapper(pal, { withAlpha: false });
  const used = pal.length / 4;
  const tIndex = transparent ? used : -1;
  const total = used + (transparent ? 1 : 0);
  let bits = 1;
  while ((1 << bits) < total) bits++;
  const tableSize = 1 << bits;
  const table = Buffer.alloc(tableSize * 3);
  for (let i = 0; i < used; i++) {
    table[i * 3] = pal[i * 4]; table[i * 3 + 1] = pal[i * 4 + 1]; table[i * 3 + 2] = pal[i * 4 + 2];
  }

  const header = Buffer.alloc(13);
  header.write('GIF89a', 0, 'ascii');
  header.writeUInt16LE(width, 6);
  header.writeUInt16LE(height, 8);
  header[10] = 0x80 | ((bits - 1) << 4) | (bits - 1);
  header[11] = transparent ? tIndex : 0;
  header[12] = 0;
  const loop = Buffer.from([0x21, 0xff, 0x0b, ...Buffer.from('NETSCAPE2.0', 'ascii'), 0x03, 0x01, 0x00, 0x00, 0x00]);
  const parts = [header, table];
  if (frames.length > 1) parts.push(loop);

  const amp = dither ? 6 : 0;
  const delay = Math.max(2, Math.round(delayMs / 10));
  for (const f of frames) {
    const idx = new Uint8Array(width * height);
    for (let y = 0, p = 0; y < height; y++) {
      for (let x = 0; x < width; x++, p++) {
        const i = p * 4;
        if (transparent && f[i + 3] < alphaCut) { idx[p] = tIndex; continue; }
        const d = amp * BAYER4[(y & 3) * 4 + (x & 3)];
        const c = (v) => Math.max(0, Math.min(255, Math.round(v + d)));
        idx[p] = map(c(f[i]), c(f[i + 1]), c(f[i + 2]), 255);
      }
    }
    const gce = Buffer.from([0x21, 0xf9, 0x04, (transparent ? 2 : 1) << 2 | (transparent ? 1 : 0), delay & 0xff, delay >> 8, transparent ? tIndex : 0, 0]);
    const desc = Buffer.alloc(10);
    desc[0] = 0x2c;
    desc.writeUInt16LE(0, 1); desc.writeUInt16LE(0, 3);
    desc.writeUInt16LE(width, 5); desc.writeUInt16LE(height, 7);
    desc[9] = 0;
    const minCode = Math.max(2, bits);
    parts.push(gce, desc, Buffer.from([minCode]), subBlocks(lzw(idx, minCode)));
  }
  parts.push(Buffer.from([0x3b]));
  return { data: Buffer.concat(parts), transparent, colors: used };
}

module.exports = { encodeGif, lzw };
