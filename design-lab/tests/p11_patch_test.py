"""Lane 11 parity patch (parity/p11_gradients.py) on a private copy of the
files it touches from the pristine assembled plugin.

    python3 -B design-lab/tests/p11_patch_test.py [--src ASSEMBLED/design-lab]

Checks every hook lands once, the result compiles, a second apply changes
nothing, and a copy without the overlay is refused.
"""
import argparse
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
from build import patch  # noqa: E402
import p11_gradients  # noqa: E402

SRC = Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab")
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
TOUCHED = ["engine/scene", "engine/pen", "engine/export", "tab/draw", "tab/speed", "tab/props", "tab/picker", "tab/canvas"]
OVERLAY = ["tab/mesh_paint", "tab/mesh_draw", "tab/paint_handles", "tab/mesh_panel", "tab/paint_clipboard",
           "tab/ext/p11_paints", "engine/mesh_scene", "engine/mesh_html", "engine/ext/p11_mesh"]
HOOKS = {
    "engine/scene": ['v.type == "mesh_gradient" or require("./mesh_scene").stashed(v)'],
    "engine/pen": ['require("../tab/mesh_paint").normalize(p)'],
    "engine/export": ['require("./mesh_scene").css(p, box)', 'require("./mesh_scene").begin(opts)', 'M.html = require("./mesh_scene").wrap(M.html)'],
    "tab/draw": ['mesh_draw().fill(c, it, m, op, p, shape_path, canvas_bounds, MeshNodes)', 'p = p.stand or p', 'MeshDraw = require("./mesh_draw")',
                 'MeshDraw.on_board = Motion.on_board', 'mesh_draw().stroke(c, it, m, op, mesh_p, s, shape_path, MeshNodes)',
                 'MeshNodes = nodes'],
    "tab/speed": ['set[p.mkey] = true'],
    "tab/props": ['label = "Mesh gradient"', 'target = if o.solid_only then nil else { ids = ids_l, slot = o.id }'],
    "tab/picker": ['local mesh_st = MeshPanel.state(p, props)', '{ value = "mesh", label = "Mesh" }',
                   'MeshPanel.to_mesh(mesh_st, props)', 'linear = plain_gradient_editor', 'MeshPanel.clip_buttons(L, props, square_btn)',
                   'kind0 = "gradient"', 'target: any?'],
    "tab/canvas": ['require("./mesh_draw").watch(view)', 'local PaintHandles = require("./paint_handles")', 'PaintHandles.press(ix:peek(), v, e.local_x, e.local_y',
                   'PaintHandles.move(ix:peek()', 'PaintHandles.hover(ix:peek()', 'PaintHandles.release()',
                   'PaintHandles.layer(tab_id, view, ix, look)'],
}


class Lane11Patch(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="p11-patch-", dir=SCRATCH))
        self.root = self.tmp / "design-lab"
        for rel in TOUCHED:
            dest = self.root / f"{rel}.luau"
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(SRC / f"{rel}.luau", dest)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def add_overlay(self):
        for rel in OVERLAY:
            dest = self.root / f"{rel}.luau"
            dest.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(HERE / "overlay" / f"{rel}.luau", dest)

    def test_refuses_without_overlay(self):
        with self.assertRaises(FileNotFoundError):
            p11_gradients.apply(self.root, patch)

    def test_hooks_land_once_and_compile(self):
        self.add_overlay()
        p11_gradients.apply(self.root, patch)
        for rel, needles in HOOKS.items():
            text = (self.root / f"{rel}.luau").read_text()
            for n in needles:
                self.assertEqual(text.count(n), 1, f"{rel}: {n!r}")
            self.assertIn(p11_gradients.MARK, text, rel)
        luauc = shutil.which("luau-compile")
        if luauc:
            files = [str(self.root / f"{rel}.luau") for rel in TOUCHED + OVERLAY]
            r = subprocess.run([luauc, "--null", *files], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)

    def test_second_apply_changes_nothing(self):
        self.add_overlay()
        p11_gradients.apply(self.root, patch)
        before = {rel: (self.root / f"{rel}.luau").read_text() for rel in TOUCHED}
        p11_gradients.apply(self.root, patch)
        after = {rel: (self.root / f"{rel}.luau").read_text() for rel in TOUCHED}
        self.assertEqual(before, after)

    def test_anchors_kept_for_later_lanes(self):
        self.add_overlay()
        p11_gradients.apply(self.root, patch)
        kept = {
            "engine/scene": '\telseif v.type == "gradient" then\n\t\tlocal kind = v.gradientType',
            "tab/draw": '\t\tif p.k == "image" then\n',
            "tab/picker": '\tlocal function image_editor(): Node\n',
            "tab/canvas": "\t\tlocal d = drag\n\t\tif not d then\n",
            "engine/export": '\t\telseif p.k == "image" then\n',
        }
        for rel, anchor in kept.items():
            self.assertIn(anchor, (self.root / f"{rel}.luau").read_text(), rel)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", type=Path, default=SRC)
    args, rest = ap.parse_known_args()
    SRC = args.src
    unittest.main(argv=[sys.argv[0], *rest])
