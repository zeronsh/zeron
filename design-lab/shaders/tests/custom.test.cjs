const test = require('node:test');
const assert = require('node:assert/strict');
const zlib = require('node:zlib');
const { prepare, parseLog, parseValues, validateJob, createCustom, reply } = require('../custom.cjs');
const { encodeTruecolor } = require('../lib/png.cjs');

// A minimal PNG decoder (8-bit RGB/RGBA, non-interlaced) for checking pixels.
function decode(b64) {
  const b = Buffer.from(b64, 'base64');
  let w = 0, h = 0, type = 0;
  const idat = [];
  for (let o = 8; o < b.length;) {
    const len = b.readUInt32BE(o), kind = b.toString('ascii', o + 4, o + 8), data = b.subarray(o + 8, o + 8 + len);
    if (kind === 'IHDR') { w = data.readUInt32BE(0); h = data.readUInt32BE(4); type = data[9]; }
    if (kind === 'IDAT') idat.push(data);
    o += 12 + len;
  }
  const bpp = type === 6 ? 4 : 3, raw = zlib.inflateSync(Buffer.concat(idat)), stride = w * bpp;
  const out = Buffer.alloc(w * h * 4), prev = Buffer.alloc(stride), row = Buffer.alloc(stride);
  for (let y = 0; y < h; y++) {
    const f = raw[y * (stride + 1)];
    for (let x = 0; x < stride; x++) {
      const v = raw[y * (stride + 1) + 1 + x], a = x >= bpp ? row[x - bpp] : 0, up = prev[x], c = x >= bpp ? prev[x - bpp] : 0;
      let p = 0;
      if (f === 1) p = a; else if (f === 2) p = up; else if (f === 3) p = (a + up) >> 1;
      else if (f === 4) { const q = a + up - c, pa = Math.abs(q - a), pb = Math.abs(q - up), pc = Math.abs(q - c); p = pa <= pb && pa <= pc ? a : pb <= pc ? up : c; }
      row[x] = (v + p) & 255;
    }
    for (let x = 0; x < w; x++) for (let k = 0; k < 4; k++) out[(y * w + x) * 4 + k] = k < bpp ? row[x * bpp + k] : 255;
    row.copy(prev);
  }
  return { w, h, at: (x, y) => [...out.subarray((y * w + x) * 4, (y * w + x) * 4 + 4)] };
}

function solid(w, h, rgba, fn) {
  const px = new Uint8Array(w * h * 4);
  for (let y = 0; y < h; y++) for (let x = 0; x < w; x++) px.set(fn ? fn(x, y) : rgba, (y * w + x) * 4);
  return encodeTruecolor(px, w, h).toString('base64');
}

test('prepare keeps line numbers and adapts the file format\'s dialect', () => {
  const src = '#version 100\n#extension GL_OES_standard_derivatives : enable\nuniform sampler2D u_t;\nvoid main() {\n  vec2 s = vec2(textureSize(u_t, 0));\n  gl_FragColor = vec4(gl_FragCoord.xy / s, 0., 1.);\n}';
  const p = prepare(src);
  assert.match(p.code, /^#extension GL_OES_standard_derivatives : enable\n/);
  assert.match(p.code, /uniform ivec2 _lab_ts_u_t;/);
  assert.match(p.code, /void _lab_main\(\)/);
  assert.match(p.code, /vec2\(_lab_ts_u_t\)/);
  assert.match(p.code, /_lab_FragCoord\.xy \/ s/);
  assert.doesNotMatch(p.code, /#version/);
  // The person's line 6 is the prepared line offset + 6.
  assert.equal(p.code.split('\n')[p.offset + 5].trim(), 'gl_FragColor = vec4(_lab_FragCoord.xy / s, 0., 1.);');
  assert.throws(() => prepare('void f(){}'), /main/);
  assert.throws(() => prepare('x'.repeat(70000)), /64 KiB/);
});

test('parseLog maps ANGLE errors to source lines', () => {
  const d = parseLog("ERROR: 0:9: 'foo' : undeclared identifier\nERROR: 0:2: 'x' : syntax error\nnoise", 4, 10);
  assert.deepEqual(d, [{ line: 5, message: "'foo' : undeclared identifier" }, { line: 0, message: "'x' : syntax error" }]);
});

test('values and jobs are validated before any page sees them', () => {
  assert.deepEqual(parseValues('{"u_a":1,"u_c":"#ff0000","u_v":[1,2],"u_t":"@object","@w":200}'),
    { u_a: 1, u_c: '#ff0000', u_v: [1, 2], u_t: '@object', '@w': 200 });
  assert.throws(() => parseValues('{"u_a":"javascript:1"}'), /Bad value/);
  assert.throws(() => parseValues('{"__proto__x y":1}'), /Bad uniform name/);
  assert.throws(() => validateJob({ ticket: 't', key: 'zz', width: 32, height: 32 }), /key/);
  assert.throws(() => validateJob({ ticket: 't', key: 'abcdef12', width: 5000, height: 32 }), /width/);
  assert.throws(() => validateJob({ ticket: 't', key: 'abcdef12', width: 32, height: 32, inputs: { object: 'GIF89a' } }), /object input/);
  const j = validateJob({ ticket: 't', key: 'abcdef12', width: 32, height: 32, auto: { time: ['u_time', 'bad name'] } });
  assert.deepEqual(j.auto.time, ['u_time']);
});

let available = true;
try { require('../lib/browser.cjs').loadPlaywright(); } catch { available = false; }

test('renders in an isolated page: uniforms, diagnostics, textures, masks and limits', { skip: !available && 'Playwright not installed', timeout: 120000 }, async () => {
  const custom = createCustom({ frameTimeoutMs: 1500, compileTimeoutMs: 8000, holdMs: 60000 });
  try {
    const job = (o) => ({ ticket: 't' + Math.random(), width: 64, height: 32, still: true, ...o });
    // Resolution in layer points: a 200x100 layer drawn at 64x32 pixels.
    const grad = '/** @resolution */\nuniform vec2 u_res;\n/** @color @default #00ff00 */\nuniform vec3 u_c;\nuniform float u_k;\nvoid main(){ vec2 uv = gl_FragCoord.xy / u_res; gl_FragColor = vec4(u_c * u_k, 1.) * step(0.5, uv.x); }';
    let r = await custom.frame(job({ key: 'aaaa0001', source: grad, uniforms: '{"@w":200,"@h":100,"u_c":"#ff0000","u_k":1}', auto: { resolution: ['u_res'] } }));
    let img = decode(r.base64);
    assert.equal(img.w, 64);
    // What runs is jailed and sandboxed, checked from /proc at launch.
    const sb = custom.sandbox();
    assert.ok(sb && sb.ok, JSON.stringify(sb && sb.problems));
    const renderers = sb.processes.filter((p) => p.type === 'renderer');
    const gpu = sb.processes.filter((p) => p.type === 'gpu-process');
    assert.ok(renderers.length >= 1 && renderers.every((p) => p.seccomp === 2 && !p.hostUser && !p.hostNet));
    assert.ok(gpu.length === 1 && !gpu[0].hostUser && !gpu[0].hostNet, 'the GPU process is outside the host namespaces');
    assert.ok(sb.processes.filter((p) => p.type !== 'jail').every((p) => !p.hostNet), 'no process can reach the network');
    assert.deepEqual(img.at(10, 16), [0, 0, 0, 0]);
    assert.deepEqual(img.at(50, 16), [255, 0, 0, 255]);
    // The cached source is reused by key.
    r = await custom.frame(job({ key: 'aaaa0001', uniforms: '{"@w":200,"@h":100,"u_c":[0,0,1],"u_k":1}', auto: { resolution: ['u_res'] } }));
    assert.deepEqual(decode(r.base64).at(50, 16), [0, 0, 255, 255]);

    // A compile error comes back with the person's line number.
    const broken = 'uniform float u_a;\nvoid main() {\n  float x = nope;\n  gl_FragColor = vec4(x);\n}';
    const failed = await reply(job({ key: 'aaaa0002', source: broken }), custom);
    assert.match(failed.error, /does not compile/);
    assert.equal(failed.diagnostics[0].line, 3);
    assert.match(failed.diagnostics[0].message, /nope/);

    // @object / background / content inputs, upright like the reference editor.
    const top = solid(16, 16, null, (x, y) => (y < 8 ? [255, 0, 0, 255] : [0, 0, 255, 255]));
    const sample = '/** @resolution */ uniform vec2 u_r;\nuniform sampler2D u_img;\nvoid main(){ gl_FragColor = texture2D(u_img, gl_FragCoord.xy / u_r); }';
    r = await custom.frame(job({ key: 'aaaa0003', source: sample, uniforms: '{"u_img":"@object"}', auto: { resolution: ['u_r'] },
      inputId: '1-1', inputs: { object: top } }));
    img = decode(r.base64);
    assert.deepEqual(img.at(32, 4), [255, 0, 0, 255], 'top of the picture at the top');
    assert.deepEqual(img.at(32, 28), [0, 0, 255, 255]);
    // A known input id needs no bytes again; an unknown one asks for a refresh.
    r = await custom.frame(job({ key: 'aaaa0003', uniforms: '{"u_img":"@object"}', auto: { resolution: ['u_r'] }, inputId: '1-1' }));
    assert.deepEqual(decode(r.base64).at(32, 4), [255, 0, 0, 255]);
    await assert.rejects(custom.frame(job({ key: 'aaaa0003', uniforms: '{"u_img":"@object"}', inputId: '9-9' })), /Refresh board input/);
    // An explicit picture, by its stored key.
    r = await custom.frame(job({ key: 'aaaa0003', uniforms: '{"u_img":"@img:pic1"}', auto: { resolution: ['u_r'] }, images: { pic1: solid(4, 4, [0, 255, 0, 255]) } }));
    assert.deepEqual(decode(r.base64).at(20, 20), [0, 255, 0, 255]);

    // @sdf from the mask: positive inside, negative outside.
    const mask = solid(32, 32, null, (x, y) => (x >= 8 && x < 24 && y >= 8 && y < 24 ? [255, 255, 255, 255] : [0, 0, 0, 0]));
    const field = '/** @resolution */ uniform vec2 u_r;\n/** @sdf */ uniform sampler2D u_sdf;\nvoid main(){ float d = texture2D(u_sdf, gl_FragCoord.xy / u_r).r; gl_FragColor = d > 0. ? vec4(1.,1.,1.,1.) : vec4(0.,0.,0.,1.); }';
    r = await custom.frame(job({ key: 'aaaa0004', source: field, width: 32, height: 32, uniforms: '{"u_sdf":"@sdf","@w":32,"@h":32}', auto: { resolution: ['u_r'] }, inputId: '2-1', inputs: { mask } }));
    img = decode(r.base64);
    assert.deepEqual(img.at(16, 16), [255, 255, 255, 255]);
    assert.deepEqual(img.at(2, 2), [0, 0, 0, 255]);

    // Live text: the result keeps only the glyph coverage.
    const flat = 'void main(){ gl_FragColor = vec4(1.,0.,0.,1.); }';
    r = await custom.frame(job({ key: 'aaaa0005', source: flat, width: 32, height: 32, inputId: '3-1', inputs: { mask }, text: true }));
    img = decode(r.base64);
    assert.deepEqual(img.at(16, 16), [255, 0, 0, 255]);
    assert.equal(img.at(2, 2)[3], 0);

    // Stacked effects: each step samples the one before (@content), upright.
    const swap = '/** @resolution */ uniform vec2 u_r;\nuniform sampler2D u_in;\nvoid main(){ vec4 c = texture2D(u_in, gl_FragCoord.xy / u_r); gl_FragColor = vec4(c.b, c.g, c.r, c.a); }';
    r = await custom.frame(job({ key: 'aaaa0003', uniforms: '{"u_img":"@object"}', auto: { resolution: ['u_r'] }, inputId: '1-1',
      then: [{ key: 'aaaa0007', source: swap, uniforms: '{"u_in":"@content"}', auto: { resolution: ['u_r'] } }] }));
    img = decode(r.base64);
    assert.equal(img.w, 64);
    assert.deepEqual(img.at(32, 4), [0, 0, 255, 255], 'the second step swapped the first one\'s top');
    assert.deepEqual(img.at(32, 28), [255, 0, 0, 255]);
    // ...three steps, the swap twice: back to the picture
    r = await custom.frame(job({ key: 'aaaa0003', uniforms: '{"u_img":"@object"}', auto: { resolution: ['u_r'] }, inputId: '1-1',
      then: [{ key: 'aaaa0007', uniforms: '{"u_in":"@content"}', auto: { resolution: ['u_r'] } },
        { key: 'aaaa0007', uniforms: '{"u_in":"@content"}', auto: { resolution: ['u_r'] } }] }));
    assert.deepEqual(decode(r.base64).at(32, 4), [255, 0, 0, 255]);
    assert.throws(() => validateJob(job({ key: 'aaaa0003', then: [1, 2, 3, 4].map(() => ({ key: 'aaaa0007' })) })), /At most 4/);

    // A turned layer: drawn in its own space, turned into its upright box.
    // (90 degrees: the layer's top edge lands on the right)
    r = await custom.frame(job({ key: 'aaaa0003', uniforms: '{"@w":40,"@h":10,"@xf":[0,1,-1,0],"@bw":10,"@bh":40,"u_img":"@object"}',
      auto: { resolution: ['u_r'] }, inputId: '1-1', bw: 16, bh: 64 }));
    img = decode(r.base64);
    assert.equal(img.w, 16);
    assert.equal(img.h, 64);
    assert.deepEqual(img.at(12, 32), [255, 0, 0, 255], 'top of the layer on the right');
    assert.deepEqual(img.at(3, 32), [0, 0, 255, 255]);
    assert.throws(() => validateJob(job({ key: 'aaaa0003', uniforms: '{"@xf":[0,0,0,0]}', bw: 16, bh: 16 })), /transform/);
    assert.throws(() => validateJob(job({ key: 'aaaa0003', uniforms: '{"@xf":[0,1,-1,0]}', bw: 9000, bh: 16 })), /bw must be/);

    // Stills are deterministic: the same time gives the same bytes.
    const wave = '/** @resolution */ uniform vec2 u_r;\n/** @time */ uniform float u_t;\nvoid main(){ vec2 uv = gl_FragCoord.xy / u_r; gl_FragColor = vec4(0.5 + 0.5 * sin(uv.x * 9. + u_t), uv.y, 0.5 + 0.5 * cos(u_t), 1.); }';
    const still = (t) => custom.frame(job({ key: 'aaaa0008', source: wave, time: t, width: 96, height: 54, auto: { resolution: ['u_r'], time: ['u_t'] } }));
    const a = await still(1.25), b = await still(1.25), c = await still(2.5);
    assert.equal(a.base64, b.base64, 'same time, same still');
    assert.notEqual(a.base64, c.base64, 'the time is applied');

    // A runaway loop is cut off, the page replaced and the shader held back.
    const spin = "uniform float u_n;\nvoid main(){ float a = 0.; for (int i = 0; i < 100000000; i++) { for (int j = 0; j < 1000; j++) { a += sin(float(i + j) * u_n); } } gl_FragColor = vec4(a); }";
    await assert.rejects(custom.frame(job({ key: 'aaaa0006', source: spin, width: 1024, height: 1024, uniforms: '{"u_n":1.5}' })), /took too long/);
    await assert.rejects(custom.frame(job({ key: 'aaaa0006', uniforms: '{"u_n":1.5}' })), /took too long/);
    // Others keep working in a fresh page.
    r = await custom.frame(job({ key: 'aaaa0005', source: flat }));
    assert.deepEqual(decode(r.base64).at(1, 1), [255, 0, 0, 255]);
    assert.ok(custom.stats().timeouts >= 1);
  } finally {
    await custom.close();
  }
});

test('the worker sends custom jobs to the isolated renderer, never the gallery page', { timeout: 3000 }, async () => {
  const { PassThrough } = require('node:stream');
  const { loop } = require('../worker.cjs');
  const input = new PassThrough(), output = new PassThrough();
  const jobs = [
    { kind: 'custom', ticket: 'c1', key: 'ab' },
    { kind: 'custom', ticket: 'c2', key: 'bad' },
    { kind: 'live', ticket: 'l1' },
  ];
  const replies = [], gallery = [], customs = [];
  output.on('data', chunk => {
    if (input.writableEnded) return;
    for (const line of String(chunk).split('\n').filter(Boolean)) {
      const msg = JSON.parse(line);
      if (msg.ticket) replies.push(msg);
      const next = jobs.shift();
      if (next) input.write(JSON.stringify(next) + '\n');
      else input.end();
    }
  });
  let closed = 0;
  await assert.rejects(loop(input, output, {
    live: { frame: async job => { gallery.push(job.ticket); return { ticket: job.ticket, base64: 'L' }; }, close: async () => {} },
    custom: {
      frame: async job => {
        customs.push(job.ticket);
        if (job.key === 'bad') { const e = new Error('compile failed'); e.diagnostics = [{ line: 2, message: 'nope' }]; throw e; }
        return { ticket: job.ticket, base64: 'C' };
      },
      close: async () => { closed++; },
    },
    render: async () => ({}), provider: null, idleMs: 1,
  }), /bridge closed/);
  assert.deepEqual(customs, ['c1', 'c2']);
  assert.deepEqual(gallery, ['l1']);
  assert.equal(replies[0].base64, 'C');
  assert.equal(replies[1].error, 'compile failed');
  assert.deepEqual(replies[1].diagnostics, [{ line: 2, message: 'nope' }]);
  assert.equal(closed, 1, 'the isolated page closes with the worker');
});

test('picture sizes come from headers and a decompression bomb is refused before decoding', () => {
  const { imageSize, validateJob, LIMITS } = require('../custom.cjs');
  const png = (w, h) => {
    const b = Buffer.alloc(33);
    Buffer.from([0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a]).copy(b, 0);
    b.writeUInt32BE(13, 8); b.write('IHDR', 12, 'latin1'); b.writeUInt32BE(w, 16); b.writeUInt32BE(h, 20);
    return b.toString('base64');
  };
  assert.deepEqual(imageSize(png(640, 480)), { type: 'png', w: 640, h: 480 });
  // GIF: every frame must lie within the logical screen the header declares
  const gifOf = (sw, sh, frames, { end = true } = {}) => {
    const b = [], p = (...a) => b.push(...a), u = (v) => p(v & 255, v >> 8);
    p(...Buffer.from('GIF89a')); u(sw); u(sh); p(0x80, 0, 0); p(0, 0, 0, 255, 255, 255);
    p(0x21, 0xf9, 4, 0, 0, 0, 0, 0);
    for (const [l, t, w, h] of frames) { p(0x2c); u(l); u(t); u(w); u(h); p(0); p(2, 2, 0x4c, 0x01, 0); }
    if (end) p(0x3b);
    return Buffer.from(b).toString('base64');
  };
  assert.deepEqual(imageSize(gifOf(800, 600, [[0, 0, 800, 600], [10, 10, 20, 20]])), { type: 'gif', w: 800, h: 600 });
  assert.equal(imageSize(gifOf(4, 4, [[0, 0, 4, 4], [0, 0, 60000, 60000]])), null, 'a later frame larger than the screen');
  assert.equal(imageSize(gifOf(4, 4, [[3, 0, 2, 1]])), null, 'a frame past the edge');
  assert.equal(imageSize(gifOf(4, 4, [[0, 0, 4, 4]], { end: false })), null, 'an unterminated stream');
  assert.equal(imageSize(gifOf(4, 4, [])), null, 'no frame');
  assert.equal(imageSize(gifOf(4, 4, Array.from({ length: LIMITS.gifFrames + 1 }, () => [0, 0, 4, 4]))), null, 'too many frames');
  assert.throws(() => validateJob({ ticket: 't', key: 'abcdef01', width: 64, height: 64, images: { k: gifOf(4, 4, [[0, 0, 4, 4], [0, 0, 60000, 60000]]) } }), /PNG, JPEG, GIF or WebP/);
  // JPEG: SOI, an APP0 segment, then SOF0 with 300x200
  const jpeg = Buffer.from([0xff, 0xd8, 0xff, 0xe0, 0x00, 0x04, 0x00, 0x00, 0xff, 0xc0, 0x00, 0x11, 0x08, 0x00, 0xc8, 0x01, 0x2c, 0x03, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]).toString('base64');
  assert.deepEqual(imageSize(jpeg), { type: 'jpeg', w: 300, h: 200 });
  const vp8x = Buffer.alloc(32); vp8x.write('RIFF', 0, 'latin1'); vp8x.write('WEBPVP8X', 8, 'latin1'); vp8x.writeUIntLE(1023, 24, 3); vp8x.writeUIntLE(511, 27, 3);
  assert.deepEqual(imageSize(vp8x.toString('base64')), { type: 'webp', w: 1024, h: 512 });
  assert.equal(imageSize(Buffer.from('<svg/>').toString('base64')), null);
  const base = { ticket: 't', key: 'abcdef01', width: 64, height: 64 };
  // a tiny file that declares 60000x60000: refused from the header alone
  assert.throws(() => validateJob({ ...base, images: { k: png(60000, 60000) } }), /too large/);
  assert.throws(() => validateJob({ ...base, images: { k: png(8000, 8000) } }), /too large/, 'pixel budget');
  assert.throws(() => validateJob({ ...base, inputId: '1', inputs: { object: png(4096, 16) } }), /too large/);
  assert.throws(() => validateJob({ ...base, images: { k: Buffer.from('<svg/>').toString('base64') } }), /PNG, JPEG, GIF or WebP/);
  const ok = validateJob({ ...base, inputId: '1', inputs: { object: png(512, 256) }, images: { k: png(4000, 4000) } });
  assert.deepEqual(ok.sizes, { object: [512, 256], 'img:k': [4000, 4000] });
  assert.ok(4000 * 4000 <= LIMITS.pixels);
});

test('the jail exposes no home, display, session or network', () => {
  const { jailScript } = require('../custom.cjs');
  const s = jailScript('/usr/lib/chromium/chromium', '/usr/lib/chromium/vk_swiftshader_icd.json');
  for (const flag of ['--unshare-user', '--unshare-net', '--unshare-pid', '--unshare-ipc', '--clearenv', '--die-with-parent', '--tmpfs /home', '--tmpfs /tmp', '--ro-bind /usr /usr']) {
    assert.ok(s.includes(flag), flag);
  }
  assert.ok(!/--(ro-)?bind(-try)? \/(run|home\/user|root|var)\b/.test(s), 'no host home, /run or /var');
  assert.ok(!/WAYLAND|DISPLAY|DBUS|XDG_RUNTIME/.test(s));
  // nothing of the host is bound writable, and nothing is built from the arguments
  assert.ok(!/(^|\s)--bind(-try)?\s/.test(s), 'no writable bind');
  assert.ok(!/\$binds|\$a\b|\$d\b|user-data-dir/.test(s), 'no argument interpolation');
});

test('browser arguments reach Chromium verbatim and never become jail options', () => {
  const { jailScript } = require('../custom.cjs');
  const os = require('node:os'), fs = require('node:fs'), path = require('node:path'), { execFileSync } = require('node:child_process');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'p15-jail-test-'));
  try {
    // a stand-in bwrap that prints its argv, one per line
    const fake = path.join(dir, 'bwrap');
    fs.writeFileSync(fake, '#!/bin/sh\nfor a in "$@"; do printf "%s\\n" "$a"; done\n', { mode: 0o700 });
    const script = path.join(dir, 'jail');
    fs.writeFileSync(script, jailScript("/opt/odd dir/chro'mium", '/x/icd.json', fake), { mode: 0o700 });
    const hostile = ['--user-data-dir=/tmp/x y', '--user-data-dir=/home/someone', "a'b", '$(touch ' + path.join(dir, 'pwned') + ')', '--bind', '/', '/', '`id`'];
    const out = execFileSync(script, hostile, { encoding: 'utf8', env: { PATH: '/usr/bin:/bin' } }).split('\n').slice(0, -1);
    const at = out.indexOf("/opt/odd dir/chro'mium");
    assert.ok(at > 0, 'the binary, quoted');
    assert.deepEqual(out.slice(at + 1), hostile, 'the arguments, verbatim, after the binary');
    const opts = out.slice(0, at);
    assert.ok(!opts.includes('--bind') && !opts.includes('--bind-try'), 'no writable bind among the jail options');
    assert.ok(!opts.some((a) => a.includes('/tmp/x y') || a === '/home/someone'), 'no profile path reaches bwrap');
    assert.equal(fs.existsSync(path.join(dir, 'pwned')), false, 'nothing is evaluated');
  } finally {
    fs.rmSync(dir, { recursive: true, force: true });
  }
});

test('where the jail cannot start (no nested user namespaces) shaders stay off', { skip: !available && 'Playwright not installed', timeout: 30000 }, async () => {
  const os = require('node:os'), fs = require('node:fs'), path = require('node:path');
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'p15-nouserns-'));
  const fake = path.join(dir, 'bwrap');
  fs.writeFileSync(fake, '#!/bin/sh\necho "bwrap: setting up uid map: Permission denied" >&2\nexit 1\n', { mode: 0o700 });
  const custom = createCustom({ bwrap: fake, frameTimeoutMs: 1500, compileTimeoutMs: 8000 });
  try {
    const job = { ticket: 't1', key: 'abcd0001', source: 'void main(){ gl_FragColor = vec4(1.); }', width: 16, height: 16 };
    await assert.rejects(custom.frame(job), /stay off: the isolated renderer could not start/);
    await assert.rejects(custom.frame({ ...job, ticket: 't2' }), /stay off/, 'and again: no fallback');
    const ours = () => fs.readdirSync('/proc').filter((x) => /^\d+$/.test(x)).filter((p) => {
      try { return fs.readFileSync('/proc/' + p + '/cmdline', 'latin1').includes('--design-lab-custom='); } catch { return false; }
    });
    // (the failed jail's shell may take a moment to exit)
    for (let i = 0; i < 20 && ours().length; i++) await new Promise((r) => setTimeout(r, 50));
    assert.equal(ours().length, 0, 'no browser runs');
    assert.equal(custom.sandbox() ?? null, null, 'no sandbox report: nothing ran');
  } finally {
    await custom.close();
    fs.rmSync(dir, { recursive: true, force: true });
  }
});
