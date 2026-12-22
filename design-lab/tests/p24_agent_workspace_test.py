#!/usr/bin/env python3
"""parity/p24_agent_workspace.py on the shared files it touches.

Applies the lane to a private copy of the baseline's board, shell, service
and manifest (plus the lane's own modules), checks every anchor is kept,
the manifest gains the permissions and tool, and a second run changes
nothing. Run from the repository root or design-lab:

    python3 -B design-lab/tests/p24_agent_workspace_test.py [--src ASSEMBLED_PLUGIN]
"""
import argparse
import importlib.util
import json
from pathlib import Path
import shutil
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
DEFAULT_SRC = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"
SHARED = ("tab/board.luau", "tab/shell.luau", "service.luau", "zeron-plugin.json")


def load():
    spec = importlib.util.spec_from_file_location("p24", LAB / "parity/p24_agent_workspace.py")
    m = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(m)
    return m


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--src", type=Path, default=DEFAULT_SRC)
    a = p.parse_args()
    lane = load()
    failures = []

    def check(cond, what):
        print(("ok   " if cond else "FAIL ") + what)
        if not cond:
            failures.append(what)

    base = LAB / "build/tmp-p24-test"
    base.parent.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory(dir=base.parent) as td:
        root = Path(td) / "design-lab"
        for rel in SHARED:
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            src = a.src / rel
            if rel == "tab/board.luau":
                src = LAB / "overlay/tab/board.luau"
            shutil.copyfile(src, root / rel)
        for rel in lane.MODULES:
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(LAB / "overlay" / rel, root / rel)
        before = {rel: (root / rel).read_text() for rel in SHARED}
        lane.apply(root)
        after = {rel: (root / rel).read_text() for rel in SHARED}
        for rel in ("tab/board.luau", "tab/shell.luau", "service.luau"):
            check(lane.MARK in after[rel], f"{rel} patched")
        for before_text, _ in lane.BOARD:
            check(before_text in after["tab/board.luau"], f"board anchor kept: {before_text[:40]!r}")
        check(lane.SHELL_ANCHOR in after["tab/shell.luau"], "shell anchor kept")
        check(lane.SERVICE_ANCHOR in after["service.luau"], "service anchor kept")
        check(after["service.luau"].index("p24_agent_runs\").render_png") > after["service.luau"].index("local function render_png"),
              "render_png handed over after it is defined")
        check('require("./agent_desk").drawer(L, source, sid, prompt' in after["tab/board.luau"], "desk mounted in the agent bar")
        check('require("./agent_presence").Layer {' in after["tab/shell.luau"], "presence layer mounted")
        m = json.loads(after["zeron-plugin.json"])
        for perm in lane.PERMISSIONS:
            check(perm in m["permissions"], f"permission {perm}")
        check("network" not in m["permissions"], "no network grant")
        tools = [t for t in m["tools"] if t["name"] == "design_run_progress"]
        check(len(tools) == 1 and tools[0]["input"]["required"] == ["did", "run", "worker"], "design_run_progress tool")
        lane.apply(root)
        again = {rel: (root / rel).read_text() for rel in SHARED}
        check(again == after, "a second run changes nothing")
        check(before["tab/board.luau"] != after["tab/board.luau"], "board changed once")
        (root / "tab/agent_desk.luau").unlink()
        try:
            lane.apply(root)
            check(False, "missing module is an error")
        except FileNotFoundError:
            check(True, "missing module is an error")
    shutil.rmtree(base, ignore_errors=True)
    print(f"\n{'FAILED' if failures else 'passed'}: {len(failures)} failure(s)")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
