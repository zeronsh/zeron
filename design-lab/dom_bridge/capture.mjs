#!/usr/bin/env node
// Capture a public page (or a local file) for Zeron Design without a browser
// window: a fresh headless Chromium profile (no cookies, no sign-ins) loads it,
// the DOM bridge measures it and the zeron-dom-capture/1 document is written
// to a file Design Lab imports ("Import web capture").
//
//   node design-lab/dom_bridge/capture.mjs URL|FILE [--out FILE] [--scope page|viewport]
//        [--width 1280] [--height 800] [--selector CSS] [--picture] [--wait MS] [--offline]
// --offline: no network at all (local files and loopback only), for fixtures.
//
// Env: PLAYWRIGHT_CORE (module path), CHROMIUM (executable), BRIDGE_FILE (page script copy).
// The browser starts as dom_bridge/launch.cjs says: the real binary (not a
// wrapper adding the person's flags), a private HOME and an allowlisted env.
import { createRequire } from 'node:module';
import fs from 'node:fs';
import path from 'node:path';
import { pathToFileURL, fileURLToPath } from 'node:url';

const require = createRequire(import.meta.url);
const HERE = path.dirname(fileURLToPath(import.meta.url));

function usage(msg) {
  if (msg) console.error(msg);
  console.error('usage: capture.mjs URL|FILE [--out FILE] [--scope page|viewport] [--width N] [--height N] [--selector CSS] [--picture] [--wait MS] [--offline]');
  process.exit(2);
}

function parse(argv) {
  const o = { scope: 'page', width: 1280, height: 800, wait: 0, picture: false, offline: false };
  for (let i = 0; i < argv.length; i++) {
    const a = argv[i];
    const next = () => { if (i + 1 >= argv.length) usage(`${a} needs a value`); return argv[++i]; };
    if (a === '--out') o.out = next();
    else if (a === '--scope') o.scope = next();
    else if (a === '--width') o.width = Number(next());
    else if (a === '--height') o.height = Number(next());
    else if (a === '--selector') o.selector = next();
    else if (a === '--wait') o.wait = Number(next());
    else if (a === '--picture') o.picture = true;
    else if (a === '--offline') o.offline = true;
    else if (a === '-h' || a === '--help') usage();
    else if (a.startsWith('--')) usage(`unknown option ${a}`);
    else if (!o.target) o.target = a;
    else usage('one page at a time');
  }
  if (!o.target) usage();
  if (!['page', 'viewport'].includes(o.scope)) usage('--scope is page or viewport');
  for (const k of ['width', 'height']) if (!(o[k] >= 200 && o[k] <= 8000)) usage(`--${k} between 200 and 8000`);
  if (!(o.wait >= 0 && o.wait <= 60000)) usage('--wait between 0 and 60000');
  return o;
}

function urlOf(target) {
  if (/^https?:\/\//i.test(target) || /^file:\/\//i.test(target)) return target;
  if (fs.existsSync(target)) return pathToFileURL(path.resolve(target)).href;
  if (/\.(x?html?|svg)$/i.test(target) || target.includes(path.sep)) usage(`no such file: ${target}`);
  if (/^[\w-]+(\.[\w-]+)+(\/|$)/.test(target)) return 'https://' + target;
  usage(`not a URL or a file: ${target}`);
}

function outName(url, scope) {
  let host = 'page';
  try { const u = new URL(url); host = u.host || path.basename(u.pathname) || 'page'; } catch (e) { /* keep */ }
  const stamp = new Date().toISOString().replace(/[-:]/g, '').replace(/\..*/, '').replace('T', '-');
  return `${host.replace(/[^a-z0-9.-]+/gi, '-')} ${scope} ${stamp}.zcapture.json`;
}

const o = parse(process.argv.slice(2));
const url = urlOf(o.target);
const { chromium } = require(process.env.PLAYWRIGHT_CORE || '/usr/lib/node_modules/@playwright/cli/node_modules/playwright-core');
// BRIDGE_FILE: another copy of the page script (an assembly's, for its tests)
const bridge = fs.readFileSync(process.env.BRIDGE_FILE || path.join(HERE, 'bridge.js'), 'utf8');
const Launch = require('./launch.cjs');

const browser = await chromium.launch(Launch.launchOptions(o.offline ? { args: Launch.OFFLINE_ARGS } : {}));
let code = 0;
try {
  const context = await browser.newContext({ viewport: { width: o.width, height: o.height }, acceptDownloads: false, serviceWorkers: 'block' });
  if (o.offline) await context.route(/^(?!file:|data:|blob:)/, (r) => r.abort());
  const page = await context.newPage();
  const res = await page.goto(url, { waitUntil: 'load', timeout: 45000 });
  if (res && res.status() >= 400) throw new Error(`the page answered ${res.status()}`);
  await page.waitForLoadState('networkidle', { timeout: 8000 }).catch(() => {});
  if (o.wait) await page.waitForTimeout(o.wait);
  await page.addScriptTag({ content: bridge }).catch(async () => {
    // pages whose CSP refuses inline scripts: run it as an evaluation instead
    await page.evaluate(bridge);
  });
  let cap;
  if (o.picture) {
    const png = await page.screenshot({ fullPage: o.scope === 'page', type: 'png' });
    const meta = await page.evaluate(() => ({ url: window.__zeronDom._scrubUrl(location.href), title: document.title,
      viewport: { width: innerWidth, height: innerHeight, dpr: devicePixelRatio, scrollX, scrollY },
      full: { width: document.documentElement.scrollWidth, height: document.documentElement.scrollHeight } }));
    const size = o.scope === 'page' ? meta.full : meta.viewport;
    cap = { format: 'zeron-dom-capture/1', version: 3, url: meta.url, title: meta.title, scope: o.scope, capturedAt: new Date().toISOString(),
      viewport: meta.viewport, origin: { x: 0, y: 0 }, nodes: 1, truncated: false, fonts: [], warnings: [],
      assets: { a1: { data: 'data:image/png;base64,' + png.toString('base64') } },
      root: { tag: 'img', selector: '', kind: 'raster', rect: { x: 0, y: 0, width: size.width, height: size.height }, image: { asset: 'a1', fit: 'stretch' } } };
  } else {
    cap = await page.evaluate((a) => window.__zeronDom.call(a),
      o.selector ? { fn: 'capture', selector: o.selector, scope: 'element', post: false }
        : { fn: 'capture', scope: o.scope, preScroll: o.scope === 'page', post: false });
  }
  if (!cap || cap.error) throw new Error(cap ? cap.error : 'no capture');
  const out = o.out || outName(url, o.selector ? 'element' : o.scope);
  fs.writeFileSync(out, JSON.stringify(cap));
  console.log(`${out}: ${cap.nodes} elements${cap.truncated ? ' (truncated)' : ''}${cap.warnings && cap.warnings.length ? `, ${cap.warnings.length} warnings` : ''}`);
} catch (e) {
  console.error(`capture failed: ${e && e.message || e}`);
  code = 1;
} finally {
  await browser.close();
}
process.exit(code);
