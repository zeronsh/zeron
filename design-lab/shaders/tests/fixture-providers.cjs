#!/usr/bin/env node
// Writes local fixture providers for trying Design Lab generation without a
// model or a network: two raster "models" (fast and detailed, drawing seeded
// gradients), one that always fails, an SVG generator (a seeded emblem), and an approved stock
// library with licence metadata. Prints the DESIGN_LAB_GENERATORS path.
//
//   node design-lab/shaders/tests/fixture-providers.cjs DIR
//   DESIGN_LAB_GENERATORS=DIR/generators.json node design-lab/shaders/worker.cjs
'use strict';
const fs = require('fs');
const path = require('path');

const dir = path.resolve(process.argv[2] || '');
if (!process.argv[2]) { console.error('usage: fixture-providers.cjs DIR'); process.exit(2); }
fs.mkdirSync(path.join(dir, 'photos'), { recursive: true });

const PNG = String.raw`
const zlib = require('zlib');
function crc(b) { let c = ~0; for (const x of b) { c ^= x; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; } return ~c >>> 0; }
function chunk(t, d) { const l = Buffer.alloc(4); l.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc(td)); return Buffer.concat([l, td, c]); }
function png(w, h, seed, rings) {
  const ih = Buffer.alloc(13); ih.writeUInt32BE(w, 0); ih.writeUInt32BE(h, 4); ih[8] = 8; ih[9] = 2;
  const raw = Buffer.alloc((w * 3 + 1) * h);
  const hue = (seed % 360) / 360, a = [Math.sin(hue * 6.28) * 0.5 + 0.5, Math.sin(hue * 6.28 + 2) * 0.5 + 0.5, Math.sin(hue * 6.28 + 4) * 0.5 + 0.5];
  for (let y = 0; y < h; y++) {
    raw[y * (w * 3 + 1)] = 0;
    for (let x = 0; x < w; x++) {
      const u = x / w, v = y / h, d = Math.hypot(u - 0.62, v - 0.38);
      const glow = Math.max(0, 1 - d * 1.6), band = rings ? 0.5 + 0.5 * Math.sin(d * 40) : 1;
      const o = y * (w * 3 + 1) + 1 + x * 3;
      for (let k = 0; k < 3; k++) raw[o + k] = Math.round(255 * Math.min(1, (a[k] * (0.25 + 0.75 * v) * 0.7 + glow * 0.5) * (0.75 + 0.25 * band)));
    }
  }
  return Buffer.concat([Buffer.from([0x89,0x50,0x4e,0x47,0x0d,0x0a,0x1a,0x0a]), chunk('IHDR', ih), chunk('IDAT', zlib.deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
}
`;
function exe(name, body) {
  const file = path.join(dir, name);
  fs.writeFileSync(file, `#!${process.execPath}\n'use strict';\n${PNG}\nlet input = ''; process.stdin.on('data', d => { input += d; });\n` +
    `process.stdin.on('end', () => { const job = JSON.parse(input);\n${body}\n});\n`, { mode: 0o755 });
  fs.chmodSync(file, 0o755);
  return file;
}
const fast = exe('fast-model', `setTimeout(() => process.stdout.write(png(job.width, job.height, job.seed || 0, false)), 1500);`);
const detailed = exe('detailed-model', `setTimeout(() => process.stdout.write(png(job.width, job.height, (job.seed || 0) + 140, true)), 6000);`);
// a model that always fails after a short wait, for the Failed state and Retry
const fault = exe('fault-model', `setTimeout(() => { process.stderr.write('fixture: model weights missing\\n'); process.exit(3); }, 1200);`);
const svg = exe('svg-model', `
  const s = job.seed || 7, hue = s % 360;
  const petals = Array.from({ length: 8 }, (_, i) => '<ellipse cx="200" cy="110" rx="34" ry="86" fill="hsl(' + ((hue + i * 12) % 360) + ',70%,55%)" fill-opacity="0.85" transform="rotate(' + (i * 45) + ' 200 200)"/>').join('');
  setTimeout(() => process.stdout.write('<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 400 400">' + petals + '<circle cx="200" cy="200" r="46" fill="#1f2937"/></svg>'), 2500);`);
const make = new Function('require', PNG + 'return png;')(require);
fs.writeFileSync(path.join(dir, 'photos', 'fern.png'), make(960, 640, 120, false));
fs.writeFileSync(path.join(dir, 'photos', 'harbour.png'), make(960, 640, 210, true));
fs.writeFileSync(path.join(dir, 'photos', 'index.json'), JSON.stringify({ photos: [
  { file: 'fern.png', keywords: ['fern', 'leaf', 'green', 'macro', 'plant'], title: 'Fern frond', photographer: 'Kai Lee',
    photographer_url: 'https://example.org/kai', source: 'Studio archive', license: 'CC BY 4.0',
    license_url: 'https://creativecommons.org/licenses/by/4.0/' },
  { file: 'harbour.png', keywords: ['harbour', 'sea', 'boats', 'dawn', 'water'], title: 'Harbour at dawn', photographer: 'Ana Ruiz',
    source: 'Studio archive', license: 'CC0 1.0', license_url: 'https://creativecommons.org/publicdomain/zero/1.0/' },
] }, null, 2));
const config = path.join(dir, 'generators.json');
fs.writeFileSync(config, JSON.stringify({ providers: [
  { id: 'fixture-fast', label: 'Fixture Flare', kind: 'image', hint: 'fast', bin: fast, references: true },
  { id: 'fixture-detailed', label: 'Fixture Sunburst', kind: 'image', hint: 'detailed', bin: detailed },
  { id: 'fixture-fault', label: 'Fixture Fault', kind: 'image', hint: 'fast', bin: fault },
  { id: 'fixture-svg', label: 'Fixture Vector', kind: 'svg', bin: svg },
  { id: 'fixture-stock', label: 'Studio archive', kind: 'stock', dir: path.join(dir, 'photos') },
] }, null, 2), { mode: 0o644 });
console.log(config);
