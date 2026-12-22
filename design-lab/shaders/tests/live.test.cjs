'use strict';
// live.cjs: validation and lifecycle with a fake browser (always run), then the real headless
// gallery (needs the gallery file and Chromium; skipped otherwise or with SHADER_SKIP_BROWSER).
const test = require('node:test');
const assert = require('node:assert/strict');
const fs = require('fs');
const crypto = require('crypto');
const { EventEmitter } = require('events');
const { createLive, validateJob, ratioFor, LiveError } = require('../live.cjs');
const { DEFAULT_GALLERY } = require('../lib/args.cjs');
const driver = require('../lib/page-driver.cjs');
const png = require('../lib/png.cjs');

const gallery = process.env.PEN_SHADER_GALLERY || DEFAULT_GALLERY;
const browserSkip = !fs.existsSync(gallery) ? 'gallery not found: ' + gallery : process.env.SHADER_SKIP_BROWSER ? 'SHADER_SKIP_BROWSER set' : false;
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));
const sha = (b64) => crypto.createHash('sha256').update(b64).digest('hex');

// JPEG width/height from the first SOFn marker.
function jpegSize(buf) {
  assert.equal(buf.readUInt16BE(0), 0xffd8, 'JPEG magic');
  let i = 2;
  while (i < buf.length) {
    if (buf[i] !== 0xff) { i++; continue; }
    const m = buf[i + 1];
    if (m >= 0xc0 && m <= 0xcf && m !== 0xc4 && m !== 0xc8 && m !== 0xcc) return [buf.readUInt16BE(i + 7), buf.readUInt16BE(i + 5)];
    i += 2 + buf.readUInt16BE(i + 2);
  }
  throw new Error('no SOF marker');
}
function imageInfo(b64) {
  const buf = Buffer.from(b64, 'base64');
  if (buf[0] === 0x89) { const h = png.readHeader(buf); return { type: 'png', size: [h.width, h.height], bytes: buf.length }; }
  return { type: 'jpeg', size: jpegSize(buf), bytes: buf.length };
}

// --- validation ---

test('validateJob normalizes defaults and rejects bad input', () => {
  const j = validateJob({ ticket: 't', id: 'aurora', time: 1.5 });
  assert.deepEqual(j, { ticket: 't', id: 'aurora', time: 1.5, preset: null, uniforms: null, text: 'Aa', width: 384, height: 216 });
  assert.deepEqual(validateJob({ ticket: 't', id: 'a', time: 0, uniforms: '{"u_b": [1,2], "u_a": "#ff8800"}' }).uniforms, { u_a: '#ff8800', u_b: [1, 2] });
  assert.equal(validateJob({ ticket: 't', id: 'a', time: 0, text: '   ' }).text, 'Aa');
  assert.equal(validateJob({ ticket: 't', id: 'a', time: 0, preset: 3 }).preset, 3);
  const bads = [
    null, [], { id: 'aurora', time: 0 }, { ticket: '', id: 'aurora' }, { ticket: 'x'.repeat(200), id: 'aurora' },
    { ticket: 't', id: '../x' }, { ticket: 't', id: 'Aurora' }, { ticket: 't', id: 'a'.repeat(90) },
    { ticket: 't', id: 'a', time: -1 }, { ticket: 't', id: 'a', time: NaN }, { ticket: 't', id: 'a', time: '1' }, { ticket: 't', id: 'a', time: 1e9 },
    { ticket: 't', id: 'a', preset: 0 }, { ticket: 't', id: 'a', preset: 1.5 }, { ticket: 't', id: 'a', preset: '1' },
    { ticket: 't', id: 'a', uniforms: '{' }, { ticket: 't', id: 'a', uniforms: '[1]' }, { ticket: 't', id: 'a', uniforms: { u_a: 1 } },
    { ticket: 't', id: 'a', uniforms: '{"x": 1}' }, { ticket: 't', id: 'a', uniforms: '{"u_a": "red"}' }, { ticket: 't', id: 'a', uniforms: '{"u_a": [1,2,3,4,5]}' },
    { ticket: 't', id: 'a', uniforms: '{"u_a": ' + '1'.repeat(5000) + '}' }, { ticket: 't', id: 'a', uniforms: '{"u_a": 1e300}' },
    { ticket: 't', id: 'a', text: 'a\nb' }, { ticket: 't', id: 'a', text: 'x'.repeat(65) }, { ticket: 't', id: 'a', text: 5 },
    { ticket: 't', id: 'a', width: 4096 }, { ticket: 't', id: 'a', width: 8 }, { ticket: 't', id: 'a', height: 100.5 }, { ticket: 't', id: 'a', height: '216' },
  ];
  for (const b of bads) assert.throws(() => validateJob(b), LiveError, JSON.stringify(b));
});

test('ratioFor keeps the gallery 2x and grows for large outputs', () => {
  assert.equal(ratioFor(384, 216), 2);
  assert.equal(ratioFor(768, 432), 2);
  assert.equal(ratioFor(960, 540), 2.5);
  assert.equal(ratioFor(16, 540), 2.5);
});

// --- lifecycle with a fake browser ---

function fakeOpen(state) {
  return async () => {
    state.launches = (state.launches || 0) + 1;
    if (state.failLaunch) { state.failLaunch--; throw new Error('launch failed'); }
    const browser = new EventEmitter();
    const page = new EventEmitter();
    const g = { browser, page, blocked: [], closed: false, close: async () => { g.closed = true; browser.emit('disconnected'); } };
    page.evaluate = async (fn, arg) => {
      if (g.closed) throw new Error('Target closed');
      if (fn === driver.listShaders) return [{ id: 'aurora', kind: 'Procedural', presets: [{}, {}], usesText: false }, { id: 'mask', kind: 'Shape', presets: [], usesText: true }];
      if (fn === driver.setupShader) { (state.setups ||= []).push(arg); return arg.uniforms && arg.uniforms.u_bad ? { error: 'bad --uniforms: u_bad is not a uniform of aurora' } : { error: null }; }
      if (fn.name === 'pagePrepare') return { lost: false };
      if (fn.name === 'pageContextLost') return false;
      if (fn.name === 'pageFrame') {
        if (state.hang) { state.hang--; return new Promise(() => {}); }
        if (state.lose) { state.lose--; return { lost: true }; }
        if (state.throwOnce) { state.throwOnce--; throw new Error('Execution context was destroyed'); }
        (state.frames ||= []).push(arg);
        return { url: (arg.png ? 'data:image/png;base64,' : 'data:image/jpeg;base64,') + Buffer.from(`${arg.t}`).toString('base64') };
      }
      throw new Error('unexpected page function ' + fn.name);
    };
    state.g = g;
    return g;
  };
}

test('compiles once per shader state and draws every frame', async () => {
  const st = {};
  const live = createLive({ openGallery: fakeOpen(st), idleMs: 60000 });
  try {
    for (let k = 0; k < 5; k++) {
      const r = await live.frame({ ticket: 'k' + k, id: 'aurora', time: k / 30 });
      assert.equal(r.ticket, 'k' + k);
      assert.equal(Buffer.from(r.base64, 'base64').toString(), String(k / 30));
    }
    assert.equal(st.launches, 1);
    assert.equal(st.setups.length, 1);
    await live.frame({ ticket: 'p', id: 'aurora', time: 0, preset: 2 });
    await live.frame({ ticket: 'u', id: 'aurora', time: 0, preset: 2, uniforms: '{"u_a":1}' });
    await live.frame({ ticket: 'u2', id: 'aurora', time: 1, preset: 2, uniforms: '{ "u_a" : 1 }' }); // same state
    await live.frame({ ticket: 'm', id: 'mask', time: 0, text: 'Hi' });
    await live.frame({ ticket: 'a', id: 'aurora', time: 0, text: 'ignored for non-text shaders' });
    await live.frame({ ticket: 'a2', id: 'aurora', time: 0, text: 'still ignored' });
    assert.deepEqual(st.setups.map((s) => [s.id, s.preset, s.text]), [['aurora', null, 'Aa'], ['aurora', 2, 'Aa'], ['aurora', 2, 'Aa'], ['mask', null, 'Hi'], ['aurora', null, 'Aa']]);
    assert.equal(st.frames.at(-3).png, true, 'Shape shaders are encoded as PNG');
    await assert.rejects(live.frame({ ticket: 'x', id: 'nope', time: 0 }), /unknown shader id/);
    await assert.rejects(live.frame({ ticket: 'x', id: 'aurora', time: 0, preset: 3 }), /unknown preset/);
    await assert.rejects(live.frame({ ticket: 'x', id: 'aurora', time: 0, uniforms: '{"u_bad":1}' }), (e) => e instanceof LiveError && /bad uniforms/.test(e.stderr));
    await live.frame({ ticket: 'y', id: 'aurora', time: 0, uniforms: '{"u_bad":1}' }).catch(() => {});
    assert.equal(st.setups.at(-1).uniforms.u_bad, 1, 'a failed setup is retried, not cached');
    assert.equal(st.launches, 1, 'validation errors keep the browser');
  } finally { await live.close(); }
  assert.ok(st.g.closed);
});

test('serializes concurrent frames in order and caps the queue', async () => {
  const st = {};
  const live = createLive({ openGallery: fakeOpen(st), idleMs: 60000 });
  try {
    const all = await Promise.all(Array.from({ length: 6 }, (_, k) => live.frame({ ticket: 'c' + k, id: 'aurora', time: k })));
    assert.deepEqual(all.map((r) => r.ticket), ['c0', 'c1', 'c2', 'c3', 'c4', 'c5']);
    assert.equal(st.launches, 1);
    const many = Array.from({ length: 20 }, (_, k) => live.frame({ ticket: 'q' + k, id: 'aurora', time: k }).then(() => 'ok', (e) => e.message));
    const res = await Promise.all(many);
    assert.equal(res.filter((x) => x === 'ok').length, 16);
    assert.ok(res.includes('renderer busy'));
  } finally { await live.close(); }
});

test('disposes after idle and relaunches on the next frame', async () => {
  const st = {};
  const live = createLive({ openGallery: fakeOpen(st), idleMs: 80 });
  try {
    await live.frame({ ticket: 'a', id: 'aurora', time: 0 });
    assert.equal(live.stats().open, true);
    await sleep(200);
    assert.equal(live.stats().open, false);
    assert.ok(st.g.closed);
    await live.frame({ ticket: 'b', id: 'aurora', time: 1 });
    assert.equal(st.launches, 2);
    assert.equal(st.setups.length, 2, 'state is set up again in the new page');
  } finally { await live.close(); }
});

test('recovers from a lost context, a closed browser, a thrown evaluate and a hung draw', async () => {
  const st = {};
  const live = createLive({ openGallery: fakeOpen(st), idleMs: 60000, frameTimeoutMs: 100 });
  try {
    await live.frame({ ticket: 'a', id: 'aurora', time: 0 });
    st.lose = 1;
    assert.equal((await live.frame({ ticket: 'b', id: 'aurora', time: 1 })).ticket, 'b');
    await st.g.close(); // browser went away behind our back
    assert.equal((await live.frame({ ticket: 'c', id: 'aurora', time: 2 })).ticket, 'c');
    st.throwOnce = 1;
    assert.equal((await live.frame({ ticket: 'd', id: 'aurora', time: 3 })).ticket, 'd');
    st.hang = 1;
    assert.equal((await live.frame({ ticket: 'e', id: 'aurora', time: 4 })).ticket, 'e');
    assert.equal(st.launches, 5);
    assert.equal(live.stats().recoveries, 3, 'the closed browser is noticed before drawing, not as a failure');
    st.lose = 2; // fails again after the restart: give up with a fixed message
    await assert.rejects(live.frame({ ticket: 'f', id: 'aurora', time: 5 }), (e) => e instanceof LiveError && e.stderr === 'Could not render this shader');
    st.failLaunch = 2;
    await assert.rejects(live.frame({ ticket: 'g', id: 'aurora', time: 6 }), /Could not render/);
    assert.equal((await live.frame({ ticket: 'h', id: 'aurora', time: 7 })).ticket, 'h', 'healthy again afterwards');
  } finally { await live.close(); }
  await assert.rejects(live.frame({ ticket: 'z', id: 'aurora', time: 0 }), /closed/);
});

// --- the real gallery ---

test('headless gallery: animated frames, switching, presets, uniforms, text, speed, recovery', { skip: browserSkip, timeout: 600000 }, async (t) => {
  const logs = [];
  const live = createLive({ gallery, idleMs: 60000, log: (m) => logs.push(m) });
  const f = (job) => live.frame({ ticket: 'x', ...job });
  try {
    const t0 = Date.now();
    const a0 = await f({ id: 'aurora', time: 0.5 });
    const firstMs = Date.now() - t0;
    const info = imageInfo(a0.base64);
    assert.equal(info.type, 'jpeg');
    assert.deepEqual(info.size, [384, 216]);
    const s = live._session();
    const meta = s.kinds.get('aurora');
    assert.ok(meta.motion, 'aurora animates');

    await t.test('frames change with time and repeat exactly at the same time', async () => {
      const a1 = await f({ id: 'aurora', time: 1.5 });
      const a2 = await f({ id: 'aurora', time: 2.5 });
      const again = await f({ id: 'aurora', time: 0.5 });
      assert.equal(new Set([a0, a1, a2].map((r) => sha(r.base64))).size, 3);
      assert.equal(sha(again.base64), sha(a0.base64));
    });

    await t.test('switching shaders draws the right program and comes back unchanged', async () => {
      // Not aurora-background: the gallery ships it with aurora's source.
      const other = s.kinds.get('color-field') || [...s.kinds.values()].find((m) => !m.id.startsWith('aurora') && m.kind === 'Procedural' && m.motion);
      const o = await f({ id: other.id, time: 0.5 });
      assert.notEqual(sha(o.base64), sha(a0.base64));
      const back = await f({ id: 'aurora', time: 0.5 });
      assert.equal(sha(back.base64), sha(a0.base64));
      const o2 = await f({ id: other.id, time: 0.5 });
      assert.equal(sha(o2.base64), sha(o.base64));
    });

    await t.test('presets and uniforms change the picture; bad uniforms are refused', async () => {
      assert.ok(meta.presets.length >= 2);
      const p1 = await f({ id: 'aurora', time: 0.5, preset: 1 });
      const p2 = await f({ id: 'aurora', time: 0.5, preset: 2 });
      assert.notEqual(sha(p1.base64), sha(p2.base64));
      const u = await f({ id: 'aurora', time: 0.5, uniforms: '{"u_color1":"#ff0000"}' });
      assert.notEqual(sha(u.base64), sha(a0.base64));
      await assert.rejects(f({ id: 'aurora', time: 0.5, uniforms: '{"u_nope":1}' }), /bad uniforms: u_nope is not a uniform/);
      await assert.rejects(f({ id: 'aurora', time: 0.5, uniforms: '{"u_time":1}' }), /set by the renderer/);
      await assert.rejects(f({ id: 'aurora', time: 0, preset: meta.presets.length + 1 }), /unknown preset/);
      assert.equal(sha((await f({ id: 'aurora', time: 0.5 })).base64), sha(a0.base64));
    });

    await t.test('text mask shaders return transparent PNGs that follow the text', async () => {
      const mask = [...s.kinds.values()].find((m) => m.kind === 'Shape');
      const hi = await f({ id: mask.id, time: 0.5, text: 'Hi' });
      const zr = await f({ id: mask.id, time: 0.5, text: 'Zeron' });
      assert.equal(imageInfo(hi.base64).type, 'png');
      assert.deepEqual(imageInfo(hi.base64).size, [384, 216]);
      assert.notEqual(sha(hi.base64), sha(zr.base64));
      const lettering = await f({ id: 'aurora', time: 0.5, text: 'Lab', glyph:true });
      assert.equal(imageInfo(lettering.base64).type, 'png');
      const area = await s.g.page.evaluate(() => {
        const a = window.__live.x.getImageData(0,0,384,216).data;
        let visible = 0;
        for (let i=3;i<a.length;i+=4) if (a[i]>127) visible++;
        return visible/(384*216);
      });
      assert.ok(area>0.1 && area<0.8, 'masked letter area '+area);
    });

    await t.test('chrome lettering animates and survives switching masks', async () => {
      const job = {id:'chrome-pro', text:'Friday.', time:0.5};
      const frame = sha((await f(job)).base64);
      assert.notEqual(frame, sha((await f({...job, time:1.5})).base64));
      assert.notEqual(frame, sha((await f({...job, text:'Saturday.'})).base64));
      assert.equal(frame, sha((await f(job)).base64));
    });

    await t.test('one-shot native fields are stable and leave active GL bindings untouched', async () => {
      const live = {id:'chrome-pro',text:'Friday',time:1.5};
      const prior = await f(live);
      const first = await f({...live,field:true});
      assert.equal(imageInfo(first.base64).type,'png');
      assert.notEqual(sha(prior.base64),sha(first.base64));
      assert.equal(sha(first.base64),sha((await f({...live,time:3,field:true})).base64));
      const glyph = await f({...live,field:true,glyph:true});
      assert.ok(imageInfo(glyph.base64).size[1]<imageInfo(first.base64).size[1]);
      assert.notEqual(sha(first.base64),sha((await f({...live,field:true,text:'Tuesday'})).base64));
      assert.equal(sha(prior.base64),sha((await f(live)).base64));
    });

    await t.test('native contour masks sharpen zoomed text and preserve legacy layout', async () => {
      const job = {id:'chrome-pro', field:true, time:0, text:'Fixed by Friday.'};
      for (const glyph of [false, true]) {
        const plain = await f({...job,glyph});
        const encoded = await f({...job,glyph,contour:true});
        assert.equal(plain.contour,undefined);
        assert.equal(encoded.contour,true);
        assert.deepEqual(imageInfo(encoded.base64).size,imageInfo(plain.base64).size);
        assert.ok(encoded.base64.length < 3000000);
        const stats = await s.g.page.evaluate(async (sources) => {
          const result=[];
          for(const src of sources) {
            const mask = new Image();
            mask.src='data:image/png;base64,'+src;
            await mask.decode();
            const canvas = document.createElement('canvas');
            canvas.width=mask.width; canvas.height=mask.height;
            const g=canvas.getContext('2d');
            g.drawImage(mask,0,0);
            const rgba=g.getImageData(0,0,mask.width,mask.height).data;
            let partial=0, ink=0, rim=0;
            for(let i=0;i<rgba.length;i+=4) {
              const a=rgba[i+3];
              if(a>0 && a<255) partial++;
              if(a>=128) ink++;
              if(a===255) rim=Math.max(rim,rgba[i]);
            }
            result.push({partial,ink,rim});
          }
          return result;
        },[plain.base64,encoded.base64]);
        const [flat,ramp]=stats;
        assert.ok(ramp.partial>flat.partial*1.5,'continuous coverage around the contour');
        assert.ok(Math.abs(ramp.ink/flat.ink-1)<0.01,'stable outline');
        assert.ok(ramp.rim>flat.rim,'more depth levels for narrow bevels');
      }
    });

    await t.test('frost requires and samples the board, never the demo', async () => {
      await assert.rejects(f({id:'frost', time:0}), /backdrop/);
      for (const [i, color] of ['red','lime'].entries()) {
        const input = await s.g.page.evaluate(color => {
          const c = document.createElement('canvas'), ctx = c.getContext('2d');
          ctx.fillStyle = color;
          ctx.fillRect(0,0,c.width,c.height);
          return c.toDataURL().split(',')[1];
        }, color);
        const job = {id:'frost', time:0.2, inputId:'99-'+i};
        const first = await f({...job,input});
        assert.equal(sha(first.base64), sha((await f(job)).base64));
        const pixel = await s.g.page.evaluate(() => Array.from(window.__live.x.getImageData(192,108,1,1).data));
        assert.ok(pixel[i] > pixel[1-i]+80, pixel.join(','));
      }
    });

    await t.test('other sizes are cropped from the 16:9 frame', async () => {
      assert.deepEqual(imageInfo((await f({ id: 'aurora', time: 0.5, width: 256, height: 256 })).base64).size, [256, 256]);
      assert.deepEqual(imageInfo((await f({ id: 'aurora', time: 0.5, width: 960, height: 540 })).base64).size, [960, 540]);
    });

    await t.test('continuous animation speed', async () => {
      const N = 60;
      const sizes = [];
      const start = Date.now();
      for (let k = 0; k < N; k++) sizes.push(imageInfo((await f({ id: 'aurora', time: 3 + k / 30 })).base64).bytes);
      const ms = (Date.now() - start) / N;
      const mask = [...s.kinds.values()].find((m) => m.kind === 'Shape');
      await f({ id: mask.id, time: 0, text: 'Aa' });
      const mStart = Date.now();
      for (let k = 0; k < 20; k++) await f({ id: mask.id, time: k / 30, text: 'Aa' });
      const maskMs = (Date.now() - mStart) / 20;
      const sw = /swiftshader/i.test(s.g.info.renderer || '');
      t.diagnostic(`renderer ${s.g.info.renderer}; first frame ${firstMs} ms (launch+compile); aurora ${ms.toFixed(1)} ms/frame (${(1000 / ms).toFixed(1)} fps), ${Math.round(sizes.reduce((a, b) => a + b) / N)} B avg; mask PNG ${maskMs.toFixed(1)} ms/frame`);
      assert.ok(ms < (sw ? 2000 : 150), `aurora ${ms} ms/frame`);
      assert.equal(live.stats().launches, 1);
    });

    await t.test('recovers from a lost WebGL context and a killed browser', async () => {
      assert.equal(await live._loseContext(), true);
      const r1 = await f({ id: 'aurora', time: 0.5 });
      assert.equal(sha(r1.base64), sha(a0.base64));
      await live._session().g.browser.close();
      const r2 = await f({ id: 'aurora', time: 0.5 });
      assert.equal(sha(r2.base64), sha(a0.base64));
      assert.equal(live.stats().launches, 3);
      assert.deepEqual(live._session().g.blocked, [], 'no outbound requests');
    });
  } finally {
    await live.close();
  }
  assert.equal(live.stats().open, false);
});

test('headless gallery: closes after idle and reopens', { skip: browserSkip, timeout: 300000 }, async () => {
  const live = createLive({ gallery, idleMs: 500 });
  try {
    await live.frame({ ticket: 'a', id: 'aurora', time: 0 });
    const g = live._session().g;
    await sleep(1200);
    assert.equal(live.stats().open, false);
    assert.equal(g.browser.isConnected(), false, 'browser process closed');
    const r = await live.frame({ ticket: 'b', id: 'aurora', time: 1 });
    assert.equal(r.ticket, 'b');
    assert.equal(live.stats().launches, 2);
  } finally { await live.close(); }
});
