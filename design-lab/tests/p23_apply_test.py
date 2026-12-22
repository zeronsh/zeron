#!/usr/bin/env python3
"""Lane 23 on a private copy of an assembled plugin, end to end.

    python3 -B design-lab/tests/p23_apply_test.py [--src DIR] [--keep] [--no-browser]

1. parity/loader.py --only 01,23 --analyze into a fresh folder under
   $DEVTMP (every Luau file must compile).
2. Checks the manifest tools, the patched anchors (each once, originals kept),
   that a second apply changes nothing.
3. tests/p23_slides_test.luau with the copy's tab/pdf.luau (deck, PDF page
   order, delivery, motion, the service's page builder).
4. tests/p23_export_probe.luau inside the copy (the patched exporter).
5. With Chromium and playwright-core available: a delivered page in a
   headless browser (generated Tailwind CSS applied, embedded picture
   decoded, motion running with its stagger, reduced motion off, centring,
   responsive zoom). Skipped, and said, when either is missing.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent.parent
BASE = Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab")
DEVTMP = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
sys.path.insert(0, str(HERE / "parity"))
sys.path.insert(0, str(Path(__file__).resolve().parent))
import p23_browser as Browser  # noqa: E402

BROWSER_JS = r"""
(async () => {
  const browser = await launch();
  const out = {};
  const page = await browser.newPage({ viewport: { width: 1000, height: 700 } });
  const errors = [];
  page.on('console', m => { if (m.type() === 'error') errors.push(m.text()); });
  await page.goto('file://' + process.env.PAGE);
  const q = (sel, f) => page.$eval(sel, f);
  out.width = await q('[data-zm-root]', e => getComputedStyle(e).width);
  out.picture = await page.evaluate(() => new Promise(r => { const i = new Image(); i.onload = () => r(i.width + 'x' + i.height); i.onerror = () => r('error'); i.src = getComputedStyle(document.querySelector('.n-pic')).backgroundImage.slice(5, -2); }));
  out.title0 = await q('[data-id="title"]', e => parseFloat(getComputedStyle(e).translate.split(' ')[1] || '0'));
  out.anims = await page.evaluate(() => document.getAnimations().map(a => a.animationName + '@' + a.effect.getTiming().delay).sort().join(' '));
  await page.waitForTimeout(1300);
  out.title1 = await q('[data-id="title"]', e => getComputedStyle(e).translate);
  out.cardOpacity = await q('[data-id="card"]', e => getComputedStyle(e).opacity);
  out.center = await q('[data-zm-root]', e => { const r = e.getBoundingClientRect(); return Math.round(r.left + r.width / 2); });
  await page.setViewportSize({ width: 420, height: 700 });
  await page.waitForTimeout(100);
  out.zoom = await q('[data-zm-root]', e => e.style.zoom);
  const bg = () => q('[data-id="btn"]', e => getComputedStyle(e).backgroundColor);
  out.btn0 = await bg();
  await page.hover('[data-id="btn"]');
  await page.waitForTimeout(400);
  out.btnHover = await bg();
  await page.mouse.down();
  await page.waitForTimeout(400);
  out.btnPress = await bg();
  await page.mouse.up();
  const reduced = await browser.newPage({ reducedMotion: 'reduce' });
  await reduced.goto('file://' + process.env.PAGE);
  out.reduced = await reduced.evaluate(() => document.getAnimations().length);
  out.errors = errors;
  out.blocked = BLOCKED;
  console.log(JSON.stringify(out));
  await browser.close();
})().catch(e => { console.error(e); process.exit(1); });
"""


def run(cmd, **kw):
    r = subprocess.run(cmd, capture_output=True, text=True, **kw)
    if r.returncode != 0:
        print(r.stdout[-4000:], r.stderr[-4000:])
        raise SystemExit(f"failed: {' '.join(map(str, cmd))[:200]}")
    return r.stdout


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--src", type=Path, default=BASE)
    p.add_argument("--keep", action="store_true")
    p.add_argument("--no-browser", action="store_true")
    a = p.parse_args()
    DEVTMP.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="p23-apply-", dir=DEVTMP))
    results = []
    try:
        log = run([sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(a.src), "--out", str(out),
                   "--only", "01,23", "--analyze"])
        assert "all Luau files compile" in log, log
        root = out / "design-lab"
        results.append("loader --only 01,23 --analyze: all Luau files compile")

        m = json.loads((root / "zeron-plugin.json").read_text())
        names = [t["name"] for t in m["tools"]]
        for t in ("design_slides", "design_web_export"):
            assert names.count(t) == 1, t
        results.append("manifest: design_slides, design_web_export registered once")

        checks = {
            "engine/ops.luau": ["function RUN.slides(draft, op)", "-- (N4) The Design's brief"],
            "engine/export.luau": ["local P23TW, P23TWX = {}, {}", "variant_css(P23TWX)", "opts.twcss == true", "data-zm-root",
                                   'local tw = opts.css == "tailwind" and opts.scaffold == false and opts.prototype ~= true'],
            "tab/shell.luau": ['TAB_NAMES.slides = "Slides"', 'tab_btn("slides", "Slides", "slides")',
                               'require("./slides").Panel(', 'require("./slides").Mount(', 'if which == "history" then'],
            "tab/icon_paths.luau": ["slides = "],
            "service.luau": ["scaffold = args.scaffold == true,", 'twcss = args.scaffold == true and args.css ~= "css"'],
            "tab/parity_ext_index.luau": ["p23_slides"],
            "engine/parity_ext_index.luau": ["p23_slides"],
        }
        for rel, needles in checks.items():
            text = (root / rel).read_text()
            for n in needles:
                assert n in text, f"{rel}: {n}"
        results.append("patched anchors present, originals kept")

        before = {f: (root / f).read_text() for f in checks}
        import p23_slides_html  # noqa: E402
        p23_slides_html.apply(root, None)
        assert all((root / f).read_text() == t for f, t in before.items()), "second apply changed files"
        results.append("second apply: no change")

        pdf_src = (root / "tab/pdf.luau").read_text()
        o = run(["luau", str(HERE / "tests/p23_slides_test.luau"), "-a", pdf_src], cwd=HERE.parent)
        last = o.strip().splitlines()[-1]
        assert "0 failed, 0 skipped" in last, o
        results.append(last)

        probe = root / "engine/p23_export_probe.luau"
        shutil.copy(HERE / "tests/p23_export_probe.luau", probe)
        o = run(["luau", probe.name], cwd=probe.parent)
        last = o.strip().splitlines()[-1]
        assert "0 failed" in last, o
        results.append(last)

        tools, why = Browser.available()
        if a.no_browser or not tools:
            results.append("browser check skipped (" + ("--no-browser" if a.no_browser else why) + ")")
        else:
            page = out / "delivered.html"
            page.write_text(run(["luau", probe.name, "-a", "page"], cwd=probe.parent))
            # (tests/p23_browser.py: the real binary, a private HOME, sandbox on, offline)
            r = Browser.run_check(BROWSER_JS, out, {"PAGE": str(page)}, timeout=120)
            assert r["width"] == "600px", r
            assert r["picture"] == "2x2", r
            assert r["title0"] > 1, r
            assert r["title1"] in ("0px", "0px 0px"), r
            assert r["anims"] == "zm-card-x@150 zm-title-opacity@0 zm-title-y@0", r
            assert r["cardOpacity"] == "0.8", r
            assert r["center"] == 500, r
            assert abs(float(r["zoom"]) - 0.54) < 0.01, r
            assert r["reduced"] == 0, r
            assert r["btn0"] == "rgb(34, 197, 94)", r
            assert r["btnHover"] == "rgb(239, 68, 68)", r
            assert r["btnPress"] == "rgb(29, 78, 216)", r
            assert r["errors"] == [], r
            results.append("browser: " + json.dumps(r))
        print("\n".join("ok  " + x for x in results))
        print("p23_apply_test: passed")
    finally:
        if a.keep:
            print("kept", out)
        else:
            shutil.rmtree(out, ignore_errors=True)


if __name__ == "__main__":
    main()
