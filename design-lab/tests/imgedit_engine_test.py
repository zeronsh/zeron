#!/usr/bin/env python3
"""engine/imgedit.luau against the assembled plugin's Edit, Svg and svg_target.

    python3 -B design-lab/tests/imgedit_engine_test.py

Needs luau and an assembled plugin: DESIGN_LAB_PLUGIN, else design-lab/build/design-lab,
else the shared read-only baseline. Scratch goes to $DEVTMP or ~/Documents/dev/tmp.
"""
import os, shutil, subprocess, sys, tempfile, unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
CANDIDATES = [os.environ.get("DESIGN_LAB_PLUGIN"), LAB / "build/design-lab",
              Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"]


def plugin():
    for c in CANDIDATES:
        if c and (Path(c) / "engine/edit.luau").is_file():
            return Path(c)
    return None


class Engine(unittest.TestCase):
    def test_imgedit_engine(self):
        src = plugin()
        if not src:
            self.skipTest("no assembled plugin")
        base = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
        base.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=base, prefix="imgedit-") as tmp:
            root = Path(tmp)
            shutil.copytree(src / "engine", root / "engine", ignore=shutil.ignore_patterns("pack"))
            for f in (LAB / "overlay/engine").rglob("*.luau"):
                dest = root / "engine" / f.relative_to(LAB / "overlay/engine")
                if not dest.exists():
                    dest.parent.mkdir(parents=True, exist_ok=True)
                    shutil.copyfile(f, dest)
            for name in ("imgcodec.luau", "imgops.luau", "imgedit.luau"):
                shutil.copyfile(LAB / "overlay/engine" / name, root / "engine" / name)
            shutil.copyfile(HERE / "imgedit_engine_test.luau", root / "test.luau")
            render = root / "engine/render.luau"
            mode = ["-a", "gen17"] if render.is_file() and "onEnd" in render.read_text() else []
            r = subprocess.run(["luau", str(root / "test.luau"), *mode], capture_output=True, text=True, timeout=600)
            print(r.stdout[-3000:], r.stderr[-3000:])
            self.assertEqual(r.returncode, 0)
            self.assertIn(" 0 failed", r.stdout)


if __name__ == "__main__":
    unittest.main()
