"""Lane 04 camera patch on a private copy of an assembled plugin: lanes 01 and
04 apply through the parity loader, every hook lands once, all Luau
compiles, luau-analyze reports nothing new in canvas.luau and shell.luau,
a second apply is a no-op, and the camera module tests pass. Run from the
repo root (DESIGN_LAB_SRC overrides the assembled plugin):
    python3 -B design-lab/tests/p04_camera_test.py
"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "parity"))
sys.path.insert(0, str(HERE))
import loader  # noqa: E402
from build import patch  # noqa: E402

SRC = Path(os.environ.get("DESIGN_LAB_SRC", HERE / "build/design-lab"))
if not (SRC / "tab/canvas.luau").is_file():
    SRC = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))


def analyze(tab, name):
    r = subprocess.run(["luau-analyze", f"{name}.luau"], cwd=tab, capture_output=True, text=True)
    out = set()
    for line in (r.stdout + r.stderr).splitlines():
        if f"/{name}.luau(" in line or line.startswith(f"{name}.luau("):
            msg = re.sub(r"^.*?\(\d+,\d+\): ", "", line)
            out.add(re.sub(r"at line \d+", "at line N", msg))
    return out


@unittest.skipUnless((SRC / "tab/canvas.luau").is_file(), "assemble design-lab first")
@unittest.skipUnless(shutil.which("luau"), "luau missing")
class P04Camera(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        cls.tmp = Path(tempfile.mkdtemp(prefix="p04-camera-", dir=SCRATCH))
        cls.root = cls.tmp / "design-lab"
        # tab/ and the files the loader and lane 01 touch; pack/ and assets stay out
        shutil.copytree(SRC / "tab", cls.root / "tab")
        shutil.copytree(SRC / "engine", cls.root / "engine", ignore=shutil.ignore_patterns("pack"))
        for f in ("service.luau", "zeron-plugin.json", "init.luau"):
            shutil.copyfile(SRC / f, cls.root / f)
        loader.copy_new_overlay(HERE / "overlay", cls.root)
        # the overlay's own versions of the camera modules (the copy may predate them)
        for rel in ("tab/cam.luau", "tab/cam_prefs.luau", "tab/cam_math.luau", "tab/cam_glide.luau", "tab/ext/p04_camera.luau"):
            shutil.copyfile(HERE / "overlay" / rel, cls.root / rel)
        cls.records = loader.apply_all(cls.root, patch, only={"01", "04"}, log=lambda *_: None)
        cls.canvas = (cls.root / "tab/canvas.luau").read_text()
        cls.shell = (cls.root / "tab/shell.luau").read_text()

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.tmp, ignore_errors=True)

    def test_lanes_applied(self):
        self.assertEqual([r["lane"] for r in self.records], ["p01_integration.py", "p04_camera.py"])
        self.assertTrue(all("warning" not in r for r in self.records))
        index = (self.root / "tab/parity_ext_index.luau").read_text()
        self.assertIn('require("./ext/p04_camera")', index)

    def test_hooks_once(self):
        for hook in ("local cam = Cam.attach(", "cam.stop()", "if cam.press(e) then", "if cam.move(e) then",
                     "if cam.release(_e) then", "cam.fling()\n\t\tend\n\t\tcursor", "cam.on_wheel(e, wheel, pan)",
                     "if cam.key(k) then", "cam.key_up(name)", "cam.blur()", "Cam.nudge(k.shift == true)",
                     "Cam.snap_box(Model, m, d.T", "Cam.move_delta(dx, dy, d.union0)", "Cam.draw_rect(x0, y0, w, h)",
                     "Cam.draw_line(d.px, d.py, cx, cy)", "Cam.line_place(node, l)", "cam.grid_layer(function(): { any }",
                     "end), cam.tool_layer(),", "insets = props.insets })",
                     "camera = cam.api,", "Cam.guides(Model.guides_for(m, d.T, v.zoom))"):
            self.assertEqual(self.canvas.count(hook), 1, hook)
        self.assertEqual(self.canvas.count("cam.sample("), 2)
        self.assertEqual(self.canvas.count("cam.begin()"), 2)
        self.assertEqual(self.canvas.count("Cam.snap_objects()"), 3)
        self.assertNotIn("pan(-e.dx, -e.dy)", self.canvas, "the old wheel body is gone")
        self.assertNotIn("local step = if k.shift then 10 else 1", self.canvas)
        self.assertIn('require("./cam").zoom_menu_rows(L)', self.shell)
        self.assertIn("api.camera.zoom_to(z, zx, 400)", self.shell)
        # The hub lists the extension's keys in the shortcuts sheet; rows of
        # our own there were listed twice and reported as a clash at runtime.
        for hook in ('local cam_prefs_open = require("./cam").prefs_panel()', "or (cam_prefs_open:get() and #(source.selection:get() or {}) == 0))",
                     "\t\t\tcam_prefs_open:set(false)\n", "if cam_prefs_open:get() and not props_open:peek() then"):
            self.assertEqual(self.shell.count(hook), 1, hook)
        self.assertNotIn('title = "Zoom tool"', self.shell)
        self.assertNotIn('label = "Pixel grid", keys', self.shell)

    def test_resize_and_first_fit(self):
        # Lane 17 (01+17 build with 2a8d5f475): the board left the screen
        # after a Properties toggle or a document change, as the editor grew
        # past its clipped bottom and every resize re-centred the view; and it
        # first opened half under Properties.
        for hook in ('local CamMath: any = require("./cam_math")', "CamMath.resized(v, now, s, root_boxes(), ins)",
                     "s.w < CamMath.FIT_MIN or s.h < CamMath.FIT_MIN", "local whole = CamMath.first_whole(s, ins)",
                     "fit_rect(extent(), 1, whole)", "CamMath.reach(v, root_boxes(), s, ins)",
                     "if CamMath.same_view(v, auto_view) and CamMath.refits(now, s, auto_home) then",
                     "\t\tfirst_fit(s)\n\t\tauto_home = { w = s.w, h = s.h }\n",
                     "auto_view = if v then { x = v.x, y = v.y, zoom = v.zoom } else nil",
                     "auto_home = { w = s.w, h = s.h }\n\tend)"):
            self.assertEqual(self.canvas.count(hook), 1, hook)
        # the per-object walk runs on a size change and the first sight only,
        # never in a pan or zoom path
        self.assertEqual(self.canvas.count("root_boxes()"), 3, "definition, on_resize, first_fit")
        self.assertEqual(self.canvas.count("CamMath.resized("), 1)
        self.assertNotIn("set_view(v.x + (s.w - now.w)/2, v.y + (s.h - now.h)/2, v.zoom)", self.canvas)
        self.assertNotIn("if view:peek() or s.w <= 0 or #list == 0 then", self.canvas)
        # Shift+1 / Zoom to fit keeps the whole board, as Pen's.
        self.assertRegex(self.canvas, r"local function fit\(\)\n\s+fit_rect\(extent\(\), 1, true\)\n")

    def test_shift_minus_is_the_canvas(self):
        # zgx's window zoom takes Ctrl with = + - _ (zoom.rs is_zoom_key) when
        # no node did; the canvas took + but not _, so Ctrl+Shift+- shrank the
        # whole app.
        self.assertEqual(self.canvas.count('if k.cmd and (key == "-" or key == "_") then'), 1)
        self.assertIn('if k.cmd and (key == "=" or key == "+") then', self.canvas)

    def test_reapply_noop(self):
        import importlib.util
        spec = importlib.util.spec_from_file_location("p04", HERE / "parity/p04_camera.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        mod.apply(self.root, patch)
        self.assertEqual((self.root / "tab/canvas.luau").read_text(), self.canvas)

    def test_prefs_use_plugin_store(self):
        # Runtime: tab modules have no `zeron` global (init.luau keeps its
        # instance local), so the preferences fell back to a per-run state and
        # were lost on restart. They take zeron.store from the plugin library.
        prefs = (self.root / "tab/cam_prefs.luau").read_text()
        self.assertIn('require("../zeron")("design-lab")', prefs)
        self.assertNotIn("(zeron :: any)", prefs)
        self.assertIn('z.store("camera", {})', prefs)
        # an offline host whose shared state has no peek/get (lanes 05/06 fakes)
        # must not break the camera: peek falls back to get, else the next backing
        self.assertIn("local readable = if okz and store then peekable(store) else nil", prefs)
        self.assertIn("return nil -- not readable at all: the next backing", prefs)
        lib = (SRC / "zeron.luau").read_text()
        self.assertIn("function M.store(key: string, default: any)", lib)
        self.assertIn('require("./zeron")("design-lab")', (self.root / "init.luau").read_text())

    def test_compiles(self):
        bad = loader.analyze(self.root)
        self.assertEqual(bad, [], bad[:5])

    def test_no_pcall_require(self):
        for rel in ("tab/cam.luau", "tab/cam_prefs.luau", "tab/cam_math.luau", "tab/cam_glide.luau", "tab/ext/p04_camera.luau"):
            self.assertNotIn("pcall(require", (self.root / rel).read_text(), rel)

    @unittest.skipUnless(shutil.which("luau-analyze"), "luau-analyze missing")
    def test_no_new_analyzer_problems(self):
        for name in ("canvas", "shell"):
            before = analyze(SRC / "tab", name)
            after = analyze(self.root / "tab", name)
            self.maxDiff = None
            self.assertEqual(sorted(after - before), [], name)

    def test_module_tests(self):
        repo = HERE.parent
        r = subprocess.run(["luau", "design-lab/tests/cam_test.luau", "-a",
                            (HERE / "overlay/tab/cam.luau").read_text(),
                            (HERE / "overlay/tab/ext/p04_camera.luau").read_text()],
                           cwd=repo, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
        self.assertIn("cam_test ok", r.stdout)
        r = subprocess.run(["luau", "design-lab/tests/wheel_test.luau"], cwd=repo, capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, "wheel_test (zoom clarity / pacing) must stay green: " + r.stdout + r.stderr)


if __name__ == "__main__":
    unittest.main(verbosity=2)
