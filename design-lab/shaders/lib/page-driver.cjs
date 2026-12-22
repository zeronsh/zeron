'use strict';
// Functions evaluated inside the gallery page. Each is serialized by Playwright, so it must be
// self-contained and only reference the gallery's own globals (items, select, controls, draw,
// resize, shape, pretty, params, gl, cv, c, ctx, W, H, time, playing, custom, lastScene, $).
// All arguments arrive as plain JSON data; nothing from the command line is evaluated as code.

// Lists every shader with the facts that do not need a compile.
function listShaders() {
  return items.map((i) => ({
    id: i.id,
    kind: i.kind,
    motion: i.motion,
    paths: i.paths,
    presets: i.presets.map(([name, values]) => ({ name, values })),
    scenes: i.scenes ? i.scenes.length : 0,
    usesText: i.kind === 'Shape' || i.src.includes('u_text'),
    usesImage: i.kind === 'Image',
  }));
}

function galleryInfo() {
  const ext = gl && gl.getExtension('WEBGL_debug_renderer_info');
  return {
    webgl2: !!gl,
    renderer: ext ? gl.getParameter(ext.UNMASKED_RENDERER_WEBGL) : gl ? gl.getParameter(gl.RENDERER) : null,
    baseWidth: W,
    baseHeight: H,
    maxViewport: gl ? Array.from(gl.getParameter(gl.MAX_VIEWPORT_DIMS)) : null,
    count: items.length,
  };
}

// Selects a shader and applies inputs. Returns uniform metadata and any compile error.
async function setupShader(opts) {
  const st = (window.__shaderCli ||= { shapeKey: 'Type|Aa', imageKey: null });
  playing = false;
  const item = items.find((i) => i.id === opts.id);
  if (!item) return { error: 'unknown shader id: ' + opts.id };

  // Supersampling ratio through the gallery's own quality control and resize().
  const q = $('quality');
  const value = String(opts.ratio);
  let opt = [...q.options].find((o) => o.value === value);
  if (!opt) { opt = new Option(value + 'x', value); q.add(opt); }
  q.value = value;
  resize();

  // select() normally deletes the last program. Retain a bounded set on
  // live boards so alternating fills don't compile or rebuild the controls
  // every frame. Save the exact image/mask/signed-distance textures
  // with each live program. Gasfire also uses a mutable CPU envelope.
  const programs = (st.livePrograms ||= new Map());
  const reusable = opts.liveKey && item.id !== 'gasfire' && typeof textures !== 'undefined';
  if (opts.liveKey || st.held) {
    for (const k of ['image','shape','sdf']) {
      if (!st.held && textures[k]) gl.deleteTexture(textures[k]);
      delete textures[k];
    }
    st.shapeKey = null;
  }
  if (st.held && program === st.held) program = null;
  st.held = null;
  if (reusable && programs.has(opts.liveKey)) {
    if (program) gl.deleteProgram(program);
    const saved = programs.get(opts.liveKey);
    programs.delete(opts.liveKey);
    programs.set(opts.liveKey, saved);
    Object.assign(textures,saved.maps);
    if (opts.glyph) {
      st.glyphMask = saved.mask;
      st.glyphText = opts.text;
    }
    selected = item;
    program = st.held = saved.program;
    params = saved.params;
    return saved.result;
  }

  // Local image input (bytes come from a file the CLI already validated).
  const imageKey = opts.imageB64 ? opts.imageHash : null;
  if (imageKey !== st.imageKey) {
    if (custom) custom.close();
    custom = null;
    if (opts.imageB64) {
      const bin = atob(opts.imageB64);
      const bytes = new Uint8Array(bin.length);
      for (let i = 0; i < bin.length; i++) bytes[i] = bin.charCodeAt(i);
      custom = await createImageBitmap(new Blob([bytes]));
    }
    st.imageKey = imageKey;
  }
  lastScene = null;

  // Shape / text mask, rebuilt only when it changes (distance transform is slow).
  const shapeKey = opts.shape + '|' + opts.text;
  if (shapeKey !== st.shapeKey || (opts.glyph && st.glyphText !== opts.text)) {
    $('shape').value = opts.shape;
    $('letters').value = opts.text;
    if (!opts.liveKey || item.kind === 'Shape' || item.src.includes('u_text') || opts.glyph) shape();
    if (opts.glyph) {
      const mask = document.createElement('canvas');
      mask.width = c.width; mask.height = c.height;
      mask.getContext('2d').drawImage(c, 0, 0);
      st.glyphText = opts.text; st.glyphMask = mask;
    }
    st.shapeKey = shapeKey;
  }

  $('error').textContent = '';
  select(item);
  let presetIndex = $('preset').selectedIndex;
  if (opts.preset != null) {
    let idx = -1;
    if (typeof opts.preset === 'number') idx = opts.preset;
    else idx = [...$('preset').options].findIndex((o) => o.text === opts.preset);
    if (idx < 0 || idx >= $('preset').options.length) return { error: 'unknown preset for ' + item.id + ': ' + opts.preset };
    $('preset').selectedIndex = idx;
    presetIndex = idx;
    controls();
  }
  // Use the exact board crop (no gallery scenes and no 16:9 centre crop).
  if (opts.liveKey && opts.imageB64 && custom) {
    ctx.clearRect(0,0,W,H);
    ctx.drawImage(custom,0,0,W,H);
    tex('image',c);
  }
  const error = $('error').textContent || null;

  // Uniform metadata, parsed with the same doc-comment rules the gallery's controls() uses.
  const uniforms = [];
  const docs = {};
  for (const [, doc = '', type, name] of item.src.matchAll(/(?:\/\*\*((?:(?!\*\/)[\s\S])*)\*\/\s*)?uniform\s+(\w+)\s+(\w+)\s*;/g)) docs[name] = { doc, type };
  const labels = {};
  for (const label of $('controls').querySelectorAll('label')) {
    const input = label.querySelector('input');
    if (input) labels[input.getAttribute('aria-label')] = input;
  }
  const errs = [];
  const overrides = opts.uniforms || {};
  const known = new Set();
  for (const p of params) {
    known.add(p.name);
    const doc = docs[p.name] ? docs[p.name].doc : '';
    const tag = (k) => { const m = doc.match(new RegExp('@' + k + '\\s+([^@*\\n]+)')); return m ? m[1].trim() : undefined; };
    if (Object.prototype.hasOwnProperty.call(overrides, p.name)) {
      const v = overrides[p.name];
      if (['u_resolution', 'u_time', 'u_mouse'].includes(p.name) || p.type === 'sampler2D') errs.push(p.name + ' is set by the renderer');
      else if (p.type === 'float' || p.type === 'int') {
        if (typeof v !== 'number' || !Number.isFinite(v)) errs.push(p.name + ' needs a number');
        else p.v = p.type === 'int' ? Math.round(v) : v;
      } else if (p.type.startsWith('vec')) {
        const count = Number(p.type.at(-1));
        if (typeof v === 'string' && /^#([0-9a-fA-F]{6}|[0-9a-fA-F]{8})$/.test(v)) {
          const c = v.slice(1).match(/../g).map((b) => parseInt(b, 16) / 255);
          if (count === 4 && c.length === 3) c.push(1);
          while (c.length < count) c.push(0);
          p.v = c.slice(0, count);
        } else if (Array.isArray(v) && v.length && v.length <= count && v.every((x) => typeof x === 'number' && Number.isFinite(x))) {
          const c = v.slice();
          while (c.length < count) c.push(0);
          p.v = c;
        } else errs.push(p.name + ' needs "#rrggbb[aa]" or up to ' + count + ' numbers');
      } else errs.push(p.name + ' has unsupported type ' + p.type);
    }
    const label = tag('label') || pretty(p.name.slice(2).replaceAll('_', '-'));
    const input = labels[label];
    let role = 'value';
    if (p.name === 'u_resolution') role = 'resolution';
    else if (p.name === 'u_time') role = 'time';
    else if (p.name === 'u_mouse') role = 'mouse';
    else if (p.type === 'sampler2D') role = 'texture:' + p.key;
    else if (input && input.type === 'color') role = 'color';
    else if (p.type.startsWith('vec')) role = 'vector';
    const u = { name: p.name, type: p.type, role, label };
    if (tag('default') !== undefined) u.default = tag('default');
    if (input && input.type === 'range') { u.min = Number(input.min); u.max = Number(input.max); u.step = input.step; }
    if (p.v !== undefined) u.value = Array.isArray(p.v) ? p.v.map((x) => Math.round(x * 1e6) / 1e6) : p.v;
    uniforms.push(u);
  }
  for (const k of Object.keys(overrides)) if (!known.has(k)) errs.push(k + ' is not a uniform of ' + item.id);
  if (errs.length) return { error: 'bad --uniforms: ' + errs.join('; ') };
  const result = {
    error,
    uniforms,
    presetIndex,
    presetName: $('preset').options[presetIndex] ? $('preset').options[presetIndex].text : null,
    canvas: [cv.width, cv.height],
  };
  if (reusable && !error && program) {
    if (programs.size >= 6) {
      const first = programs.keys().next().value;
      gl.deleteProgram(programs.get(first).program);
      for (const texture of Object.values(programs.get(first).maps)) if (texture) gl.deleteTexture(texture);
      programs.delete(first);
    }
    const maps = {image:textures.image,shape:textures.shape,sdf:textures.sdf};
    programs.set(opts.liveKey, { program, params, result, maps, mask: opts.glyph ? st.glyphMask : null });
    st.held = program;
  }
  return result;
}

// Draws at a given time and returns RGBA bytes (base64) resampled to outW x outH.
// fit 'cover' crops the gallery's 16:9 frame to the target aspect; 'contain' pads with transparency.
// source 'input' resamples the gallery's current image input instead (used to spot shaders whose
// output equals their input at the chosen settings).
function renderFrame({ t, outW, outH, fit, source }) {
  let cw, ch, src, glError = 0;
  if (source === 'input') {
    cw = c.width; ch = c.height;
    const d = ctx.getImageData(0, 0, cw, ch).data;
    src = new Uint8Array(cw * ch * 4);
    for (let y = 0; y < ch; y++) {
      const from = y * cw * 4, to = (ch - 1 - y) * cw * 4; // bottom-up like readPixels
      for (let x = 0; x < cw * 4; x += 4) {
        const a = d[from + x + 3] / 255;
        src[to + x] = d[from + x] * a; src[to + x + 1] = d[from + x + 1] * a; src[to + x + 2] = d[from + x + 2] * a; src[to + x + 3] = d[from + x + 3];
      }
    }
  } else {
    time = t;
    draw();
    cw = cv.width; ch = cv.height;
    src = new Uint8Array(cw * ch * 4);
    gl.readPixels(0, 0, cw, ch, gl.RGBA, gl.UNSIGNED_BYTE, src);
    glError = gl.getError();
  }

  // Source rectangle (in canvas pixels) and destination rectangle (in output pixels).
  let sx = 0, sy = 0, sw = cw, sh = ch, dx = 0, dy = 0, dw = outW, dh = outH;
  if (fit === 'contain') {
    const s = Math.min(outW / cw, outH / ch);
    dw = Math.max(1, Math.round(cw * s)); dh = Math.max(1, Math.round(ch * s));
    dx = Math.floor((outW - dw) / 2); dy = Math.floor((outH - dh) / 2);
  } else {
    const s = Math.max(outW / cw, outH / ch);
    sw = outW / s; sh = outH / s;
    sx = (cw - sw) / 2; sy = (ch - sh) / 2;
  }

  // Area-weighted resampling weights along one axis.
  function weights(srcStart, srcLen, dstLen, limit) {
    const scale = srcLen / dstLen, list = [];
    for (let d = 0; d < dstLen; d++) {
      const a = srcStart + d * scale, b = a + Math.max(scale, 1);
      const lo = Math.max(0, Math.floor(a)), hi = Math.min(limit, Math.ceil(b));
      const idx = [], w = [];
      let total = 0;
      for (let s = lo; s < hi; s++) {
        const cover = Math.min(b, s + 1) - Math.max(a, s);
        if (cover > 0) { idx.push(s); w.push(cover); total += cover; }
      }
      list.push({ idx, w: w.map((x) => x / total) });
    }
    return list;
  }
  const wx = weights(sx, sw, dw, cw), wy = weights(sy, sh, dh, ch);

  // Horizontal pass on rows (readPixels rows are bottom-up), values stay premultiplied.
  const tmp = new Float32Array(dw * ch * 4);
  for (let y = 0; y < ch; y++) {
    const row = y * cw * 4;
    for (let x = 0; x < dw; x++) {
      const { idx, w } = wx[x];
      let r = 0, g = 0, b = 0, a = 0;
      for (let k = 0; k < idx.length; k++) {
        const i = row + idx[k] * 4, f = w[k];
        r += src[i] * f; g += src[i + 1] * f; b += src[i + 2] * f; a += src[i + 3] * f;
      }
      const o = (y * dw + x) * 4;
      tmp[o] = r; tmp[o + 1] = g; tmp[o + 2] = b; tmp[o + 3] = a;
    }
  }
  const out = new Uint8Array(outW * outH * 4);
  for (let y = 0; y < dh; y++) {
    const { idx, w } = wy[y];
    for (let x = 0; x < dw; x++) {
      let r = 0, g = 0, b = 0, a = 0;
      for (let k = 0; k < idx.length; k++) {
        const srcRow = ch - 1 - idx[k]; // flip to top-down
        const i = (srcRow * dw + x) * 4, f = w[k];
        r += tmp[i] * f; g += tmp[i + 1] * f; b += tmp[i + 2] * f; a += tmp[i + 3] * f;
      }
      const o = ((dy + y) * outW + dx + x) * 4;
      // Un-premultiply like canvas.toDataURL() (the gallery's own Save PNG path).
      const A = Math.round(a);
      if (A > 0) {
        const m = 255 / a;
        out[o] = Math.min(255, Math.round(r * m)); out[o + 1] = Math.min(255, Math.round(g * m)); out[o + 2] = Math.min(255, Math.round(b * m));
      }
      out[o + 3] = Math.min(255, A);
    }
  }
  let bin = '';
  for (let i = 0; i < out.length; i += 0x8000) bin += String.fromCharCode.apply(null, out.subarray(i, i + 0x8000));
  return { rgba: btoa(bin), glError };
}

module.exports = { listShaders, galleryInfo, setupShader, renderFrame };
