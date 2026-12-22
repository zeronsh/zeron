// How the capture CLI and the DOM tests start Chromium: the browser binary
// itself (a distribution's /usr/bin/chromium is often a shell wrapper that
// appends the person's own flags and extensions from ~/.config), an
// allowlisted environment with a private HOME (no display sockets, session
// bus, config dirs or proxies), and Chromium's own sandbox on.
const fs = require('fs');
const os = require('os');
const path = require('path');

const BINARIES = ['/usr/lib/chromium/chromium', '/usr/lib/chromium-browser/chromium-browser', '/usr/lib64/chromium-browser/chromium-browser'];

function isScript(file) {
  try {
    const fd = fs.openSync(file, 'r');
    const head = Buffer.alloc(2);
    fs.readSync(fd, head, 0, 2, 0);
    fs.closeSync(fd);
    return head.toString('latin1') === '#!';
  } catch (e) { return false; }
}

function chromiumPath(explicit) {
  for (const p of [explicit, process.env.CHROMIUM, '/usr/bin/chromium', '/usr/bin/chromium-browser']) {
    if (!p || !fs.existsSync(p)) continue;
    if (!isScript(p)) return p;
    const real = BINARIES.find((b) => fs.existsSync(b));
    if (real) return real;
    throw new Error(`${p} is a launcher script and the browser binary beside it was not found; set CHROMIUM to the binary`);
  }
  return undefined; // Playwright's bundled browser, if installed
}

let home = null;
function browserEnv() {
  if (!home || !fs.existsSync(home)) {
    home = fs.mkdtempSync(path.join(os.tmpdir(), 'dl20-browser-'));
    process.once('exit', () => { try { fs.rmSync(home, { recursive: true, force: true }); } catch (e) { /* gone */ } });
  }
  return { PATH: '/usr/bin:/bin', HOME: home, XDG_CONFIG_HOME: path.join(home, '.config'), LANG: 'C.UTF-8', TZ: 'UTC' };
}

// Tests reach nothing but local files and loopback.
const OFFLINE_ARGS = ['--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1', '--no-proxy-server'];

function launchOptions(extra = {}) {
  return Object.assign({ executablePath: chromiumPath(), headless: true, chromiumSandbox: true, env: browserEnv() }, extra);
}

module.exports = { chromiumPath, browserEnv, launchOptions, OFFLINE_ARGS, isScript };
