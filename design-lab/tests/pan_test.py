#!/usr/bin/env python3
"""Middle-button panning (pan_patch.py) on a scratch copy of the assembled canvas.

Run from the checkout root after assembly:
    python3 -B design-lab/tests/pan_test.py
Set DESIGN_LAB_BUILD to test another assembled plugin. Needs `luau` on PATH.
The scratch copy goes under $DEVTMP (default ~/Documents/dev/tmp) and is removed.
"""
import os
import re
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
sys.path.insert(0, str(LAB))
import pan_patch  # noqa: E402
from build import patch  # noqa: E402

BUILD = Path(os.environ.get("DESIGN_LAB_BUILD", LAB / "build" / "design-lab"))
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))


def copy_sources(dest):
    """The plugin's Luau and JSON only (no fonts or images)."""
    for f in BUILD.rglob("*"):
        if f.is_file() and f.suffix in (".luau", ".json"):
            out = dest / f.relative_to(BUILD)
            out.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(f, out)


def fake_ui(root):
    """Modules required under the luau CLI see no globals: in the scratch copy
    each module that reads the global `ui` requires tests/pan_ui.luau instead."""
    shutil.copy2(HERE / "pan_ui.luau", root / "pan_ui.luau")
    for f in root.rglob("*.luau"):
        if f.name.startswith("pan_"):
            continue
        text = f.read_text()
        if re.search(r"^local ui\b", text, re.M) or not re.search(r"(?<![.\w])ui\b", text):
            continue
        up = os.path.relpath(root / "pan_ui", f.parent)
        up = up if up.startswith(".") else "./" + up
        f.write_text(f'local ui = require("{up}").ui\n' + text)


@unittest.skipUnless((BUILD / "tab/canvas.luau").is_file(), f"no assembled plugin at {BUILD}")
class PanPatch(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="pan-test-", dir=SCRATCH))
        self.root = self.tmp / "design-lab"
        copy_sources(self.root)
        self.canvas = self.root / "tab/canvas.luau"
        # The build may already carry the patch once build.py runs it.
        if pan_patch.MARK not in self.canvas.read_text():
            pan_patch.integrate(self.root, patch)
        self.patched = self.canvas.read_text()
        fake_ui(self.root)
        shutil.copy2(HERE / "pan_harness.luau", self.root / "tab/pan_harness.luau")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def harness(self, mode):
        r = subprocess.run(["luau", str(self.root / "tab/pan_harness.luau"), "-a", mode],
                           capture_output=True, text=True, timeout=60)
        out = r.stdout + r.stderr
        self.assertEqual(r.returncode, 0, out)
        self.assertNotIn("FAIL", out)
        return out

    def test_patched_once(self):
        text = self.patched
        self.canvas.write_text(text)
        self.assertEqual(text.count("on_aux_press = function() end, on_aux_release = function() end"), 1)
        self.assertEqual(text.count("if mid and key == \"Escape\" then"), 1)
        # A second run finds no anchors and changes nothing.
        with self.assertRaises(ValueError):
            pan_patch.integrate(self.root, patch)
        self.assertEqual(self.canvas.read_text(), text)

    def test_host_with_aux_press_and_release(self):
        print(self.harness("aux").strip())

    def test_host_with_only_aux_press(self):
        print(self.harness("half").strip())

    def test_pinned_host_without_aux_press(self):
        print(self.harness("none").strip())

    def test_analyze(self):
        if not shutil.which("luau-analyze"):
            self.skipTest("no luau-analyze")
        self.canvas.write_text(self.patched)
        r = subprocess.run(["luau-analyze", str(self.canvas)], capture_output=True, text=True, timeout=120)
        mine = [line for line in (r.stdout + r.stderr).splitlines()
                if "canvas.luau" in line and any(w in line for w in ("on_aux_release", "mid", "Escape"))]
        self.assertEqual(mine, [], "\n".join(mine))


if __name__ == "__main__":
    unittest.main(verbosity=2)
