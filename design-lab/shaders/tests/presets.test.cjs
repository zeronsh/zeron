'use strict';
// Per-preset posters: render.cjs helpers, the --no-presets flag, and design-lab/presets.py
// (driven through python3 on synthetic fixtures). The browser test needs the gallery and Chromium.
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const os = require('os');
const path = require('path');
const { spawnSync } = require('child_process');
const { parseArgs, validate, UsageError, DEFAULT_GALLERY } = require('../lib/args.cjs');
const { presetFile, presetSummary, renderPresets, supersampleRatio, PRESET_SIZE } = require('../render.cjs');
const png = require('../lib/png.cjs');

const gallery = process.env.PEN_SHADER_GALLERY || DEFAULT_GALLERY;
const haveGallery = fs.existsSync(gallery);
const browserSkip = !haveGallery ? 'gallery not found: ' + gallery : process.env.SHADER_SKIP_BROWSER ? 'SHADER_SKIP_BROWSER set' : false;
const pySkip = spawnSync('python3', ['-c', 'import PIL'], { encoding: 'utf8' }).status === 0 ? false : 'python3 with Pillow not found';
const dir = fs.mkdtempSync(path.join(process.env.SHADER_TEST_TMP || os.tmpdir(), 'shader-presets-'));
test.after(() => fs.rmSync(dir, { recursive: true, force: true }));
const PRESETS_PY = path.join(__dirname, '..', '..', 'presets.py');

test('--all renders presets unless --no-presets; --no-presets needs --all', { skip: haveGallery ? false : 'gallery not found' }, () => {
  assert.equal(validate(parseArgs(['--all', '--out', dir])).presets, true);
  assert.equal(validate(parseArgs(['--all', '--out', dir, '--no-presets'])).presets, false);
  assert.equal(validate(parseArgs(['--id', 'aurora', '--out', dir])).presets, false);
  assert.throws(() => validate(parseArgs(['--id', 'aurora', '--out', dir, '--no-presets'])), UsageError);
});

test('preset file names are <id>-<n>.png at 400x225', () => {
  assert.equal(presetFile('aurora', 1), 'aurora-1.png');
  assert.deepEqual(PRESET_SIZE, { width: 400, height: 225 });
});

test('preset summary counts rendered and skipped, and marks failed shaders skipped', () => {
  const meta = (id, n) => ({ id, kind: 'Procedural', paths: ['x/' + id + '.glsl'], presets: Array.from({ length: n }, (_, k) => ({ name: 'P' + (k + 1), values: { u_a: k } })) });
  const g = { info: { renderer: 'test', gpu: 'gl' } };
  const s = presetSummary({}, g, [1, 2, 3], [
    { meta: meta('a', 2), result: { rendered: [{ index: 1, name: 'P1', file: 'a-1.png' }], skipped: [{ index: 2, name: 'P2', reason: 'blank output' }] } },
    { meta: meta('b', 3), error: 'boom' },
  ]);
  assert.equal(s.presetCount, 5);
  assert.equal(s.rendered, 1);
  assert.equal(s.skipped, 4);
  assert.deepEqual(s.shaders.a.paths, ['x/a.glsl']);
  assert.equal(s.shaders.b.presets.length, 0);
  assert.deepEqual(s.shaders.b.skipped.map((x) => [x.index, x.reason]), [[1, 'boom'], [2, 'boom'], [3, 'boom']]);
});

// Python side: builds a fake renders dir, runs prepare(), prints JSON for the asserts below.
const PY = String.raw`
import json, sys, pathlib
from PIL import Image
sys.path.insert(0, sys.argv[1])
import presets
root = pathlib.Path(sys.argv[2])
(root / "presets").mkdir(parents=True)
def img(name, rgba):
    Image.new("RGBA", (400, 225), rgba).save(root / "presets" / name)
img("aurora-1.png", (10, 20, 30, 255))
img("aurora-2.png", (200, 20, 30, 255))
img("aurora-3.png", (10, 200, 30, 255))
img("glass-1.png", (255, 255, 255, 90))
(root / "presets" / "aurora-4.png").write_bytes(b"not a png")
U = lambda c, t: {"u_color1": c, "u_turbulence": t}
index = {"shaders": {
  "aurora": {"paths": ["out/editor/goodies/shader-library/assets/aurora.glsl"], "presets": [
    {"index": 1, "name": "Real usage scene", "values": U("#1C1C1A", 0.3), "file": "aurora-1.png"},
    {"index": 2, "name": "Shader only", "values": U("#1C1C1A", 0.3), "file": "aurora-2.png"},
    {"index": 3, "name": "Turbulent", "values": U("#ff6f91", 1.4), "file": "aurora-3.png"},
    {"index": 4, "name": "Broken", "values": U("#000000", 9), "file": "aurora-4.png"},
    {"index": 5, "name": "Escape", "values": U("#111111", 9), "file": "../index.json"}]},
  "glass": {"paths": ["out/editor/goodies/shader-library/assets/glass.glsl"], "presets": [
    {"index": 1, "name": "Clear", "values": {"u_a": 1}, "file": "glass-1.png"}]}}}
(root / "presets" / "index.json").write_text(json.dumps(index))
paint = lambda name, u: {"type": "shader", "url": "goodies/shader-library/assets/" + name + ".glsl", "uniforms": u}
doc = [
  {"type": "frame", "name": "Real usage scene", "fill": paint("aurora", U("#1c1c1aFF", 0.30000001))},
  {"type": "frame", "name": "Shader only", "children": [{"type": "rectangle", "fill": [paint("aurora", U("#1C1C1A", 0.3))]}]},
  {"type": "frame", "name": "Renamed", "fill": paint("aurora", U("#FF6F91", 1.4))},
  {"type": "frame", "name": "Edited", "fill": paint("aurora", U("#123456", 0.5))},
  {"type": "frame", "name": "Broken", "fill": paint("aurora", U("#000000", 9))},
  {"type": "frame", "name": "Escape", "fill": paint("aurora", U("#111111", 9))},
  {"type": "frame", "name": "Clear", "fill": paint("glass", {"u_a": 1})},
  {"type": "frame", "name": "Other", "fill": paint("unknown", {})},
]
before = json.dumps(doc)
calls = []
def blob(data):
    calls.append(len(data))
    return "b%d" % len(calls)
out, mapping = presets.prepare(doc, "aurora", root, blob)
again, mapping2 = presets.prepare(doc, "aurora", root, blob)
def labels(d):
    res = []
    for e in d:
        found = []
        presets._shader_paints(e, found)
        res.append([p.get("labPreview") for p in found])
    return res
missing, m3 = presets.prepare(doc, "aurora", root / "nowhere", blob)
presets.BUDGET = 0
calls2 = []
def blob2(data):
    calls2.append(1)
    return "c"
_, m4 = presets.prepare(doc, "aurora", root, blob2)
print(json.dumps({
  "labels": labels(out), "mapping": mapping, "mapping2": mapping2, "calls": len(calls),
  "unchanged": json.dumps(doc) == before, "missing": m3, "missingSame": missing is doc,
  "budgetMapping": m4, "budgetCalls": len(calls2), "spent": presets.spent(blob),
}))
`;

test('presets.prepare tags preset-made paints and returns poster modules', { skip: pySkip }, () => {
  const root = path.join(dir, 'py-renders');
  const r = spawnSync('python3', ['-I', '-c', PY, path.dirname(PRESETS_PY), root], { encoding: 'utf8', timeout: 60000 });
  assert.equal(r.status, 0, r.stderr);
  const o = JSON.parse(r.stdout);
  assert.deepEqual(o.labels, [
    ['preset/aurora-1'], // uniforms tie between 1 and 2; scene name decides
    ['preset/aurora-2'], // nested paint inside a fill list
    ['preset/aurora-3'], // uniforms alone (case-insensitive colors)
    [null], // edited uniforms and unknown name
    [null], // poster file is not a PNG
    [null], // poster path escapes presets/
    ['preset/glass-1'], // another shader's url resolves through gallery paths
    [null],
  ]);
  assert.deepEqual(Object.keys(o.mapping).sort(), ['preset/aurora-1', 'preset/aurora-2', 'preset/aurora-3', 'preset/glass-1']);
  assert.equal(o.calls, 4, 'the second prepare() reuses modules from the first');
  assert.deepEqual(o.mapping2, o.mapping);
  assert.ok(o.unchanged, 'input document is not mutated');
  assert.deepEqual(o.missing, {});
  assert.ok(o.missingSame);
  assert.deepEqual(o.budgetMapping, {});
  assert.equal(o.budgetCalls, 0);
  assert.ok(o.spent > 0);
});

test('presets.py encodes opaque posters as JPEG and transparent ones as PNG', { skip: pySkip }, () => {
  const root = path.join(dir, 'py-enc');
  fs.mkdirSync(root);
  const code = String.raw`
import sys, base64, pathlib
from PIL import Image
sys.path.insert(0, sys.argv[1])
import presets
root = pathlib.Path(sys.argv[2])
Image.new("RGB", (400, 225), (9, 99, 199)).save(root / "a.png")
Image.effect_noise((400, 225), 80).convert("RGBA").save(root / "b.png")
im = Image.open(root / "b.png"); im.putalpha(128); im.save(root / "b.png")
for n in ("a.png", "b.png"):
    print(base64.b64decode(presets._encode(root / n))[:4].hex())
print(presets._encode(root / "nope.png"))
`;
  const r = spawnSync('python3', ['-I', '-c', code, path.dirname(PRESETS_PY), root], { encoding: 'utf8', timeout: 60000 });
  assert.equal(r.status, 0, r.stderr);
  const [a, b, none] = r.stdout.trim().split('\n');
  assert.equal(a.slice(0, 6), 'ffd8ff');
  assert.equal(b, '89504e47');
  assert.equal(none, 'None');
});

test('renders a distinct 400x225 poster for every named aurora preset', { skip: browserSkip, timeout: 300000 }, async () => {
  const { openGallery } = require('../lib/browser.cjs');
  const driver = require('../lib/page-driver.cjs');
  const out = path.join(dir, 'browser');
  const g = await openGallery({ gallery });
  try {
    const meta = (await g.page.evaluate(driver.listShaders)).find((m) => m.id === 'aurora');
    const o = { out, time: 0, text: 'Aa', shape: 'Type', image: null, width: 480, height: 270, fit: 'cover', supersample: 2 };
    const r = await renderPresets(g.page, o, meta, supersampleRatio({ ...o, ...PRESET_SIZE }, g.info));
    assert.equal(r.rendered.length, meta.presets.length);
    assert.deepEqual(r.skipped, []);
    const hashes = new Set();
    for (const p of r.rendered) {
      const buf = fs.readFileSync(path.join(out, 'presets', p.file));
      const h = png.readHeader(buf);
      assert.deepEqual([h.width, h.height], [400, 225]);
      hashes.add(require('crypto').createHash('sha256').update(buf).digest('hex'));
    }
    assert.equal(hashes.size, r.rendered.length, 'each preset poster differs');
    assert.deepEqual(g.blocked, []);
  } finally {
    await g.close();
  }
});
