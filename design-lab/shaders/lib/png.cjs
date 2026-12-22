'use strict';
// Minimal PNG encoder (RGBA, RGB and indexed) built on Node's zlib.

const zlib = require('zlib');

const CRC_TABLE = (() => {
  const t = new Uint32Array(256);
  for (let n = 0; n < 256; n++) {
    let c = n;
    for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1;
    t[n] = c >>> 0;
  }
  return t;
})();

function crc32(buf) {
  if (typeof zlib.crc32 === 'function') return zlib.crc32(buf) >>> 0;
  let c = 0xffffffff;
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8);
  return (c ^ 0xffffffff) >>> 0;
}

function chunk(type, data) {
  const len = Buffer.alloc(4);
  len.writeUInt32BE(data.length);
  const td = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(td));
  return Buffer.concat([len, td, crc]);
}

function paeth(a, b, c) {
  const p = a + b - c;
  const pa = Math.abs(p - a), pb = Math.abs(p - b), pc = Math.abs(p - c);
  return pa <= pb && pa <= pc ? a : pb <= pc ? b : c;
}

// Filter rows. mode 'adaptive' picks the filter with the smallest absolute sum per row.
function filterRows(raw, width, height, bpp, mode) {
  const stride = width * bpp;
  const out = Buffer.alloc((stride + 1) * height);
  const cand = Array.from({ length: 5 }, () => Buffer.alloc(stride));
  for (let y = 0; y < height; y++) {
    const row = raw.subarray(y * stride, (y + 1) * stride);
    const prev = y ? raw.subarray((y - 1) * stride, y * stride) : null;
    let best = 0;
    if (mode === 'adaptive') {
      let bestSum = Infinity;
      for (let f = 0; f < 5; f++) {
        const dst = cand[f];
        let sum = 0;
        for (let i = 0; i < stride; i++) {
          const a = i >= bpp ? row[i - bpp] : 0;
          const b = prev ? prev[i] : 0;
          const c = prev && i >= bpp ? prev[i - bpp] : 0;
          const x = row[i];
          let v;
          if (f === 0) v = x;
          else if (f === 1) v = x - a;
          else if (f === 2) v = x - b;
          else if (f === 3) v = x - ((a + b) >> 1);
          else v = x - paeth(a, b, c);
          v &= 0xff;
          dst[i] = v;
          sum += v < 128 ? v : 256 - v;
        }
        if (sum < bestSum) { bestSum = sum; best = f; }
      }
      out[y * (stride + 1)] = best;
      cand[best].copy(out, y * (stride + 1) + 1);
    } else {
      out[y * (stride + 1)] = 0;
      out.set(row, y * (stride + 1) + 1);
    }
  }
  return out;
}

function ihdr(width, height, colorType, bitDepth = 8) {
  const b = Buffer.alloc(13);
  b.writeUInt32BE(width, 0);
  b.writeUInt32BE(height, 4);
  b[8] = bitDepth; b[9] = colorType; b[10] = 0; b[11] = 0; b[12] = 0;
  return b;
}

const SIGNATURE = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);

function deflate(buf) {
  return zlib.deflateSync(buf, { level: 9, memLevel: 9 });
}

function isOpaque(rgba) {
  for (let i = 3; i < rgba.length; i += 4) if (rgba[i] !== 255) return false;
  return true;
}

// Truecolor PNG. Drops the alpha channel when every pixel is opaque.
function encodeTruecolor(rgba, width, height) {
  const src = Buffer.from(rgba.buffer, rgba.byteOffset, rgba.byteLength);
  let raw = src, bpp = 4, colorType = 6;
  if (isOpaque(src)) {
    raw = Buffer.alloc(width * height * 3);
    for (let i = 0, j = 0; i < src.length; i += 4, j += 3) {
      raw[j] = src[i]; raw[j + 1] = src[i + 1]; raw[j + 2] = src[i + 2];
    }
    bpp = 3; colorType = 2;
  }
  const idat = deflate(filterRows(raw, width, height, bpp, 'adaptive'));
  return Buffer.concat([
    SIGNATURE,
    chunk('IHDR', ihdr(width, height, colorType)),
    chunk('IDAT', idat),
    chunk('IEND', Buffer.alloc(0)),
  ]);
}

// Indexed PNG. palette: Uint8Array of RGBA quadruples, indices: Uint8Array (one per pixel).
function encodeIndexed(indices, palette, width, height) {
  const n = palette.length / 4;
  const plte = Buffer.alloc(n * 3);
  let lastAlpha = -1;
  for (let i = 0; i < n; i++) {
    plte[i * 3] = palette[i * 4]; plte[i * 3 + 1] = palette[i * 4 + 1]; plte[i * 3 + 2] = palette[i * 4 + 2];
    if (palette[i * 4 + 3] !== 255) lastAlpha = i;
  }
  const raw = Buffer.from(indices.buffer, indices.byteOffset, indices.byteLength);
  const a = deflate(filterRows(raw, width, height, 1, 'none'));
  const b = deflate(filterRows(raw, width, height, 1, 'adaptive'));
  const parts = [SIGNATURE, chunk('IHDR', ihdr(width, height, 3)), chunk('PLTE', plte)];
  if (lastAlpha >= 0) {
    const trns = Buffer.alloc(lastAlpha + 1);
    for (let i = 0; i <= lastAlpha; i++) trns[i] = palette[i * 4 + 3];
    parts.push(chunk('tRNS', trns));
  }
  parts.push(chunk('IDAT', a.length <= b.length ? a : b), chunk('IEND', Buffer.alloc(0)));
  return Buffer.concat(parts);
}

// Reads IHDR fields back (used by tests and size checks).
function readHeader(png) {
  if (!SIGNATURE.equals(png.subarray(0, 8))) throw new Error('not a PNG');
  return { width: png.readUInt32BE(16), height: png.readUInt32BE(20), bitDepth: png[24], colorType: png[25] };
}

module.exports = { encodeTruecolor, encodeIndexed, readHeader, crc32, isOpaque };
