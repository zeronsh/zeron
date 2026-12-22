"""Parity lane loader: discovery order, apply contract, failures and helpers.
Needs no assembly. Run from the repo root:
    python3 -B design-lab/tests/parity_loader_test.py
"""
import json
import os
from pathlib import Path
import shutil
import sys
import tempfile
import unittest

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))
sys.path.insert(0, str(HERE / "parity"))
from build import patch  # noqa: E402
from parity import loader  # noqa: E402
import parity_lib  # noqa: E402

SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))


class Loader(unittest.TestCase):
    def setUp(self):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        self.tmp = Path(tempfile.mkdtemp(prefix="parity-loader-", dir=SCRATCH))
        self.lanes = self.tmp / "parity"
        self.lanes.mkdir()
        self.root = self.tmp / "design-lab"
        (self.root / "tab").mkdir(parents=True)
        (self.root / "tab/shell.luau").write_text('local A = 1\nreturn A\n')
        (self.root / "zeron-plugin.json").write_text(json.dumps(
            {"id": "design-lab", "permissions": ["storage"], "tools": [{"name": "design_state"}]}))

    def tearDown(self):
        shutil.rmtree(self.tmp, ignore_errors=True)

    def lane(self, name, body):
        (self.lanes / name).write_text(body)

    def test_sorted_order_and_ignores_other_files(self):
        self.lane("p10_b.py", "def apply(root, patch):\n    (root/'order').write_text((root/'order').read_text()+'10')\n")
        self.lane("p02_a.py", "def apply(root, patch):\n    (root/'order').write_text('02')\n")
        self.lane("helper.py", "raise SystemExit('must not load')\n")
        self.lane("p3_bad.py", "raise SystemExit('must not load')\n")
        recs = loader.apply_all(self.root, patch, folder=self.lanes, log=lambda *_: None)
        self.assertEqual((self.root / "order").read_text(), "0210")
        self.assertEqual([r["lane"] for r in recs], ["p02_a.py", "p10_b.py"])

    def test_patch_is_build_patch(self):
        self.lane("p05_sel.py", "def apply(root, patch):\n    patch(root, 'tab/shell', [('local A = 1', 'local A = 2')])\n")
        loader.apply_all(self.root, patch, folder=self.lanes, log=lambda *_: None)
        self.assertIn("local A = 2", (self.root / "tab/shell.luau").read_text())

    def test_failure_names_lane(self):
        self.lane("p07_pen.py", "def apply(root, patch):\n    patch(root, 'tab/shell', [('nope', 'x')])\n")
        with self.assertRaisesRegex(loader.LaneError, "p07_pen.py"):
            loader.apply_all(self.root, patch, folder=self.lanes, log=lambda *_: None)

    def test_missing_apply_and_duplicates(self):
        self.lane("p08_a.py", "x = 1\n")
        with self.assertRaisesRegex(loader.LaneError, "no apply"):
            loader.apply_all(self.root, patch, folder=self.lanes, log=lambda *_: None)
        self.lane("p08_b.py", "def apply(root, patch): pass\n")
        with self.assertRaisesRegex(loader.LaneError, "08"):
            loader.discover(self.lanes)

    def test_only_and_budget_warning(self):
        self.lane("p96_big.py", "def apply(root, patch):\n    (root/'big.bin').write_bytes(b'x' * (151*1024))\n")
        self.lane("p12_x.py", "def apply(root, patch):\n    raise RuntimeError('skipped')\n")
        recs = loader.apply_all(self.root, patch, folder=self.lanes, only={"96"}, log=lambda *_: None)
        self.assertIn("warning", recs[0])

    def test_broken_manifest_fails(self):
        self.lane("p13_m.py", "def apply(root, patch):\n    (root/'zeron-plugin.json').write_text('{')\n")
        with self.assertRaises(ValueError):
            loader.apply_all(self.root, patch, folder=self.lanes, log=lambda *_: None)

    def test_lanes_can_import_parity_lib(self):
        self.lane("p14_t.py", "import parity_lib\ndef apply(root, patch):\n"
                  "    parity_lib.add_tool(root, 'design_x', 'X', {'did': 'string'}, ['did'])\n")
        loader.apply_all(self.root, patch, folder=self.lanes, log=lambda *_: None)
        m = json.loads((self.root / "zeron-plugin.json").read_text())
        self.assertEqual(m["tools"][-1]["input"]["required"], ["did"])

    def test_helpers(self):
        with self.assertRaises(ValueError):
            parity_lib.add_tool(self.root, "design_state", "dup", {})
        with self.assertRaises(FileExistsError):
            parity_lib.add_file(self.root, "tab/shell.luau", "")
        parity_lib.add_file(self.root, "tab/new.luau", "return {}\n")
        with self.assertRaises(ValueError):
            parity_lib.patch_text(self.root, "tab/shell.luau", [("A", "B")])  # twice
        with self.assertRaises(ValueError):
            parity_lib.add_permission(self.root, "network")
        parity_lib.add_permission(self.root, "clipboard")
        parity_lib.add_permission(self.root, "clipboard")
        m = json.loads((self.root / "zeron-plugin.json").read_text())
        self.assertEqual(m["permissions"], ["storage", "clipboard"])

    def test_cli_on_private_copy(self):
        src = self.tmp / "src"
        shutil.copytree(self.root, src)
        out = self.tmp / "out"
        # the real lane folder: whatever lanes exist must apply to this tiny fixture or be skipped
        rc = loader.main(["--src", str(src), "--out", str(out), "--list"])
        self.assertEqual(rc, 0)
        with self.assertRaises(SystemExit):
            loader.main(["--src", str(src), "--out", str(src)])  # the copy would land inside src
        self.assertTrue((src / "zeron-plugin.json").is_file())

    def test_out_guard_and_real_copy(self):
        src = self.tmp / "src"
        shutil.copytree(self.root, src)
        (src / "engine").mkdir()
        (src / "engine/pack").mkdir()
        (src / "engine/pack/data.json").write_text("{}")
        out = self.tmp / "out"
        (out / "design-lab").mkdir(parents=True)
        (out / "design-lab/keep.txt").write_text("mine")
        with self.assertRaises(SystemExit):
            loader.main(["--src", str(src), "--out", str(out), "--lanes", str(self.lanes), "--only", "99"])
        self.assertEqual((out / "design-lab/keep.txt").read_text(), "mine")
        out2 = self.tmp / "out2"
        self.lane("p97_pack.py", "def apply(root, patch):\n    (root/'engine/pack/data.json').write_text('changed')\n")
        rc = loader.main(["--src", str(src), "--out", str(out2), "--lanes", str(self.lanes), "--only", "97", "--no-overlay"])
        self.assertEqual(rc, 0)
        self.assertEqual((src / "engine/pack/data.json").read_text(), "{}")
        self.assertFalse((out2 / "design-lab/engine/pack").is_symlink())
        # a second run may replace its own scratch copy
        rc = loader.main(["--src", str(src), "--out", str(out2), "--lanes", str(self.lanes), "--only", "97", "--no-overlay"])
        self.assertEqual(rc, 0)

    def test_several_lane_folders(self):
        other = self.tmp / "other"
        other.mkdir()
        body = "def apply(root, patch):\n    (root/'n').write_text(((root/'n').read_text() if (root/'n').exists() else '') + 'x')\n"
        self.lane("p03_files.py", body)
        (other / "p03_files.py").write_text(body)  # identical copy: applied once
        (other / "p04_cam.py").write_text("def apply(root, patch): pass\n")
        names = [f.name for f in loader.discover([self.lanes, other])]
        self.assertEqual(names, ["p03_files.py", "p04_cam.py"])
        loader.apply_all(self.root, patch, folder=[self.lanes, other], log=lambda *_: None)
        self.assertEqual((self.root / "n").read_text(), "x")
        (other / "p03_files.py").write_text(body + "# changed\n")
        with self.assertRaisesRegex(loader.LaneError, "lane 03"):
            loader.discover([self.lanes, other])

    def test_relative_pcall_require_is_refused(self):
        self.lane("p21_fig.py", "def apply(root, patch):\n    (root/'tab/fig.luau').write_text('local ok, m = pcall(require, \"./figma_core\")\\n')\n")
        with self.assertRaisesRegex(loader.LaneError, "tab/fig.luau:1"):
            loader.apply_all(self.root, patch, folder=self.lanes, log=lambda *_: None)
        (self.root / "tab/fig.luau").write_text('local ok, m = pcall(function() return require("./figma_core") end)\n'
                                                'local ok2, l = pcall(require, "@ds/locale")\n')
        (self.root / "init.luau").write_text('local a, b = pcall(require, "./dev/pulse_zdesign")\n')
        (self.lanes / "p21_fig.py").unlink()
        loader.apply_all(self.root, patch, folder=self.lanes, log=lambda *_: None)

    def test_build_calls_loader_before_enumeration(self):
        text = (HERE / "build.py").read_text()
        call = text.index("apply_all(root, patch)")
        self.assertLess(text.index('image_effects.luau'), call)
        self.assertLess(call, text.index('paths = [f for f in root.rglob("*") if f.is_file()]'))

    def test_extension_indexes(self):
        (self.root / "tab/parity_ext.luau").write_text("return {}\n")
        (self.root / "tab/ext").mkdir()
        (self.root / "tab/ext/p09_type.luau").write_text("return {id='09'}\n")
        (self.root / "tab/ext/p02_pages.luau").write_text("return {id='02'}\n")
        (self.root / "tab/ext/helper.luau").write_text("return {}\n")
        recs = loader.apply_all(self.root, patch, folder=self.lanes, log=lambda *_: None)
        self.assertEqual(recs, [])
        idx = (self.root / "tab/parity_ext_index.luau").read_text()
        self.assertLess(idx.index("./ext/p02_pages"), idx.index("./ext/p09_type"))
        self.assertNotIn("helper", idx)
        self.assertFalse((self.root / "engine/parity_ext_index.luau").exists())

    def test_overlay_outside_git_fails_or_uses_explicit_base(self):
        """A lane's edit to an existing overlay file (board.luau) is merged or the run
        fails: never dropped silently because the overlay is not in git."""
        ov = self.tmp / "loose/overlay"
        (ov / "tab").mkdir(parents=True)
        (ov / "tab/board.luau").write_text("a\nlane edit\nc\n")
        root = self.tmp / "asm"
        (root / "tab").mkdir(parents=True)
        (root / "tab/board.luau").write_text("a\nb\nc\nassembly patch\n")
        with self.assertRaisesRegex(loader.LaneError, "not in a git checkout"):
            loader.merge_changed_overlay(ov, root)
        base = self.tmp / "base"
        (base / "tab").mkdir(parents=True)
        (base / "tab/board.luau").write_text("a\nb\nc\n")
        merged, conflicts = loader.merge_changed_overlay(ov, root, base_dir=base)
        self.assertEqual((merged, conflicts), (["tab/board.luau"], []))
        self.assertEqual((root / "tab/board.luau").read_text(), "a\nlane edit\nc\nassembly patch\n")
        (ov / "tab/new.luau").write_text("lane\n")
        (root / "tab/new.luau").write_text("other\n")
        _, conflicts = loader.merge_changed_overlay(ov, root, base_dir=base)
        self.assertTrue(conflicts and conflicts[0].startswith("tab/new.luau"))

    def test_host_limits(self):
        said = []
        loader.check_host_limits(self.root, said.append)
        self.assertIn("MiB", said[0])
        saved = loader.HOST_MAX_FILES
        loader.HOST_MAX_FILES = 1
        try:
            (self.root / "a.txt").write_text("a")
            (self.root / "b.txt").write_text("b")
            with self.assertRaisesRegex(loader.LaneError, "install limits"):
                loader.check_host_limits(self.root, said.append)
        finally:
            loader.HOST_MAX_FILES = saved

    def test_only_limits_extension_indexes(self):
        """An --only run loads only the applied lanes' extensions, though the
        overlay copied every lane's ext files."""
        (self.root / "tab/parity_ext.luau").write_text("return {}\n")
        (self.root / "tab/ext").mkdir()
        for n in ("p09_type", "p11_paints", "p20_x"):
            (self.root / f"tab/ext/{n}.luau").write_text("return {}\n")
        said = []
        loader.apply_all(self.root, patch, folder=self.lanes, only={"11", "20"}, log=said.append)
        idx = (self.root / "tab/parity_ext_index.luau").read_text()
        self.assertIn("./ext/p11_paints", idx)
        self.assertIn("./ext/p20_x", idx)
        self.assertNotIn("p09_type", idx)
        self.assertTrue(any("not loaded" in line and "p09_type" in line for line in said))


# The read-only baseline assembly: build/design-lab already carries the lanes.
BASE = Path(os.environ.get("DESIGN_LAB_BASE", loader.BASELINE))


@unittest.skipUnless((BASE / "tab/shell.luau").is_file(), "assemble design-lab first or set DESIGN_LAB_BASE")
class RealLanes(unittest.TestCase):
    """Every committed lane applies to a private copy of the assembled plugin and compiles."""

    def test_apply_and_compile(self):
        out = Path(tempfile.mkdtemp(prefix="parity-real-", dir=SCRATCH))
        try:
            rc = loader.main(["--src", str(BASE), "--out", str(out), "--analyze"])
            self.assertEqual(rc, 0)
            shell = (out / "design-lab/tab/shell.luau").read_text()
            for call in ("Ext.context_menu(ext_ctx, ids, items)", "Ext.actions(ext_ctx, acts)",
                         "Ext.key(ext_ctx, k)", "Ext.inspector(ext_ctx, \"top\")", "Ext.inspector(ext_ctx, \"bottom\")"):
                self.assertEqual(shell.count(call), 1, call)
            self.assertIn("engine/parity_ext\").install", (out / "design-lab/service.luau").read_text())
            self.assertTrue((BASE / "tab/shell.luau").read_text().count("Ext.actions") <= 1)
            # asset presence: the packed library survives the copy, byte for byte in count and size
            def inventory(r):
                return sorted((f.relative_to(r).as_posix(), f.stat().st_size)
                              for f in (r / "engine/pack").rglob("*") if f.is_file())
            src_pack, out_pack = inventory(BASE), inventory(out / "design-lab")
            self.assertGreater(len(src_pack), 100)
            self.assertFalse(set(src_pack) - set(out_pack), "a baseline pack file is missing or changed size")
            # lane 17 adds its guide pack entries to the assembled copy (never to a shared pack)
            self.assertLessEqual(len(out_pack) - len(src_pack), 8)
            self.assertFalse((out / "design-lab/engine/pack").is_symlink())
            base_inodes = {(f.stat().st_dev, f.stat().st_ino) for f in (BASE / "engine/pack").rglob("*") if f.is_file()}
            linked = [f.name for f in (out / "design-lab/engine/pack").rglob("*")
                      if f.is_file() and (f.stat().st_dev, f.stat().st_ino) in base_inodes]
            self.assertFalse(linked, f"assembled pack files hard-linked to the baseline: {linked[:5]}")
        finally:
            shutil.rmtree(out, ignore_errors=True)


if __name__ == "__main__":
    unittest.main()
