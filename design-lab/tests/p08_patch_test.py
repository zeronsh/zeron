"""Lane 08 (shapes and layout) on a private copy of an assembled plugin.

Applies lanes 01 and 08 with parity/loader.py into a fresh scratch folder,
then checks: every anchor applied once and kept whole (later lanes still
match), re-applying is a no-op, the manifest gained the clipboard grant and
still parses, every Luau file compiles, the lane stays under its size budget,
and the Luau tests pass on the patched files:
  tests/p08_shapes_test.luau   polygons, arcs, icons, SVG paste, Properties
  tests/p08_layout_test.luau   include stroke in layout, flex edge cases
  tests/p08_unlayout_test.luau Remove flex layout on the real Draft and ops,
                               frames, instances and layers inside them
  tests/p08_export_test.luau   Pen write/read and HTML export of radius,
                               arcs, icons and include-stroke frames
tests/p08_combo_test.py runs the Canvas with lanes 04, 12 and 21 as well.

    python3 -B design-lab/tests/p08_patch_test.py

DESIGN_LAB_SRC overrides the assembly (default: the read-only baseline).
"""
import json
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
import p08_shapes_layout as lane  # noqa: E402

SRC = Path(os.environ.get("DESIGN_LAB_SRC", Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"))
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
BUDGET = 150 * 1024

OWN = ["tab/shape_geom_p08.luau", "tab/canvas_p08.luau", "tab/shape_props_p08.luau", "tab/icon_browser_p08.luau",
       "engine/icon_catalog_p08.luau", "engine/icon_sets_p08.luau", "tab/ext/p08_shapes.luau"]
SHAPES_DEPS = ["tab/shape_geom_p08", "tab/canvas_p08", "tab/shape_props_p08", "tab/icon_browser_p08",
               "engine/icon_catalog_p08", "engine/icon_sets_p08", "engine/local_icons", "engine/svg"]


def luau(*args):
    return subprocess.run(["luau", *args], capture_output=True, text=True, timeout=300)


@unittest.skipUnless((SRC / "tab/canvas.luau").is_file(), "no assembled plugin")
@unittest.skipUnless(shutil.which("luau"), "luau missing")
class Lane08(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        cls.tmp = Path(tempfile.mkdtemp(prefix="p08-", dir=SCRATCH))
        r = subprocess.run([sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(SRC),
                            "--out", str(cls.tmp), "--only", "01,08", "--analyze"],
                           capture_output=True, text=True, timeout=900)
        cls.log = r.stdout + r.stderr
        if r.returncode != 0:
            raise AssertionError("loader failed:\n" + cls.log)
        cls.root = cls.tmp / "design-lab"

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def text(self, rel):
        return (self.root / rel).read_text()

    def test_compiles(self):
        self.assertIn("all Luau files compile", self.log)

    def test_overlay_present(self):
        for rel in OWN:
            self.assertTrue((self.root / rel).is_file(), rel)

    def test_anchors_applied_and_kept(self):
        lists = [("engine/layout.luau", lane.LAYOUT), ("engine/scene.luau", lane.SCENE),
                 ("tab/draw.luau", lane.DRAW), ("tab/props.luau", lane.PROPS),
                 ("tab/canvas.luau", lane.CANVAS), ("tab/ia_clip.luau", lane.IA_CLIP),
                 ("engine/ops.luau", lane.OPS), ("engine/export.luau", lane.EXPORT)]
        if "local ext_ctx = {" in self.text("tab/shell.luau"):
            lists.append(("tab/shell.luau", lane.SHELL))
        if (self.root / "engine/vx_geom.luau").is_file():
            lists.append(("engine/vx_geom.luau", lane.VX))
        for rel, reps in lists:
            text = self.text(rel)
            for before, after in reps:
                self.assertEqual(text.count(after), 1, f"{rel}: {after[:60]!r}")
                # later lanes still find the original anchor
                self.assertIn(before, after, f"{rel}: anchor not kept {before[:60]!r}")
        self.assertIn('require("./icon_catalog_p08").svg(name)', self.text("engine/icons.luau"))

    def test_reapply_is_noop(self):
        from build import patch
        before = self.text("tab/canvas.luau")
        lane.apply(self.root, patch)
        self.assertEqual(before, self.text("tab/canvas.luau"))

    def test_manifest(self):
        m = json.loads(self.text("zeron-plugin.json"))
        self.assertIn("clipboard", m["permissions"])
        self.assertNotIn("network", m["permissions"])

    def test_extension_registered(self):
        index = self.text("tab/parity_ext_index.luau")
        self.assertIn("p08_shapes", index)

    def test_size_budget(self):
        own = sum((self.root / rel).stat().st_size for rel in OWN)
        self.assertLess(own + 11 * 1024, BUDGET, f"{own} bytes of lane 08 modules (+ ~10 KiB of patches)")

    def test_shapes_luau(self):
        args = []
        for rel in SHAPES_DEPS:
            args += [rel, self.text(rel + ".luau")]
        r = luau(str(HERE / "tests/p08_shapes_test.luau"), "-a", *args)
        print(r.stdout.strip())
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("0 failed", r.stdout)

    def test_layout_luau(self):
        r = luau(str(HERE / "tests/p08_layout_test.luau"), "-a", "patched", self.text("engine/layout.luau"),
                 "plain", (SRC / "engine/layout.luau").read_text())
        print(r.stdout.strip())
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("0 failed", r.stdout)

    def root_luau(self, name):
        dest = self.root / name
        shutil.copy(HERE / "tests" / name, dest)
        try:
            r = subprocess.run(["luau", dest.name], cwd=self.root, capture_output=True, text=True, timeout=300)
        finally:
            dest.unlink()
        print(r.stdout.strip())
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("0 failed", r.stdout)

    def test_unlayout_luau(self):
        self.root_luau("p08_unlayout_test.luau")

    def test_export_luau(self):
        self.root_luau("p08_export_test.luau")

    def test_no_bare_relative_pcall_require(self):
        import re
        for rel in OWN:
            self.assertIsNone(re.search(r"pcall\(\s*require\s*,", self.text(rel)), rel)


if __name__ == "__main__":
    unittest.main(verbosity=2)
