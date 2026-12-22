"""Lane 23: how its tests start headless Chromium (offline fixtures only).

- The browser binary itself, never a distribution wrapper: /usr/bin/chromium is often a shell script
  that adds the person's flags from ~/.config/chromium-flags.conf. A script is refused, and its
  binary beside it (/usr/lib/chromium/chromium) is used only after an ELF check.
- A private, disposable HOME and XDG dirs under the test's own scratch folder, removed with it, and a
  short private TMPDIR in /tmp for Playwright's profile and Chromium's sockets (a socket path has at
  most 108 bytes), removed after the run. A minimal environment for node and the browser: no display, session
  bus, proxies or config dirs.
- Chromium's sandbox on, host resolution off (only loopback), no proxy, and every request other
  than file: and data: aborted and counted (`blocked` in the result must stay 0).

    run_check(js_source, scratch, extra_env) -> parsed JSON of the script's last stdout line
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile

BINARIES = ["/usr/lib/chromium/chromium", "/usr/lib/chromium-browser/chromium-browser",
            "/usr/lib64/chromium-browser/chromium-browser"]

# Prepended to every check script: the launch every lane 23 browser test uses.
PRELUDE = r"""
const { chromium } = require(process.env.PWC);
const OFFLINE_ARGS = ['--host-resolver-rules=MAP * ~NOTFOUND, EXCLUDE localhost, EXCLUDE 127.0.0.1', '--no-proxy-server',
  '--disable-extensions', '--disable-background-networking', '--disable-sync', '--no-first-run'];
const BLOCKED = [];
async function launch() {
  const browser = await chromium.launch({ executablePath: process.env.CHROME, headless: true, chromiumSandbox: true,
    env: process.env, args: OFFLINE_ARGS });
  const ctx0 = browser.newContext.bind(browser);
  browser.newPage = async (opts) => {
    const ctx = await ctx0(opts || {});
    await ctx.route('**/*', (r) => {
      const u = r.request().url();
      if (u.startsWith('file:') || u.startsWith('data:')) return r.continue();
      BLOCKED.push(u);
      return r.abort();
    });
    return ctx.newPage();
  };
  return browser;
}
"""


def _is_elf(path):
    try:
        with open(path, "rb") as f:
            return f.read(4) == b"\x7fELF"
    except OSError:
        return False


def real_chromium():
    """The Chromium binary (ELF), or (None, why). Wrappers are never returned."""
    for p in [os.environ.get("CHROMIUM"), "/usr/bin/chromium", "/usr/bin/chromium-browser"]:
        if not p or not os.path.exists(p):
            continue
        p = os.path.realpath(p)
        if _is_elf(p):
            return p, None
        real = next((b for b in BINARIES if _is_elf(b)), None)
        if real:
            return real, None
        return None, f"{p} is a launcher script and no browser binary was found beside it"
    return None, "no chromium"


def real_node():
    """The node binary's real path (a version manager's shim needs the person's env)."""
    node = shutil.which("node")
    if not node:
        return None
    r = subprocess.run([node, "-p", "process.execPath"], capture_output=True, text=True)
    path = r.stdout.strip()
    return path if r.returncode == 0 and _is_elf(path) else None


def find_playwright():
    roots = sorted((Path.home() / ".npm/_npx").glob("*/node_modules/playwright-core"))
    return roots[-1] if roots else None


def available():
    chrome, why = real_chromium()
    node, pwc = real_node(), find_playwright()
    if not chrome:
        return None, why
    if not node or not pwc:
        return None, "no node or playwright-core"
    return (chrome, node, pwc), None


def private_env(scratch, chrome, pwc, tmp, extra=None):
    home = Path(scratch) / "browser-home"
    for d in ("", ".config", ".cache", ".local/share"):
        (home / d).mkdir(parents=True, exist_ok=True)
    env = {
        "PATH": "/usr/bin:/bin",
        "HOME": str(home),
        "XDG_CONFIG_HOME": str(home / ".config"),
        "XDG_CACHE_HOME": str(home / ".cache"),
        "XDG_DATA_HOME": str(home / ".local/share"),
        "TMPDIR": str(tmp),
        "LANG": "C.UTF-8",
        "TZ": "UTC",
        "PWC": str(pwc),
        "CHROME": chrome,
    }
    env.update(extra or {})
    return env


def run_check(js, scratch, extra_env=None, timeout=180):
    tools, why = available()
    if not tools:
        raise RuntimeError(why)
    chrome, node, pwc = tools
    script = Path(scratch) / "check.cjs"
    script.write_text(PRELUDE + js)
    tmp = tempfile.mkdtemp(prefix="p23b-", dir="/tmp")
    try:
        env = private_env(scratch, chrome, pwc, tmp, extra_env)
        r = subprocess.run([node, str(script)], capture_output=True, text=True, env=env, cwd=str(scratch), timeout=timeout)
    finally:
        shutil.rmtree(tmp, ignore_errors=True)
    if r.returncode != 0:
        raise RuntimeError(f"browser check failed: {r.stdout[-2000:]} {r.stderr[-2000:]}")
    out = json.loads(r.stdout.strip().splitlines()[-1])
    if out.get("blocked"):
        raise RuntimeError(f"the page tried the network: {out['blocked']}")
    return out
