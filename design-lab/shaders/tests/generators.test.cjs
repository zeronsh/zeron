'use strict';
// Configured providers (generators.cjs) and the worker's generation slot:
// several raster models, an SVG generator, a local stock library and a stock
// executable, all local fixtures built here. No model, no network.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { PassThrough } = require('stream');
const readline = require('readline');
const G = require('../generators.cjs');
const { loop } = require('../worker.cjs');

const base = process.env.DEVTMP && fs.existsSync(process.env.DEVTMP) ? process.env.DEVTMP : os.tmpdir();
const dir = fs.mkdtempSync(path.join(base, 'generators-'));
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));

const pngSource = String.raw`
const zlib = require('zlib');
function crc(b) { let c = ~0; for (const x of b) { c ^= x; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; } return ~c >>> 0; }
function chunk(t, d) { const l = Buffer.alloc(4); l.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc(td)); return Buffer.concat([l, td, c]); }
function png(w, h) {
  const ih = Buffer.alloc(13); ih.writeUInt32BE(w, 0); ih.writeUInt32BE(h, 4); ih[8] = 8; ih[9] = 2;
  const raw = Buffer.alloc((w * 3 + 1) * h, 0x40); for (let y = 0; y < h; y++) raw[y * (w * 3 + 1)] = 0;
  return Buffer.concat([Buffer.from([0x89,0x50,0x4e,0x47,0x0d,0x0a,0x1a,0x0a]), chunk('IHDR', ih), chunk('IDAT', zlib.deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
}
`;
function exe(name, body) {
  const file = path.join(dir, name);
  fs.writeFileSync(file, `#!${process.execPath}\n'use strict';\nconst fs = require('fs');\n${pngSource}\n` +
    `let input = ''; process.stdin.on('data', d => { input += d; }); process.stdin.on('end', () => { const job = JSON.parse(input);\n` +
    `fs.writeFileSync(${JSON.stringify(path.join(dir, name + '.last'))}, JSON.stringify(job));\n${body}\n});\n`, { mode: 0o755 });
  return file;
}
const last = (name) => JSON.parse(fs.readFileSync(path.join(dir, name + '.last'), 'utf8'));

const fast = exe('fast', `process.stdout.write(png(job.width, job.height));`);
const detailed = exe('detailed', `if (job.prompt === 'hang') { setInterval(() => {}, 1000); return; } setTimeout(() => process.stdout.write(png(job.width, job.height)), 20);`);
const broken = exe('broken', `process.stderr.write('model weights missing\\n'); process.exit(3);`);
const svg = exe('svg', `
  const modes = {
    ok: '<?xml version="1.0"?><svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 10 10"><path d="M0 0L10 10" fill="#123456"/></svg>',
    script: '<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>',
    handler: '<svg xmlns="http://www.w3.org/2000/svg"><rect onload="x()"/></svg>',
    remote: '<svg xmlns="http://www.w3.org/2000/svg"><image href="https://example.com/a.png"/></svg>',
    text: 'here is your svg: <svg></svg>',
  };
  process.stdout.write(modes[job.prompt.split(' ')[0]] || modes.ok);`);
const stockBin = exe('stock', `
  if (job.query === 'nothing') { process.stdout.write(JSON.stringify({ error: 'No results' })); return; }
  if (job.query === 'unlicensed') { process.stdout.write(JSON.stringify({ base64: png(4, 4).toString('base64'), attribution: { photographer: 'A' } })); return; }
  process.stdout.write(JSON.stringify({ base64: png(4, 4).toString('base64'), attribution: {
    photographer: 'Ana Ruiz', photographer_url: 'https://unsplash.com/@ana', source: 'Unsplash',
    source_url: 'http://insecure.example/x', license: 'Unsplash License', license_url: 'https://unsplash.com/license' } }));`);

const photos = path.join(dir, 'photos');
fs.mkdirSync(photos);
{
  // a real PNG for the library, written by the fixture helper
  const make = new Function('require', pngSource + 'return png;')(require);
  fs.writeFileSync(path.join(photos, 'fern.png'), make(8, 8));
  fs.writeFileSync(path.join(photos, 'nolicense.png'), make(8, 8));
  fs.writeFileSync(path.join(photos, 'index.json'), JSON.stringify({ photos: [
    { file: 'fern.png', keywords: ['fern', 'leaf', 'macro'], title: 'Fern frond', photographer: 'Kai Lee',
      source: 'Studio archive', license: 'CC BY 4.0', license_url: 'https://creativecommons.org/licenses/by/4.0/' },
    { file: 'nolicense.png', keywords: ['cactus'], title: 'Cactus', photographer: 'Nobody' },
    { file: '../escape.png', keywords: ['escape'] },
  ] }));
}

const config = path.join(dir, 'generators.json');
fs.writeFileSync(config, JSON.stringify({ providers: [
  { id: 'flux-schnell', label: 'FLUX schnell', kind: 'image', hint: 'fast', bin: fast, references: true },
  { id: 'sdxl', label: 'SDXL\u0007 base', kind: 'image', hint: 'detailed', bin: detailed },
  { id: 'broken', label: 'Broken model', kind: 'image', hint: 'fast', bin: broken },
  { id: 'starvector', label: 'StarVector', kind: 'svg', bin: svg },
  { id: 'studio', label: 'Studio library', kind: 'stock', dir: photos },
  { id: 'unsplash', label: 'Unsplash', kind: 'stock', bin: stockBin },
  { id: 'BAD ID', label: 'x', kind: 'image', bin: fast },
  { id: 'rel', label: 'Relative', kind: 'image', bin: 'relative/path' },
  { id: 'remote', label: 'Remote', kind: 'cloud', bin: fast },
] }));
const env = { DESIGN_LAB_GENERATORS: config, PATH: process.env.PATH };
const gens = G.createGenerators({ env, timeoutMs: 2000, killGraceMs: 50 });
const refPng = new Function('require', pngSource + 'return png;')(require)(4, 4).toString('base64');

test('lists only valid configured providers, without paths', () => {
  const list = gens.list();
  assert.deepEqual(list.map((p) => p.id), ['flux-schnell', 'sdxl', 'broken', 'starvector', 'studio', 'unsplash']);
  assert.deepEqual(list[0], { id: 'flux-schnell', label: 'FLUX schnell', kind: 'image', hint: 'fast', references: true });
  assert.equal(list[1].label, 'SDXL base');
  assert.ok(!JSON.stringify(list).includes(dir), 'no path crosses the bridge');
});

test('legacy DESIGN_LAB_IMAGE_BIN appears as the local model', () => {
  const g = G.createGenerators({ env: { DESIGN_LAB_IMAGE_BIN: fast } });
  assert.deepEqual(g.list(), [{ id: 'local', label: 'Local model', kind: 'image' }]);
});

test('a world-writable configuration is ignored', () => {
  const loose = path.join(dir, 'loose.json');
  fs.copyFileSync(config, loose);
  fs.chmodSync(loose, 0o666);
  assert.deepEqual(G.createGenerators({ env: { DESIGN_LAB_GENERATORS: loose } }).list(), []);
});

test('routes an image job to the chosen model and passes references when supported', async () => {
  const out = await gens.generate({ ticket: 't1', kind: 'image', provider: 'flux-schnell', prompt: 'A fern', width: 256, height: 320, seed: 7, references: [refPng] });
  assert.equal(out.ticket, 't1');
  assert.ok(Buffer.from(out.base64, 'base64').subarray(1, 4).toString() === 'PNG');
  const job = last('fast');
  assert.deepEqual([job.kind, job.width, job.height, job.seed, job.references.length], ['image', 256, 320, 7, 1]);
  assert.equal(job.provider, undefined, 'the executable gets no routing details');
});

test('a model without reference support never receives them', async () => {
  await gens.generate({ ticket: 't2', kind: 'image', provider: 'sdxl', prompt: 'A fern', width: 256, height: 256, references: [refPng] });
  assert.equal(last('detailed').references, undefined);
});

test('rejects bad references, unknown providers and kind mismatches', async () => {
  await assert.rejects(gens.generate({ ticket: 'x', kind: 'image', provider: 'flux-schnell', prompt: 'p', references: ['bm90IGFuIGltYWdl'] }), /Reference images/);
  await assert.rejects(gens.generate({ ticket: 'x', kind: 'image', provider: 'nope', prompt: 'p' }), /not configured/);
  await assert.rejects(gens.generate({ ticket: 'x', kind: 'svg', provider: 'flux-schnell', prompt: 'p' }), /SVG generator is not configured/);
  await assert.rejects(gens.generate({ ticket: 'x', kind: 'image', provider: 'sdxl', prompt: 'p', extra: 1 }), /Unsupported/);
});

test('SVG generator output is checked before it is returned', async () => {
  const ok = await gens.generate({ ticket: 's', kind: 'svg', provider: 'starvector', prompt: 'ok emblem', width: 400, height: 400 });
  assert.match(ok.svg, /^<\?xml/);
  for (const mode of ['script', 'handler', 'remote', 'text']) {
    await assert.rejects(gens.generate({ ticket: 's', kind: 'svg', provider: 'starvector', prompt: mode, width: 400, height: 400 }), /SVG/, mode);
  }
});

test('stock library search keeps licence metadata and refuses unlicensed or escaping entries', async () => {
  const hit = await gens.generate({ ticket: 'k', kind: 'stock', provider: 'studio', prompt: 'fern macro' });
  assert.ok(hit.base64.length > 0);
  assert.deepEqual(hit.attribution, { title: 'Fern frond', photographer: 'Kai Lee', source: 'Studio archive',
    license: 'CC BY 4.0', license_url: 'https://creativecommons.org/licenses/by/4.0/' });
  await assert.rejects(gens.generate({ ticket: 'k', kind: 'stock', provider: 'studio', prompt: 'cactus' }), /licence/);
  await assert.rejects(gens.generate({ ticket: 'k', kind: 'stock', provider: 'studio', prompt: 'escape' }), /No stock photo/);
  await assert.rejects(gens.generate({ ticket: 'k', kind: 'stock', provider: 'studio', prompt: 'volcano' }), /No stock photo/);
});

test('stock executable replies are validated and insecure links dropped', async () => {
  const hit = await gens.generate({ ticket: 'u', kind: 'stock', provider: 'unsplash', prompt: 'fern' });
  assert.equal(last('stock').query, 'fern');
  assert.equal(hit.attribution.photographer, 'Ana Ruiz');
  assert.equal(hit.attribution.source_url, undefined);
  await assert.rejects(gens.generate({ ticket: 'u', kind: 'stock', provider: 'unsplash', prompt: 'nothing' }), /No stock photo/);
  await assert.rejects(gens.generate({ ticket: 'u', kind: 'stock', provider: 'unsplash', prompt: 'unlicensed' }), /licence/);
});

test('a model that exits with an error fails the job without leaking its output', async () => {
  await assert.rejects(gens.generate({ ticket: 'b', kind: 'image', provider: 'broken', prompt: 'x', width: 256, height: 256 }),
    (err) => err.message === 'Image generator failed' && !/weights/.test(err.message));
  const again = await gens.generate({ ticket: 'b2', kind: 'image', provider: 'flux-schnell', prompt: 'x', width: 256, height: 256 });
  assert.ok(again.base64.length > 0, 'the queue keeps working after a failure');
});

test('an abort stops a running model', async () => {
  const abort = new AbortController();
  const started = Date.now();
  const run = gens.generate({ ticket: 'h', kind: 'image', provider: 'sdxl', prompt: 'hang', width: 256, height: 256 }, abort.signal);
  setTimeout(() => abort.abort(), 100);
  await assert.rejects(run, /cancelled/);
  assert.ok(Date.now() - started < 1500);
});

// ── the worker's loop with a scripted service ─────────────────────────────
function bridge(script) {
  const toWorker = new PassThrough(), fromWorker = new PassThrough();
  const sent = [];
  const lines = readline.createInterface({ input: fromWorker });
  lines.on('line', (line) => {
    const msg = JSON.parse(line);
    sent.push(msg);
    const reply = script(msg, sent) || { idle: true };
    toWorker.write(JSON.stringify(reply) + '\n');
  });
  return { toWorker, fromWorker, sent, close: () => toWorker.end() };
}

test('worker advertises providers, runs svg jobs and honours cancel', async () => {
  let phase = 0, done;
  const finished = new Promise((r) => { done = r; });
  const b = bridge((msg, sent) => {
    if (phase === 0 && msg.providers) {
      phase = 1;
      return { ticket: 'svg-1', kind: 'svg', provider: 'starvector', prompt: 'ok', width: 300, height: 300 };
    }
    if (phase === 1 && msg.ticket === 'svg-1') {
      phase = 2;
      assert.match(msg.svg, /<svg/);
      return { accepted: true };
    }
    if (phase === 2 && msg.providers) {
      phase = 3;
      return { ticket: 'img-1', kind: 'image', provider: 'sdxl', prompt: 'hang', width: 256, height: 256 };
    }
    if (phase === 3 && msg.providers) {
      phase = 4;
      return { idle: true, cancel: ['img-1'] };
    }
    if (phase === 4 && msg.ticket === 'img-1') {
      phase = 5;
      assert.equal(msg.error, 'Generation was cancelled');
      done(sent);
      return { expired: true };
    }
    return { idle: true };
  });
  const running = loop(b.toWorker, b.fromWorker, { generators: gens, idleMs: 5, render: async () => ({}), live: { frame: async () => ({}), close: async () => {} } });
  const sent = await finished;
  b.close();
  await running.catch(() => {});
  const first = sent.find((m) => m.providers);
  assert.equal(first.images, true);
  assert.deepEqual(first.providers.map((p) => p.kind), ['image', 'image', 'image', 'svg', 'stock', 'stock']);
});

test('worker reports a failing model to the service as an error result', async () => {
  let done;
  const finished = new Promise((r) => { done = r; });
  let asked = false;
  const b = bridge((msg) => {
    if (!asked && msg.providers) {
      asked = true;
      return { ticket: 'bad-1', kind: 'image', provider: 'broken', prompt: 'x', width: 256, height: 256 };
    }
    if (msg.ticket === 'bad-1') { done(msg); return { expired: true }; }
    return { idle: true };
  });
  const running = loop(b.toWorker, b.fromWorker, { generators: gens, idleMs: 5, render: async () => ({}), live: { frame: async () => ({}), close: async () => {} } });
  const msg = await finished;
  b.close();
  await running.catch(() => {});
  assert.equal(msg.error, 'Image generator failed');
  assert.equal(msg.base64, undefined);
});
