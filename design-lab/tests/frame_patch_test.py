"""frame_patch on a copy of the assembled tab/: every anchor applies once, the
names and agent marks leave the view-less marks canvas for one under the
board's view, agent_fx hides script-placed marks while the view moves, the
patched files compile, and the module's own tests pass. Run from the repo
root after assembly:
    python3 -B design-lab/tests/frame_patch_test.py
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
import frame_patch  # noqa: E402
from build import patch  # noqa: E402

BUILD = HERE / "build/design-lab"
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))

COMPILE = """
local src, name = ...
local f, err = loadstring(src, name)
if not f then error(err) end
print("compiled " .. name)
"""


def luau(*args):
    return subprocess.run(["luau", *args], capture_output=True, text=True)


@unittest.skipUnless((BUILD / "tab/canvas.luau").is_file(), "assemble design-lab first")
@unittest.skipUnless(shutil.which("luau"), "luau missing")
class FramePatch(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="frame-patch-", dir=SCRATCH))
        self.root = self.tmp / "design-lab"
        shutil.copytree(BUILD / "tab", self.root / "tab")
        canvas = (self.root / "tab/canvas.luau").read_text()
        if "design-frames-" not in canvas:
            frame_patch.integrate(self.root, patch)
        elif "frame_hits" not in canvas:
            # an assembly from before LABELS: bring it up to this patch
            (self.root / "tab/frame_marks.luau").write_text(frame_patch.MODULE)
            patch(self.root, "tab/canvas", frame_patch.LABELS)
        self.canvas = (self.root / "tab/canvas.luau").read_text()
        self.fx = (self.root / "tab/agent_fx.luau").read_text()

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def overlay_body(self):
        start = self.canvas.index("function draw_overlay_inner(")
        end = self.canvas.index("-- Prototype links", start)
        return self.canvas[start:end]

    def test_marks_leave_the_viewless_overlay(self):
        body = self.overlay_body()
        self.assertNotIn("glyph_frame(nx", body)
        self.assertNotIn("In progress", body)
        self.assertNotIn("Draw.speed.wip_ids(i)", body)
        # selection, hover and flashes are still drawn there
        self.assertIn("-- Flashes.", body)
        self.assertIn("-- Hover.", body)

    def test_frames_canvas_follows_the_board_view(self):
        start = self.canvas.index("local function frame_labels(")
        end = self.canvas.index("return ui.overlay(with_aux({", start)
        block = self.canvas[start:end]
        # Read the camera in this draw. A canvas_view attribute would force
        # glyphs back into the raster pyramid and blur them during motion.
        self.assertNotIn("view = function(): any", block)
        draw = block[block.index("draw = function"):]
        self.assertIn("local camera = view:get()", draw)
        self.assertIn("project_marks(c, camera, _w, _h, FrameMarks,", draw)
        self.assertIn("zoom = camera.zoom", draw)
        # under the selection's marks, over agent_fx
        self.assertIn("if selectedOnly then shown:get() else nil", draw)
        self.assertLess(self.canvas.index("AgentFx.Layer("), self.canvas.index("frame_labels(false), frame_labels(true)"))
        self.assertLess(self.canvas.index("design-frames-"), self.canvas.index("design-marks-"))
        self.assertIn('local FrameMarks = require("./frame_marks")', self.canvas)

    def test_agent_fx_quiet_while_moving(self):
        self.assertIn("moving = frame_moving", self.canvas)
        self.assertEqual(self.fx.count("o.moving and o.moving:get()"), 2)

    def test_input_handlers_untouched(self):
        before = (BUILD / "tab/canvas.luau").read_text()
        for name in ("on_aux_press", "on_aux_release", "on_pointer_move", "on_wheel", "on_key"):
            self.assertEqual(before.count(name), self.canvas.count(name), name)

    def test_patched_luau_compiles(self):
        for path in ("tab/canvas.luau", "tab/agent_fx.luau", "tab/frame_marks.luau"):
            script = self.tmp / "compile.luau"
            script.write_text(COMPILE)
            r = luau(str(script), "-a", (self.root / path).read_text(), path)
            self.assertEqual(r.returncode, 0, r.stderr + r.stdout)

    def test_module_tests(self):
        r = luau(str(HERE / "tests/frame_marks_test.luau"), "-a", frame_patch.MODULE)
        self.assertEqual(r.returncode, 0, r.stderr + r.stdout)
        self.assertIn("14 passed", r.stdout)

    def test_name_hits_follow_the_drawn_names(self):
        start = self.canvas.index("local function label_at(")
        body = self.canvas[start:self.canvas.index("\n\tend\n", start)]
        self.assertIn("FrameMarks.hit_w(frame_hits, n, r[3])", body)
        self.assertNotIn("6.5 *", body)
        self.assertLess(self.canvas.index("local frame_hits"), start)
        labels = self.canvas[self.canvas.index("local function frame_labels("):]
        self.assertIn("hits = frame_hits,", labels[:labels.index("return ui.overlay(")])
        # every press path still asks label_at first
        self.assertEqual(self.canvas.count("label_at(e.local_x, e.local_y)"), 2)

    def test_needs_speed_patch_first(self):
        other = self.tmp / "early"
        (other / "tab").mkdir(parents=True)
        (other / "tab/canvas.luau").write_text("local x = 1\n")
        with self.assertRaises(ValueError):
            frame_patch.integrate(other, patch)


if __name__ == "__main__":
    unittest.main()
