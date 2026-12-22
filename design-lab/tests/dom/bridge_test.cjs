// DOM bridge in headless Chromium on the local fixture.
//   node design-lab/tests/dom/bridge_test.cjs [--write]
// --write refreshes tests/dom/fixture_capture.json (used by dom_import_test.luau).
// Env: PLAYWRIGHT_CORE (module path), CHROMIUM (executable), BRIDGE_FILE (a compacted copy).
const path = require('path');
const fs = require('fs');
const { chromium } = require(process.env.PLAYWRIGHT_CORE || '/usr/lib/node_modules/@playwright/cli/node_modules/playwright-core');
const Launch = require('../../dom_bridge/launch.cjs');

const HERE = __dirname;
const BRIDGE = fs.readFileSync(process.env.BRIDGE_FILE || path.join(HERE, '../../dom_bridge/bridge.js'), 'utf8');
let passed = 0, failed = 0;
const test = async (name, fn) => {
  try { await fn(); passed++; console.log('ok   ' + name); } catch (e) { failed++; console.log('FAIL ' + name + ': ' + (e && e.stack || e)); }
};
const eq = (a, b, what) => { if (a !== b) throw new Error(`${what || 'value'}: expected ${JSON.stringify(b)}, got ${JSON.stringify(a)}`); };
const ok = (v, what) => { if (!v) throw new Error(what || 'expected truthy'); };
const near = (a, b, tol, what) => { if (typeof a !== 'number' || Math.abs(a - b) > tol) throw new Error(`${what}: expected ~${b}, got ${a}`); };
const find = (n, pred) => { if (pred(n)) return n; for (const c of n.children || []) { const f = find(c, pred); if (f) return f; } return null; };
const all = (n, pred, out = []) => { if (pred(n)) out.push(n); for (const c of n.children || []) all(c, pred, out); return out; };

(async () => {
  const browser = await chromium.launch(Launch.launchOptions({ args: Launch.OFFLINE_ARGS }));
  const page = await browser.newPage({ viewport: { width: 900, height: 700 } });
  await page.goto('file://' + path.join(HERE, 'fixture.html'));
  await page.addScriptTag({ content: BRIDGE });
  const call = (a) => page.evaluate((x) => window.__zeronDom.call(x), a);

  await test('launch: the browser binary, a private env, no flags of the person', async () => {
    const exe = Launch.chromiumPath();
    ok(!exe || !Launch.isScript(exe), 'not a wrapper script: ' + exe);
    const env = Launch.browserEnv();
    ok(env.HOME !== require('os').homedir() && !env.DISPLAY && !env.WAYLAND_DISPLAY && !env.DBUS_SESSION_BUS_ADDRESS, 'allowlisted env');
    const v = await browser.newPage();
    try {
      await v.goto('chrome://version');
      const cmd = await v.evaluate(() => (document.querySelector('#command_line') || {}).textContent || '');
      ok(cmd.length > 0 && !/load-extension/.test(cmd), 'no extension flags from the person');
      ok(!cmd.includes(require('os').homedir() + '/.config'), 'no profile under the real HOME');
    } finally { await v.close(); }
  });

  await test('ping and idempotent injection', async () => {
    await page.addScriptTag({ content: BRIDGE });
    const r = await call({ fn: 'ping' });
    eq(r.ok, true); eq(r.title, 'Northwind Fixture');
  });

  await test('colour normalization incl. oklch and alpha', async () => {
    eq(await page.evaluate(() => window.__zeronDom._color('rgb(255, 0, 0)')), '#FF0000');
    eq(await page.evaluate(() => window.__zeronDom._color('rgba(0, 0, 0, 0.25)')), '#00000040');
    eq(await page.evaluate(() => window.__zeronDom._color('rgba(0, 0, 0, 0)')), null);
    const ok1 = await page.evaluate(() => window.__zeronDom._color('oklch(0.6 0.2 30)'));
    ok(/^#[0-9A-F]{6}$/.test(ok1), 'oklch -> hex ' + ok1);
  });

  await test('gradient parsing', async () => {
    const g = await page.evaluate(() => window.__zeronDom._gradient('linear-gradient(to right, rgb(255, 0, 0), rgb(0, 255, 0) 30%, rgb(0, 0, 255))'));
    eq(g.gradientType, 'linear'); eq(g.angle, 90); eq(g.colors.length, 3); eq(g.colors[1].position, 0.3); eq(g.colors[2].position, 1);
    const r = await page.evaluate(() => window.__zeronDom._gradient('radial-gradient(circle at 25% 75%, red, blue)'));
    eq(r.gradientType, 'radial'); eq(r.center.x, 0.25); eq(r.center.y, 0.75);
  });

  await test('url scrubbing', async () => {
    const u = await page.evaluate(() => window.__zeronDom._scrubUrl('https://u:p@example.com/a?token=xyz&plan=team#access_token=abc'));
    ok(!u.includes('xyz') && !u.includes('u:p') && !u.includes('abc') && u.includes('plan=team'), u);
  });

  await test('inspect: component, box model, typography, copied css', async () => {
    const i = await call({ fn: 'inspect', selector: '#plan-team' });
    eq(i.component, 'PlanCard'); eq(i.tag, 'article'); eq(i.classes[0], 'card');
    eq(i.box.width, 200); eq(i.box.height, 120); eq(i.box.padding[0], 16); eq(i.box.border[0], 2);
    eq(i.borders.radius[0], 14); eq(i.shadow[0].blur, 24); eq(i.shadow[0].spread, -4); eq(i.shadow[0].color, '#00000040');
    eq(i.layout.display, 'block'); ok(i.css.includes('border-radius: 14px;'), i.css); ok(i.css.includes('linear-gradient'), 'gradient in css');
    eq(i.selector, '#plan-team');
    const h = await call({ fn: 'inspect', selector: 'header' });
    eq(h.layout.display, 'flex'); eq(h.layout.gap, '16px'); eq(h.fill.color, '#0F766E');
    const bad = await call({ fn: 'inspect', selector: '#nope' });
    eq(bad.error, 'Element not found');
    const inv = await call({ fn: 'inspect', selector: '##' });
    eq(inv.error, 'Invalid selector');
  });

  await test('refs stay stable across calls', async () => {
    const a = await call({ fn: 'inspect', selector: '#plan-solo' });
    const b = await call({ fn: 'inspect', ref: a.ref });
    eq(b.ref, a.ref); eq(b.selector, '#plan-solo');
  });

  await test('measure between siblings and nested', async () => {
    const m = await call({ fn: 'measure', a: { selector: '#plan-team' }, b: { selector: '#plan-solo' } });
    eq(m.relation, 'beside'); eq(m.horizontal, 20); eq(m.vertical, 0); eq(m.lines.length, 1);
    const n = await call({ fn: 'measure', a: { selector: '#plan-team span' }, b: { selector: '#plan-team' } });
    eq(n.relation, 'inside'); eq(n.top, 18); eq(n.left, 18);
  });

  let cap;
  await test('capture page: structure, styles, text, images, svg, privacy', async () => {
    cap = await call({ fn: 'capture', scope: 'page', post: false });
    eq(cap.format, 'zeron-dom-capture/1'); eq(cap.scope, 'page'); ok(cap.nodes > 20, 'nodes ' + cap.nodes);
    eq(cap.viewport.width, 900);
    const team = find(cap.root, (n) => n.htmlId === 'plan-team');
    ok(team, 'card captured'); eq(team.component, 'PlanCard');
    eq(team.style.layers[0].type, 'gradient'); eq(team.style.layers[0].angle, 90);
    eq(team.style.border.width[0], 2); eq(team.style.radius[0], 14); eq(team.style.shadow[0].y, 8);
    const solo = find(cap.root, (n) => n.htmlId === 'plan-solo');
    ok(/^#[0-9A-F]{6}$/.test(solo.style.background), 'oklch bg ' + solo.style.background);
    eq(solo.style.border.width[2], 3); eq(solo.style.border.style[2], 'dashed'); eq(solo.style.border.width[0], 0);
    const h1 = find(cap.root, (n) => n.kind === 'text' && /GROCERIES/.test(n.text.content));
    ok(h1, 'uppercase transform applied'); eq(h1.text.font.size, 40); eq(h1.text.font.lineHeight, 48); eq(h1.text.font.letterSpacing, -1);
    // mixed paragraph: split into runs and lines
    const runs = all(cap.root, (n) => n.kind === 'text' && /like|meals|Tell/.test(n.text.content));
    ok(runs.length >= 3, 'mixed runs ' + runs.length);
    const strong = runs.find((n) => /what you like/.test(n.text.content));
    eq(strong.text.font.weight, 700);
    const badge = find(cap.root, (n) => n.htmlId === 'badge');
    near(badge.rotation, 30, 0.1, 'rotation'); eq(badge.box.width, 60);
    const clipper = find(cap.root, (n) => n.htmlId === 'clipper');
    eq(clipper.style.clip, true);
    const svg = find(cap.root, (n) => n.kind === 'svg');
    ok(svg && svg.svg.includes('<circle') && !svg.svg.includes('<use'), 'svg use expanded');
    const img = find(cap.root, (n) => n.kind === 'image');
    ok(img.image.asset && cap.assets[img.image.asset].data.startsWith('data:image/png;base64,'), 'image asset inlined');
    const email = find(cap.root, (n) => n.htmlId === 'email');
    eq(email.children[0].text.content, 'you@example.com');
    const json = JSON.stringify(cap);
    ok(!json.includes('person@private.test') && !json.includes('hunter2'), 'field values never captured');
    ok(!json.includes('abc123secret'), 'no secrets');
    ok(!json.includes('bgsecret999'), 'no secrets in background images');
    const clipInfo = await call({ fn: 'inspect', selector: '#clipper' });
    ok(!JSON.stringify(clipInfo).includes('bgsecret999'), 'inspect scrubs css urls');
    ok(/tile\.png/.test(clipInfo.fill.image) && /tile\.png/.test(clipInfo.css), 'the picture is still named');
    const shadow = find(cap.root, (n) => n.kind === 'text' && n.text.content === 'Shadow');
    ok(shadow, 'open shadow root walked');
    const before = find(cap.root, (n) => n.tag === '::before');
    eq(before && before.text.content, 'New');
    const header = find(cap.root, (n) => n.htmlId === 'top');
    eq(header.style.layout.display, 'flex'); eq(header.style.layout.gap, 16); eq(header.style.layout.padding[1], 24);
    ok(cap.root.rect.height >= 600, 'page height');
    ok(cap.fonts !== undefined && Array.isArray(cap.warnings), 'fonts and warnings');
  });

  await test('capture element and viewport', async () => {
    const el = await call({ fn: 'capture', selector: '.cards', post: false });
    eq(el.scope, 'element'); eq(el.root.selector, 'body > div:nth-of-type(1)'); eq(el.root.children.length, 3);
    const vp = await call({ fn: 'capture', scope: 'viewport', post: false });
    eq(vp.root.rect.width, 900); eq(vp.root.style.clip, true);
    const tiny = await call({ fn: 'capture', scope: 'page', maxNodes: 10, post: false });
    eq(tiny.truncated, true); ok(tiny.warnings.some((w) => /first 10/.test(w)), 'truncation warning');
    const missing = await call({ fn: 'capture', selector: '#nope', post: false });
    eq(missing.error, 'Element not found');
  });

  await test('screenshot element via foreignObject', async () => {
    const s = await call({ fn: 'screenshot', selector: '#plan-team', post: false });
    ok(s.dataUrl && s.dataUrl.startsWith('data:image/png;base64,'), 'png'); eq(s.width, 200); eq(s.height, 120);
    const v = await call({ fn: 'screenshot', scope: 'viewport', post: false });
    eq(v.width, 900); eq(v.pixels, 'foreignObject');
    eq(v.redacted, 2, 'typed email and password left out'); ok(Array.isArray(v.unsupported), 'unsupported list');
    eq(v.redactions.length, 2, 'where they were');
    const em = await page.evaluate(() => { const r = document.getElementById('email').getBoundingClientRect(); return { x: r.left + scrollX, y: r.top + scrollY, w: r.width }; });
    const fr = v.redactions.find((x) => x.kind === 'field' && Math.abs(x.rect.width - em.w) < 0.5);
    ok(fr && Math.abs(fr.rect.x - (em.x - v.rect.x)) < 0.5 && Math.abs(fr.rect.y - (em.y - v.rect.y)) < 0.5, 'email field rect, shot-relative');
  });

  await test('screenshot reports what it cannot show', async () => {
    await page.evaluate(() => {
      const box = document.createElement('div'); box.id = 'zz-px'; box.style.cssText = 'position:absolute;left:10px;top:10px;';
      const ok = document.createElement('canvas'); ok.id = 'zz-ok'; ok.width = 40; ok.height = 30;
      const g = ok.getContext('2d'); g.fillStyle = '#ff0000'; g.fillRect(0, 0, 40, 30);
      const fr = document.createElement('iframe'); fr.style.cssText = 'width:120px;height:80px;border:0;display:block;'; fr.srcdoc = '<p>inner</p>';
      const vid = document.createElement('video'); vid.style.cssText = 'width:64px;height:48px;display:block;';
      box.append(ok, fr, vid); document.body.appendChild(box);
    });
    try {
      const s = await call({ fn: 'screenshot', scope: 'viewport', post: false });
      const kinds = s.unsupported.map((u) => u.kind).sort().join(',');
      eq(kinds, 'embedded,video', 'same-origin canvas drawn, iframe and idle video reported');
      const fr = s.unsupported.find((u) => u.kind === 'embedded');
      eq(fr.rect.width, 120); eq(fr.rect.height, 80); eq(fr.reason, 'separate document');
      const el = await call({ fn: 'screenshot', selector: '#plan-team', post: false });
      eq(el.unsupported.length, 0, 'regions outside the shot are not listed');
      await page.evaluate(() => { const n = document.createElement('div'); n.contentEditable = 'true'; n.textContent = 'draft note'; document.getElementById('zz-px').appendChild(n); });
      const kept = await call({ fn: 'screenshot', scope: 'viewport', post: false });
      const hid = await call({ fn: 'screenshot', scope: 'viewport', redactEditable: true, post: false });
      eq(hid.redacted, kept.redacted + 1, 'editable text left out on request');
      ok(hid.redactions.some((x) => x.kind === 'editable'), 'editable region located');
    } finally {
      await page.evaluate(() => document.getElementById('zz-px').remove());
    }
  });

  await test('agent actions: query, click, type, press, scroll, verify', async () => {
    const q = await call({ fn: 'query', role: 'button' });
    ok(q.items.length >= 1 && q.items[0].element.startsWith('button'), 'query button');
    const c = await call({ fn: 'act', action: 'click', selector: '#go', post: false });
    eq(c.ok, true);
    const v = await call({ fn: 'verify', selector: '#go', expect: { text: 'Clicked', visible: true, styles: { display: 'inline-block' } } });
    eq(v.checks[0].ok, true); eq(v.checks[1].ok, true);
    const t = await call({ fn: 'act', action: 'type', selector: '#email', text: 'a@b.c', post: false });
    eq(t.ok, true);
    eq(await page.inputValue('#email'), 'a@b.c');
    const pw = await call({ fn: 'act', action: 'type', selector: '#pw', text: 'x', post: false });
    ok(/not allowed/.test(pw.error), 'password typing refused');
    const s = await call({ fn: 'act', action: 'scroll', dy: 100, post: false });
    eq(s.ok, true);
    const vb = await call({ fn: 'verify', selector: '#plan-team', expect: { styles: { borderTopLeftRadius: '14px', color: '#FFFFFF' }, box: { width: 200 } } });
    eq(vb.ok, true);
    const byText = await call({ fn: 'inspect', text: 'Docs' });
    eq(byText.tag, 'a');
  });

  await test('picker: trusted clicks select, synthetic ignored, Esc stops', async () => {
    await page.evaluate(() => { window.__events = []; addEventListener('zeron-dom', (e) => window.__events.push(e.detail)); });
    await call({ fn: 'pick', nonce: 7 });
    await page.evaluate(() => document.getElementById('plan-solo').click()); // synthetic: ignored
    let ev = await page.evaluate(() => window.__events.filter((e) => e.type === 'select').length);
    eq(ev, 0, 'synthetic click ignored');
    const box = await page.locator('#plan-solo').boundingBox();
    await page.mouse.move(box.x + 10, box.y + 10);
    await page.mouse.click(box.x + 10, box.y + 10);
    ev = await page.evaluate(() => window.__events.filter((e) => e.type === 'select'));
    eq(ev.length, 1); eq(ev[0].items[0].selector, '#plan-solo'); eq(ev[0].nonce, 7);
    // hover another card with Alt: measurement event
    const tb = await page.locator('#plan-team').boundingBox();
    await page.keyboard.down('Alt');
    await page.mouse.move(tb.x + 5, tb.y + 5);
    await page.waitForTimeout(60);
    await page.keyboard.up('Alt');
    const meas = await page.evaluate(() => window.__events.filter((e) => e.type === 'measure'));
    ok(meas.length >= 1 && meas[meas.length - 1].measure.horizontal === 20, 'alt measure ' + JSON.stringify(meas[meas.length - 1] && meas[meas.length - 1].measure));
    await page.keyboard.press('ArrowUp');
    const up = await page.evaluate(() => window.__events.filter((e) => e.type === 'select').pop());
    eq(up.items[0].classes[0], 'cards');
    await page.keyboard.press('Escape');
    const stop = await page.evaluate(() => window.__events.filter((e) => e.type === 'stop'));
    eq(stop.length, 1);
    const taken = await call({ fn: 'take', nonce: 7 });
    ok(taken.length >= 3, 'take queue');
    // clicks reach the page again once stopped
    await page.click('#go');
  });

  await test('compare overlay onion and diff', async () => {
    const shot = await call({ fn: 'screenshot', selector: '#plan-team', post: false });
    const on = await call({ fn: 'overlay', dataUrl: shot.dataUrl, selector: '#plan-team', mode: 'onion', post: false });
    eq(on.ok, true); eq(on.mode, 'onion');
    const same = await call({ fn: 'overlay', dataUrl: shot.dataUrl, selector: '#plan-team', mode: 'diff', pageDataUrl: shot.dataUrl, post: false });
    eq(same.diff.different, 0);
    const other = await call({ fn: 'screenshot', selector: '#plan-solo', post: false });
    const diff = await call({ fn: 'overlay', dataUrl: other.dataUrl, selector: '#plan-team', mode: 'diff', post: false });
    ok(diff.diff.ratio > 0.3, 'different picture ' + diff.diff.ratio);
    const off = await call({ fn: 'overlay', off: true });
    eq(off.off, true);
    const bad = await call({ fn: 'overlay', dataUrl: 'javascript:alert(1)', post: false });
    ok(/Expected/.test(bad.error), 'rejects non-image');
  });

  await test('responsive checks in frames', async () => {
    const r = await call({ fn: 'responsive', widths: [320, 1200], post: false });
    eq(r.results.length, 2);
    const narrow = r.results[0];
    ok(narrow.error || narrow.issues.some((i) => i.kind === 'horizontal-scroll' || i.kind === 'overflows-viewport'), 'narrow overflow found ' + JSON.stringify(narrow).slice(0, 200));
  });

  await test('capture CLI: a file to a capture, element and picture modes, clear failures', async () => {
    const { execFileSync, spawnSync } = require('child_process');
    const os = require('os');
    const dir = fs.mkdtempSync(path.join(os.homedir(), 'Documents/dev/tmp/dl20-cli-'));
    try {
      const cli = path.join(HERE, '../../dom_bridge/capture.mjs');
      const fixture = path.join(HERE, 'fixture.html');
      execFileSync('node', [cli, fixture, '--out', path.join(dir, 'p.json'), '--width', '900', '--height', '700']);
      const p = JSON.parse(fs.readFileSync(path.join(dir, 'p.json'), 'utf8'));
      eq(p.format, 'zeron-dom-capture/1'); eq(p.scope, 'page'); eq(p.viewport.width, 900); ok(p.nodes > 20, 'nodes');
      execFileSync('node', [cli, fixture, '--out', path.join(dir, 'e.json'), '--selector', '#plan-team']);
      eq(JSON.parse(fs.readFileSync(path.join(dir, 'e.json'), 'utf8')).root.selector, '#plan-team');
      execFileSync('node', [cli, fixture, '--out', path.join(dir, 'i.json'), '--picture', '--scope', 'viewport', '--width', '640', '--height', '480']);
      const i = JSON.parse(fs.readFileSync(path.join(dir, 'i.json'), 'utf8'));
      eq(i.root.kind, 'raster'); eq(i.root.rect.width, 640); ok(i.assets.a1.data.startsWith('data:image/png;base64,'), 'png');
      const missing = spawnSync('node', [cli, path.join(dir, 'none.html')], { encoding: 'utf8' });
      eq(missing.status, 2); ok(/no such file/.test(missing.stderr), missing.stderr);
      const nothing = spawnSync('node', [cli, fixture, '--selector', '#nope', '--out', path.join(dir, 'x.json')], { encoding: 'utf8' });
      eq(nothing.status, 1); ok(/capture failed/.test(nothing.stderr), nothing.stderr); ok(!fs.existsSync(path.join(dir, 'x.json')), 'no file on failure');
      const bad = spawnSync('node', [cli, fixture, '--scope', 'galaxy'], { encoding: 'utf8' });
      eq(bad.status, 2);
    } finally {
      fs.rmSync(dir, { recursive: true, force: true });
    }
  });

  if (process.argv.includes('--write') && cap) {
    fs.writeFileSync(path.join(HERE, 'fixture_capture.json'), JSON.stringify(cap));
    const text = JSON.stringify(cap);
    if (text.includes(']==]')) throw new Error('capture holds the Luau long-string terminator');
    fs.writeFileSync(path.join(HERE, 'fixture_capture.luau'), '-- generated by bridge_test.cjs --write\nreturn [==[' + text + ']==]\n');
    console.log('wrote fixture_capture.json', fs.statSync(path.join(HERE, 'fixture_capture.json')).size, 'bytes');
  }
  await browser.close();
  console.log(`${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})().catch((e) => { console.error(e); process.exit(2); });
