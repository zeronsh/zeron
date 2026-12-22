'use strict';
// Headless Chromium launch with every outbound request blocked except the gallery file itself.

const fs = require('fs');
const os = require('os');
const path = require('path');
const { pathToFileURL } = require('url');

const NPX_PLAYWRIGHT = path.join(os.homedir(), '.npm/_npx/9833c18b2d85bc59/node_modules/playwright');

function loadPlaywright() {
  const tried = [];
  for (const id of [process.env.SHADER_PLAYWRIGHT, NPX_PLAYWRIGHT, 'playwright', 'playwright-core']) {
    if (!id) continue;
    try {
      return require(id);
    } catch (e) {
      tried.push(id);
    }
  }
  throw new Error('Playwright not found (tried ' + tried.join(', ') + '). Set SHADER_PLAYWRIGHT to its module path.');
}

// A distribution's chromium is often a shell wrapper that appends the
// person's own flags and extensions (~/.config/chromium-flags.conf). Launch
// the browser binary beside it instead, so no worker inherits them.
function realBinary(found) {
  if (!found) return found;
  try {
    const fd = fs.openSync(found, 'r');
    const head = Buffer.alloc(2);
    fs.readSync(fd, head, 0, 2, 0);
    fs.closeSync(fd);
    if (head.toString('latin1') !== '#!') return found;
  } catch { return found; }
  for (const p of ['/usr/lib/chromium/chromium', '/usr/lib/chromium-browser/chromium-browser', '/usr/lib64/chromium-browser/chromium-browser']) {
    if (fs.existsSync(p)) return p;
  }
  throw new Error(found + ' is a launcher script and the browser binary beside it was not found. Set SHADER_CHROMIUM to the binary.');
}

function findChromium(explicit) {
  const list = [explicit, process.env.SHADER_CHROMIUM, '/usr/bin/chromium', '/usr/bin/chromium-browser'];
  for (const p of list) if (p && fs.existsSync(p)) return realBinary(p);
  return undefined; // Playwright's bundled browser, if installed
}

// The environment a worker browser gets: an allowlist, never the person's
// (no display sockets, session bus, config dirs or proxies), and a private
// HOME so nothing under ~ is read or written.
let privateHome = null;
function browserEnv(extra = {}) {
  if (!privateHome || !fs.existsSync(privateHome)) {
    privateHome = fs.mkdtempSync(path.join(os.tmpdir(), 'design-lab-browser-'));
    process.once('exit', () => { try { fs.rmSync(privateHome, { recursive: true, force: true }); } catch {} });
  }
  return { PATH: '/usr/bin:/bin', HOME: privateHome, LANG: 'C.UTF-8', TZ: 'UTC', ...extra };
}

const BASE_ARGS = [
  '--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost',
  '--no-proxy-server',
  '--disable-background-networking',
  '--disable-component-update',
  '--disable-default-apps',
  '--disable-domain-reliability',
  '--disable-sync',
  '--disable-extensions',
  '--no-first-run',
  '--no-pings',
  '--metrics-recording-only',
  '--disable-features=MediaRouter,OptimizationHints,Translate,AutofillServerCommunication',
  '--force-color-profile=srgb',
];

const GPU_ARGS = {
  gl: ['--use-angle=gl-egl', '--ignore-gpu-blocklist', '--enable-gpu'],
  swiftshader: ['--use-angle=swiftshader', '--enable-unsafe-swiftshader'],
};

/**
 * Opens the gallery in a fresh headless browser.
 * Returns { browser, page, blocked, info, close }. `blocked` collects every refused request.
 */
async function openGallery({ gallery, gpu = 'auto', chromium: chromiumPath, log = () => {} }) {
  const { chromium } = loadPlaywright();
  const galleryPath = path.resolve(gallery);
  const galleryUrl = pathToFileURL(galleryPath).href;
  const executablePath = findChromium(chromiumPath);
  const order = gpu === 'auto' ? ['gl', 'swiftshader'] : [gpu];
  const env = browserEnv();

  let lastErr;
  for (const mode of order) {
    if (!GPU_ARGS[mode]) throw new Error('unknown --gpu ' + mode + ' (use auto, gl or swiftshader)');
    const blocked = [];
    let browser;
    try {
      browser = await chromium.launch({ executablePath, headless: true, chromiumSandbox: true, env, args: [...BASE_ARGS, ...GPU_ARGS[mode]] });
      const context = await browser.newContext({
        offline: true,
        serviceWorkers: 'block',
        acceptDownloads: false,
        viewport: { width: 1400, height: 900 },
        deviceScaleFactor: 1,
        reducedMotion: 'reduce',
      });
      await context.route('**/*', (route) => {
        const url = route.request().url();
        if (url === galleryUrl) return route.continue();
        blocked.push({ url: url.slice(0, 300), type: route.request().resourceType() });
        return route.abort('blockedbyclient');
      });
      if (typeof context.routeWebSocket === 'function') {
        await context.routeWebSocket(/.*/, (ws) => {
          blocked.push({ url: ws.url().slice(0, 300), type: 'websocket' });
          ws.close();
        });
      }
      const page = await context.newPage();
      const pageErrors = [];
      page.on('pageerror', (e) => pageErrors.push(String(e && e.message || e)));
      page.on('dialog', (d) => d.dismiss().catch(() => {}));
      page.on('download', (d) => { blocked.push({ url: d.url().slice(0, 300), type: 'download' }); d.cancel().catch(() => {}); });
      await page.goto(galleryUrl, { waitUntil: 'load', timeout: 120000 });
      const driver = require('./page-driver.cjs');
      const info = await page.evaluate(driver.galleryInfo);
      if (!info.webgl2) throw new Error('WebGL 2 unavailable with --gpu ' + mode);
      if (gpu === 'auto' && mode === 'gl' && /swiftshader/i.test(info.renderer || '')) throw new Error('GPU path fell back to SwiftShader');
      // Apply at the gallery's compile boundary, after gallery variants
      // (notably Gasfire) have selected their actual source.
      const pass = await page.evaluateHandle(require('./noise.cjs').createNoisePass);
      await page.evaluate((stabilize) => {
        const compileStage = shader;
        shader = (type, source) => compileStage(type, type === gl.FRAGMENT_SHADER ? stabilize(source) : source);
      }, pass);
      await pass.dispose();
      log(`renderer: ${info.renderer} (${mode})`);
      return {
        browser, page, blocked, pageErrors, galleryUrl,
        info: { ...info, gpu: mode },
        close: () => browser.close().catch(() => {}),
      };
    } catch (e) {
      lastErr = e;
      log(`gpu ${mode} failed: ${e.message.split('\n')[0]}`);
      if (browser) await browser.close().catch(() => {});
    }
  }
  throw lastErr;
}

module.exports = { openGallery, loadPlaywright, findChromium, realBinary, browserEnv, BASE_ARGS, GPU_ARGS };
