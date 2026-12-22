'use strict';
// Runs a mocked image provider (a small Node script) through the adapter.
// No model, no network: the mock writes a PNG built here.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const provider = require('../image-provider.cjs');
const { createProvider, validateJob, verifyPng, LIMITS } = provider;

const posix = process.platform !== 'win32';
const base = process.env.DEVTMP && fs.existsSync(process.env.DEVTMP) ? process.env.DEVTMP : os.tmpdir();
const dir = fs.mkdtempSync(path.join(base, 'image-provider-'));
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));

// The mock: behaviour picked by the prompt so tests need no extra job fields.
const mockSource = String.raw`
'use strict';
const fs = require('fs');
const path = require('path');
const zlib = require('zlib');
const { spawn } = require('child_process');
const out = process.env.MOCK_DIR;
fs.appendFileSync(path.join(out, 'calls'), 'x');
function crc(b) { let c = ~0; for (const x of b) { c ^= x; for (let k = 0; k < 8; k++) c = c & 1 ? 0xedb88320 ^ (c >>> 1) : c >>> 1; } return ~c >>> 0; }
function chunk(t, d) { const l = Buffer.alloc(4); l.writeUInt32BE(d.length); const td = Buffer.concat([Buffer.from(t), d]); const c = Buffer.alloc(4); c.writeUInt32BE(crc(td)); return Buffer.concat([l, td, c]); }
function png(w, h) {
  const ih = Buffer.alloc(13); ih.writeUInt32BE(w, 0); ih.writeUInt32BE(h, 4); ih[8] = 8; ih[9] = 2;
  const raw = Buffer.alloc((w * 3 + 1) * h, 0x40); for (let y = 0; y < h; y++) raw[y * (w * 3 + 1)] = 0;
  return Buffer.concat([Buffer.from([0x89,0x50,0x4e,0x47,0x0d,0x0a,0x1a,0x0a]), chunk('IHDR', ih), chunk('IDAT', zlib.deflateSync(raw)), chunk('IEND', Buffer.alloc(0))]);
}
let input = '';
process.stdin.on('data', (d) => { input += d; });
process.stdin.on('end', () => {
  const job = JSON.parse(input);
  fs.writeFileSync(path.join(out, 'last.json'), JSON.stringify({
    job, argv: process.argv.slice(2), cwd: process.cwd(),
    env: Object.fromEntries(Object.entries(process.env).filter(([k]) => /TOKEN|API_KEY|OFFLINE|TELEMETRY|DO_NOT_TRACK|ZERON_|SAFE_VAR/.test(k))),
  }));
  const mode = job.prompt.split(' ')[0];
  if (mode === 'fail') { process.stderr.write('stderr leak ' + job.prompt); process.stdout.write('leak'); process.exit(2); }
  if (mode === 'garbage') { process.stdout.write('not a png at all, ' + job.prompt); return; }
  if (mode === 'wrongsize') { process.stdout.write(png(job.width + 8, job.height)); return; }
  if (mode === 'badcrc') { const b = png(job.width, job.height); b[b.length - 20] ^= 0xff; process.stdout.write(b); return; }
  if (mode === 'trailing') { process.stdout.write(Buffer.concat([png(job.width, job.height), Buffer.from('junk')])); return; }
  if (mode === 'huge') { const b = Buffer.alloc(1024 * 1024, 1); let n = 0; const w = () => { while (n < 64) { n++; if (!process.stdout.write(b)) { process.stdout.once('drain', w); return; } } }; w(); return; }
  if (mode === 'hang' || mode === 'orphan') {
    const kid = spawn(process.execPath, ['-e', 'setInterval(() => {}, 1000)'], { stdio: mode === 'orphan' ? ['ignore', 'inherit', 'ignore'] : 'ignore' });
    fs.writeFileSync(path.join(out, 'kid.pid'), String(kid.pid));
    if (mode === 'orphan') { process.stdout.write(png(job.width, job.height), () => process.exit(0)); return; }
    setInterval(() => {}, 1000);
    return;
  }
  if (mode === 'slow') { setTimeout(() => process.stdout.write(png(job.width, job.height)), 150); return; }
  process.stdout.write(png(job.width, job.height));
});
`;
const mock = path.join(dir, 'mock-provider');
fs.writeFileSync(mock, `#!${process.execPath}\n${mockSource}`, { mode: 0o755 });

const env = (extra = {}) => ({ PATH: process.env.PATH, MOCK_DIR: dir, DESIGN_LAB_IMAGE_BIN: mock, ...extra });
const last = () => JSON.parse(fs.readFileSync(path.join(dir, 'last.json'), 'utf8'));
const calls = () => { try { return fs.readFileSync(path.join(dir, 'calls'), 'utf8').length; } catch { return 0; } };
const alive = (pid) => { try { process.kill(pid, 0); return true; } catch { return false; } };
const waitDead = async (pid, ms = 3000) => { const end = Date.now() + ms; while (alive(pid) && Date.now() < end) await new Promise((r) => setTimeout(r, 25)); return !alive(pid); };
const header = (b64) => { const b = Buffer.from(b64, 'base64'); return { w: b.readUInt32BE(16), h: b.readUInt32BE(20), b }; };
const rejects = (p, re) => assert.rejects(p, (e) => e.name === 'ImageProviderError' && re.test(e.message));

test('available() follows DESIGN_LAB_IMAGE_BIN', { skip: !posix }, () => {
  assert.equal(createProvider({ env: {} }).available(), false);
  assert.equal(createProvider({ env: { DESIGN_LAB_IMAGE_BIN: 'mock-provider' } }).available(), false, 'relative');
  assert.equal(createProvider({ env: { DESIGN_LAB_IMAGE_BIN: path.join(dir, 'missing') } }).available(), false);
  assert.equal(createProvider({ env: { DESIGN_LAB_IMAGE_BIN: dir } }).available(), false, 'directory');
  const plain = path.join(dir, 'not-exec');
  fs.writeFileSync(plain, '#!/bin/sh\n', { mode: 0o644 });
  assert.equal(createProvider({ env: { DESIGN_LAB_IMAGE_BIN: plain } }).available(), false, 'not executable');
  const open = path.join(dir, 'world-writable');
  fs.writeFileSync(open, '#!/bin/sh\n'); fs.chmodSync(open, 0o777);
  assert.equal(createProvider({ env: { DESIGN_LAB_IMAGE_BIN: open } }).available(), false, 'world-writable');
  assert.equal(createProvider({ env: env() }).available(), true);
  assert.equal(typeof provider.available(), 'boolean');
});

test('generates a PNG, passes only the JSON request and no arguments', { skip: !posix }, async () => {
  const p = createProvider({ env: env() });
  const res = await p.generate({ ticket: 't-1', kind: 'image', prompt: '  a red bicycle  ', width: 320, height: 256, seed: 42 });
  assert.equal(res.ticket, 't-1');
  assert.deepEqual(Object.keys(res).sort(), ['base64', 'ticket']);
  const { w, h, b } = header(res.base64);
  assert.equal(w, 320); assert.equal(h, 256);
  verifyPng(b, 320, 256);
  const seen = last();
  assert.deepEqual(seen.job, { prompt: 'a red bicycle', width: 320, height: 256, seed: 42 });
  assert.deepEqual(seen.argv, []);
});

test('defaults to 1024x1024 and leaves seed out when absent', { skip: !posix }, async () => {
  const res = await createProvider({ env: env() }).generate({ ticket: 7, prompt: 'plain' });
  const { w, h } = header(res.base64);
  assert.equal(res.ticket, 7);
  assert.equal(w, 1024); assert.equal(h, 1024);
  assert.deepEqual(last().job, { prompt: 'plain', width: 1024, height: 1024 });
});

test('strips credential variables and forces offline flags', { skip: !posix }, async () => {
  await createProvider({ env: env({ HF_TOKEN: 'x', OPENAI_API_KEY: 'x', ZERON_AGENT_TOKEN: 'x', SAFE_VAR: 'kept', HF_HUB_OFFLINE: '0' }) })
    .generate({ prompt: 'env', width: 256, height: 256 });
  const e = last().env;
  assert.equal(e.HF_TOKEN, undefined); assert.equal(e.OPENAI_API_KEY, undefined); assert.equal(e.ZERON_AGENT_TOKEN, undefined);
  assert.equal(e.SAFE_VAR, 'kept');
  assert.equal(e.HF_HUB_OFFLINE, '1'); assert.equal(e.TRANSFORMERS_OFFLINE, '1');
  assert.equal(e.HF_HUB_DISABLE_TELEMETRY, '1'); assert.equal(e.DO_NOT_TRACK, '1');
});

test('rejects bad jobs before starting anything', { skip: !posix }, async () => {
  const p = createProvider({ env: env() });
  const before = calls();
  const cases = [
    [null, /Invalid image job/], [[], /Invalid image job/], ['draw', /Invalid image job/],
    [{}, /Prompt is required/], [{ prompt: '   ' }, /Prompt is required/], [{ prompt: 5 }, /Prompt is required/],
    [{ prompt: 'x'.repeat(LIMITS.promptMax + 1) }, /longer than/],
    [{ prompt: 'a\u0000b' }, /control characters/],
    [{ prompt: 'ok', width: 255 }, /Width/], [{ prompt: 'ok', width: 2049 }, /Width/],
    [{ prompt: 'ok', width: 512.5 }, /Width/], [{ prompt: 'ok', width: '512' }, /Width/],
    [{ prompt: 'ok', height: 0 }, /Height/], [{ prompt: 'ok', height: Infinity }, /Height/],
    [{ prompt: 'ok', seed: -1 }, /Seed/], [{ prompt: 'ok', seed: 1.5 }, /Seed/], [{ prompt: 'ok', seed: 2 ** 32 }, /Seed/],
    [{ prompt: 'ok', args: ['--model', 'x'] }, /Unsupported/], [{ prompt: 'ok', endpoint: 'https://example.com' }, /Unsupported/],
    [{ prompt: 'ok', model: '/etc' }, /Unsupported/],
  ];
  for (const [job, re] of cases) await rejects(p.generate(job), re);
  assert.equal(calls(), before, 'provider never started');
  assert.equal(validateJob({ prompt: 'x'.repeat(LIMITS.promptMax) }).prompt.length, LIMITS.promptMax);
  assert.equal(validateJob({ prompt: '\u{1F600}'.repeat(LIMITS.promptMax) }).prompt.length, LIMITS.promptMax * 2, 'counts code points');
  assert.deepEqual(validateJob({ prompt: 'ok', width: 256, height: 2048 }), { prompt: 'ok', width: 256, height: 2048 });
});

test('unconfigured provider refuses without spawning', async () => {
  await rejects(createProvider({ env: {} }).generate({ prompt: 'x' }), /not configured/);
});

test('bad provider output is refused with a sanitized error', { skip: !posix }, async () => {
  const p = createProvider({ env: env() });
  for (const [mode, re] of [['fail', /^Image generator failed$/], ['garbage', /invalid PNG/], ['wrongsize', /wrong image size/],
    ['badcrc', /invalid PNG/], ['trailing', /invalid PNG/]]) {
    const prompt = `${mode} secret-prompt-text`;
    await assert.rejects(p.generate({ prompt, width: 256, height: 256 }), (e) => {
      assert.match(e.message, re);
      assert.ok(!e.message.includes('secret-prompt-text'), 'no prompt in error');
      assert.ok(!e.message.includes('leak'), 'no provider output in error');
      return true;
    });
  }
});

test('oversized output is cut off', { skip: !posix }, async () => {
  const t = Date.now();
  await rejects(createProvider({ env: env() }).generate({ prompt: 'huge', width: 256, height: 256 }), /too large/);
  assert.ok(Date.now() - t < 10000);
});

test('timeout kills the provider and its children', { skip: !posix }, async () => {
  const kidFile = path.join(dir, 'kid.pid');
  fs.rmSync(kidFile, { force: true });
  await rejects(createProvider({ env: env(), timeoutMs: 400, killGraceMs: 200 }).generate({ prompt: 'hang', width: 256, height: 256 }), /timed out/);
  const pid = Number(fs.readFileSync(kidFile, 'utf8'));
  assert.ok(await waitDead(pid), 'grandchild killed');
});

test('a leftover child holding stdout does not stall a finished image', { skip: !posix }, async () => {
  const kidFile = path.join(dir, 'kid.pid');
  fs.rmSync(kidFile, { force: true });
  const t = Date.now();
  const res = await createProvider({ env: env(), timeoutMs: 5000 }).generate({ prompt: 'orphan', width: 256, height: 256 });
  assert.equal(header(res.base64).w, 256);
  assert.ok(Date.now() - t < 4000, 'did not wait for the timeout');
  assert.ok(await waitDead(Number(fs.readFileSync(kidFile, 'utf8'))), 'leftover child killed');
});

test('concurrent jobs run one after another and all finish', { skip: !posix }, async () => {
  const p = createProvider({ env: env() });
  const jobs = [1, 2, 3].map((n) => p.generate({ ticket: n, prompt: 'slow', width: 256 + n * 8, height: 256 }));
  const res = await Promise.all(jobs);
  assert.deepEqual(res.map((r) => r.ticket), [1, 2, 3]);
  assert.deepEqual(res.map((r) => header(r.base64).w), [264, 272, 280]);
  // A failure does not block the queue.
  await rejects(p.generate({ prompt: 'fail x', width: 256, height: 256 }), /failed/);
  assert.equal((await p.generate({ prompt: 'after', width: 256, height: 256 })).ticket, undefined);
});

test('never logs the prompt', { skip: !posix }, async () => {
  const seen = [];
  const orig = { out: process.stdout.write, err: process.stderr.write, log: console.log, error: console.error, warn: console.warn };
  process.stdout.write = function (c, ...a) { seen.push(String(c)); return orig.out.call(this, c, ...a); };
  process.stderr.write = function (c, ...a) { seen.push(String(c)); return orig.err.call(this, c, ...a); };
  console.log = console.error = console.warn = (...a) => seen.push(a.join(' '));
  try {
    const p = createProvider({ env: env() });
    await p.generate({ prompt: 'quiet unique-prompt-marker', width: 256, height: 256 });
    await p.generate({ prompt: 'fail unique-prompt-marker', width: 256, height: 256 }).catch(() => {});
  } finally {
    Object.assign(process.stdout, { write: orig.out }); Object.assign(process.stderr, { write: orig.err });
    Object.assign(console, { log: orig.log, error: orig.error, warn: orig.warn });
  }
  assert.ok(!seen.join('').includes('unique-prompt-marker'));
});

test('module source has no network or shell use', () => {
  const src = fs.readFileSync(path.join(__dirname, '..', 'image-provider.cjs'), 'utf8');
  assert.doesNotMatch(src, /require\(["'](node:)?(https?|net|tls|dgram|dns|http2)["']\)/);
  assert.doesNotMatch(src, /\bexec(Sync)?\(|execFile|shell:\s*true|fetch\(/);
  assert.match(src, /shell:\s*false/);
});

test('verifyPng rejects truncated files', () => {
  assert.throws(() => verifyPng(Buffer.alloc(10), 256, 256), /invalid PNG/);
  const sig = Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]);
  assert.throws(() => verifyPng(Buffer.concat([sig, Buffer.alloc(80)]), 256, 256), /invalid PNG/);
});
