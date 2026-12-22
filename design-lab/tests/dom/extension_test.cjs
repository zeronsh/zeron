// The capture extension in headless Chromium: builds it, loads it, serves the
// fixture on a private loopback port and runs each capture through the real
// chrome.scripting / chrome.downloads / captureVisibleTab paths.
//   node design-lab/tests/dom/extension_test.cjs
// The toolbar click that grants activeTab can't be made headless, so the test
// build adds <all_urls> (--grant; captureVisibleTab accepts nothing narrower).
// Env: PLAYWRIGHT_CORE, CHROMIUM, WORK (scratch dir; default ~/Documents/dev/tmp/dl20-ext-test).
const path = require('path');
const fs = require('fs');
const os = require('os');
const http = require('http');
const { execFileSync } = require('child_process');
const { chromium } = require(process.env.PLAYWRIGHT_CORE || '/usr/lib/node_modules/@playwright/cli/node_modules/playwright-core');
const Launch = require('../../dom_bridge/launch.cjs');

const HERE = __dirname;
const WORK = process.env.WORK || path.join(os.homedir(), 'Documents/dev/tmp/dl20-ext-test');
let passed = 0, failed = 0;
const test = async (name, fn) => {
  try { await fn(); passed++; console.log('ok   ' + name); } catch (e) { failed++; console.log('FAIL ' + name + ': ' + (e && e.stack || e)); }
};
const eq = (a, b, what) => { if (a !== b) throw new Error(`${what || 'value'}: expected ${JSON.stringify(b)}, got ${JSON.stringify(a)}`); };
const ok = (v, what) => { if (!v) throw new Error(what || 'expected truthy'); };
const find = (n, pred) => { if (pred(n)) return n; for (const c of n.children || []) { const f = find(c, pred); if (f) return f; } return null; };
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

(async () => {
  fs.rmSync(WORK, { recursive: true, force: true });
  const ext = path.join(WORK, 'ext'), profile = path.join(WORK, 'profile'), downloads = path.join(WORK, 'downloads');
  fs.mkdirSync(downloads, { recursive: true });
  execFileSync('python3', ['-B', path.join(HERE, '../../extension/build.py'), '--out', ext, '--grant', '<all_urls>']);

  const fixture = fs.readFileSync(path.join(HERE, 'fixture.html'));
  const server = http.createServer((_req, res) => {
    res.writeHead(200, { 'content-type': 'text/html; charset=utf-8', 'content-security-policy': "script-src 'self' 'unsafe-inline'", 'set-cookie': 'sid=secret-session; HttpOnly' });
    res.end(fixture);
  });
  await new Promise((r) => server.listen(0, '127.0.0.1', r));
  const base = `http://127.0.0.1:${server.address().port}/plans?token=abc123&page=2`;

  const ctx = await chromium.launchPersistentContext(profile, Launch.launchOptions({
    acceptDownloads: true, downloadsPath: downloads,
    viewport: { width: 900, height: 700 },
    args: [...Launch.OFFLINE_ARGS, `--disable-extensions-except=${ext}`, `--load-extension=${ext}`],
  }));
  try {
    let [sw] = ctx.serviceWorkers();
    if (!sw) sw = await ctx.waitForEvent('serviceworker', { timeout: 15000 });
    const id = new URL(sw.url()).host;
    // Downloads made by the extension go to the private folder.
    const page = ctx.pages()[0] || await ctx.newPage();
    await page.goto(base);
    await page.bringToFront();
    const tabId = await sw.evaluate(async (u) => (await chrome.tabs.query({})).find((t) => t.url === u).id, base);
    const popup = await ctx.newPage();
    await popup.goto(`chrome-extension://${id}/popup.html?tab=${tabId}`);
    // The popup page is in front now; captureVisibleTab needs the page shown.
    await page.bringToFront();

    // Playwright names saved files by GUID: the requested names are recorded
    // by wrapping chrome.downloads.download in the popup and the worker.
    const spy = () => {
      const real = chrome.downloads.download.bind(chrome.downloads);
      self.__names = [];
      chrome.downloads.download = (o) => real(o).then((id) => { self.__names.push({ id, name: o.filename }); return id; });
    };
    await popup.evaluate(spy);
    await sw.evaluate(spy);
    const seen = new Set();
    const waitFile = async (pattern) => {
      for (let i = 0; i < 150; i++) {
        const names = [...await popup.evaluate(() => self.__names), ...await sw.evaluate(() => self.__names)];
        const done = await sw.evaluate(() => new Promise((r) => chrome.downloads.search({ state: 'complete' }, r)));
        for (const n of names) {
          const d = done.find((x) => x.id === n.id);
          if (d && pattern.test(n.name) && !seen.has(n.id)) { seen.add(n.id); return { name: n.name, text: fs.readFileSync(d.filename, 'utf8') }; }
        }
        await sleep(100);
      }
      throw new Error('no download matching ' + pattern + '; popup says: ' + await popup.textContent('#capture-status'));
    };

    await test('popup: host, actions and keyboard', async () => {
      eq(await popup.textContent('#capture-host'), `127.0.0.1:${server.address().port}`);
      eq(await popup.locator('#capture-actions button').count(), 4);
      eq(await popup.evaluate(() => document.activeElement.id), 'act-page');
      await popup.keyboard.press('ArrowDown');
      eq(await popup.evaluate(() => document.activeElement.id), 'act-viewport');
      await popup.keyboard.press('ArrowUp'); await popup.keyboard.press('ArrowUp');
      eq(await popup.evaluate(() => document.activeElement.id), 'act-picture');
    });

    await test('whole page: a capture in Downloads, no cookies, secrets scrubbed', async () => {
      await popup.click('#act-page');
      const f = await waitFile(/page .*\.zcapture\.json$/);
      ok(/^127\.0\.0\.1-\d+ page \d{8}-\d{6}\.zcapture\.json$/.test(f.name), f.name);
      const c = JSON.parse(f.text);
      eq(c.format, 'zeron-dom-capture/1'); eq(c.scope, 'page');
      ok(c.nodes > 20, 'nodes ' + c.nodes);
      ok(!/token=abc123/.test(c.url), 'url scrubbed: ' + c.url);
      ok(!f.text.includes('secret-session'), 'no session cookie');
      ok(!f.text.includes('hunter2'), 'no password value');
      ok(find(c.root, (n) => n.component === 'PlanCard'), 'component names from the page world');
      ok(/Saved \d+ elements/.test(await popup.textContent('#capture-status')), 'status');
    });

    await test('visible area', async () => {
      await popup.click('#act-viewport');
      const c = JSON.parse((await waitFile(/ view .*\.zcapture\.json$/)).text);
      eq(c.scope, 'viewport'); eq(c.viewport.width, 900);
    });

    await test('picture: the visible area as a raster capture with its source', async () => {
      await page.bringToFront();
      await popup.evaluate(() => document.getElementById('act-picture').click());
      const c = JSON.parse((await waitFile(/ picture .*\.zcapture\.json$/)).text);
      eq(c.root.kind, 'raster'); eq(c.root.image.asset, 'a1');
      ok(/^data:image\/png;base64,/.test(c.assets.a1.data), 'png');
      eq(c.viewport.width, 900); ok(!/token=abc123/.test(c.url), 'url scrubbed');
    });

    await test('pick element: the clicked element arrives through the service worker', async () => {
      await popup.click('#act-element');
      await popup.waitForFunction(() => document.querySelector('#capture-status').textContent !== '', null, { timeout: 5000 }).catch(() => {});
      eq(await popup.textContent('#capture-status'), 'Click an element on the page');
      await page.bringToFront();
      const box = await page.locator('#plan-team').boundingBox();
      await page.mouse.move(box.x + 6, box.y + 6);
      await page.mouse.click(box.x + 6, box.y + 6);
      const f = await waitFile(/ PlanCard .*\.zcapture\.json$/);
      const c = JSON.parse(f.text);
      eq(c.scope, 'element'); eq(c.root.selector, '#plan-team');
      // the picker is gone after the pick
      eq(await page.evaluate(() => window.__zeronDom.call({ fn: 'ping' }).picking), false);
    });

    await test('service worker refuses foreign or malformed messages', async () => {
      const r = await sw.evaluate(() => new Promise((res) => chrome.runtime.sendMessage({ type: 'zeron-capture', json: '{}' }, (x) => res(x === undefined ? 'ignored' : x))));
      eq(r, 'ignored', 'no tab sender');
    });

    await test('restricted pages report plainly', async () => {
      const ids = () => sw.evaluate(async () => (await chrome.tabs.query({})).map((t) => t.id));
      const before = await ids();
      const t2 = await ctx.newPage();
      await t2.goto('chrome://version');
      const tid = (await ids()).find((x) => !before.includes(x));
      const p2 = await ctx.newPage();
      await p2.goto(`chrome-extension://${id}/popup.html?tab=${tid}`);
      await p2.click('#act-page');
      await p2.waitForFunction(() => document.getElementById('capture-status').textContent.length > 0);
      eq(await p2.textContent('#capture-status'), 'This page can’t be captured');
      ok(await p2.evaluate(() => document.getElementById('capture-status').classList.contains('bad')), 'shown as an error');
    });
  } finally {
    await ctx.close();
    server.close();
  }
  console.log(`\n${passed} passed, ${failed} failed`);
  process.exit(failed ? 1 : 0);
})().catch((e) => { console.error(e); process.exit(2); });
