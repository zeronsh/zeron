#!/usr/bin/env python3
"""Lane 20's one shared-file patch: the board canvas as a drop target.

    python3 -B design-lab/tests/p20_patch_test.py [--src <assembled design-lab>]

Applies parity/p20_dom_bridge.canvas_drop to a private copy of tab/canvas.luau
(from --src, default the baseline assembly), checks it lands once, inside the
canvas element next to its pointer handlers, is idempotent, and compiles.
"""
import argparse
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "parity"))
import p20_dom_bridge as P  # noqa: E402
from loader import BASELINE  # noqa: E402


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", default=str(BASELINE))
    a = ap.parse_args()
    src = Path(a.src) / "tab/canvas.luau"
    work = Path(tempfile.mkdtemp(prefix="p20-patch-", dir=Path.home() / "Documents/dev/tmp"))
    try:
        (work / "tab").mkdir()
        shutil.copy2(src, work / "tab/canvas.luau")
        P.canvas_drop(work)
        P.canvas_drop(work)  # a re-run changes nothing
        text = (work / "tab/canvas.luau").read_text()
        assert text.count("Drop.board_drop(") == 1, "patched once"
        i = text.index(P.CANVAS_ANCHOR)
        assert text[i + len(P.CANVAS_ANCHOR):].startswith(P.CANVAS_DROP), "right after on_release"
        before = text[:i]
        assert before.rfind("on_press = on_press,") > before.rfind("ui.canvas {"), "inside the canvas element"
        assert "local function to_canvas(" in before and "local function drop_target(" in before, "helpers in scope"
        assert 'pcall(function() return require("./dom_drop") end)' in text, "protected require the loader accepts"
        r = subprocess.run(["luau-compile", "--null", str(work / "tab/canvas.luau")], capture_output=True, text=True)
        assert r.returncode == 0, r.stdout + r.stderr
        print("p20_patch_test: canvas drop target ok")
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
