"""native.py merges the compositor lanes' edit lists into one rewrite per file
and refuses no-op backends that would be advertised. No cargo needed:
    python3 -B design-lab/tests/native_hooks_test.py
"""
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
import native  # noqa: E402

SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))


class Hooks(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="native-hooks-", dir=SCRATCH))

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def lane(self, name, body, files=None):
        d = self.tmp / name
        d.mkdir()
        (d / "hooks.py").write_text(body)
        for rel, text in (files or {}).items():
            (d / rel).write_text(text)
        return d

    def test_order_and_files(self):
        self.lane("native_api10", "def patches():\n    return {('zgx', 'canvas', 'rs'): [('A', 'B')], ('zgx-gpu', 'canvas', 'rs'): [('m', 'n')]}\n")
        self.lane("native_cpu32", "from pathlib import Path\nHERE = Path(__file__).parent\n"
                  "FILES = {'crates/zgx-gpu/src/layer_cpu.rs': HERE / 'layer_cpu.rs'}\n"
                  "def patches():\n    return {('zgx-gpu', 'canvas', 'rs'): [('n', 'o')]}\n",
                  {"layer_cpu.rs": "// cpu"})
        merged, files = native.collect_hooks(native.HOOKS, here=self.tmp)
        self.assertEqual(merged[("zgx-gpu", "canvas", "rs")], [("m", "n"), ("n", "o")])
        self.assertEqual(list(files), ["crates/zgx-gpu/src/layer_cpu.rs"])

    def test_bad_keys_and_paths(self):
        self.lane("native_api10", "def patches():\n    return {'canvas': []}\n")
        with self.assertRaisesRegex(ValueError, "crate, name, ext"):
            native.collect_hooks(native.HOOKS, here=self.tmp)
        shutil.rmtree(self.tmp / "native_api10")
        self.lane("native_gpu31", "FILES = {'../../etc/x': __file__}\n")
        with self.assertRaisesRegex(ValueError, "under crates/"):
            native.collect_hooks(native.HOOKS, here=self.tmp)

    def tree(self, gpu_text, api=True, script="", extra=None):
        base = self.tmp / "tree"
        if base.exists():
            shutil.rmtree(base)
        for d in ("zgx/src", "zgx-gpu/src/canvas/board", "zgx-script/src"):
            (base / "crates" / d).mkdir(parents=True)
        (base / "crates/zgx/src/canvas.rs").write_text("pub mod layer_support {}" if api else "")
        (base / "crates/zgx-gpu/src/canvas.rs").write_text(gpu_text)
        (base / "crates/zgx-script/src/canvas.rs").write_text(script or "pub fn install(lua: &Lua) {\n}\n")
        for rel, text in (extra or {}).items():
            (base / "crates" / rel).write_text(text)
        return base

    # Lane 32's CPU entry points, each routing layered canvases (cpu32.md route checklist)
    ROUTED = ("fn picture_up_to(&self) { if l { layer_cpu::draw(x); } }\n"
              "fn paint_with_text(&self) { { layer_cpu::draw(y); } }\n"
              "fn rasterize_pixels(&self) { layer_cpu::paint_range_words(z); }\n"
              "fn paint_into(&self) { layer_cpu::paint_range(w); }\n"
              "pub fn register_layer_cpu() { layer_support::register_cpu(BITS); }\n"
              "// lane10:layer-cpu\n// lane10:layer-cpu-skip\n")
    SCRIPT = "pub fn install(lua: &Lua) {\n    zgx_gpu::canvas::register_layer_cpu();\n}\n"
    GPU = {"zgx-gpu/src/canvas/board/layers31.rs": "pub fn draw() {}",
           "zgx-gpu/src/canvas/board.rs": "fn submit() { if let Some(x) = layers31::draw() {} register_gpu(BITS); }"}

    def test_backend_assertions(self):
        noop = "// lane10:layer-cpu\n// lane10:layer-gpu\n"
        native.check_backends(self.tree(noop), set())  # API only: fine, nothing advertised
        with self.assertRaisesRegex(ValueError, "no-op arm would be advertised"):
            native.check_backends(self.tree(noop + "layer_support::register_gpu(BITS);"), set())
        with self.assertRaisesRegex(ValueError, "never calls"):
            native.check_backends(self.tree("// lane10:layer-gpu\n"), {"native_cpu32"})
        native.check_backends(self.tree("register_gpu(1)", api=False), set())  # before lane 10: skipped

    def test_cpu_needs_registration_and_every_route(self):
        # lane 10's CPU arms may stay (unreachable once routed); all five routes present: passes
        native.check_backends(self.tree(self.ROUTED + "// lane10:layer-gpu\n", script=self.SCRIPT), {"native_cpu32"})
        # negative: registration present, one route removed (tiles/pans through paint_with_text)
        cut = self.ROUTED.replace("fn paint_with_text(&self) { { layer_cpu::draw(y); } }", "fn paint_with_text(&self) { {} }")
        with self.assertRaisesRegex(ValueError, "fn paint_with_text .* does not route layers"):
            native.check_backends(self.tree(cut, script=self.SCRIPT), {"native_cpu32"})
        # picture (render_canvas, export) and window text routes are checked too
        for fn, call in (("picture_up_to", "layer_cpu::draw(x);"), ("rasterize_pixels", "layer_cpu::paint_range_words(z);")):
            with self.assertRaisesRegex(ValueError, f"fn {fn} "):
                native.check_backends(self.tree(self.ROUTED.replace(call, ""), script=self.SCRIPT), {"native_cpu32"})
        # the headless first draw needs the install hook
        with self.assertRaisesRegex(ValueError, "fn install .*register_layer_cpu"):
            native.check_backends(self.tree(self.ROUTED), {"native_cpu32"})
        # a removed entry point is an error, not a pass
        with self.assertRaisesRegex(ValueError, "has no fn paint_into"):
            native.check_backends(self.tree(self.ROUTED.replace("fn paint_into", "fn other"), script=self.SCRIPT),
                                  {"native_cpu32"})

    def test_gpu_needs_arm_replaced_registration_and_route(self):
        both = {"native_cpu32", "native_gpu31"}
        native.check_backends(self.tree(self.ROUTED, script=self.SCRIPT, extra=self.GPU), both)
        with self.assertRaisesRegex(ValueError, "lane10:layer-gpu is still"):
            native.check_backends(self.tree(self.ROUTED + "// lane10:layer-gpu\n", script=self.SCRIPT, extra=self.GPU), both)
        unrouted = dict(self.GPU, **{"zgx-gpu/src/canvas/board.rs": "fn submit() { register_gpu(BITS); }"})
        with self.assertRaisesRegex(ValueError, "calls layers31::"):
            native.check_backends(self.tree(self.ROUTED, script=self.SCRIPT, extra=unrouted), both)

    def test_native_merges_into_one_update(self):
        text = (HERE / "native.py").read_text()
        self.assertIn('for crate in ("zgx", "zgx-script", "zgx-gpu", "zgx-desktop")', text)
        self.assertIn("extra.pop((crate, name, ext), [])", text)
        self.assertLess(text.index("check_backends(base"), text.index('print("paths = "'))


if __name__ == "__main__":
    unittest.main()
