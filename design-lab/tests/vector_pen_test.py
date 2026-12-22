"""Vector pen lane (07) against an assembled Design Lab: the loader applies
parity/p07_vector_pen.py to a private copy, the patch is idempotent, every
anchor lands once, and the Luau suites run inside the copy.
Needs an assembled plugin (DESIGN_LAB_SRC, default the baseline build) and
`luau` on PATH. Run from the repo root:
    python3 -B design-lab/tests/vector_pen_test.py
"""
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
from parity import loader  # noqa: E402

SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
SRC = Path(os.environ.get(
    "DESIGN_LAB_SRC",
    Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"))


@unittest.skipUnless(SRC.is_dir() and shutil.which("luau") and shutil.which("luau-compile"),
                     "needs an assembled plugin, luau and luau-compile")
class VectorPen(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        cls.tmp = Path(tempfile.mkdtemp(prefix="vector-pen-", dir=SCRATCH))
        cls.root = cls.tmp / "design-lab"
        shutil.copytree(SRC, cls.root, symlinks=False,
                        ignore=shutil.ignore_patterns("*.png", "*.jpg", "*.wasm", "fonts", "vu"))
        overlay = HERE / "overlay"
        for f in overlay.rglob("*.luau"):
            dst = cls.root / f.relative_to(overlay)
            if not dst.exists():
                dst.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(f, dst)
        cls.recs = loader.apply_all(cls.root, patch, only={"01", "07"}, log=lambda *_: None)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_lane_applied(self):
        self.assertIn("p07_vector_pen.py", [r["lane"] for r in self.recs])
        for name in ("tab/vector_path.luau", "tab/vector_edit.luau", "tab/ext/p07_vector.luau", "engine/vector_op.luau"):
            self.assertTrue((self.root / name).is_file(), name)

    def test_hooks_once(self):
        canvas = (self.root / "tab/canvas.luau").read_text()
        self.assertIn("(design-lab vector pen)", canvas)
        self.assertEqual(canvas.count('require("./vector_edit")'), 1)
        for hook in ("VEC.press(", "VEC.move(", "VEC.release(", "VEC.key(", "VEC.draw(", "VEC.hover_at("):
            self.assertEqual(canvas.count(hook), 1, hook)
        # a new, empty Design gets its default view on the first press
        self.assertEqual(canvas.count("a new, empty Design: the default view"), 1)
        self.assertEqual((self.root / "engine/ops.luau").read_text().count('RUN.vector = require("./vector_op")'), 1)
        self.assertIn("shapes == nil", (self.root / "tab/draw.luau").read_text())

    def test_idempotent(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location("p07", HERE / "parity/p07_vector_pen.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        before = (self.root / "tab/canvas.luau").read_text()
        mod.apply(self.root, patch)
        self.assertEqual((self.root / "tab/canvas.luau").read_text(), before)

    def test_compiles(self):
        files = [self.root / n for n in ("tab/canvas.luau", "tab/draw.luau", "engine/ops.luau",
                                          "tab/vector_edit.luau", "tab/vector_path.luau",
                                          "tab/ext/p07_vector.luau", "engine/vector_op.luau")]
        for f in files:
            r = subprocess.run(["luau-compile", "--null", str(f)], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, f"{f}: {r.stdout}{r.stderr}")

    def test_luau_suites(self):
        shutil.copy2(HERE / "tests/vector_edit_test.luau", self.root / "vector_edit_test.luau")
        r = subprocess.run(["luau", "vector_edit_test.luau"], cwd=self.root, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("0 failed", r.stdout)
        # The inspector against a ui whose state refuses userdata, in a copy of
        # its own (tab/pointer.luau there is the test's stand-in).
        insp = self.tmp / "inspector"
        shutil.copytree(self.root / "tab", insp / "tab")
        shutil.copytree(self.root / "engine", insp / "engine", ignore=shutil.ignore_patterns("pack"))
        shutil.copy2(HERE / "tests/vector_inspector_ui_stub.luau", insp / "tab/pointer.luau")
        shutil.copy2(HERE / "tests/vector_inspector_test.luau", insp / "vector_inspector_test.luau")
        r = subprocess.run(["luau", "vector_inspector_test.luau"], cwd=insp, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("0 failed", r.stdout)
        src = (HERE / "overlay/tab/vector_path.luau").read_text()
        r = subprocess.run(["luau", str(HERE / "tests/vector_path_test.luau"), "-a", src], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("0 failed", r.stdout)


if __name__ == "__main__":
    unittest.main()
