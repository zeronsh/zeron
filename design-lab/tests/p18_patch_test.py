"""Lane 18 patch: anchors land once on the real baseline files, re-apply is a no-op, bad input fails loudly.
Copies four small files of the assembled baseline into a private scratch dir. Run from the repo root:
    DESIGN_LAB_SRC=PATH_TO_ASSEMBLED_DESIGN_LAB python3 -B design-lab/tests/p18_patch_test.py
"""
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE / "parity"))
import p18_image_edit as p18  # noqa: E402

SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
SRC = Path(os.environ.get("DESIGN_LAB_SRC", Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"))
FILES = ("engine/library.luau", "engine/agent.luau", "service.luau", "zeron-plugin.json")
OVERLAY = ("engine/imgcodec.luau", "engine/imgops.luau", "engine/imgedit.luau",
           "engine/ext/p18_image_edit.luau", "tab/imgedit_sheet.luau", "tab/ext/p18_image_edit.luau")


@unittest.skipUnless(all((SRC / f).is_file() for f in FILES), f"assembled baseline not found at {SRC}")
class Patch(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="p18-patch-", dir=SCRATCH))
        self.root = self.tmp / "design-lab"
        for f in FILES:
            (self.root / f).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(SRC / f, self.root / f)
        for f in OVERLAY:
            (self.root / f).parent.mkdir(parents=True, exist_ok=True)
            (self.root / f).write_text("return {}\n")

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def read(self, f):
        return (self.root / f).read_text()

    def test_applies_once_and_is_idempotent(self):
        p18.apply(self.root, None)
        first = {f: self.read(f) for f in FILES}
        self.assertEqual(first["engine/library.luau"].count("M.image_controller = function() return controller end"), 1)
        lib = first["engine/library.luau"]
        self.assertLess(lib.index("M.image_controller"), lib.index('    serve("library", library)'))
        agent = first["engine/agent.luau"]
        self.assertEqual(agent.count("(lane 18) image edits"), 1)
        self.assertGreater(agent.index("(lane 18) image edits"), agent.rfind('env.Generate = api("Generate"', 0, agent.index("(lane 18)")))
        svc = first["service.luau"]
        self.assertEqual(svc.count("imageEditRequests"), 1)
        self.assertLess(svc.index("pcall(Agent.execute, zeron, d, snippet"), svc.index("imageEditRequests"))
        man = json.loads(first["zeron-plugin.json"])
        tools = {t["name"]: t for t in man["tools"]}
        self.assertIn("design_image_edit", tools)
        self.assertIn("vectorize-image", tools["design_execute"]["description"])
        p18.apply(self.root, None)
        for f in FILES:
            self.assertEqual(self.read(f), first[f], f"{f} changed on second apply")

    def test_missing_overlay_fails(self):
        (self.root / "engine/imgops.luau").unlink()
        with self.assertRaises(FileNotFoundError):
            p18.apply(self.root, None)

    def test_moved_anchor_fails(self):
        lib = self.root / "engine/library.luau"
        lib.write_text(lib.read_text().replace('    serve("library", library)', '    serve("library",library)'))
        with self.assertRaises(ValueError):
            p18.apply(self.root, None)


if __name__ == "__main__":
    unittest.main()
