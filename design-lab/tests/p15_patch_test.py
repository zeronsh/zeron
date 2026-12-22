"""Lane 15 parity patch: anchors hold on an assembled plugin, the patch is
idempotent and declares the design_shader tool. Uses the assembled plugin in
DESIGN_LAB_BUILD (default design-lab/build/design-lab) read only: only the
patched files are copied to a scratch folder. Run from the repo root:
    python3 -B design-lab/tests/p15_patch_test.py
"""
import importlib.util
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "parity"))
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
BUILD = Path(os.environ.get("DESIGN_LAB_BUILD", HERE / "build" / "design-lab"))
FILES = ["engine/scene.luau", "engine/stream.luau", "engine/library.luau", "engine/design_project.luau",
         "engine/design_file.luau", "engine/export.luau", "tab/motion.luau", "tab/draw.luau", "zeron-plugin.json"]


def lane():
    spec = importlib.util.spec_from_file_location("p15_shaders", HERE / "parity" / "p15_shaders.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


@unittest.skipUnless((BUILD / "zeron-plugin.json").is_file(), "no assembled plugin")
class Patch(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="p15-", dir=SCRATCH))
        for rel in FILES:
            (self.tmp / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(BUILD / rel, self.tmp / rel)

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def read(self, rel):
        return (self.tmp / rel).read_text()

    def test_applies_once(self):
        m = lane()
        m.apply(self.tmp, None)
        first = {rel: self.read(rel) for rel in FILES}
        m.apply(self.tmp, None)
        self.assertEqual(first, {rel: self.read(rel) for rel in FILES}, "a second apply changes nothing")
        scene = first["engine/scene.luau"]
        self.assertIn('require("./lab_shader").scene(out)', scene)
        self.assertIn("item.fx = effects(node.effect, opts.images)", scene)
        self.assertIn('require("./lab_shader").scene_effect(e, images)', scene)
        stream = first["engine/stream.luau"]
        self.assertIn('"^custom/%x+[%x%+]*$"', stream)
        self.assertLess(stream.index('require("./lab_shader").reply'), stream.index("if frame.gone then"))
        motion = first["tab/motion.luau"]
        self.assertIn("roles=p.labInputs", motion)
        self.assertIn('require("./shader_input")', motion)
        draw = first["tab/draw.luau"]
        self.assertIn("it.fxl", draw)
        self.assertIn("not it.fxs and", draw)
        self.assertIn("if p.inputId and not bitmap and not p.labInputs then continue end", draw)
        self.assertIn('require("./lab_shader").note(url, images)', first["engine/scene.luau"])
        export = first["engine/export.luau"]
        self.assertEqual(export.count('require("./lab_shader").html_items('), 2, "both places Export.html builds scene items")
        self.assertIn("PLACEHOLDER", first["engine/library.luau"])
        self.assertIn("effect = labEffect", first["engine/design_project.luau"])
        self.assertIn("x.labKey = labKey", first["engine/design_file.luau"])
        tools = {t["name"]: t for t in json.loads(first["zeron-plugin.json"])["tools"]}
        self.assertIn("design_shader", tools)
        self.assertEqual(tools["design_shader"]["input"]["required"], ["action"])

    def test_export_hooks_follow_lane_12(self):
        # Lane 12 (5cb7fd535) passes its picture sizes to both Scene.items
        # calls before lane 15 applies: the hooks must find either form.
        rel = "engine/export.luau"
        f = self.tmp / rel
        pristine = f.read_text()
        p12 = pristine.replace("local its = Scene.items(rt, { icons = opts.icons, screens = screens, vsets = vsets",
                               "local its = Scene.items(rt, { images = p12_sizes, icons = opts.icons, screens = screens, vsets = vsets")
        p12 = p12.replace("entry.items or Scene.items(root, { icons = opts.icons, screens = screens, vsets = vsets",
                          "entry.items or Scene.items(root, { images = p12_sizes, icons = opts.icons, screens = screens, vsets = vsets")
        self.assertEqual(p12.count("images = p12_sizes"), 2)
        f.write_text(p12)
        m = lane()
        m.apply(self.tmp, None)
        text = f.read_text()
        self.assertIn("local its = Scene.items(rt, { images = p12_sizes, icons = opts.icons, screens = screens, vsets = vsets })\n"
                      '\t\tits = require("./lab_shader").html_items(its, opts)\n', text)
        self.assertIn('local items = entry.items or require("./lab_shader").html_items(Scene.items(root, { images = p12_sizes, '
                      "icons = opts.icons, screens = screens, vsets = vsets }), opts)\n", text)
        self.assertEqual(text.count("images = p12_sizes"), 2, "lane 12's sizes kept")
        m.apply(self.tmp, None)
        self.assertEqual(f.read_text(), text, "idempotent")
        # an export without either site fails loudly
        f.write_text(pristine.replace("local its = Scene.items(rt,", "local its = Other.items(rt,"))
        with self.assertRaises(ValueError):
            lane()._export(self.tmp)

    def test_gpu_path_untouched(self):
        # Library shaders keep their ids; only custom/ ids take the new branch.
        lane().apply(self.tmp, None)
        self.assertIn('local live = if #url <= 160 then (string.match(url, "^lab:(shader/', self.read("engine/scene.luau"))


if __name__ == "__main__":
    unittest.main()
