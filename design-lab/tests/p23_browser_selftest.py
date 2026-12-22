#!/usr/bin/env python3
"""Lane 23: synthetic checks of tests/p23_browser.py (no Zeron, no network, local fixture only).

    python3 -B design-lab/tests/p23_browser_selftest.py

- the launcher refuses a wrapper script and picks an ELF binary
- the running browser is that binary, with no --no-sandbox, and its environment has the private HOME,
  no DISPLAY / WAYLAND_DISPLAY / DBUS_SESSION_BUS_ADDRESS and no proxy variables
- a fixture page that tries https, http and a remote picture gets every request aborted and counted
"""
import os
from pathlib import Path
import shutil
import sys
import tempfile

sys.path.insert(0, str(Path(__file__).resolve().parent))
import p23_browser as B  # noqa: E402

DEVTMP = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))

JS = r"""
(async () => {
  const browser = await launch();
  const fs = require('fs');
  // (the browser: this node process's child)
  const pid = fs.readdirSync('/proc').filter(d => /^\d+$/.test(d)).find(d => {
    try { return fs.readFileSync('/proc/' + d + '/stat', 'latin1').split(') ')[1].split(' ')[1] === String(process.pid); } catch (e) { return false; }
  });
  const out = { pid };
  try {
    out.file = fs.readlinkSync('/proc/' + pid + '/exe');
    out.args = fs.readFileSync('/proc/' + pid + '/cmdline', 'latin1').split('\0').filter(Boolean);
    const env = fs.readFileSync('/proc/' + pid + '/environ', 'latin1').split('\0');
    out.env = env.filter(Boolean).map(l => l.split('=')[0]).sort();
    out.home = (env.find(l => l.startsWith('HOME=')) || '').slice(5);
  } catch (e) { out.env = 'unreadable: ' + e.message; }
  const page = await browser.newPage();
  await page.goto('file://' + process.env.PAGE);
  await page.waitForTimeout(800);
  out.title = await page.title();
  out.tried = BLOCKED.slice();
  out.blocked = [];  // expected here; counted in `tried`
  await browser.close();
  console.log(JSON.stringify(out));
})().catch(e => { console.error(e); process.exit(1); });
"""

PAGE = """<!doctype html><title>fixture</title>
<img src="https://example.invalid/a.png"><img src="http://192.0.2.1/b.png">
<script>fetch('https://example.invalid/x').catch(() => {});</script>"""


def main():
    fails = []

    def check(name, cond, detail=""):
        print(("ok   " if cond else "FAIL ") + name + ("" if cond else f"   {detail}"))
        if not cond:
            fails.append(name)

    scratch = Path(tempfile.mkdtemp(prefix="p23-browser-", dir=DEVTMP))
    try:
        fake = scratch / "wrapper"
        fake.write_text("#!/bin/sh\nexec /bin/true\n")
        fake.chmod(0o755)
        os.environ["CHROMIUM"] = str(fake)
        chrome, why = B.real_chromium()
        check("a wrapper script is never returned", chrome is None or B._is_elf(chrome), chrome)
        del os.environ["CHROMIUM"]
        chrome, why = B.real_chromium()
        check("the binary is ELF, not /usr/bin/chromium's script", chrome is not None and B._is_elf(chrome), why)
        tools, why = B.available()
        if not tools:
            print("skip browser part:", why)
            return 1 if fails else 0
        page = scratch / "fixture.html"
        page.write_text(PAGE)
        r = B.run_check(JS, scratch, {"PAGE": str(page)})
        check("the running browser is that binary", r["file"] == chrome, r["file"])
        check("Chromium's sandbox is on (no --no-sandbox)", "--no-sandbox" not in r["args"], [a for a in r["args"] if "sandbox" in a])
        check("offline resolver rules passed", any(a.startswith("--host-resolver-rules=MAP * ~NOTFOUND") for a in r["args"]))
        env = r["env"] if isinstance(r["env"], list) else []
        check("private HOME", r.get("home", "").startswith(str(scratch)), r.get("home"))
        bad = [k for k in env if k in ("DISPLAY", "WAYLAND_DISPLAY", "DBUS_SESSION_BUS_ADDRESS", "XAUTHORITY", "SSH_AUTH_SOCK")
               or k.lower().endswith("_proxy")]
        check("no display, session bus, agent or proxy variables", isinstance(r["env"], list) and not bad, r["env"] if not env else bad)
        check("the fixture page loaded", r["title"] == "fixture", r["title"])
        tried = r["tried"]
        check("network attempts were aborted (https, http, fetch)", len(tried) >= 2 and all(not u.startswith("file:") for u in tried), tried)
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    print("p23_browser_selftest: " + ("passed" if not fails else f"FAILED ({len(fails)})"))
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
