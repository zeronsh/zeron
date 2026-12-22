'use strict';
// Command-line parsing and validation. Every value is checked here; nothing is evaluated as code.

const fs = require('fs');
const os = require('os');
const path = require('path');
const crypto = require('crypto');

const DEFAULT_GALLERY = path.join(os.homedir(), 'Documents', 'dev', 'design-assets', 'shader-gallery.html');

const FLAGS = {
  '--all': 'bool', '--id': 'str', '--out': 'str',
  '--width': 'int', '--height': 'int', '--time': 'num',
  '--uniforms': 'str', '--preset': 'str', '--text': 'str', '--shape': 'str', '--image': 'str',
  '--gif': 'bool', '--duration': 'num', '--fps': 'num',
  '--fit': 'str', '--supersample': 'num', '--max-bytes': 'int',
  '--gallery': 'str', '--gpu': 'str', '--chromium': 'str',
  '--no-presets': 'bool', '--quiet': 'bool', '--help': 'bool',
};

const SHAPES = { type: 'Type', circle: 'Circle', 'rounded-tile': 'Rounded tile' };
const IMAGE_MAGIC = [
  [0, [0x89, 0x50, 0x4e, 0x47]], // PNG
  [0, [0xff, 0xd8, 0xff]], // JPEG
  [0, [0x47, 0x49, 0x46, 0x38]], // GIF
  [0, [0x42, 0x4d]], // BMP
];

class UsageError extends Error {}

function fail(msg) { throw new UsageError(msg); }

function parseArgs(argv) {
  const raw = {};
  for (let i = 0; i < argv.length; i++) {
    let a = argv[i], val;
    const eq = a.indexOf('=');
    if (a.startsWith('--') && eq > 0) { val = a.slice(eq + 1); a = a.slice(0, eq); }
    const kind = FLAGS[a];
    if (!kind) fail('unknown argument: ' + a);
    if (kind === 'bool') {
      if (val !== undefined) fail(a + ' takes no value');
      raw[a.slice(2)] = true;
      continue;
    }
    if (val === undefined) {
      if (i + 1 >= argv.length) fail(a + ' needs a value');
      val = argv[++i];
    }
    if (kind === 'int') {
      if (!/^\d+$/.test(val)) fail(a + ' needs a whole number');
      raw[a.slice(2)] = Number(val);
    } else if (kind === 'num') {
      if (!/^\d+(\.\d+)?$/.test(val)) fail(a + ' needs a non-negative number');
      raw[a.slice(2)] = Number(val);
    } else raw[a.slice(2)] = val;
  }
  return raw;
}

function readImage(p) {
  const file = path.resolve(p);
  let st;
  try { st = fs.statSync(file); } catch { fail('--image not found: ' + p); }
  if (!st.isFile()) fail('--image is not a file: ' + p);
  if (st.size > 64 * 1024 * 1024) fail('--image larger than 64 MB');
  const buf = fs.readFileSync(file);
  const webp = buf.length > 12 && buf.toString('ascii', 0, 4) === 'RIFF' && buf.toString('ascii', 8, 12) === 'WEBP';
  const ok = webp || IMAGE_MAGIC.some(([off, sig]) => sig.every((b, i) => buf[off + i] === b));
  if (!ok) fail('--image must be PNG, JPEG, GIF, WebP or BMP');
  return { path: file, b64: buf.toString('base64'), hash: crypto.createHash('sha256').update(buf).digest('hex') };
}

function parseUniforms(json) {
  let v;
  try { v = JSON.parse(json); } catch (e) { fail('--uniforms is not valid JSON: ' + e.message); }
  if (!v || typeof v !== 'object' || Array.isArray(v)) fail('--uniforms must be a JSON object of name: value');
  const out = {};
  for (const [k, x] of Object.entries(v)) {
    if (!/^u_\w{1,64}$/.test(k)) fail('--uniforms: bad uniform name ' + JSON.stringify(k));
    const okNum = typeof x === 'number' && Number.isFinite(x);
    const okHex = typeof x === 'string' && /^#([0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/.test(x);
    const okVec = Array.isArray(x) && x.length >= 1 && x.length <= 4 && x.every((n) => typeof n === 'number' && Number.isFinite(n));
    if (!okNum && !okHex && !okVec) fail('--uniforms: ' + k + ' must be a number, "#rrggbb[aa]" or an array of up to 4 numbers');
    out[k] = x;
  }
  return out;
}

// Returns a normalized options object or throws UsageError.
function validate(raw) {
  if (raw.help) return { help: true };
  const o = { all: !!raw.all, id: raw.id || null, quiet: !!raw.quiet };
  if (o.all === !!o.id) fail('use exactly one of --all or --id ID');
  if (raw['no-presets'] && !o.all) fail('--no-presets applies to --all');
  o.presets = o.all && !raw['no-presets'];
  if (o.id && !/^[a-z0-9][a-z0-9-]{0,80}$/.test(o.id)) fail('--id must be a gallery shader id (lowercase letters, digits, dashes)');
  if (!raw.out) fail('--out DIR is required');
  o.out = path.resolve(raw.out);

  o.width = raw.width ?? 480;
  o.height = raw.height ?? 270;
  for (const k of ['width', 'height']) if (o[k] < 16 || o[k] > 4096) fail(`--${k} must be 16..4096`);
  o.time = raw.time ?? 0;
  if (o.time > 3600) fail('--time must be 0..3600 seconds');
  o.timeGiven = raw.time !== undefined;

  o.gif = !!raw.gif;
  o.duration = raw.duration ?? 2;
  o.fps = raw.fps ?? 15;
  if (o.duration <= 0 || o.duration > 20) fail('--duration must be >0 and <=20 seconds');
  if (o.fps < 1 || o.fps > 50) fail('--fps must be 1..50');
  if (o.gif && Math.ceil(o.duration * o.fps) > 400) fail('--gif: too many frames (duration x fps must be <= 400)');
  if (o.gif && (o.width > 1600 || o.height > 1600)) fail('--gif: width and height must be <= 1600');

  o.fit = raw.fit ?? 'cover';
  if (!['cover', 'contain'].includes(o.fit)) fail('--fit must be cover or contain');
  o.supersample = raw.supersample ?? 2;
  if (o.supersample < 1 || o.supersample > 4) fail('--supersample must be 1..4');
  o.maxBytes = raw['max-bytes'] ?? (o.all ? 350000 : null);

  o.uniforms = raw.uniforms !== undefined ? parseUniforms(raw.uniforms) : null;
  if (o.uniforms && o.all) fail('--uniforms applies to a single --id');
  o.preset = null;
  if (raw.preset !== undefined) {
    if (o.all) fail('--preset applies to a single --id');
    o.preset = /^\d+$/.test(raw.preset) ? Number(raw.preset) : raw.preset;
    if (typeof o.preset === 'string' && (o.preset.length > 120 || /[\u0000-\u001f]/.test(o.preset))) fail('--preset name is invalid');
  }
  o.text = raw.text ?? 'Aa';
  if (typeof o.text !== 'string' || o.text.length > 64 || /[\u0000-\u001f\u007f]/.test(o.text)) fail('--text must be up to 64 printable characters');
  if (!o.text.trim()) o.text = 'Aa';
  const shapeKey = (raw.shape ?? 'type').toLowerCase();
  if (!SHAPES[shapeKey]) fail('--shape must be type, circle or rounded-tile');
  o.shape = SHAPES[shapeKey];
  o.image = raw.image !== undefined ? readImage(raw.image) : null;

  o.gallery = path.resolve(raw.gallery ?? process.env.DESIGN_LAB_GALLERY ?? DEFAULT_GALLERY);
  if (!fs.existsSync(o.gallery) || !fs.statSync(o.gallery).isFile()) fail('gallery not found: ' + o.gallery + ' (use --gallery PATH)');
  if (!/\.html?$/i.test(o.gallery)) fail('--gallery must be an .html file');
  o.gpu = raw.gpu ?? 'auto';
  if (!['auto', 'gl', 'swiftshader'].includes(o.gpu)) fail('--gpu must be auto, gl or swiftshader');
  o.chromium = raw.chromium ?? null;
  return o;
}

const HELP = `Offline renderer for the local shader gallery (headless Chromium, no network).

  node render.cjs --all --out DIR [options]      every shader -> DIR/<id>.png + DIR/index.json,
                                                 every named preset -> DIR/presets/<id>-<n>.png (400x225)
  node render.cjs --id ID --out DIR [options]    one shader   -> DIR/<id>.png (or .gif)

Options
  --width W --height H   output size in pixels (default 480x270)
  --time N               shader time in seconds (default 0; --all retries later times if blank)
  --uniforms JSON        {"u_name": 1.5, "u_color": "#ff8800", "u_vec": [1, 2]}   (--id only)
  --preset NAME|INDEX    gallery preset; 0 = "Default settings"                    (--id only)
  --text TEXT            text for shape shaders (default "Aa")
  --shape KIND           type | circle | rounded-tile (default type)
  --image PATH           local PNG/JPEG/GIF/WebP/BMP used as the image input
  --gif                  write a looping GIF (1-bit transparency) instead of a PNG
  --duration S --fps N   GIF length and rate (default 2 s at 15 fps)
  --fit cover|contain    crop or letterbox the gallery's 16:9 frame (default cover)
  --supersample N        source pixels per output pixel, 1..4 (default 2)
  --max-bytes N          shrink PNGs above N bytes via a 256-color palette (default 350000 with --all)
  --gallery PATH         gallery HTML (default ~/Documents/dev/design-assets/shader-gallery.html or $DESIGN_LAB_GALLERY)
  --gpu auto|gl|swiftshader   WebGL backend (default auto: GPU, else SwiftShader)
  --chromium PATH        browser binary (default /usr/bin/chromium or $SHADER_CHROMIUM)
  --no-presets           with --all, skip the per-preset posters in DIR/presets/
  --quiet                no progress on stderr
`;

module.exports = { parseArgs, validate, UsageError, HELP, DEFAULT_GALLERY };
