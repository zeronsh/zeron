'use strict';
// Project GLSL (the file format shader fills and effects) compiled and drawn in isolation.
//
// The plugin never compiles untrusted GLSL. This module runs it in its own
// headless Chromium page: offline, every request refused, no file access,
// software rendered (SwiftShader) unless DESIGN_LAB_CUSTOM_GPU=gl, so a runaway
// loop costs one CPU thread, never the compositor's GPU. Each frame has a time
// limit; a page that misses it is closed and the shader is held back for a
// while. Sources, programs and textures are bounded LRU caches.
//
//   const custom = createCustom();
//   await custom.frame({ ticket, key, source, time, uniforms, width, height, inputs, images, auto });
//
// job (from engine/lab_shader.luau M.request):
//   key       content hash of the source (hex)
//   source    GLSL text, sent once per worker session (else reused by key)
//   uniforms  JSON object: values, "@object"/"@background"/"@content"/"@sdf"/"@img:<key>"
//             bindings, "@w"/"@h" = the layer's size in document points
//   inputs    {object, background, content, mask}: canvas PNG base64 (cached by inputId)
//   images    {key: base64}: stored pictures for explicit textures (cached by key)
//   auto      {resolution:[names], time:[names], mouse:[names], mipmap:[names]}
//   compile   check only and return diagnostics (with one frame on success)
//   text      multiply the result by the mask's coverage (live text)
// reply: {ticket, base64} or {ticket, error, diagnostics:[{line, message}]}.

const fs = require('fs');
const path = require('path');
const os = require('os');
const crypto = require('crypto');

const LIMITS = {
  source: 65536, uniformsJson: 6200, chain: 4, width: [16, 1024], height: [16, 1024], bw: [16, 1536], bh: [16, 1536], time: 86400,
  input: 3500000, inputSide: 1024, imageSide: 2048, inputDecode: 2048, imageDecode: 8192, pixels: 16777216, gifFrames: 256, ticket: 128, queue: 16,
  sources: 32, programs: 8, inputs: 12, images: 8, sdfSide: 256,
};
const JPEG_QUALITY = 0.92;

class CustomError extends Error {
  constructor(message, diagnostics) {
    super(message);
    this.name = 'CustomError';
    this.stderr = message;
    this.diagnostics = diagnostics;
  }
}
const bad = (m, d) => { throw new CustomError(m, d); };

// ── source preparation (pure, tested without a browser) ─────────────────

// the format's dialect: WebGL 1.0 fragment shaders (#version 100) plus
// textureSize(sampler, lod), and gl_FragCoord in the layer's own points.
// Returns {code, offset, sizes}; `offset` lines precede the person's line 1.
function prepare(src) {
  if (typeof src !== 'string' || !src) bad('The shader is empty');
  if (src.length > LIMITS.source) bad('Keep shader source under 64 KiB');
  const lines = src.split('\n');
  const head = [];
  for (let i = 0; i < lines.length; i++) {
    const t = lines[i].trim();
    if (/^#\s*version\b/.test(t)) lines[i] = '';
    else if (/^#\s*extension\b/.test(t)) { head.push(t); lines[i] = ''; }
  }
  let body = lines.join('\n');
  const sizes = new Set();
  body = body.replace(/\btextureSize\s*\(\s*([A-Za-z_]\w*)\s*,[^()]*\)/g, (_, name) => { sizes.add(name); return '_lab_ts_' + name; });
  body = body.replace(/\bgl_FragCoord\b/g, '_lab_FragCoord');
  let mains = 0;
  body = body.replace(/\bvoid\s+main\s*\(\s*(?:void\s*)?\)/g, () => { mains++; return 'void _lab_main()'; });
  if (mains !== 1) bad(mains ? 'Declare main() once' : 'Add a void main() entry point', [{ line: 1, message: 'void main() not found' }]);
  head.push('precision highp float;', 'uniform vec2 _lab_scale;', 'vec4 _lab_FragCoord;');
  for (const name of sizes) head.push('uniform ivec2 _lab_ts_' + name + ';');
  const code = head.join('\n') + '\n' + body +
    '\nvoid main(){_lab_FragCoord=vec4(gl_FragCoord.xy*_lab_scale,gl_FragCoord.zw);_lab_main();}\n';
  return { code, offset: head.length, sizes: [...sizes] };
}

// ANGLE's log lines ("ERROR: 0:12: 'x' : undeclared identifier") on the
// person's own line numbers.
function parseLog(log, offset, count) {
  const out = [];
  for (const raw of String(log || '').split('\n')) {
    const m = raw.match(/^\s*(ERROR|WARNING):\s*\d+:(\d+):\s*(.*)$/);
    if (!m) continue;
    let line = Number(m[2]) - offset;
    if (line < 1 || line > count) line = 0;
    out.push({ line, message: (m[1] === 'WARNING' ? 'Warning: ' : '') + m[3].trim().slice(0, 300) });
    if (out.length >= 32) break;
  }
  if (!out.length && log && String(log).trim()) out.push({ line: 0, message: String(log).trim().slice(0, 300) });
  return out;
}

function parseValues(json) {
  if (json == null || json === '') return {};
  if (typeof json !== 'string' || json.length > LIMITS.uniformsJson) bad('Shader values are too large');
  let v;
  try { v = JSON.parse(json); } catch { bad('Shader values are not valid JSON'); }
  if (!v || typeof v !== 'object' || Array.isArray(v)) bad('Shader values must be an object');
  const out = {};
  for (const [k, x] of Object.entries(v)) {
    if (!/^(@(w|h|bw|bh|xf)|[A-Za-z_]\w{0,63})$/.test(k)) bad('Bad uniform name ' + k.slice(0, 40));
    const num = (n) => typeof n === 'number' && Number.isFinite(n) && Math.abs(n) <= 1e9;
    const ok = num(x) || (typeof x === 'string' && (/^#([0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/.test(x) || /^@(object|background|content|sdf|img:[\w-]{1,80})$/.test(x)))
      || (Array.isArray(x) && x.length >= 1 && x.length <= 4 && x.every(num));
    if (!ok) bad('Bad value for ' + k.slice(0, 40));
    out[k] = x;
  }
  return out;
}

// A picture's pixel size from its header, before anything decodes it: a
// small file can declare a huge image (a decompression bomb).
// A GIF's frames may claim more than its logical screen; a decoder sizing
// to a frame would then decode past what the header says. Every block is
// walked: each image descriptor must lie within the screen, the stream must
// be well formed and end, and at most LIMITS.gifFrames frames.
function gifFramesFit(b, w, h) {
  const u16 = (o) => b[o] | (b[o + 1] << 8);
  if (b.length < 13) return false;
  let o = 13;
  if (b[10] & 0x80) o += 3 << ((b[10] & 7) + 1);
  const skipBlocks = () => {
    while (o < b.length) {
      const n = b[o];
      o += 1 + n;
      if (n === 0) return true;
    }
    return false;
  };
  let frames = 0;
  while (o < b.length) {
    const tag = b[o];
    if (tag === 0x3b) return frames > 0;
    if (tag === 0x21) {
      if (o + 2 > b.length) return false;
      o += 2;
      if (!skipBlocks()) return false;
    } else if (tag === 0x2c) {
      if (o + 10 > b.length) return false;
      const left = u16(o + 1), top = u16(o + 3), fw = u16(o + 5), fh = u16(o + 7), flags = b[o + 9];
      if (fw < 1 || fh < 1 || left + fw > w || top + fh > h) return false;
      if (++frames > LIMITS.gifFrames) return false;
      o += 10;
      if (flags & 0x80) o += 3 << ((flags & 7) + 1);
      o += 1; // (LZW minimum code size)
      if (!skipBlocks()) return false;
    } else {
      return false;
    }
  }
  return false;
}

function imageSize(b64) {
  const head = Buffer.from(b64.slice(0, 64), 'base64');
  const u16be = (b, o) => (b[o] << 8) | b[o + 1];
  const u16le = (b, o) => b[o] | (b[o + 1] << 8);
  const u24le = (b, o) => b[o] | (b[o + 1] << 8) | (b[o + 2] << 16);
  if (head.length >= 24 && head.readUInt32BE(0) === 0x89504e47 && head.toString('latin1', 12, 16) === 'IHDR') {
    return { type: 'png', w: head.readUInt32BE(16), h: head.readUInt32BE(20) };
  }
  if (head.length >= 10 && head.toString('latin1', 0, 4) === 'GIF8') {
    const w = u16le(head, 6), h = u16le(head, 8);
    return gifFramesFit(Buffer.from(b64, 'base64'), w, h) ? { type: 'gif', w, h } : null;
  }
  if (head.length >= 30 && head.toString('latin1', 0, 4) === 'RIFF' && head.toString('latin1', 8, 12) === 'WEBP') {
    const chunk = head.toString('latin1', 12, 16);
    if (chunk === 'VP8 ') return { type: 'webp', w: u16le(head, 26) & 0x3fff, h: u16le(head, 28) & 0x3fff };
    if (chunk === 'VP8L') return { type: 'webp', w: 1 + (head[21] | ((head[22] & 0x3f) << 8)), h: 1 + ((head[22] >> 6) | (head[23] << 2) | ((head[24] & 0x0f) << 10)) };
    if (chunk === 'VP8X') return { type: 'webp', w: 1 + u24le(head, 24), h: 1 + u24le(head, 27) };
    return null;
  }
  if (head.length >= 4 && head[0] === 0xff && head[1] === 0xd8) {
    const b = Buffer.from(b64, 'base64');
    let o = 2;
    while (o + 9 < b.length) {
      if (b[o] !== 0xff) return null;
      const m = b[o + 1];
      if (m === 0xff) { o++; continue; }
      if (m === 0xd8 || m === 0x01 || (m >= 0xd0 && m <= 0xd7)) { o += 2; continue; }
      if ((m >= 0xc0 && m <= 0xcf) && m !== 0xc4 && m !== 0xc8 && m !== 0xcc) return { type: 'jpeg', w: u16be(b, o + 7), h: u16be(b, o + 5) };
      if (m === 0xda || m === 0xd9) return null;
      o += 2 + u16be(b, o + 2);
    }
  }
  return null;
}

function checkedSize(b64, side, what) {
  const size = imageSize(b64);
  if (!size) bad(what + ' must be a PNG, JPEG, GIF or WebP picture');
  if (!(size.w >= 1 && size.h >= 1) || size.w > side || size.h > side || size.w * size.h > LIMITS.pixels) {
    bad(what + ' is too large (' + size.w + 'x' + size.h + '; at most ' + side + ' a side)');
  }
  return [size.w, size.h];
}

function validateJob(job) {
  if (!job || typeof job !== 'object') bad('job must be an object');
  const { ticket, key } = job;
  if (typeof ticket !== 'string' || !ticket || ticket.length > LIMITS.ticket) bad('invalid ticket');
  if (typeof key !== 'string' || !/^[0-9a-f]{8,32}$/.test(key)) bad('invalid shader key');
  if (job.source != null && (typeof job.source !== 'string' || job.source.length > LIMITS.source)) bad('Keep shader source under 64 KiB');
  const time = job.time == null ? 0 : job.time;
  if (typeof time !== 'number' || !Number.isFinite(time) || time < 0 || time > LIMITS.time) bad('time must be 0..86400 seconds');
  const size = (k) => {
    const v = job[k];
    const [lo, hi] = LIMITS[k];
    if (!Number.isInteger(v) || v < lo || v > hi) bad(k + ' must be ' + lo + '..' + hi);
    return v;
  };
  const width = size('width'), height = size('height');
  const values = parseValues(job.uniforms);
  const inputs = {}, sizes = {};
  if (job.inputs != null) {
    if (typeof job.inputs !== 'object') bad('invalid inputs');
    for (const role of ['object', 'background', 'content', 'mask']) {
      const v = job.inputs[role];
      if (v == null) continue;
      if (typeof v !== 'string' || v.length > LIMITS.input || !v.startsWith('iVBORw0K')) bad('invalid ' + role + ' input');
      sizes[role] = checkedSize(v, LIMITS.inputDecode, 'The ' + role + ' input');
      inputs[role] = v;
    }
  }
  if (job.inputId != null && (typeof job.inputId !== 'string' || !/^[0-9-]{1,80}$/.test(job.inputId))) bad('invalid input id');
  const images = {};
  if (job.images != null) {
    for (const [k, v] of Object.entries(job.images)) {
      if (!/^[\w-]{1,80}$/.test(k) || typeof v !== 'string' || v.length > LIMITS.input) bad('invalid image');
      sizes['img:' + k] = checkedSize(v, LIMITS.imageDecode, 'A picture');
      images[k] = v;
    }
  }
  const autoOf = (a) => {
    const auto = { resolution: [], time: [], mouse: [], mipmap: [] };
    if (a && typeof a === 'object') {
      for (const k of Object.keys(auto)) {
        const list = a[k];
        if (Array.isArray(list)) auto[k] = list.filter((n) => typeof n === 'string' && /^[A-Za-z_]\w{0,63}$/.test(n)).slice(0, 32);
      }
    }
    return auto;
  };
  const auto = autoOf(job.auto);
  // Stacked effects: each later step samples the previous one's output.
  const then = [];
  if (job.then != null) {
    if (!Array.isArray(job.then) || job.then.length > LIMITS.chain - 1) bad('At most ' + LIMITS.chain + ' shader effects run on one layer');
    for (const st of job.then) {
      if (!st || typeof st.key !== 'string' || !/^[0-9a-f]{8,32}$/.test(st.key)) bad('invalid shader key');
      if (st.source != null && (typeof st.source !== 'string' || st.source.length > LIMITS.source)) bad('Keep shader source under 64 KiB');
      then.push({ key: st.key, source: st.source, values: parseValues(st.uniforms), auto: autoOf(st.auto) });
    }
  }
  // A turned layer: drawn in its own space, then turned into its upright box.
  let xf = null, bw = null, bh = null;
  if (values['@xf'] != null) {
    const m = values['@xf'];
    if (!Array.isArray(m) || m.length !== 4 || Math.abs(m[0] * m[3] - m[1] * m[2]) < 1e-6) bad('invalid layer transform');
    xf = m;
    bw = size('bw'); bh = size('bh');
  }
  return { ticket, key, source: job.source, time, width, height, values, inputs, inputId: job.inputId || null,
    images, sizes, auto, then, xf, bw, bh, compile: job.compile === true, still: job.still === true, text: job.text === true };
}

// ── page side (serialized by Playwright: self-contained) ────────────────

function pageInit() {
  const cv = document.createElement('canvas');
  cv.width = 16; cv.height = 16;
  document.body.appendChild(cv);
  const gl = cv.getContext('webgl2', { premultipliedAlpha: true, preserveDrawingBuffer: true, antialias: false, alpha: true });
  if (!gl) return { error: 'WebGL 2 unavailable' };
  const vs = gl.createShader(gl.VERTEX_SHADER);
  gl.shaderSource(vs, 'attribute vec2 p;void main(){gl_Position=vec4(p,0.,1.);}');
  gl.compileShader(vs);
  const buf = gl.createBuffer();
  gl.bindBuffer(gl.ARRAY_BUFFER, buf);
  gl.bufferData(gl.ARRAY_BUFFER, new Float32Array([-1, -1, 3, -1, -1, 3]), gl.STATIC_DRAW);
  const out = document.createElement('canvas');
  window.__lab = { cv, gl, vs, programs: new Map(), textures: new Map(), out, x: out.getContext('2d', { willReadFrequently: true }) };
  const ext = gl.getExtension('WEBGL_debug_renderer_info');
  return { renderer: ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : gl.getParameter(gl.RENDERER) };
}

// Compiles and links once per prepared source (its own time limit: drawing
// a frame is measured separately, so a runaway loop is caught quickly).
function pageCompile(job) {
  const S = window.__lab;
  const { gl } = S;
  if (gl.isContextLost()) return { lost: true };
  const touch = (map, key, value) => { map.delete(key); map.set(key, value); return value; };
  const evict = (map, limit, free) => { while (map.size > limit) { const k = map.keys().next().value; free(map.get(k)); map.delete(k); } };
  let prog = S.programs.get(job.key);
  if (!prog) {
    const fs = gl.createShader(gl.FRAGMENT_SHADER);
    gl.shaderSource(fs, job.code);
    gl.compileShader(fs);
    if (!gl.getShaderParameter(fs, gl.COMPILE_STATUS)) {
      const log = gl.getShaderInfoLog(fs) || 'compile failed';
      gl.deleteShader(fs);
      return { compileLog: log };
    }
    const p = gl.createProgram();
    gl.attachShader(p, S.vs); gl.attachShader(p, fs);
    gl.bindAttribLocation(p, 0, 'p');
    gl.linkProgram(p);
    gl.deleteShader(fs);
    if (!gl.getProgramParameter(p, gl.LINK_STATUS)) {
      const log = gl.getProgramInfoLog(p) || 'link failed';
      gl.deleteProgram(p);
      return { compileLog: log };
    }
    const uniforms = [];
    const n = gl.getProgramParameter(p, gl.ACTIVE_UNIFORMS);
    for (let i = 0; i < n; i++) {
      const u = gl.getActiveUniform(p, i);
      uniforms.push({ name: u.name, type: u.type, loc: gl.getUniformLocation(p, u.name) });
    }
    prog = { p, uniforms };
    S.programs.set(job.key, prog);
    evict(S.programs, job.limits.programs, (x) => gl.deleteProgram(x.p));
  } else touch(S.programs, job.key, prog);

  return { ok: true };
}

async function pageFrame(job) {
  const S = window.__lab;
  const { gl } = S;
  if (gl.isContextLost()) return { lost: true };
  const touch = (map, key, value) => { map.delete(key); map.set(key, value); return value; };
  const evict = (map, limit, free) => { while (map.size > limit) { const k = map.keys().next().value; free(map.get(k)); map.delete(k); } };
  const prog = S.programs.get(job.key);
  if (!prog) return { recompile: true };
  touch(S.programs, job.key, prog);
  // (a stacked effect: the previous step's output is this step's content)
  let prevTex = null;
  if (job.prev) {
    const snap = await createImageBitmap(S.out);
    prevTex = await uploadOnce(snap);
    prevTex.img = snap;
  }
  async function uploadOnce(src) {
    const flipped = await createImageBitmap(src, { imageOrientation: 'flipY', premultiplyAlpha: 'premultiply' });
    const t = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, t);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, flipped);
    const tex = { t, w: flipped.width, h: flipped.height };
    flipped.close();
    return tex;
  }
  // (decoded once, straight to the texture size; the header's size was
  // checked against the pixel budget before the job reached the page)
  async function bitmap(b64, side, size) {
    if (!size) throw new Error('picture size unknown');
    const bin = atob(b64);
    const bytes = new Uint8Array(bin.length);
    for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
    const s = Math.min(1, side / Math.max(size[0], size[1]));
    const w = Math.max(1, Math.round(size[0] * s)), h = Math.max(1, Math.round(size[1] * s));
    return createImageBitmap(new Blob([bytes]), { resizeWidth: w, resizeHeight: h, resizeQuality: s < 1 ? 'high' : 'pixelated' });
  }
  // ImageBitmap uploads ignore UNPACK_FLIP_Y: flip (and premultiply) at
  // decode instead, so texture2D(t, gl_FragCoord.xy / res) is upright, as in the file format.
  async function upload(src, wrap, mip) {
    const flipped = await createImageBitmap(src, { imageOrientation: 'flipY', premultiplyAlpha: 'premultiply' });
    const t = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, t);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, gl.RGBA, gl.UNSIGNED_BYTE, flipped);
    const tex = { t, w: flipped.width, h: flipped.height, wrap, mip };
    flipped.close();
    return tex;
  }
  function params(tex, wrap, mip) {
    gl.bindTexture(gl.TEXTURE_2D, tex.t);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_S, wrap);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_WRAP_T, wrap);
    if (mip && !tex.mipped && !tex.float) { gl.generateMipmap(gl.TEXTURE_2D); tex.mipped = true; }
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MIN_FILTER, mip && tex.mipped ? gl.LINEAR_MIPMAP_LINEAR : gl.LINEAR);
    gl.texParameteri(gl.TEXTURE_2D, gl.TEXTURE_MAG_FILTER, gl.LINEAR);
  }
  // A signed distance field of a mask's coverage (positive inside), in the
  // layer's points, with its normalized gradient in g and b (texel space).
  function sdf(img, resolution, side) {
    const s = Math.min(1, side / Math.max(img.width, img.height));
    const w = Math.max(2, Math.round(img.width * s)), h = Math.max(2, Math.round(img.height * s));
    const c = document.createElement('canvas'); c.width = w; c.height = h;
    const g = c.getContext('2d', { willReadFrequently: true });
    g.drawImage(img, 0, 0, w, h);
    const a = g.getImageData(0, 0, w, h).data;
    const INF = 1e20;
    function edt(inside) {
      const f = new Float64Array(w * h);
      for (let i = 0; i < w * h; i++) f[i] = ((a[i * 4 + 3] >= 128) === inside) ? 0 : INF;
      const n = Math.max(w, h), d = new Float64Array(n), v = new Int32Array(n), z = new Float64Array(n + 1), q = new Float64Array(n);
      function pass(get, set, len) {
        for (let i = 0; i < len; i++) q[i] = get(i);
        let k = 0; v[0] = 0; z[0] = -INF; z[1] = INF;
        for (let i = 1; i < len; i++) {
          let s2;
          do { const r = v[k]; s2 = ((q[i] + i * i) - (q[r] + r * r)) / (2 * i - 2 * r); } while (s2 <= z[k] && --k >= 0);
          k++; v[k] = i; z[k] = s2; z[k + 1] = INF;
        }
        k = 0;
        for (let i = 0; i < len; i++) { while (z[k + 1] < i) k++; const r = v[k]; d[i] = (i - r) * (i - r) + q[r]; }
        for (let i = 0; i < len; i++) set(i, d[i]);
      }
      for (let x = 0; x < w; x++) pass((y) => f[y * w + x], (y, val) => { f[y * w + x] = val; }, h);
      for (let y = 0; y < h; y++) pass((x) => f[y * w + x], (x, val) => { f[y * w + x] = val; }, w);
      return f;
    }
    const out = edt(false), inn = edt(true);
    const unit = resolution[0] / w;
    const dist = new Float32Array(w * h);
    for (let i = 0; i < w * h; i++) dist[i] = (Math.sqrt(out[i]) - Math.sqrt(inn[i])) * unit;
    // Bottom-up rows to match the flipped picture textures.
    const data = new Float32Array(w * h * 4);
    for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) {
      const i = y * w + x, o = ((h - 1 - y) * w + x) * 4;
      const l = dist[y * w + Math.max(0, x - 1)], r = dist[y * w + Math.min(w - 1, x + 1)];
      const up = dist[Math.max(0, y - 1) * w + x], dn = dist[Math.min(h - 1, y + 1) * w + x];
      let gx = (r - l) / 2, gy = (up - dn) / 2; // y grows upward in texel space
      const len = Math.hypot(gx, gy);
      if (len > 1e-6) { gx /= len; gy /= len; } else { gx = 0; gy = 0; }
      data[o] = dist[i]; data[o + 1] = gx; data[o + 2] = gy; data[o + 3] = 1;
    }
    const t = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, t);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA16F, w, h, 0, gl.RGBA, gl.FLOAT, data);
    return { t, w, h, float: true };
  }
  const empty = S.empty || (S.empty = (() => {
    const t = gl.createTexture();
    gl.bindTexture(gl.TEXTURE_2D, t);
    gl.texImage2D(gl.TEXTURE_2D, 0, gl.RGBA, 1, 1, 0, gl.RGBA, gl.UNSIGNED_BYTE, new Uint8Array(4));
    return { t, w: 1, h: 1 };
  })());
  const free = (x) => x && x.t && gl.deleteTexture(x.t);
  async function input(role) {
    if (!job.inputId) return null;
    const id = job.inputId + '/' + role;
    let tex = S.textures.get(id);
    if (!tex) {
      const b64 = job.inputs[role];
      if (!b64) return 'missing';
      const img = await bitmap(b64, job.limits.inputSide, job.sizes[role]);
      tex = await upload(img, null, false);
      if (role === 'mask' || role === 'content') tex.img = img; else img.close();
      S.textures.set(id, tex);
      evict(S.textures, job.limits.inputs * 2, (x) => { free(x); if (x.img) x.img.close(); if (x.sdf) free(x.sdf); });
    } else touch(S.textures, id, tex);
    return tex;
  }
  const W = job.width, H = job.height;
  const res = [job.values['@w'] || W, job.values['@h'] || H];
  S.cv.width = W; S.cv.height = H;
  gl.viewport(0, 0, W, H);
  gl.useProgram(prog.p);
  gl.enableVertexAttribArray(0);
  gl.vertexAttribPointer(0, 2, gl.FLOAT, false, 0, 0);
  const roles = new Set();
  for (const k of Object.keys(job.auto)) for (const n of job.auto[k]) roles.add(k + ':' + n);
  let unit = 0;
  const sizes = {};
  for (const u of prog.uniforms) {
    const v = job.values[u.name];
    const loc = u.loc;
    if (u.name === '_lab_scale') { gl.uniform2f(loc, res[0] / W, res[1] / H); continue; }
    if (u.name.startsWith('_lab_ts_')) { sizes[u.name.slice(8)] = loc; continue; }
    if (roles.has('resolution:' + u.name)) {
      if (u.type === gl.INT_VEC2) gl.uniform2i(loc, Math.round(res[0]), Math.round(res[1])); else gl.uniform2f(loc, res[0], res[1]);
      continue;
    }
    if (roles.has('time:' + u.name)) { gl.uniform1f(loc, job.time); continue; }
    if (roles.has('mouse:' + u.name)) {
      if (u.type === gl.INT_VEC2) gl.uniform2i(loc, Math.round(res[0] / 2), Math.round(res[1] / 2)); else gl.uniform2f(loc, res[0] / 2, res[1] / 2);
      continue;
    }
    if (u.type === gl.SAMPLER_2D) {
      let tex = empty, wrap = gl.CLAMP_TO_EDGE;
      const mip = roles.has('mipmap:' + u.name);
      if (prevTex && (v === '@object' || v === '@content')) {
        tex = prevTex;
      } else if (v === '@object' || v === '@content') {
        const t = await input(v.slice(1));
        if (t === 'missing') return { refresh: true };
        if (t) tex = t;
      } else if (v === '@background') {
        const t = await input('background');
        if (t === 'missing') return { refresh: true };
        if (t) { tex = t; wrap = gl.MIRRORED_REPEAT; }
      } else if (v === '@sdf') {
        let base = await input('mask');
        if (base === 'missing' || base === null) base = await input('content');
        if (base === 'missing') return { refresh: true };
        if (base && base.img) {
          if (!base.sdf) base.sdf = sdf(base.img, res, job.limits.sdfSide);
          tex = base.sdf;
        }
      } else if (typeof v === 'string' && v.startsWith('@img:')) {
        const k = v.slice(5);
        const id = 'img:' + k;
        let t = S.textures.get(id);
        if (!t) {
          const b64 = job.images[k];
          if (!b64) return { refresh: true };
          const img = await bitmap(b64, job.limits.imageSide, job.sizes['img:' + k]);
          t = await upload(img, null, false);
          img.close();
          S.textures.set(id, t);
          evict(S.textures, job.limits.inputs * 2, (x) => { free(x); if (x.img) x.img.close(); if (x.sdf) free(x.sdf); });
        } else touch(S.textures, id, t);
        tex = t; wrap = gl.REPEAT;
      }
      gl.activeTexture(gl.TEXTURE0 + unit);
      params(tex, wrap, mip);
      gl.uniform1i(loc, unit);
      if (sizes[u.name] !== undefined || prog.uniforms.some((x) => x.name === '_lab_ts_' + u.name)) {
        const sl = gl.getUniformLocation(prog.p, '_lab_ts_' + u.name);
        if (sl) gl.uniform2i(sl, tex.w, tex.h);
      }
      unit++;
      continue;
    }
    // Numbers, vectors and colours.
    let arr;
    if (typeof v === 'number') arr = [v];
    else if (Array.isArray(v)) arr = v.slice();
    else if (typeof v === 'string' && v[0] === '#') arr = v.slice(1).match(/../g).map((b) => parseInt(b, 16) / 255);
    else arr = [0];
    const want = { [gl.FLOAT]: 1, [gl.FLOAT_VEC2]: 2, [gl.FLOAT_VEC3]: 3, [gl.FLOAT_VEC4]: 4, [gl.INT]: 1, [gl.INT_VEC2]: 2,
      [gl.INT_VEC3]: 3, [gl.INT_VEC4]: 4, [gl.BOOL]: 1, [gl.BOOL_VEC2]: 2, [gl.BOOL_VEC3]: 3, [gl.BOOL_VEC4]: 4 }[u.type];
    if (!want) continue;
    while (arr.length < want) arr.push(want === 4 && arr.length === 3 ? 1 : 0);
    arr = arr.slice(0, want);
    const ints = u.type === gl.INT || u.type === gl.INT_VEC2 || u.type === gl.INT_VEC3 || u.type === gl.INT_VEC4 ||
      u.type === gl.BOOL || u.type === gl.BOOL_VEC2 || u.type === gl.BOOL_VEC3 || u.type === gl.BOOL_VEC4;
    if (ints) gl['uniform' + want + 'iv'](loc, arr.map((x) => Math.trunc(x)));
    else gl['uniform' + want + 'fv'](loc, arr);
  }
  gl.disable(gl.BLEND);
  gl.clearColor(0, 0, 0, 0);
  gl.clear(gl.COLOR_BUFFER_BIT);
  gl.drawArrays(gl.TRIANGLES, 0, 3);
  const glError = gl.getError();
  if (gl.isContextLost()) return { lost: true };
  S.out.width = W; S.out.height = H;
  const x = S.x;
  x.globalCompositeOperation = 'source-over';
  x.clearRect(0, 0, W, H);
  x.drawImage(S.cv, 0, 0);
  if (job.keep) {
    if (prevTex) { gl.deleteTexture(prevTex.t); prevTex.img.close(); }
    return { kept: true, glError };
  }
  if (job.text) {
    const m = await input('mask');
    if (m === 'missing') return { refresh: true };
    if (m && m.img) {
      x.globalCompositeOperation = 'destination-in';
      x.drawImage(m.img, 0, 0, W, H);
      x.globalCompositeOperation = 'source-over';
    }
  }
  if (prevTex) { gl.deleteTexture(prevTex.t); prevTex.img.close(); }
  let out = S.out, alpha = job.still || job.text;
  if (job.xf) {
    // local pixel (u, v) -> layer point (u*lw/W, v*lh/H) -> upright box pixel
    const [a, b, c, d] = job.xf, lw = res[0], lh = res[1];
    const xs = [0, a * lw, c * lh, a * lw + c * lh], ys = [0, b * lw, d * lh, b * lw + d * lh];
    const minx = Math.min(...xs), miny = Math.min(...ys);
    const sx = job.bw / (Math.max(...xs) - minx), sy = job.bh / (Math.max(...ys) - miny);
    const R = S.turned || (S.turned = document.createElement('canvas'));
    R.width = job.bw; R.height = job.bh;
    const g = R.getContext('2d');
    g.setTransform(1, 0, 0, 1, 0, 0);
    g.clearRect(0, 0, job.bw, job.bh);
    g.imageSmoothingQuality = 'high';
    g.setTransform(sx * a * lw / W, sy * b * lw / W, sx * c * lh / H, sy * d * lh / H, -sx * minx, -sy * miny);
    g.drawImage(S.out, 0, 0);
    out = R;
    alpha = true;
  }
  if (!alpha) {
    const dd = x.getImageData(0, 0, W, H).data;
    for (let i = 3; i < dd.length; i += 4) if (dd[i] !== 255) { alpha = true; break; }
  }
  const url = alpha ? out.toDataURL('image/png') : out.toDataURL('image/jpeg', job.quality);
  return { url, glError };
}

// ── renderer ─────────────────────────────────────────────────────────────

function withTimeout(promise, ms, what) {
  let timer;
  return Promise.race([
    promise,
    new Promise((_, reject) => { timer = setTimeout(() => reject(Object.assign(new Error(what + ' timed out'), { timeout: true })), ms); }),
  ]).finally(() => clearTimeout(timer));
}

// ── the jail ────────────────────────────────────────────────────────────
// Project GLSL is untrusted input to the GPU process (ANGLE's translator and
// SwiftShader), which Chromium does not seccomp-sandbox when it renders WebGL
// in software. So the whole browser runs in bubblewrap: its own user, pid,
// network, ipc and uts namespaces, no network at all (Playwright talks over
// the --remote-debugging-pipe file descriptors), /usr read-only, a private
// tmpfs /tmp and HOME, no /run (no session bus, display or sockets) and an
// emptied environment. Chromium's own sandbox (chromiumSandbox: true) still
// confines the renderers inside it. Nothing falls back to an unjailed or
// unsandboxed browser: without either, project shaders stay off.
const BWRAP = '/usr/bin/bwrap';

// Nothing of the host is writable inside: Playwright's --user-data-dir names
// a path that Chromium creates in the jail's own empty /tmp (or /home),
// gone with the jail. The browser's arguments pass through as "$@" only;
// the script interpolates nothing from them.
function jailScript(binary, icd, bwrap = BWRAP) {
  const q = (v) => "'" + String(v).replace(/'/g, "'\\''") + "'";
  return [
    '#!/bin/sh',
    '# Generated by design-lab/shaders/custom.cjs: Chromium for project shaders, jailed.',
    'exec ' + q(bwrap) + ' --die-with-parent --new-session --clearenv \\',
    '  --unshare-user --unshare-net --unshare-ipc --unshare-uts --unshare-pid --unshare-cgroup-try \\',
    '  --ro-bind /usr /usr --symlink usr/lib /lib --symlink usr/lib /lib64 --symlink usr/bin /bin --symlink usr/bin /sbin \\',
    '  --ro-bind-try /etc/ld.so.cache /etc/ld.so.cache --ro-bind-try /etc/fonts /etc/fonts \\',
    '  --ro-bind-try /sys/devices/system/cpu /sys/devices/system/cpu \\',
    '  --proc /proc --dev /dev --tmpfs /tmp --tmpfs /home --dir /home/lab \\',
    '  --setenv HOME /home/lab --setenv PATH /usr/bin --setenv LANG C.UTF-8 --setenv TZ UTC \\',
    (icd ? '  --setenv VK_ICD_FILENAMES ' + q(icd) + ' --setenv VK_DRIVER_FILES ' + q(icd) + ' \\' : '  \\'),
    '  ' + q(binary) + ' "$@"',
    '',
  ].join('\n');
}

function readProc(pid) {
  try {
    const cmd = fs.readFileSync('/proc/' + pid + '/cmdline', 'latin1').split('\0').join(' ');
    const status = fs.readFileSync('/proc/' + pid + '/status', 'latin1');
    const stat = fs.readFileSync('/proc/' + pid + '/stat', 'latin1');
    const ppid = Number(stat.slice(stat.lastIndexOf(')') + 2).split(' ')[1]);
    const ns = (n) => { try { return fs.readlinkSync('/proc/' + pid + '/ns/' + n); } catch { return null; } };
    return { pid: String(pid), ppid: String(ppid), cmd, seccomp: Number((status.match(/Seccomp:\s*(\d)/) || [])[1]),
      user: ns('user'), net: ns('net'), pidns: ns('pid') };
  } catch { return null; }
}

// What actually runs: every process under the jail started with `marker`.
// Renderers must be seccomp-filtered in namespaces of their own; the GPU
// process and every other one must be outside the host's user and network
// namespaces; no process may run with a sandbox switched off.
function verifySandbox(marker) {
  const self = { user: fs.readlinkSync('/proc/self/ns/user'), net: fs.readlinkSync('/proc/self/ns/net') };
  const all = fs.readdirSync('/proc').filter((x) => /^\d+$/.test(x)).map(readProc).filter(Boolean);
  const roots = all.filter((p) => p.cmd.includes(marker));
  const tree = new Set(roots.map((p) => p.pid));
  for (let grew = true; grew;) {
    grew = false;
    for (const p of all) if (!tree.has(p.pid) && tree.has(p.ppid)) { tree.add(p.pid); grew = true; }
  }
  const procs = all.filter((p) => tree.has(p.pid));
  const type = (p) => (p.cmd.match(/--type=(\S+)/) || [, p.cmd.startsWith(BWRAP) ? 'jail' : 'browser'])[1];
  const problems = [];
  const report = procs.map((p) => ({ pid: p.pid, type: type(p), seccomp: p.seccomp, hostUser: p.user === self.user, hostNet: p.net === self.net }));
  const renderers = report.filter((p) => p.type === 'renderer');
  const gpu = report.filter((p) => p.type === 'gpu-process');
  if (renderers.length === 0) problems.push('no renderer process found');
  if (gpu.length === 0) problems.push('no GPU process found');
  for (const p of procs) {
    if (/--no-sandbox|--disable-gpu-sandbox|--disable-seccomp-filter-sandbox|--disable-namespace-sandbox|--single-process|--in-process-gpu/.test(p.cmd)) {
      problems.push(type(p) + ' ' + p.pid + ' runs with a sandbox switched off');
    }
  }
  for (const r of report) {
    if (r.type === 'jail') continue;
    if (r.hostUser || r.hostNet) problems.push(r.type + ' ' + r.pid + ' is in the host namespaces');
    if (r.type === 'renderer' && r.seccomp !== 2) problems.push('renderer ' + r.pid + ' has no seccomp filter');
  }
  return { ok: problems.length === 0, problems, processes: report };
}

async function openPage({ chromium: chromiumPath, log, bwrap = BWRAP }) {
  const { loadPlaywright, findChromium, BASE_ARGS, GPU_ARGS } = require('./lib/browser.cjs');
  const { chromium } = loadPlaywright();
  const binary = findChromium(chromiumPath);
  if (!binary) throw new CustomError('Chromium was not found. Install chromium to draw project shaders.');
  if (!fs.existsSync(bwrap)) throw new CustomError('Project shaders need bubblewrap (bwrap) to run isolated. Install bubblewrap.');
  // (only SwiftShader's Vulkan driver is visible inside, whatever GPUs the machine has)
  const icd = path.join(path.dirname(binary), 'vk_swiftshader_icd.json');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'design-lab-custom-'));
  const script = path.join(dir, 'chromium-jail');
  fs.writeFileSync(script, jailScript(binary, fs.existsSync(icd) ? icd : null, bwrap), { mode: 0o700 });
  const marker = '--design-lab-custom=' + crypto.randomBytes(8).toString('hex');
  const cleanup = () => { try { fs.rmSync(dir, { recursive: true, force: true }); } catch {} };
  let browser;
  try {
    try {
      browser = await chromium.launch({
        executablePath: script, headless: true, chromiumSandbox: true, env: { PATH: '/usr/bin:/bin' },
        args: [...BASE_ARGS, ...GPU_ARGS.swiftshader, '--js-flags=--max-old-space-size=256', marker],
      });
    } catch (e) {
      // (for example a host or container that forbids nested user namespaces:
      // the jail or Chromium's own sandbox cannot start, and nothing else runs)
      throw new CustomError('Project shaders stay off: the isolated renderer could not start (' +
        String(e && e.message || e).split('\n')[0].slice(0, 160) + ').');
    }
    const context = await browser.newContext({ offline: true, serviceWorkers: 'block', acceptDownloads: false,
      viewport: { width: 64, height: 64 }, deviceScaleFactor: 1, javaScriptEnabled: true });
    await context.route('**/*', (route) => route.abort('blockedbyclient'));
    const page = await context.newPage();
    page.on('dialog', (d) => d.dismiss().catch(() => {}));
    await page.setContent('<!doctype html><meta http-equiv="Content-Security-Policy" content="default-src \'none\'; img-src blob: data:"><body></body>');
    const info = await page.evaluate(pageInit);
    if (info.error) throw new Error(info.error);
    if (!/swiftshader/i.test(info.renderer || '')) {
      throw new CustomError('The software renderer is unavailable, so project shaders stay off.');
    }
    const sandbox = verifySandbox(marker);
    if (!sandbox.ok) {
      throw new CustomError('Project shaders stay off: the renderer is not isolated (' + sandbox.problems.slice(0, 3).join('; ') + ').');
    }
    info.sandbox = sandbox;
    log('custom shaders: ' + info.renderer + ', jailed, ' + sandbox.processes.length + ' processes checked');
    const b = browser;
    return { browser, page, info, close: () => b.close().catch(() => {}).finally(cleanup) };
  } catch (e) {
    if (browser) await browser.close().catch(() => {});
    cleanup();
    throw e;
  }
}

/**
 * createCustom(options?) -> { frame(job), close(), stats() }
 * options: frameTimeoutMs (2500),
 *   compileTimeoutMs (6000), idleMs (20000), holdMs (30000), log, open (tests).
 */
function createCustom(options = {}) {
  const frameTimeoutMs = options.frameTimeoutMs ?? 2500;
  const compileTimeoutMs = options.compileTimeoutMs ?? 6000;
  const idleMs = options.idleMs ?? 20000;
  const holdMs = options.holdMs ?? 30000;
  const log = options.log || (() => {});
  const open = options.open || openPage;
  const sources = new Map(); // key -> {code, offset, count}
  const held = new Map();    // key -> until (ms): a shader that hung the page
  const compiled = new Set(); // keys compiled in the current page
  let session = null, opening = null, idleTimer = null, chain = Promise.resolve(), queued = 0, closed = false;
  const stats = { launches: 0, frames: 0, timeouts: 0, compiles: 0 };

  function dispose() {
    const s = session;
    session = null;
    compiled.clear();
    // (a page stuck in a draw can delay a polite close: don't wait on it)
    return s ? withTimeout(s.close(), 3000, 'close').catch(() => {}) : Promise.resolve();
  }
  function armIdle() {
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => { if (queued === 0 && session) { log('custom shaders: idle, closing'); dispose(); } }, idleMs);
    if (idleTimer.unref) idleTimer.unref();
  }
  async function ensure() {
    if (session && !session.dead) return session;
    if (session) await dispose();
    if (!opening) {
      opening = (async () => {
        stats.launches++;
        const s = await withTimeout(open({ chromium: options.chromium, log, bwrap: options.bwrap }), 60000, 'custom renderer launch');
        s.dead = false;
        s.browser.on('disconnected', () => { s.dead = true; });
        s.page.on('crash', () => { s.dead = true; });
        return s;
      })().finally(() => { opening = null; });
    }
    session = await opening;
    return session;
  }

  async function run(j) {
    const steps = [{ key: j.key, source: j.source, values: j.values, auto: j.auto }, ...j.then];
    for (const st of steps) {
      const until = held.get(st.key);
      if (until && until > Date.now()) bad('This shader took too long to draw. Simplify its loops and try again.');
      if (st.source != null) {
        const p = prepare(st.source);
        sources.delete(st.key);
        sources.set(st.key, { ...p, count: st.source.split('\n').length });
        while (sources.size > LIMITS.sources) sources.delete(sources.keys().next().value);
      }
      if (!sources.get(st.key)) bad('Shader source not loaded');
    }
    const s = await ensure();
    let r, timeout = compileTimeoutMs, current = j.key;
    try {
      for (const st of steps) {
        if (compiled.has(st.key)) continue;
        const prepared = sources.get(st.key);
        current = st.key;
        timeout = compileTimeoutMs;
        r = await withTimeout(s.page.evaluate(pageCompile, { key: st.key, code: prepared.code, limits: LIMITS }), timeout, 'compile');
        if (r.compileLog) {
          stats.compiles++;
          const diagnostics = parseLog(r.compileLog, prepared.offset, prepared.count);
          bad('This shader does not compile: ' + (diagnostics[0] ? diagnostics[0].message : 'unknown error'), diagnostics);
        }
        if (r.lost) { await dispose(); throw Object.assign(new Error('WebGL context lost'), { recover: true }); }
        compiled.add(st.key);
      }
      timeout = frameTimeoutMs;
      for (let i = 0; i < steps.length; i++) {
        const st = steps[i], last = i === steps.length - 1;
        current = st.key;
        r = await withTimeout(s.page.evaluate(pageFrame, {
          key: st.key, width: j.width, height: j.height, time: j.time, values: { ...st.values, '@w': j.values['@w'], '@h': j.values['@h'] },
          inputs: j.inputs, inputId: j.inputId, images: j.images, sizes: j.sizes, auto: st.auto, text: last && j.text,
          still: j.still || j.compile, prev: i > 0, keep: !last, xf: last ? j.xf : null, bw: j.bw, bh: j.bh,
          quality: JPEG_QUALITY, limits: LIMITS,
        }), timeout, 'frame');
        if (!last && (r.recompile || r.refresh || r.lost)) break;
      }
    } catch (e) {
      if (e.timeout) {
        stats.timeouts++;
        held.set(current, Date.now() + holdMs);
        log('custom shaders: ' + (e.message || 'frame') + ' after ' + timeout + ' ms, page closed');
        await dispose();
        bad('This shader took too long to draw. Simplify its loops and try again.');
      }
      throw e;
    }
    if (r.recompile) { compiled.clear(); throw Object.assign(new Error('program evicted'), { recover: true }); }
    if (r.refresh) bad('Refresh board input');
    if (r.lost) { await dispose(); throw Object.assign(new Error('WebGL context lost'), { recover: true }); }
    const comma = r.url.indexOf(',');
    if (!r.url.startsWith('data:image/') || comma < 0) throw new Error('bad frame encoding');
    stats.frames++;
    return { ticket: j.ticket, base64: r.url.slice(comma + 1), renderer: s.info && s.info.renderer, diagnostics: [] };
  }

  async function guarded(j) {
    for (let attempt = 0; ; attempt++) {
      try {
        return await run(j);
      } catch (e) {
        if (e instanceof CustomError || closed) throw e;
        log('custom shaders: renderer failed (' + String(e && e.message || e).split('\n')[0] + ')');
        await dispose();
        if (attempt >= 1) throw new CustomError('Could not draw this shader');
      }
    }
  }

  function frame(job) {
    let j;
    try { j = validateJob(job); } catch (e) { return Promise.reject(e); }
    if (closed) return Promise.reject(new CustomError('renderer closed'));
    if (queued >= LIMITS.queue) return Promise.reject(new CustomError('renderer busy'));
    queued++;
    clearTimeout(idleTimer);
    const result = chain.then(() => guarded(j)).finally(() => { queued--; if (!closed) armIdle(); });
    chain = result.catch(() => {});
    return result;
  }

  async function close() {
    closed = true;
    clearTimeout(idleTimer);
    await chain;
    if (opening) await opening.catch(() => {});
    await dispose();
  }

  // (what isolates the open page, as verified at launch; null when closed)
  const sandbox = () => (session && session.info && session.info.sandbox) || null;
  return { frame, close, sandbox, stats: () => ({ ...stats, open: !!session, queued, held: held.size }) };
}

// A worker reply: frames, or an error with the compiler's diagnostics.
async function reply(job, custom) {
  try {
    return await custom.frame(job);
  } catch (err) {
    return { ticket: job && job.ticket, error: String(err.stderr || err.message || 'Could not draw this shader').slice(0, 320),
      diagnostics: Array.isArray(err.diagnostics) ? err.diagnostics : undefined };
  }
}

module.exports = { createCustom, prepare, parseLog, parseValues, validateJob, imageSize, verifySandbox, jailScript, reply, CustomError, LIMITS };
