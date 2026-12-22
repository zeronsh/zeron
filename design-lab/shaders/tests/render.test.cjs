'use strict';
// Browser tests. They need the local gallery file and a Chromium; otherwise they are skipped.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { execFileSync, spawnSync } = require('child_process');
const { DEFAULT_GALLERY } = require('../lib/args.cjs');
const { openGallery } = require('../lib/browser.cjs');
const png = require('../lib/png.cjs');

const gallery = process.env.DESIGN_LAB_GALLERY || DEFAULT_GALLERY;
const skip = !fs.existsSync(gallery) ? 'gallery not found: ' + gallery : process.env.SHADER_SKIP_BROWSER ? 'SHADER_SKIP_BROWSER set' : false;
const CLI = path.join(__dirname, '..', 'render.cjs');
const dir = fs.mkdtempSync(path.join(process.env.SHADER_TEST_TMP || os.tmpdir(), 'shader-render-'));
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));

const run = (...args) => JSON.parse(execFileSync(process.execPath, [CLI, ...args, '--quiet'], { encoding: 'utf8', timeout: 180000 }));

test('renders one shader to a PNG of the requested size', { skip }, () => {
  const r = run('--id', 'aurora', '--out', dir, '--width', '320', '--height', '180', '--time', '1.5');
  assert.equal(r.path, path.join(dir, 'aurora.png'));
  const h = png.readHeader(fs.readFileSync(r.path));
  assert.deepEqual([h.width, h.height], [320, 180]);
  assert.equal(r.shader.render.time, 1.5);
  assert.equal(r.failures.length, 0);
  assert.deepEqual(r.network.blocked, []);
  assert.ok(r.shader.uniforms.some((u) => u.name === 'u_color1' && u.role === 'color'));
});

test('applies uniforms, text and transparency for shape shaders', { skip }, () => {
  const r = run('--id', 'chrome', '--out', dir, '--text', 'Ze', '--uniforms', '{"u_depth": 10}');
  const depth = r.shader.uniforms.find((u) => u.name === 'u_depth');
  assert.equal(depth.value, 10);
  assert.equal(r.shader.render.transparent, true);
  assert.equal(png.readHeader(fs.readFileSync(r.path)).colorType, 6);
});

test('writes a looping GIF', { skip }, () => {
  const r = run('--id', 'aurora', '--out', dir, '--gif', '--duration', '0.5', '--fps', '8', '--width', '160', '--height', '90');
  const buf = fs.readFileSync(r.path);
  assert.equal(buf.toString('ascii', 0, 6), 'GIF89a');
  assert.ok(buf.includes(Buffer.from('NETSCAPE2.0')));
  assert.equal(r.shader.render.frames, 4);
});

test('rejects unknown uniforms and ids with exit code 2', { skip }, () => {
  const a = spawnSync(process.execPath, [CLI, '--id', 'aurora', '--out', dir, '--uniforms', '{"u_nope":1}', '--quiet'], { encoding: 'utf8' });
  assert.equal(a.status, 2);
  assert.match(a.stderr, /not a uniform/);
  const b = spawnSync(process.execPath, [CLI, '--id', 'no-such-shader', '--out', dir, '--quiet'], { encoding: 'utf8' });
  assert.equal(b.status, 2);
});

test('blocks and records every outbound request from the page', { skip }, async () => {
  const g = await openGallery({ gallery });
  try {
    const results = await g.page.evaluate(async () => {
      const out = [];
      for (const url of ['https://example.com/x.js', 'http://127.0.0.1:9/', 'file:///etc/hostname']) {
        try { await fetch(url); out.push('ok'); } catch { out.push('blocked'); }
      }
      for (const src of ['https://example.org/p.png', 'file:///etc/hostname']) {
        await new Promise((r) => { const i = new Image(); i.onload = i.onerror = r; i.src = src; });
      }
      return out;
    });
    assert.deepEqual(results, ['blocked', 'blocked', 'blocked']);
    const urls = g.blocked.map((b) => b.url);
    assert.ok(urls.some((u) => u.startsWith('https://example.com/')));
    assert.ok(urls.some((u) => u.startsWith('https://example.org/')));
    assert.ok(urls.includes('file:///etc/hostname'));
    assert.ok(!urls.includes(g.galleryUrl));
  } finally {
    await g.close();
  }
});
