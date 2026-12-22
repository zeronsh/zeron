#!/usr/bin/env python3
"""Ledger 133 fixture: the Design published as a running page, compared and iterated.

    python3 -B design-lab/tests/dom/site_fixture.py --root <assembled design-lab> --p29 <lane 29 tests dir>
        [--write] [--work DIR]

1. Lane 29's host (tests/web_workspace_host on a private copy of --root, set up as
   lane 29's acceptance29.sh does) publishes the synthetic Checkout Design through
   lane 28 (lane 22's HTML export), an agent edits it, and it is published again:
   tests/p133_site.luau prints revision 1 and revision 2.
2. Both pages are captured with the page script shipped in --root
   (dom_bridge/capture.mjs --offline: isolated Chromium, no network).
3. tests/dom_import_test.luau ("site: ...") runs against --root with those two
   captures: revision 1 imported as layers matches itself, revision 2 is reported
   as the edits, the Design side is edited to match, and they agree again.
--write also stores the captures as tests/dom/site_revs.luau (the checked-in copy
that test uses otherwise). Never writes to --root or to lane 29's files.
"""
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent          # design-lab/tests/dom
TESTS = HERE.parent
LAB = TESTS.parent
P29_FILES = ["review_support.luau", "workspace_db.luau", "web_workspace_host.luau"]


def long_string(text):
    level = 0
    while ("]" + "=" * level + "]") in text:
        level += 1
    eq = "=" * level
    return f"[{eq}[{text}]{eq}]"


def copy_root(root, dst):
    shutil.copytree(root, dst, symlinks=False, ignore=shutil.ignore_patterns("__pycache__"))


def run(cmd, cwd, env=None, timeout=300):
    p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)
    return p.returncode, p.stdout + p.stderr


def bridge_from(root):
    src = (root / "engine/dom_bridge_js.luau").read_text()
    m = re.search(r"return \[(=*)\[(.*)\]\1\]\s*$", src, re.S)
    if not m:
        raise SystemExit("engine/dom_bridge_js.luau: not the generated page script")
    return m.group(2)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", required=True)
    ap.add_argument("--p29", required=True, help="lane 29's design-lab/tests folder (read only)")
    ap.add_argument("--write", action="store_true")
    ap.add_argument("--work")
    a = ap.parse_args()
    root, p29 = Path(a.root).resolve(), Path(a.p29).resolve()
    for rel in ["engine/web_workspace.luau", "engine/dom_bridge_js.luau", "service.luau"]:
        if not (root / rel).exists():
            raise SystemExit(f"{root}: no {rel} (needs lanes 20, 22, 28 and 29 assembled)")
    work = Path(a.work) if a.work else Path(tempfile.mkdtemp(prefix="p133-", dir=Path.home() / "Documents/dev/tmp"))

    # 1. lane 29's host: <work>/h/build/design-lab + <work>/h/tests
    h = work / "h"
    if h.exists():
        shutil.rmtree(h)
    (h / "tests").mkdir(parents=True)
    copy_root(root, h / "build/design-lab")
    z = h / "build/design-lab/zeron.luau"
    z.unlink()
    z.write_text('return function() return require("../../tests/review_support").zeron end\n')
    for f in P29_FILES:
        shutil.copy2(p29 / f, h / "tests" / f)
    shutil.copy2(TESTS / "p133_site.luau", h / "tests/p133_site.luau")
    code, out = run(["luau", "tests/p133_site.luau"], h)
    m = re.search(r"^@@P133 (.*)$", out, re.M)
    if code != 0 or not m:
        print(out[-2000:])
        raise SystemExit("publishing through lane 28/29 failed")
    site = json.loads(m.group(1))
    print(f"published: revision 1 and 2 of {site['sid'][:8]}…")

    # 2. capture both pages with the assembly's page script, offline
    bridge = work / "bridge.js"
    bridge.write_text(bridge_from(root))
    env = dict(os.environ, BRIDGE_FILE=str(bridge))
    caps = {}
    for rev in ("rev1", "rev2"):
        page = work / f"{rev}.html"
        page.write_text(site[rev])
        outf = work / f"{rev}.zcapture.json"
        code, out = run(["node", str(LAB / "dom_bridge/capture.mjs"), str(page), "--out", str(outf),
                         "--width", "1280", "--height", "900", "--offline"], work, env)
        if code != 0:
            print(out)
            raise SystemExit(f"capturing {rev} failed")
        cap = json.loads(outf.read_text())
        # the page's address on the review host, not the scratch file it was loaded from
        cap["url"] = f"http://127.0.0.1:40999/r/review/api/frame?screen=screen&rev={rev[3:]}"
        caps[rev] = json.dumps(cap, separators=(",", ":"))
        print(out.strip().splitlines()[-1].replace(str(work) + "/", ""))
    module = ("-- Ledger 133 fixture (tests/dom/site_fixture.py --write): lane 28's published page of lane 29's\n"
              "-- synthetic Checkout Design, revision 1 and revision 2 (an agent's edit), captured by lane 20.\n"
              f"return {{ rev1 = {long_string(caps['rev1'])}, rev2 = {long_string(caps['rev2'])} }}\n")
    if a.write:
        (HERE / "site_revs.luau").write_text(module)
        print(f"wrote {HERE / 'site_revs.luau'}")

    # 3. compare and iterate in lane 20's tests against the same assembly
    b = work / "b/design-lab"
    if b.exists():
        shutil.rmtree(b)
    (b / "tests").mkdir(parents=True)
    copy_root(root, b / "build/design-lab")
    for f in ["review_support.luau", "dom_import_test.luau"]:
        shutil.copy2(TESTS / f, b / "tests" / f)
    shutil.copytree(HERE, b / "tests/dom", ignore=shutil.ignore_patterns("__pycache__", "*.py"))
    (b / "tests/dom/site_revs.luau").write_text(module)
    code, out = run(["luau", "design-lab/tests/dom_import_test.luau"], work / "b")
    lines = [l for l in out.splitlines() if l.startswith(("ok   site:", "FAIL site:")) or re.match(r"^\d+ passed", l)]
    print("\n".join(lines) if lines else out[-2000:])
    # (other dom_import tests may fail on an assembly with an older lane 20; only the site check decides here)
    ok = any(l.startswith("ok   site:") for l in lines)
    print(f"work dir: {work}")
    return 0 if ok else 1


if __name__ == "__main__":
    sys.exit(main())
