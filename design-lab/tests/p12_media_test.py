"""Lane 12 (image fills, strokes, media clipboard) on an assembled plugin.

Applies lanes 01 and 12 with the parity loader to a private copy of an
assembled plugin, then checks the patched files, re-applying, the manifest,
the analyzer and the Luau suite (tests/p12_media_test.luau). Run from the repo
root:
    python3 -B design-lab/tests/p12_media_test.py [--src ASSEMBLED_PLUGIN]
The source defaults to $P12_SRC or the Design Lab worktree's build; it is only
read. The private copy goes under $DEVTMP (never /tmp) and is removed after.
"""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE / "parity"))

DEFAULT_SRC = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
SRC = Path(os.environ.get("P12_SRC", DEFAULT_SRC))

PATCHED = ["engine/scene", "engine/images", "tab/draw", "engine/export", "engine/designs", "service", "tab/service_source", "tab/props", "tab/picker", "tab/canvas", "tab/shell"]
OWN = ["engine/image_crop", "engine/stroke_dash", "engine/ext/p12_media", "tab/image_paint", "tab/stroke_paint",
       "tab/stroke_options", "tab/image_crop_editor", "tab/media_clipboard", "tab/ext/p12_media", "tab/p12_host"]
# Window modules the Luau suite loads from source (they need a fake `ui`).
WINDOW = ["tab/image_paint", "tab/stroke_paint", "tab/stroke_options", "tab/image_crop_editor", "tab/media_clipboard",
          "tab/p12_host"]


def digest(root):
    h = hashlib.sha256()
    for p in sorted(root.rglob("*")):
        if p.is_file() and p.suffix in (".luau", ".json"):
            h.update(str(p.relative_to(root)).encode())
            h.update(p.read_bytes())
    return h.hexdigest()


class Lane12(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        if not (SRC / "zeron-plugin.json").is_file():
            raise unittest.SkipTest(f"no assembled plugin at {SRC}")
        SCRATCH.mkdir(parents=True, exist_ok=True)
        cls.tmp = Path(tempfile.mkdtemp(prefix="p12-media-", dir=SCRATCH))
        out = cls.tmp / "out"
        r = subprocess.run([sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(SRC), "--out", str(out),
                            "--only", "01,12", "--analyze"], capture_output=True, text=True)
        cls.loader_log = r.stdout + r.stderr
        if r.returncode != 0:
            raise AssertionError("loader failed:\n" + cls.loader_log)
        cls.root = out / "design-lab"

    @classmethod
    def tearDownClass(cls):
        if getattr(cls, "tmp", None):
            shutil.rmtree(cls.tmp, ignore_errors=True)

    def text(self, rel):
        return (self.root / (rel + ".luau")).read_text()

    def test_loader_applied_and_compiled(self):
        self.assertIn("p12_media.py", self.loader_log)
        self.assertIn("all Luau files compile", self.loader_log)

    def test_every_hook_landed(self):
        for rel in PATCHED:
            self.assertIn("-- (lane 12)", self.text(rel), rel)
        draw = self.text("tab/draw")
        self.assertNotIn("pcall(c.image, c, bitmap,", draw, "image fills go through ImagePaint")
        self.assertNotIn("pcall(c.image, c, src,", draw, "image fills go through ImagePaint")
        self.assertEqual(draw.count("pcall(ImagePaint.draw,"), 2)
        self.assertIn("StrokePaint.sides(c, it, m, s, paint, apply)", draw)
        self.assertIn("on_file_drop", self.text("tab/canvas"))
        self.assertIn("i.w AS w, i.h AS h", self.text("engine/images"))
        export = self.text("engine/export")
        self.assertEqual(export.count('images = require("./image_crop").export_sizes(doc, opts, screens)'), 2)
        self.assertNotIn("p12_sizes", export, "no line of lane 12's at the function's head, where other lanes insert")
        self.assertIn("pre = p12_pre", export)
        self.assertEqual(export.count('{el.pre or ""}'), 2)
        self.assertIn("function M.did_of(doc: any)", self.text("engine/designs"))
        self.assertIn("sizes = Images.links(d.did)", self.text("service"))
        self.assertIn('svg_attrs(item.stroke)', self.text("engine/export"))

    def test_manifest_asks_for_the_clipboard(self):
        import json
        m = json.loads((self.root / "zeron-plugin.json").read_text())
        self.assertIn("clipboard", m.get("permissions", []))

    def test_reapplying_changes_nothing(self):
        from build import patch
        import p12_media
        before = digest(self.root)
        p12_media.apply(self.root, patch)
        self.assertEqual(digest(self.root), before)

    def test_media_clipboard_requires_no_other_lane(self):
        # (lane 03's file session, lane 08's ia_clip, lane 14's libraries and lane 08's Canvas code all
        # reach it back; tab/p12_host.luau, attached by the Shell, provides them)
        import re
        mods = set(re.findall(r'require\("([^"]+)"\)', self.text("tab/media_clipboard")))
        self.assertEqual(mods, {"./pointer", "../zeron", "./toast"})
        host = self.text("tab/p12_host")
        for mod in ("./file_session", "./ia_clip", "./libraries", "./media_clipboard"):
            self.assertIn(f'require("{mod}")', host, mod)

    def test_own_modules_analyze_clean(self):
        if not shutil.which("luau-analyze"):
            self.skipTest("no luau-analyze")
        files = [str(self.root / (rel + ".luau")) for rel in OWN]
        r = subprocess.run(["luau-analyze", *files], capture_output=True, text=True, cwd=self.root)
        own = []
        for line in (r.stdout + r.stderr).splitlines():
            if not any(rel + ".luau" in line for rel in OWN):
                continue
            # (window modules use the host's global `ui`, as tab/draw.luau does)
            if "Unknown global 'ui'" in line:
                continue
            own.append(line)
        self.assertEqual(own, [], "\n".join(own))

    def test_luau_suite(self):
        if not shutil.which("luau"):
            self.skipTest("no luau")
        test = self.root / "p12_media_test.luau"
        shutil.copy(HERE / "tests/p12_media_test.luau", test)
        args = []
        for rel in WINDOW:
            args += [rel, (self.root / (rel + ".luau")).read_text()]
        r = subprocess.run(["luau", test.name, "-a", *args], capture_output=True, text=True, cwd=self.root)
        out = r.stdout + r.stderr
        print(out.strip().splitlines()[-1] if out.strip() else "(no output)")
        self.assertEqual(r.returncode, 0, out)
        self.assertIn("0 failed", out)



if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", type=Path)
    a, rest = ap.parse_known_args()
    if a.src:
        SRC = a.src
    unittest.main(argv=[sys.argv[0], *rest], verbosity=2)
