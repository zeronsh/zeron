#!/usr/bin/env python3
"""Checks lane 25's parity patch on a private assembly of the pristine plugin:
it applies with lane 01, every anchor lands once, the tools register once, the
manifest copy parses, a second apply changes nothing, and Luau compiles.

    python3 -B design-lab/tests/p25_patch_test.py --src <pristine>/design-lab [--out-parent DIR]
"""
import argparse
import hashlib
import importlib.util
import json
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

LAB = pathlib.Path(__file__).resolve().parents[1]
TOOLS = ["design_style", "design_task", "design_files", "design_sources", "design_export"]


def digest(root):
    h = hashlib.sha256()
    for p in sorted(root.rglob("*")):
        if p.is_file() and not p.is_symlink() and "pack" not in p.parts:
            h.update(str(p.relative_to(root)).encode())
            h.update(p.read_bytes())
    return h.hexdigest()


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", required=True)
    ap.add_argument("--out-parent", default=os.path.expanduser("~/Documents/dev/tmp"))
    a = ap.parse_args()
    out = pathlib.Path(tempfile.mkdtemp(prefix="p25-patch-", dir=a.out_parent))
    fails = []

    def check(name, cond, detail=""):
        print(("PASS " if cond else "FAIL ") + name + ("" if cond else f": {detail}"))
        if not cond:
            fails.append(name)

    try:
        r = subprocess.run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", a.src, "--out", str(out),
                            "--only", "01,25", "--analyze"], capture_output=True, text=True)
        check("loader applies 01 and 25 and compiles", r.returncode == 0 and "all Luau files compile" in r.stdout,
              r.stdout[-800:] + r.stderr[-800:])
        root = out / "design-lab"
        svc = (root / "service.luau").read_text()
        for needle in ['local AgentKit = require("./engine/agent_kit")', "AgentKit.state(state, _args, chat)",
                       "AgentKit.flush(d.did, ok and not", "AgentKit.hooks.render_png = render_png"]:
            check(f"service has {needle[:40]}", svc.count(needle) == 1, svc.count(needle))
        flush_at, exec_at = svc.find("AgentKit.flush("), svc.find("pcall(Agent.execute")
        version_at = svc.find("args.expectedVersion ~= before")
        check("version check before execute before flush", 0 < version_at < exec_at < flush_at, (version_at, exec_at, flush_at))
        agent = (root / "engine/agent.luau").read_text()
        check("execute env extended once", agent.count('require("./agent_kit").extend(env, api, draft, zeron, chat)') == 1)
        m = json.loads((root / "zeron-plugin.json").read_text())
        names = [t["name"] for t in m["tools"]]
        for t in TOOLS:
            check(f"{t} registered once", names.count(t) == 1, names.count(t))
        text = (root / "engine/agent_manifest.luau").read_text()
        inner = json.loads(text[len("return [==["):text.rindex("]==]")])
        check("agent manifest mirrors tools", sorted(x["name"] for x in inner["tools"]) == sorted(names))
        check("extension index lists p25", "p25_agent_tools" in (root / "engine/parity_ext_index.luau").read_text())
        # At the plugin root "./x" is the same either way; below it, it is not.
        bare = [str(p.relative_to(root)) for p in root.rglob("*/*.luau") if "pack" not in p.parts
                and ('pcall(require, "./' in p.read_text() or 'pcall(require, "../' in p.read_text())]
        check("no bare relative pcall(require", not bare, bare)
        before = digest(root)
        spec = importlib.util.spec_from_file_location("p25", LAB / "parity/p25_agent_tools.py")
        mod = importlib.util.module_from_spec(spec)
        sys.path.insert(0, str(LAB / "parity"))
        spec.loader.exec_module(mod)
        mod.apply(root, None)
        check("second apply changes nothing", digest(root) == before)
    finally:
        shutil.rmtree(out, ignore_errors=True)
    print(f"{'ok' if not fails else str(len(fails)) + ' failed'}")
    return 1 if fails else 0


if __name__ == "__main__":
    sys.exit(main())
