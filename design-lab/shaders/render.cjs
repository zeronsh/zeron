#!/usr/bin/env node
'use strict';
// Offline renderer for the local Pen shader gallery. See README.md.

const fs = require('fs');
const path = require('path');
const crypto = require('crypto');
const { parseArgs, validate, UsageError, HELP } = require('./lib/args.cjs');
const { openGallery } = require('./lib/browser.cjs');
const driver = require('./lib/page-driver.cjs');
const png = require('./lib/png.cjs');
const { quantizeRGBA } = require('./lib/quantize.cjs');
const { encodeGif } = require('./lib/gif.cjs');

const FALLBACK_TIMES = [1, 2.5, 5, 10];
const MAX_ATTEMPTS = 16;

const pretty = (id) => id.replaceAll('-', ' ').replace(/\b\w/g, (c) => c.toUpperCase());

// Content measures used to reject blank previews.
// blank: nothing visible at all. faint: a near-transparent layer. passthrough: equals the image input.
function measure(rgba, reference) {
  let covered = 0, n = 0, sum = 0, sum2 = 0, maxA = 0, diff = 0;
  const bins = new Set();
  for (let i = 0; i < rgba.length; i += 4) {
    const a = rgba[i + 3];
    if (a > 16) covered++;
    if (a > maxA) maxA = a;
    // Luminance as seen over black, weighted by alpha.
    const l = (0.2126 * rgba[i] + 0.7152 * rgba[i + 1] + 0.0722 * rgba[i + 2]) * (a / 255);
    sum += l; sum2 += l * l; n++;
    if (bins.size < 64) bins.add((rgba[i] >> 4) << 12 | (rgba[i + 1] >> 4) << 8 | (rgba[i + 2] >> 4) << 4 | (a >> 4));
    if (reference) {
      for (let k = 0; k < 4; k++) diff += Math.abs(rgba[i + k] - reference[i + k]);
    }
  }
  const mean = sum / n;
  const contrast = Math.sqrt(Math.max(0, sum2 / n - mean * mean));
  const coverage = covered / n;
  const blank = maxA === 0 || (contrast < 0.05 && bins.size <= 1);
  const faint = !blank && maxA < 32;
  const inputDiff = reference ? diff / (n * 4) : null;
  const passthrough = reference ? inputDiff < 1 : false;
  const weak = blank || faint || passthrough || coverage < 0.01 || contrast < 1.5;
  const score = (blank ? 0 : 1) + Math.min(1, maxA / 255) + coverage * Math.min(contrast, 40) / 40 + (inputDiff == null ? 0 : Math.min(inputDiff, 8) / 8);
  return {
    coverage: +coverage.toFixed(4), contrast: +contrast.toFixed(2), maxAlpha: maxA,
    ...(inputDiff == null ? {} : { inputDiff: +inputDiff.toFixed(2) }),
    blank, faint, passthrough, weak, score,
  };
}

function supersampleRatio(o, info) {
  const sx = o.width / info.baseWidth, sy = o.height / info.baseHeight;
  const need = o.supersample * (o.fit === 'contain' ? Math.min(sx, sy) : Math.max(sx, sy));
  let r = Math.max(2, Math.ceil(need * 4) / 4);
  const maxDim = Math.min(8192, ...(info.maxViewport || [8192]));
  r = Math.min(r, 8, Math.floor((maxDim / info.baseWidth) * 4) / 4);
  return r;
}

function encodePng(rgba, w, h, maxBytes) {
  let data = png.encodeTruecolor(rgba, w, h);
  let encoding = png.isOpaque(rgba) ? 'png-rgb' : 'png-rgba';
  if (maxBytes && data.length > maxBytes) {
    const q = quantizeRGBA(rgba, w, h, 256);
    const small = png.encodeIndexed(q.indices, q.palette, w, h);
    if (small.length < data.length) { data = small; encoding = 'png-indexed'; }
  }
  return { data, encoding };
}

async function frame(page, o, t, source) {
  const r = await page.evaluate(driver.renderFrame, { t, outW: o.width, outH: o.height, fit: o.fit, source });
  const rgba = new Uint8Array(Buffer.from(r.rgba, 'base64'));
  return { rgba, glError: r.glError };
}

async function setup(page, o, id, ratio, preset, uniforms) {
  return page.evaluate(driver.setupShader, {
    id, ratio, preset, uniforms,
    text: o.text, shape: o.shape,
    imageB64: o.image ? o.image.b64 : null,
    imageHash: o.image ? o.image.hash : null,
  });
}

// Renders one shader. In auto mode (--all) it retries other times and presets until not blank.
async function renderOne(page, o, meta, ratio, auto) {
  const warnings = [];
  const attempts = [];
  const times = auto && meta.motion ? [o.time, ...FALLBACK_TIMES.filter((t) => t !== o.time)] : [o.time];
  // Plan: the gallery's default preset at each time, then every other preset (auto mode only).
  const plan = times.map((t) => [o.preset, t]);
  if (auto) for (let p = 0; p <= meta.presets.length; p++) for (const t of times) plan.push([p, t]);

  const check = (s) => {
    if (s.error && /^(unknown|bad --uniforms)/.test(s.error)) throw new Error(s.error);
    if (s.error) throw new Error('shader error: ' + s.error.trim().split('\n').slice(0, 6).join(' | '));
    return s;
  };
  // Image shaders are compared with their input so a no-op preview counts as weak.
  const reference = async () => (meta.kind === 'Image' ? (await frame(page, o, 0, 'input')).rgba : null);
  let best = null, s = null, ref = null, active, defaultIndex = null;
  for (const [preset, t] of plan) {
    if (attempts.length >= MAX_ATTEMPTS) break;
    if (!s || preset !== active) {
      s = check(await setup(page, o, meta.id, ratio, preset, o.uniforms));
      active = preset;
      if (defaultIndex === null) defaultIndex = s.presetIndex;
      else if (s.presetIndex === defaultIndex) continue; // same as the default already tried
      if (auto) ref = await reference();
    } else if (preset !== null && s.presetIndex === defaultIndex && active !== o.preset) continue;
    const f = await frame(page, o, t);
    const m = measure(f.rgba, ref);
    attempts.push({ preset: s.presetIndex, time: t });
    if (f.glError) warnings.push('gl error 0x' + f.glError.toString(16) + ' at t=' + t);
    // Keep the gallery default unless a later attempt is clearly better (two no-ops are a tie).
    const tie = best && best.m.passthrough && m.passthrough;
    if (!best || (best.m.weak && !m.weak) || (best.m.weak && m.weak && !tie && m.score > best.m.score)) {
      best = { f, m, t, ref, presetIndex: s.presetIndex, presetName: s.presetName, setup: s, last: true };
    }
    if (!m.weak) break;
    best.last = best.f === f;
  }
  let chosenSetup = best.setup;
  if (!best.last) {
    // Re-render the winning attempt so the encoded frame, GIF frames and metadata agree.
    chosenSetup = check(await setup(page, o, meta.id, ratio, best.presetIndex, o.uniforms));
    best.f = await frame(page, o, best.t);
    best.m = measure(best.f.rgba, best.ref);
  }
  if (best.m.blank) warnings.push('blank output');
  else if (best.m.faint) warnings.push(`near-transparent output (max alpha ${best.m.maxAlpha}/255)`);
  else if (best.m.passthrough) warnings.push('output equals the image input at every tried preset and time');
  else if (best.m.weak) warnings.push('low-content output');

  let file, out;
  if (o.gif) {
    const frames = [];
    const count = meta.motion ? Math.max(1, Math.round(o.duration * o.fps)) : 1;
    for (let k = 0; k < count; k++) frames.push(k === 0 ? best.f.rgba : (await frame(page, o, best.t + k / o.fps)).rgba);
    const g = encodeGif(frames, o.width, o.height, { delayMs: 1000 / o.fps });
    file = meta.id + '.gif';
    out = { data: g.data, encoding: 'gif', transparent: g.transparent, frames: frames.length, colors: g.colors };
  } else {
    const p = encodePng(best.f.rgba, o.width, o.height, o.maxBytes);
    file = meta.id + '.png';
    out = { data: p.data, encoding: p.encoding, transparent: !png.isOpaque(best.f.rgba) };
    if (o.maxBytes && p.data.length > o.maxBytes) warnings.push(`over ${o.maxBytes} bytes`);
  }
  fs.writeFileSync(path.join(o.out, file), out.data);
  return {
    file,
    setup: chosenSetup,
    render: {
      width: o.width, height: o.height, time: best.t,
      preset: best.presetIndex, presetName: best.presetName,
      supersample: ratio, canvas: chosenSetup.canvas, fit: o.fit,
      bytes: out.data.length, encoding: out.encoding, transparent: out.transparent,
      ...(out.frames ? { frames: out.frames, fps: o.fps, colors: out.colors } : {}),
      coverage: best.m.coverage, contrast: best.m.contrast, maxAlpha: best.m.maxAlpha,
      ...(best.m.inputDiff != null ? { inputDiff: best.m.inputDiff } : {}),
      ...(attempts.length > 1 ? { attempts: attempts.length } : {}),
      ...(warnings.length ? { warnings } : {}),
    },
  };
}

// Per-preset posters: every named gallery preset (1-based, "Default settings" excluded) gets its
// own still in DIR/presets/<id>-<n>.png so examples built from different presets stop sharing one
// picture. The top-level <id>.png and index.json are not touched by this pass.
const PRESET_SIZE = { width: 400, height: 225 };
const presetFile = (id, n) => `${id}-${n}.png`;

async function renderPresets(page, o, meta, ratio) {
  const po = { ...o, ...PRESET_SIZE, fit: 'cover' };
  const dir = path.join(o.out, 'presets');
  const times = meta.motion ? [o.time, ...FALLBACK_TIMES.filter((t) => t !== o.time)] : [o.time];
  const rendered = [], skipped = [];
  for (let n = 1; n <= meta.presets.length; n++) {
    const p = meta.presets[n - 1];
    const base = { index: n, name: p.name, values: p.values };
    try {
      const s = await setup(page, po, meta.id, ratio, n, null);
      if (s.error) { skipped.push({ ...base, reason: 'shader error: ' + s.error.trim().split('\n')[0] }); continue; }
      if (s.presetIndex !== n) { skipped.push({ ...base, reason: 'gallery did not select preset ' + n }); continue; }
      const ref = meta.kind === 'Image' ? (await frame(page, po, 0, 'input')).rgba : null;
      let best = null;
      for (const t of times) {
        const f = await frame(page, po, t);
        const m = measure(f.rgba, ref);
        if (!best || (best.m.weak && !m.weak) || (best.m.weak && m.weak && m.score > best.m.score)) best = { f, m, t };
        if (!m.weak) break;
      }
      if (best.m.blank || best.m.faint) { skipped.push({ ...base, reason: best.m.blank ? 'blank output' : 'near-transparent output' }); continue; }
      const data = png.encodeTruecolor(best.f.rgba, po.width, po.height);
      const file = presetFile(meta.id, n);
      fs.mkdirSync(dir, { recursive: true });
      fs.writeFileSync(path.join(dir, file), data);
      const warnings = [];
      if (best.m.passthrough) warnings.push('output equals the image input');
      else if (best.m.weak) warnings.push('low-content output');
      if (best.f.glError) warnings.push('gl error 0x' + best.f.glError.toString(16));
      rendered.push({
        ...base, file, time: best.t, bytes: data.length, transparent: !png.isOpaque(best.f.rgba),
        coverage: best.m.coverage, contrast: best.m.contrast,
        ...(warnings.length ? { warnings } : {}),
      });
    } catch (e) {
      skipped.push({ ...base, reason: String(e && e.message || e).split('\n')[0] });
    }
  }
  return { rendered, skipped };
}

function presetSummary(o, g, all, entries) {
  const shaders = {};
  let rendered = 0, skipped = 0, total = 0;
  for (const { meta, result, error } of entries) {
    total += meta.presets.length;
    const r = result || { rendered: [], skipped: meta.presets.map((p, k) => ({ index: k + 1, name: p.name, values: p.values, reason: error })) };
    rendered += r.rendered.length; skipped += r.skipped.length;
    shaders[meta.id] = { paths: meta.paths, kind: meta.kind, presets: r.rendered, ...(r.skipped.length ? { skipped: r.skipped } : {}) };
  }
  return {
    tool: 'design-lab/shaders/render.cjs',
    version: 1,
    generatedAt: new Date().toISOString(),
    renderer: g.info.renderer,
    gpu: g.info.gpu,
    size: PRESET_SIZE,
    format: 'png',
    naming: '<gallery-id>-<n>.png, n = 1-based index of the named preset (Default settings excluded)',
    galleryCount: all.length,
    presetCount: total,
    rendered,
    skipped,
    shaders,
  };
}

function metadata(meta, result) {
  const s = result.setup;
  return {
    file: result.file,
    title: pretty(meta.id),
    kind: meta.kind,
    motion: meta.motion,
    inputs: { image: meta.usesImage, text: meta.usesText, scene: meta.scenes > 0 },
    paths: meta.paths,
    presets: [{ name: 'Default settings', values: {} }, ...meta.presets],
    uniforms: s.uniforms,
    render: result.render,
  };
}

async function main(argv) {
  let o;
  try {
    o = validate(parseArgs(argv));
  } catch (e) {
    if (e instanceof UsageError) { process.stderr.write('render.cjs: ' + e.message + '\n\n' + HELP); return 2; }
    throw e;
  }
  if (o.help) { process.stdout.write(HELP); return 0; }
  const log = o.quiet ? () => {} : (m) => process.stderr.write(m + '\n');
  fs.mkdirSync(o.out, { recursive: true });

  const galleryBytes = fs.readFileSync(o.gallery);
  const g = await openGallery({ gallery: o.gallery, gpu: o.gpu, chromium: o.chromium, log });
  try {
    const all = await g.page.evaluate(driver.listShaders);
    const ratio = supersampleRatio(o, g.info);
    const targets = o.all ? all : all.filter((m) => m.id === o.id);
    if (!targets.length) throw new UsageError('unknown --id ' + o.id + ' (run --all or see index.json for ids)');

    const shaders = {}, failures = [], warned = [];
    let i = 0;
    for (const meta of targets) {
      i++;
      const t0 = Date.now();
      try {
        const r = await renderOne(g.page, o, meta, ratio, o.all);
        shaders[meta.id] = metadata(meta, r);
        const w = r.render.warnings ? '  ! ' + r.render.warnings.join(', ') : '';
        log(`[${i}/${targets.length}] ${meta.id}  ${r.render.bytes} B  t=${r.render.time}  ${Date.now() - t0} ms${w}`);
        if (r.render.warnings) {
          if (r.render.warnings.some((x) => /^blank|^over /.test(x))) failures.push({ id: meta.id, error: r.render.warnings.join(', ') });
          else warned.push({ id: meta.id, warnings: r.render.warnings });
        }
      } catch (e) {
        if (e instanceof UsageError || /^(unknown|bad --uniforms)/.test(e.message)) throw new UsageError(e.message);
        failures.push({ id: meta.id, error: e.message.split('\n')[0] });
        log(`[${i}/${targets.length}] ${meta.id}  FAILED: ${e.message.split('\n')[0]}`);
      }
    }

    let presets = null;
    if (o.presets) {
      const entries = [];
      const pratio = supersampleRatio({ ...o, ...PRESET_SIZE, fit: 'cover' }, g.info);
      const t1 = Date.now();
      let k = 0;
      for (const meta of targets) {
        k++;
        if (!meta.presets.length) continue;
        try {
          const result = await renderPresets(g.page, o, meta, pratio);
          entries.push({ meta, result });
          const sk = result.skipped.length ? `  skipped ${result.skipped.length}: ${[...new Set(result.skipped.map((x) => x.reason))].join('; ')}` : '';
          log(`[presets ${k}/${targets.length}] ${meta.id}  ${result.rendered.length}/${meta.presets.length}${sk}`);
        } catch (e) {
          entries.push({ meta, error: String(e && e.message || e).split('\n')[0] });
          log(`[presets ${k}/${targets.length}] ${meta.id}  FAILED: ${entries.at(-1).error}`);
        }
      }
      presets = presetSummary(o, g, all, entries);
      fs.mkdirSync(path.join(o.out, 'presets'), { recursive: true });
      fs.writeFileSync(path.join(o.out, 'presets', 'index.json'), JSON.stringify(presets, null, 1) + '\n');
      log(`presets rendered ${presets.rendered}/${presets.presetCount}, skipped ${presets.skipped} in ${Date.now() - t1} ms -> ${path.join(o.out, 'presets', 'index.json')}`);
    }

    const summary = {
      tool: 'design-lab/shaders/render.cjs',
      version: 1,
      generatedAt: new Date().toISOString(),
      gallery: { file: path.basename(o.gallery), bytes: galleryBytes.length, sha256: crypto.createHash('sha256').update(galleryBytes).digest('hex') },
      renderer: g.info.renderer,
      gpu: g.info.gpu,
      size: { width: o.width, height: o.height },
      format: o.gif ? 'gif' : 'png',
      galleryCount: all.length,
      count: targets.length,
      rendered: Object.keys(shaders).length,
      failures,
      warnings: warned,
      network: { allowed: [path.basename(o.gallery)], blocked: g.blocked },
      pageErrors: g.pageErrors,
      shaders,
    };
    if (o.all) {
      fs.writeFileSync(path.join(o.out, 'index.json'), JSON.stringify(summary, null, 1) + '\n');
      log(`rendered ${summary.rendered}/${summary.count}, failures ${failures.length}, warnings ${warned.length}, blocked requests ${g.blocked.length} -> ${path.join(o.out, 'index.json')}`);
    } else {
      const { shaders: one, ...rest } = summary;
      process.stdout.write(JSON.stringify({ ...rest, id: o.id, path: one[o.id] ? path.join(o.out, one[o.id].file) : null, shader: one[o.id] || null }, null, 1) + '\n');
    }
    return failures.length ? 1 : 0;
  } finally {
    await g.close();
  }
}

if (require.main === module) {
  main(process.argv.slice(2)).then((code) => { process.exitCode = code; }, (e) => {
    if (e instanceof UsageError) { process.stderr.write('render.cjs: ' + e.message + '\n'); process.exitCode = 2; return; }
    process.stderr.write('render.cjs: ' + (e && e.stack || e) + '\n');
    process.exitCode = 1;
  });
}

module.exports = { main, measure, supersampleRatio, encodePng, renderPresets, presetSummary, presetFile, PRESET_SIZE };
