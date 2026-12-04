"""gate_base.py: which of main's kept perf binaries a perf run measures against."""

import pathlib
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

HERE = pathlib.Path(__file__).resolve().parent
ROOT = HERE.parents[1]
sys.path.insert(0, str(HERE))

import gate_base  # noqa: E402


class GateBaseTests(unittest.TestCase):
    def test_choose(self):
        diffs = {("c3", "b"): ["crates/zgx/src/a.rs"], ("c2", "b"): ["docs/x.md", "crates/zgx/tests/t.rs"],
                 ("c1", "b"): []}
        diff = lambda a, b: diffs.get((a, b))  # noqa: E731
        self.assertEqual(gate_base.choose("b", ["c3", "b", "c2"], diff), "b")  # its own first
        self.assertEqual(gate_base.choose("b", ["c3", "c2", "c1"], diff), "c2")  # newest with the same sources
        self.assertIsNone(gate_base.choose("b", ["c3", "unknown"], diff))
        # Linux-only code is linked into the binaries though perf doesn't run it.
        diffs[("c2", "b")] = ["crates/zgx-desktop/src/x11_startup.rs"]
        self.assertEqual(gate_base.choose("b", ["c3", "c2", "c1"], diff), "c1")

    def test_changed_is_zgxs_files(self):
        """git names files from zeron's root: zgx's as plan's rules do, zeron's not at all."""
        def changed(code, listed):
            done = subprocess.CompletedProcess([], code, stdout=listed)
            with mock.patch.object(gate_base.subprocess, "run", return_value=done):
                return gate_base.changed("a", "b")
        listed = "zgx/crates/zgx/src/a.rs\napps/zgx/src/main.rs\n.github/workflows/zgx-framework-ci.yml\n"
        self.assertEqual(changed(0, listed), ["crates/zgx/src/a.rs", ".github/workflows/ci.yml"])
        self.assertEqual(changed(0, "apps/x.rs\n"), [])
        self.assertIsNone(changed(128, ""))
        # Commits that differ only in zeron's files share perf's binaries.
        self.assertEqual(gate_base.choose("b", ["c1"], lambda a, b: []), "c1")

    def test_adopt(self):
        with tempfile.TemporaryDirectory() as d:
            stamp = pathlib.Path(d) / "built-from"
            self.assertFalse(gate_base.adopt(pathlib.Path(d), "aaa", "bbb"))
            stamp.write_text("aaa\nrustc 1.95.0\nhost: x\n")
            self.assertFalse(gate_base.adopt(pathlib.Path(d), "ccc", "bbb"))
            self.assertTrue(gate_base.adopt(pathlib.Path(d), "aaa", "bbb"))
            self.assertEqual(stamp.read_text(), "bbb\nrustc 1.95.0\nhost: x\n")

    def test_needed(self):
        compare = lambda files: (lambda a, b: files)  # noqa: E731
        self.assertTrue(gate_base.needed("a", "b", compare(["crates/zgx/src/a.rs"])))
        self.assertTrue(gate_base.needed("a", "b", compare(["crates/zgx-desktop/src/x11_startup.rs"])))
        self.assertFalse(gate_base.needed("a", "b", compare(["docs/a.md", "crates/zgx/tests/t.rs",
                                                              "crates/zgx-gpu/src/metal_frame.rs"])))
        self.assertTrue(gate_base.needed("a", "b", compare(None)))  # unknown

        def broken(a, b):
            raise OSError("down")
        self.assertTrue(gate_base.needed("a", "b", broken))

    def test_stamp_format_is_gate_pys(self):
        """adopt rewrites the first line of gate.py's stamp: the commit, then rustc -vV."""
        gate = ROOT / "scripts/perf/gate.py"
        if not gate.exists():
            self.skipTest("no full checkout")
        self.assertIn("return git('rev-parse', 'HEAD') + rustc", gate.read_text(encoding="utf-8"))


if __name__ == "__main__":
    unittest.main()
