'use strict';
// Persistent headless WebGL renderer for live (continuously animated) shader previews.
//
// One headless Chromium page keeps the local the file format gallery open (lib/browser.cjs: every request
// other than the gallery file is refused). Each frame() is a fresh WebGL draw at the requested
// time, read back through a small 2D canvas and returned as base64 JPEG (PNG when the frame has
// transparency, e.g. text masks). The shader is compiled only when the shader, preset, uniforms,
// text or size change. The browser closes after idleMs without frames and relaunches on demand;
// a crashed page, closed browser, lost WebGL context or stuck draw is torn down and retried once.
//
//   const live = createLive();
//   const { ticket, base64 } = await live.frame({ ticket: 't1', id: 'aurora', time: 1.25 });
//   await live.close();
//
// job = { ticket, id, time, preset?, uniforms?, text?, width?, height? }
//   id        gallery shader id, e.g. 'aurora'
//   time      seconds, 0..86400
//   preset    1-based index of a named gallery preset (omit for the gallery default)
//   uniforms  JSON string {"u_name": number | "#rrggbb[aa]" | [up to 4 numbers]}
//   text      text for mask shaders (up to 64 printable characters, default "Aa")
//   width/height  output size, default 384x216, at most 960x540
// Nothing in a job is evaluated as code or used as a path.

const os = require('os');
const path = require('path');

const DEFAULT_GALLERY = path.join(os.homedir(), 'Documents', 'dev', 'design-assets', 'shader-gallery.html');
const LIMITS = {
  width: [16, 960], height: [16, 540], time: 86400, text: 64,
  uniformsJson: 4096, uniformKeys: 48, preset: 256, ticket: 128, queue: 16,
};
const DEFAULTS = { width: 384, height: 216, text: 'Aa' };
const BASE = { width: 768, height: 432 }; // the gallery's logical canvas
const JPEG_QUALITY = 0.92;

class LiveError extends Error {
  constructor(message) {
    super(message);
    this.name = 'LiveError';
    this.stderr = message; // worker.cjs renderReply() reports err.stderr
  }
}
const bad = (m) => { throw new LiveError(m); };

function parseUniforms(json) {
  if (json == null || json === '') return null;
  if (typeof json !== 'string') bad('uniforms must be a JSON string');
  if (json.length > LIMITS.uniformsJson) bad('uniforms too long');
  let v;
  try { v = JSON.parse(json); } catch { bad('uniforms is not valid JSON'); }
  if (!v || typeof v !== 'object' || Array.isArray(v)) bad('uniforms must be a JSON object');
  const keys = Object.keys(v);
  if (keys.length > LIMITS.uniformKeys) bad('too many uniforms');
  const out = {};
  for (const k of keys.sort()) {
    if (!/^u_\w{1,64}$/.test(k)) bad('bad uniform name');
    const x = v[k];
    const okNum = typeof x === 'number' && Number.isFinite(x) && Math.abs(x) <= 1e9;
    const okHex = typeof x === 'string' && /^#([0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/.test(x);
    const okVec = Array.isArray(x) && x.length >= 1 && x.length <= 4 && x.every((n) => typeof n === 'number' && Number.isFinite(n) && Math.abs(n) <= 1e9);
    if (!okNum && !okHex && !okVec) bad(k + ' must be a number, "#rrggbb[aa]" or up to 4 numbers');
    out[k] = x;
  }
  return keys.length ? out : null;
}

// Returns a normalized job or throws LiveError. Unknown keys are ignored.
function validateJob(job) {
  if (!job || typeof job !== 'object' || Array.isArray(job)) bad('job must be an object');
  const ticket = job.ticket;
  if (typeof ticket !== 'string' || !ticket || ticket.length > LIMITS.ticket) bad('invalid ticket');
  const id = job.id;
  if (typeof id !== 'string' || !/^[a-z0-9][a-z0-9-]{0,80}$/.test(id)) bad('invalid shader id');
  const time = job.time == null ? 0 : job.time;
  if (typeof time !== 'number' || !Number.isFinite(time) || time < 0 || time > LIMITS.time) bad('time must be 0..' + LIMITS.time + ' seconds');
  let preset = null;
  if (job.preset != null) {
    if (!Number.isInteger(job.preset) || job.preset < 1 || job.preset > LIMITS.preset) bad('preset must be a 1-based whole number');
    preset = job.preset;
  }
  const uniforms = parseUniforms(job.uniforms);
  let text = DEFAULTS.text;
  if (job.text != null && job.text !== '') {
    if (typeof job.text !== 'string' || [...job.text].length > LIMITS.text || /[\u0000-\u001f\u007f-\u009f]/.test(job.text)) bad('text must be up to ' + LIMITS.text + ' printable characters');
    if (job.text.trim()) text = job.text;
  }
  const size = (k) => {
    const v = job[k] == null ? DEFAULTS[k] : job[k];
    const [lo, hi] = LIMITS[k];
    if (!Number.isInteger(v) || v < lo || v > hi) bad(k + ' must be ' + lo + '..' + hi);
    return v;
  };
  const width = size('width'), height = size('height');
  const source = {};
  if (job.field === true && id === 'chrome-pro') {
    source.field = true;
    if (job.contour === true) source.contour = true;
  }
  if (job.inputId != null) {
    if (typeof job.inputId !== 'string' || !/^[0-9-]{1,80}$/.test(job.inputId)) bad('invalid input id');
    source.inputId = job.inputId;
    if (job.input != null) {
      if (typeof job.input !== 'string' || job.input.length > 3500000 || !job.input.startsWith("iVBORw0K")) bad('invalid input');
      const header = Buffer.from(job.input.slice(0, 40),'base64');
      if (header.length < 24 || header.readUInt32BE(16) > 1024 || header.readUInt32BE(20) > 1024) bad("oversized input");
      source.input = job.input;
    }
  }
  return { ticket, id, time, preset, uniforms, text, width, height, ...source, ...(job.glyph === true ? {glyph:true} : {}) };
}

// Canvas pixel ratio: at least the gallery's own 2x (pixel-unit effects such as grain depend on
// it), more for outputs above 768x432 so there are about 2 source pixels per output pixel.
function ratioFor(width, height) {
  const need = 2 * Math.max(width / BASE.width, height / BASE.height);
  return Math.min(3, Math.max(2, Math.ceil(need * 4) / 4));
}

// --- page functions (serialized by Playwright; only gallery globals and their arguments) ---

function pagePrepare() {
  // Stop the gallery's own animation loop from redrawing between our frames.
  playing = false;
  $('live').hidden = true;
  return { lost: !gl || gl.isContextLost() };
}

function pageFrame({ t, outW, outH, png, quality, glyph }) {
  if (!gl || gl.isContextLost()) return { lost: true };
  if (!program) return { error: 'no shader program' };
  const L = (window.__live ||= {});
  if (!L.c) { L.c = document.createElement('canvas'); L.x = L.c.getContext('2d', { willReadFrequently: true }); }
  time = t;
  draw();
  const glError = gl.getError();
  if (gl.isContextLost()) return { lost: true };
  if (L.c.width !== outW || L.c.height !== outH) { L.c.width = outW; L.c.height = outH; }
  const x = L.x;
  x.imageSmoothingEnabled = true;
  x.imageSmoothingQuality = 'high';
  const cw = cv.width, ch = cv.height, s = Math.max(outW / cw, outH / ch), sw = outW / s, sh = outH / s;
  x.clearRect(0, 0, outW, outH);
  x.drawImage(cv, (cw - sw) / 2, (ch - sh) / 2, sw, sh, 0, 0, outW, outH);
  if (glyph) {
    // Crop once per mask. Cut off any opaque background produced by
    // a shader so only the letters are drawn into the text layer.
    if (!L.glyph || L.glyph.text !== glyph) {
      const m = document.createElement('canvas');
      m.width = c.width; m.height = c.height;
      const g = m.getContext('2d');
      g.drawImage(window.__shaderCli.glyphMask, 0, 0);
      const a = g.getImageData(0,0,m.width,m.height).data;
      let x0=m.width, y0=m.height, x1=0, y1=0;
      for (let i=3; i<a.length; i+=4) if (a[i]) {
        const u=(i>>2)%m.width, v=Math.floor((i>>2)/m.width);
        x0=Math.min(x0,u); y0=Math.min(y0,v); x1=Math.max(x1,u); y1=Math.max(y1,v);
      }
      if (x1 < x0 || y1 < y0) return {error:'Empty glyph mask'};
      const pad=(y1-y0)*0.12;
      L.glyph={text:glyph,m,rect:[x0,y0-pad,x1-x0+1,y1-y0+1+2*pad]};
    }
    const {m,rect}=L.glyph;
    const crop=rect.map((v,i)=>v*(i%2 ? ch/m.height : cw/m.width));
    x.clearRect(0,0,outW,outH);
    x.drawImage(cv,...crop,0,0,outW,outH);
    x.globalCompositeOperation='destination-in';
    x.drawImage(m,...rect,0,0,outW,outH);
    x.globalCompositeOperation='source-over';
  }
  let alpha = !!png || !!glyph;
  if (!alpha) {
    const d = x.getImageData(0, 0, outW, outH).data;
    for (let i = 3; i < d.length; i += 4) if (d[i] !== 255) { alpha = true; break; }
  }
  const url = alpha ? L.c.toDataURL('image/png') : L.c.toDataURL('image/jpeg', quality);
  return { url, alpha, glError };
}

function pageContextLost() {
  return !gl || gl.isContextLost();
}

function pageLoseContext() {
  const ext = gl && gl.getExtension('WEBGL_lose_context');
  if (ext) ext.loseContext();
  return !!ext;
}

// Pack the gallery's antialiased distance and normal map once per text
// change. Keep its GL bindings intact when other effects are playing.
function pageField({text,glyph,contour}) {
  const saved = tex, oldShape = $('shape').value, oldLetters = $('letters').value;
  let field;
  try {
    tex = (key,data) => { if (key==='sdf') field=data; };
    $('shape').value='Type'; $('letters').value=text;
    shape();
  } finally {
    tex=saved;
    $('shape').value=oldShape; $('letters').value=oldLetters;
  }
  const w=c.width,h=c.height;
  const result=document.createElement('canvas');
  result.width=w; result.height=h;
  const g=result.getContext('2d'), im=g.createImageData(w,h);
  // The bevel distance is deliberately blurred. It cannot double as the
  // outline. Filter the original antialiased type into a short, continuous
  // coverage ramp whose midpoint the GPU can resolve at display scale.
  const stride=w*4;
  function row(a) {
    return field[a-4] + 2*field[a] + field[a+4];
  }
  let x0=w,x1=0,y0=h,y1=0;
  for (let y=1;y<h-1;y++) for(let x=1;x<w-1;x++) {
    const i=((h-y-1)*w+x)*4,j=(y*w+x)*4, a=i+3;
    const coverage=contour ? (row(a-stride) + 2*row(a) + row(a+stride))/16 : field[a];
    if (!coverage) continue;
    // Keep the exact old crop. Padding the ramp must not resize glyphs.
    if (field[a]) {
      x0=Math.min(x0,x); y0=Math.min(y0,y); x1=Math.max(x1,x); y1=Math.max(y1,y);
    }
    // Preserve precision where the bevel turns most sharply. A linear
    // 8-bit depth steps by 0.25, very visible on a narrow chrome rim.
    const d=field[i];
    im.data[j]=contour ? Math.log2(1+Math.max(0,d))*(255/Math.log2(65)) : d*255/64;
    im.data[j+1]=127.5*(1+field[i+1]);
    im.data[j+2]=127.5*(1+field[i+2]);
    im.data[j+3]=255*coverage;
  }
  if (x0>x1) return null;
  g.putImageData(im,0,0);
  if (!glyph) return result.toDataURL().split(',')[1];
  const crop=document.createElement('canvas');
  crop.width=x1-x0+1; crop.height=Math.ceil((y1-y0+1)*1.24);
  crop.getContext('2d').drawImage(result,-x0,Math.floor((crop.height-y1-y0)/2));
  return crop.toDataURL().split(',')[1];
}

// --- renderer ---

function withTimeout(promise, ms, what) {
  let timer;
  return Promise.race([
    promise,
    new Promise((_, reject) => { timer = setTimeout(() => reject(Object.assign(new Error(what + ' timed out'), { timeout: true })), ms); }),
  ]).finally(() => clearTimeout(timer));
}

/**
 * createLive(options?) -> { frame(job), close() }
 * options: gallery (default $DESIGN_LAB_GALLERY or ~/Documents/dev/design-assets/shader-gallery.html),
 *   gpu ('auto' | 'gl' | 'swiftshader'), chromium, idleMs (15000), frameTimeoutMs (8000),
 *   setupTimeoutMs (30000), launchTimeoutMs (120000), log (message => void).
 */
function createLive(options = {}) {
  const gallery = path.resolve(options.gallery || process.env.DESIGN_LAB_GALLERY || DEFAULT_GALLERY);
  const idleMs = options.idleMs ?? 15000;
  const frameTimeoutMs = options.frameTimeoutMs ?? 8000;
  const setupTimeoutMs = options.setupTimeoutMs ?? 30000;
  const launchTimeoutMs = options.launchTimeoutMs ?? 120000;
  const log = options.log || (() => {});
  const open = options.openGallery || require('./lib/browser.cjs').openGallery;
  const driver = require('./lib/page-driver.cjs');

  let session = null; // { g, ids, kinds, key, dead, opening }
  let opening = null;
  let idleTimer = null;
  let chain = Promise.resolve();
  let queued = 0;
  let closed = false;
  const stats = { launches: 0, recoveries: 0, setups: 0, frames: 0, disposals: 0 };

  function armIdle() {
    clearTimeout(idleTimer);
    idleTimer = setTimeout(() => {
      if (queued === 0 && session) { stats.disposals++; log('live: idle, closing renderer'); dispose(); }
    }, idleMs);
    if (idleTimer.unref) idleTimer.unref();
  }

  function dispose() {
    const s = session;
    session = null;
    if (s) { s.dead = true; return s.g.close(); }
    return Promise.resolve();
  }

  async function ensure() {
    if (session && !session.dead) return session;
    if (session) await dispose();
    if (!opening) {
      opening = (async () => {
        if (!options.openGallery && !require('node:fs').existsSync(gallery)) {
          throw new LiveError(`No shader gallery at ${gallery}. Set DESIGN_LAB_GALLERY to use gallery shaders.`);
        }
        stats.launches++;
        const g = await withTimeout(open({ gallery, gpu: options.gpu || 'auto', chromium: options.chromium, log }), launchTimeoutMs, 'renderer launch');
        const s = { g, key: null, dead: false, inputs:new Map() };
        const kill = () => { s.dead = true; };
        g.browser.on('disconnected', kill);
        g.page.on('crash', kill);
        g.page.on('close', kill);
        try {
          const list = await g.page.evaluate(driver.listShaders);
          s.kinds = new Map(list.map((m) => [m.id, m]));
          const p = await g.page.evaluate(pagePrepare);
          if (p.lost) throw new Error('WebGL context unavailable');
        } catch (e) { await g.close(); throw e; }
        if (closed) { await g.close(); throw new LiveError('renderer closed'); }
        return s;
      })().finally(() => { opening = null; });
    }
    session = await opening;
    return session;
  }

  async function renderOn(s, j) {
    const meta = s.kinds.get(j.id);
    if (!meta) bad('unknown shader id: ' + j.id);
    if (j.preset != null && j.preset > meta.presets.length) bad('unknown preset ' + j.preset + ' for ' + j.id);
    if (j.field) {
      const base64=await withTimeout(s.g.page.evaluate(pageField,{text:j.text,glyph:j.glyph,contour:j.contour}),setupTimeoutMs,'chrome mask');
      if (!base64) bad('Empty text mask');
      return {ticket:j.ticket,base64,...(j.contour ? {contour:true} : {})};
    }
    const usesText = meta.usesText || j.glyph;
    let input = null;
    if (j.inputId) {
      input = j.input || s.inputs.get(j.inputId);
      if (!input) bad("Refresh board input");
      s.inputs.delete(j.inputId);
      s.inputs.set(j.inputId,input);
      if (s.inputs.size>8) s.inputs.delete(s.inputs.keys().next().value);
    }
    if (meta.usesImage && !input && !usesText) bad("This shader needs a board backdrop");

    // A background preview should not shade 16x the displayed pixel count.
    // Give filters and chrome at least the gallery's logical resolution.
    // Using the same surface for both avoids reallocating the WebGL buffer
    // on every switch between a title and a backdrop.
    const ratio = meta.kind === 'Procedural'
      ? Math.ceil(4 * Math.max(0.5, j.width / BASE.width, j.height / BASE.height)) / 4
      : (meta.kind === 'Image' || j.id === 'chrome-pro') && j.width <= BASE.width && j.height <= BASE.height
        ? 1 : ratioFor(j.width, j.height);
    const key = JSON.stringify([j.id, j.preset, j.uniforms, usesText ? j.text : null, !!j.glyph, j.inputId, ratio]);
    const page = s.g.page;
    if (s.key !== key) {
      s.key = null;
      stats.setups++;
      const r = await withTimeout(page.evaluate(driver.setupShader, {
        id: j.id, ratio, preset: j.preset, uniforms: j.uniforms, liveKey: key, glyph:j.glyph,
        text: usesText ? j.text : DEFAULTS.text, shape: 'Type', imageB64: input, imageHash: j.inputId || null,
      }), setupTimeoutMs, 'shader setup');
      if (r.error) {
        // A context lost mid-setup surfaces as a compile error ("null"): restart instead.
        if (await page.evaluate(pageContextLost)) throw Object.assign(new Error('WebGL context lost'), { recover: true });
        if (/^(unknown|bad --uniforms)/.test(r.error)) bad(r.error.replace('bad --uniforms: ', 'bad uniforms: '));
        bad('shader error: ' + String(r.error).trim().split('\n').slice(0, 4).join(' | ').slice(0, 300));
      }
      s.key = key;
    }
    const f = await withTimeout(page.evaluate(pageFrame, { t: j.time, outW: j.width, outH: j.height, png: meta.kind === 'Shape', glyph:j.glyph ? j.text : null, quality: JPEG_QUALITY }), frameTimeoutMs, 'frame');
    if (f.lost) throw Object.assign(new Error('WebGL context lost'), { recover: true });
    if (f.error) throw Object.assign(new Error(f.error), { recover: true });
    const comma = f.url.indexOf(',');
    if (!f.url.startsWith('data:image/') || comma < 0) throw Object.assign(new Error('bad frame encoding'), { recover: true });
    stats.frames++;
    return { ticket: j.ticket, base64: f.url.slice(comma + 1) };
  }

  async function run(j) {
    for (let attempt = 0; ; attempt++) {
      let s;
      try {
        s = await ensure();
        return await renderOn(s, j);
      } catch (e) {
        if (e instanceof LiveError || closed) throw e;
        log('live: renderer failed (' + String(e && e.message || e).split('\n')[0] + ')' + (attempt ? '' : ', restarting'));
        if (s && session === s) await dispose();
        if (attempt >= 1) throw new LiveError('Could not render this shader');
        stats.recoveries++;
      }
    }
  }

  function frame(job) {
    let j;
    try { j = validateJob(job); } catch (e) { return Promise.reject(e); }
    if (closed) return Promise.reject(new LiveError('renderer closed'));
    if (queued >= LIMITS.queue) return Promise.reject(new LiveError('renderer busy'));
    queued++;
    clearTimeout(idleTimer);
    const result = chain.then(() => run(j)).finally(() => { queued--; if (!closed) armIdle(); });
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

  return {
    frame,
    close,
    // Diagnostics and test hooks, not part of the worker contract.
    stats: () => ({ ...stats, open: !!(session && !session.dead), queued }),
    _session: () => session,
    _loseContext: async () => session && session.g.page.evaluate(pageLoseContext),
  };
}

module.exports = { createLive, validateJob, parseUniforms, ratioFor, LiveError, LIMITS };
