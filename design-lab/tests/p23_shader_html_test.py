#!/usr/bin/env python3
"""Lane 23: shader effects in HTML (engine/shader_html.luau, reports/shader-html.md).

    python3 -B design-lab/tests/p23_shader_html_test.py [--lanes 11,12,15] [--no-browser] [--keep]

1. Assembles a private copy from lane 01's lane set with lanes 11, 12 and 15's current files and this branch's
   (tests/p23_combo.py), and runs tests/p23_shader_html_probe.luau in it. The probe covers:
   - pages in CSS, fragments in CSS and Tailwind, a Tailwind page, a prototype with a variant state, and a root
     with an effect
   - valid, stale, missing and unlinked stills
   - turned, flipped, stacked and nested effects, an upright layer inside a turned parent, and a layer in a flex row
   - siblings before and after
   - the given list left untouched, with consistent counts
   - the slide delivery's notes, with embedded and relative pictures, and a still the Design no longer has
   With lanes 11 and 12, tests/p23_mixed_probe.luau adds one page with a current and a stale still, a turned
   picture crop, a mesh gradient and a sibling (page and fragment), its delivery embedded and relative (the mesh
   PNG and the crop's picture as files), and a host that can't draw the mesh PNG (stand-in gradient).
2. Opens the CSS pages in the hardened headless Chromium (tests/p23_browser.py: no network, file: and data: only).
   Each still is swapped for a data: picture, as delivery does, and each flattened layer must cover its output
   layer's upright box (the board's) within 0.5 px.
3. Assembles 01 + 23 alone and runs the probe's export of a plain page there (no lane 15: nothing to normalize).
Scratch lives under ~/Documents/dev/tmp (p23-shtml-*), removed unless --keep.
"""
import argparse
import json
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import p23_browser as Browser  # noqa: E402
from p23_combo import assemble  # noqa: E402

DEVTMP = Path.home() / "Documents/dev/tmp"
PNG = "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGP4z8DwHwAFAAH/iZk9HQAAAABJRU5ErkJggg=="
FAILS = []


def check(name, cond, detail=""):
    print(("ok   " if cond else "FAIL ") + name + ("" if cond else f"   {detail}"))
    if not cond:
        FAILS.append(name)


def sections(text):
    out, key, buf = {}, None, []
    for line in text.splitlines():
        if line.startswith("@@") and line != "@@end":
            key, buf = line[2:], []
        elif line == "@@end" and key:
            out[key] = "\n".join(buf)
            key = None
        elif key is not None:
            buf.append(line)
        elif line.startswith(("ok   ", "FAIL ", "p23_shader_html_probe")):
            print("  " + line)
    return out


GEOM_JS = r"""
(async () => {
  const browser = await launch();
  const out = { pages: {} };
  const want = JSON.parse(process.env.WANT);
  for (const [name, file] of Object.entries(JSON.parse(process.env.PAGES))) {
    const page = await browser.newPage({ viewport: { width: 1400, height: 1200 } });
    await page.goto('file://' + file);
    out.pages[name] = await page.evaluate((want) => {
      const res = {};
      for (const w of want) {
        const el = document.querySelector('[data-id="' + w.id + '"]');
        const root = document.querySelector('[data-id="' + w.root + '"]');
        if (!el || !root) { continue; }
        const a = el.getBoundingClientRect(), r = root.getBoundingClientRect();
        res[w.id] = [a.left - r.left, a.top - r.top, a.width, a.height];
      }
      return res;
    }, want);
    await page.close();
  }
  out.blocked = BLOCKED;
  await browser.close();
  console.log(JSON.stringify(out));
})().catch(e => { console.error(e); process.exit(1); });
"""


def run_probe(root, probe="p23_shader_html_probe.luau"):
    shutil.copy(HERE / probe, root / "engine" / probe)
    return subprocess.run(["luau", probe], capture_output=True, text=True, cwd=root / "engine", timeout=300)


ALONE = r"""
local Text = require("./text")
Text.use(function(s, o) return #s * 7, 16 end)
local Export = require("./export")
local ok, H = pcall(require, "./shader_html")
assert(ok and type(H.items) == "function", "shader_html loads without lane 15")
local items = { { id = "a", t = "frame", n = 0, box = { x = 0, y = 0, w = 10, h = 10 } } }
assert(H.items(items, {}) == items, "nothing to normalize: the same list")
local html = Export.html({ children = { { id = "pg", type = "frame", x = 0, y = 0, width = 200, height = 100, fill = "#ffffff",
	children = { { id = "c", type = "rectangle", x = 10, y = 10, width = 50, height = 50, rotation = 20, fill = "#000000" } } } } }, nil, { layerIds = true })
assert(string.find(html, 'data-id="c"', 1, true) and string.find(html, "rotate(-20deg)", 1, true), "ordinary turns as before")
print("alone ok")
"""


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--lanes", default="11,12,15")
    ap.add_argument("--no-browser", action="store_true")
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    DEVTMP.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="p23-shtml-", dir=DEVTMP))
    try:
        lanes = [x for x in a.lanes.split(",") if x]
        root, log = assemble(tmp / "combo", lanes)
        print("heads " + json.dumps(log["heads"]))
        check(f"assemble 01+{'+'.join(lanes)}+23 --analyze", root is not None, log["stdout"][-1500:] + log["stderr"][-1500:])
        if root is None:
            return 1
        exp = (root / "engine" / "export.luau").read_text()
        check("lane 15's hook and lane 23's placement patch are both in Export.html",
              exp.count('require("./lab_shader").html_items(') == 2 and "item.p23m" in exp and 'require("./shader_html").begin(doc, opts)' in exp)
        r = run_probe(root)
        s = sections(r.stdout)
        check("probe: all checks pass", r.returncode == 0 and "0 failed" in r.stdout and "FAIL" not in r.stdout,
              (r.stdout[-3000:] if "FAIL" in r.stdout else "") + r.stderr[-1500:])
        if {"11", "12"} <= set(lanes):
            rm = run_probe(root, "p23_mixed_probe.luau")
            sm = sections(rm.stdout)
            check("mixed 11+12+15+23 probe: all checks pass", rm.returncode == 0 and "0 failed" in rm.stdout and "FAIL" not in rm.stdout,
                  rm.stdout[-2500:] + rm.stderr[-1000:])
            for k in ("fallback", "mixed-embed", "mixed-relative"):
                print(f"  [{k}] " + sm.get(k, "?").replace("\n", " | ")[:400])
        boxes = []
        for line in s.get("boxes", "").splitlines():
            i, rt, x, y, w, h = line.split()
            boxes.append({"id": i, "root": rt, "box": [float(x), float(y), float(w), float(h)]})
        check("expected boxes for 8 flattened layers", len(boxes) == 8, s.get("boxes"))
        if a.no_browser:
            print("browser check skipped (--no-browser)")
        elif not Browser.available():
            check("hardened Chromium available", False, "no real chromium binary or playwright")
        else:
            pages = {}
            for name, key in (("page css", "page:page css"), ("fragment css", "page:fragment css"),
                              ("page tailwind", "page:page tailwind (twcss)"), ("root", "page:root")):
                html = s.get(key, "")
                html = re.sub(r'lab:custom/[0-9a-f]+\.[A-Za-z0-9_]+-[0-9a-f]+', PNG, html)
                if "<html" not in html:
                    html = "<!DOCTYPE html><html><head></head><body>" + html + "</body></html>"
                f = tmp / (name.replace(" ", "-") + ".html")
                f.write_text(html)
                pages[name] = str(f)
            (tmp / "browser").mkdir()
            want = [{"id": b["id"], "root": b["root"]} for b in boxes]
            out = Browser.run_check(GEOM_JS, tmp / "browser", {"PAGES": json.dumps(pages), "WANT": json.dumps(want)}, timeout=180)
            check("browser: nothing blocked", out.get("blocked") == [], out.get("blocked"))
            for name, got in out["pages"].items():
                bad = []
                for b in boxes:
                    if (name == "root") != (b["root"] == "rootfx"):
                        continue
                    g = got.get(b["id"])
                    if g is None or max(abs(p - q) for p, q in zip(g, b["box"])) > 0.5:
                        bad.append((b["id"], b["box"], g))
                check(f"browser {name}: every still covers its layer's upright box", not bad, bad)
        # 01 + 23 alone
        alone, log2 = assemble(tmp / "alone", [])
        check("assemble 01+23 alone --analyze", alone is not None, log2["stdout"][-1200:] + log2["stderr"][-1200:])
        if alone is not None:
            (alone / "engine" / "p23_alone.luau").write_text(ALONE)
            r2 = subprocess.run(["luau", "p23_alone.luau"], capture_output=True, text=True, cwd=alone / "engine", timeout=120)
            check("01+23 alone: export unchanged, the normalizer inert", "alone ok" in r2.stdout, r2.stdout[-800:] + r2.stderr[-800:])
    finally:
        if a.keep:
            print("kept " + str(tmp))
        else:
            shutil.rmtree(tmp, ignore_errors=True)
    print("FAILED: " + ", ".join(FAILS) if FAILS else "all passed")
    return 1 if FAILS else 0


if __name__ == "__main__":
    sys.exit(main())
