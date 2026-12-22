#!/usr/bin/env python3
"""Runs agent_modules_test.luau over lane 25's engine modules with the real
style data (archetypes, options, imagery) turned into a Luau fixture.

    python3 -B design-lab/tests/agent_modules_test.py [--styles ~/Documents/dev/design-assets/styles]
"""
import argparse
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

LAB = pathlib.Path(__file__).resolve().parents[1]
MODULES = ["agent_styles", "agent_files", "agent_tasks", "agent_sources", "agent_pair", "agent_sha"]


def lua_str(s):
    out = []
    for b in s.encode("utf-8"):
        c = chr(b)
        if c == '"' or c == "\\":
            out.append("\\" + c)
        elif 32 <= b < 127:
            out.append(c)
        else:
            out.append("\\%d" % b)
    return '"' + "".join(out) + '"'


def lua(v):
    if isinstance(v, bool):
        return "true" if v else "false"
    if v is None:
        return "nil"
    if isinstance(v, (int, float)):
        return repr(v)
    if isinstance(v, str):
        return lua_str(v)
    if isinstance(v, list):
        return "{" + ",".join(lua(x) for x in v) + "}"
    return "{" + ",".join("[%s]=%s" % (lua_str(k), lua(x)) for k, x in v.items()) + "}"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--styles", default=os.path.expanduser("~/Documents/dev/design-assets/styles"))
    a = ap.parse_args()
    styles = pathlib.Path(a.styles)
    data = {n: json.loads((styles / f"{n}.json").read_text()) for n in ("archetypes", "options", "imagery")}
    work = pathlib.Path(tempfile.mkdtemp(prefix="p25-modules-"))
    try:
        for m in MODULES:
            shutil.copy(LAB / "overlay/engine" / f"{m}.luau", work)
        shutil.copy(LAB / "tests/agent_modules_test.luau", work / "test.luau")
        (work / "styles_fixture.luau").write_text("return " + lua(data) + "\n")
        r = subprocess.run(["luau", "test.luau"], cwd=work, capture_output=True, text=True)
        sys.stdout.write(r.stdout)
        sys.stderr.write(r.stderr)
        return r.returncode
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
