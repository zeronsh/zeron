#!/usr/bin/env python3
"""Lane 15: Export.html with shader effects, offline.

Assembles lanes 01 and 15 into a private temporary copy of the baseline
(--src, read only), then runs tests/p15_html_probe.luau inside it:
  1. plain: no HTML normalizer installed, so the output layers are left out
  2. helper: a stand-in engine/shader_html.luau, which must be used
  3. lane23: lane 23's engine/shader_html.luau, when its tree has one

    DESIGN_LAB_BUILD=<baseline build/design-lab> python3 -B design-lab/tests/p15_html_test.py [--lane23 DIR]
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
STUB = '''-- (test stand-in for lane 23's normalizer)
local M = {}
function M.items(items, opts)
	local S = require("./lab_shader")
	S._helper_calls = (S._helper_calls or 0) + 1
	return S.without_outputs(items)
end
return M
'''


def run(cmd, cwd):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=300)
    out = r.stdout + r.stderr
    if r.returncode != 0:
        raise SystemExit(out)
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", default=os.environ.get("DESIGN_LAB_BUILD"))
    ap.add_argument("--lane23", default=str(LAB.parent.parent / "23" / "design-lab" / "overlay" / "engine" / "shader_html.luau"))
    a = ap.parse_args()
    if not a.src:
        raise SystemExit("pass --src or DESIGN_LAB_BUILD (the baseline build/design-lab)")
    base = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    out = Path(tempfile.mkdtemp(prefix="p15-html-", dir=base if base.is_dir() else None))
    try:
        run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", a.src, "--out", str(out), "--only", "01,15"], cwd=LAB.parent)
        engine = out / "design-lab/engine"
        shutil.copy(HERE / "p15_html_probe.luau", engine / "p15_html_probe.luau")
        results = []
        o = run(["luau", "p15_html_probe.luau", "-a", "plain"], cwd=engine)
        assert "0 failed" in o.splitlines()[-1], o
        results.append(o.splitlines()[-1])
        helper = engine / "shader_html.luau"
        helper.write_text(STUB)
        o = run(["luau", "p15_html_probe.luau", "-a", "helper"], cwd=engine)
        assert "0 failed" in o.splitlines()[-1], o
        results.append(o.splitlines()[-1])
        lane23 = Path(a.lane23)
        if lane23.is_file():
            shutil.copy(lane23, helper)
            o = run(["luau", "p15_html_probe.luau", "-a", "lane23"], cwd=engine)
            assert "0 failed" in o.splitlines()[-1], o
            results.append(o.splitlines()[-1])
        else:
            results.append("lane 23's shader_html.luau not found: skipped")
        print("\n".join("ok  " + x for x in results))
        print("p15_html_test: passed")
    finally:
        shutil.rmtree(out, ignore_errors=True)


if __name__ == "__main__":
    main()
