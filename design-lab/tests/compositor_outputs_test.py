#!/usr/bin/env python3
"""Lane 10 offline end-to-end fixture: one document drawn through every output
path of an assembled plugin, on the software canvas (simulated pixels).

    python3 -B design-lab/tests/compositor_outputs_test.py --plugin ASSEMBLED/design-lab [--keep] [--ppm DIR]

ASSEMBLED is a loader output with lanes 01, 10, 11, 12 and 15 (01's
parity/loader.py --only 01,10,11,12,15). Nothing is written there: it is
hard-linked into a scratch folder under $DEVTMP (~/Documents/dev/tmp), with
the test, tests/compositor_raster.luau and a bundle of the window modules
draw.luau reaches (the plain Luau CLI keeps globals read only, so they are
loaded with the test's `ui`).

What it draws and compares (compositor_outputs_test.luau has the detail):
the engine's scene for the agent screenshot / PNG export render
(tab/render.luau), the editor board (tab/canvas.luau, on_board) and Play
(engine/sim.luau's composed frame, as Simulate's screenshots), each with a
host without layers (today's binaries: the emulation) and with all layer
features (lane 10's native API as lanes 31/32 register it). No engine, window,
display or network is used.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

LAB = Path(__file__).resolve().parent.parent
SWARM = Path.home() / "Documents/dev/tmp/design-parity-4b15-MNYM"
# Window modules the test stands in for: no engine, window or frames here.
STUBS = {"tab/motion", "tab/streaming", "tab/pointer"}
REQ = re.compile(r'require\("(\.{1,2}/[^"]+)"\)')


def resolve(base_dir, rel):
    parts = base_dir.split("/") if base_dir else []
    for seg in rel.split("/"):
        if seg == "..":
            parts.pop()
        elif seg != ".":
            parts.append(seg)
    return "/".join(parts)


def closure(plugin, start):
    """Every module `start` reaches by a literal relative require, minus the stubs."""
    seen, todo = {}, [start]
    while todo:
        key = todo.pop()
        if key in seen or key in STUBS:
            continue
        f = plugin / (key + ".luau")
        if not f.is_file():
            continue
        src = f.read_text()
        seen[key] = src
        d = key.rsplit("/", 1)[0] if "/" in key else ""
        for rel in REQ.findall(src):
            todo.append(resolve(d, rel))
    return seen


def long_string(s):
    level = 1
    while ("]" + "=" * level + "]") in s:
        level += 1
    eq = "=" * level
    return f"[{eq}[\n{s}]{eq}]"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--plugin", type=Path, required=True)
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--ppm", type=Path, help="write each output's pixels as PPM files there (evidence)")
    a = ap.parse_args()
    plugin = a.plugin.resolve()
    if not (plugin / "tab/draw.luau").is_file() or not (plugin / "tab/fx.luau").is_file():
        sys.exit(f"{plugin}: not an assembled plugin with lane 10 (tab/draw.luau, tab/fx.luau)")
    devtmp = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    root = SWARM if SWARM.is_dir() else devtmp
    tmp = Path(tempfile.mkdtemp(prefix="p10-outputs-", dir=root))
    try:
        staged = tmp / "design-lab"
        subprocess.run(["cp", "-al", str(plugin), str(staged)], check=True)
        pack = staged / "engine" / "pack"
        if pack.is_symlink():  # (Luau's require can't walk a symlinked folder)
            target = pack.resolve()
            pack.unlink()
            subprocess.run(["cp", "-al", str(target), str(pack)], check=True)
        t = tmp / "t"
        t.mkdir()
        for name in ("compositor_outputs_test.luau", "compositor_raster.luau"):
            shutil.copy(LAB / "tests" / name, t / name)
        mods = closure(plugin, "tab/draw")
        body = "".join(f'\t["{k}"] = {long_string(v)},\n' for k, v in sorted(mods.items()))
        (t / "bundle.luau").write_text("--!nocheck\nreturn {\n" + body + "}\n")
        args = ["luau", "compositor_outputs_test.luau"]
        if a.ppm:
            a.ppm.mkdir(parents=True, exist_ok=True)
            args += ["-a", "ppm"]
        r = subprocess.run(args, cwd=t, capture_output=True, text=True)
        out = r.stdout
        if a.ppm:
            # PPM files come back as hex lines: "PPM <name> <hex>"
            keep = []
            for line in out.splitlines():
                if line.startswith("PPM "):
                    _, name, hx = line.split(" ", 2)
                    (a.ppm / f"{name}.ppm").write_bytes(bytes.fromhex(hx))
                else:
                    keep.append(line)
            out = "\n".join(keep)
        print(out.strip())
        print(f"bundle: {len(mods)} window modules ({', '.join(sorted(mods))})")
        if r.returncode != 0:
            print(r.stderr.strip()[-3000:])
        return r.returncode
    finally:
        if a.keep:
            print("kept", tmp)
        else:
            shutil.rmtree(tmp)


if __name__ == "__main__":
    sys.exit(main())
