#!/usr/bin/env python3
"""speed_patch.py, before and after, on the local the file format corpus.

From an assembled plugin (with or without speed_patch in it) this makes both
versions in a scratch folder on disk, checks that they draw every root of every
local design file with the same canvas commands (twice, so kept paths are
compared too, and under a live paint and a live text), then times the Luau side
of both with a fake canvas: whole Designs, a live paint's Screen per move, the
overlay's per-frame scan, and a burst of six fonts. Rust's side (paths built,
tiles rasterized) is not in these numbers.

    python3 -B design-lab/tests/speed_bench.py [--build DIR] [--assets DIR] [--rounds N]

Needs luau and the design-assets documents. Writes only under $DEVTMP (default
~/Documents/dev/tmp).
"""
import sys as _sys, pathlib as _pl
_sys.path.insert(0, str(_pl.Path(__file__).resolve().parent / '..'))
import saved_names
import argparse
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
sys.path.insert(0, str(LAB))
import speed_patch  # noqa: E402

PRELUDE = 'local ui = require("../../harness/stub").ui\n'


def speeded(root):
    return 'require("./speed")' in (root / "tab/draw.luau").read_text()


def edit(root, edits, undo):
    for path, pairs in edits.items():
        f = root / (path + ".luau")
        text = f.read_text()
        for old, new in (reversed(pairs) if undo else pairs):
            a, b = (new, old) if undo else (old, new)
            if text.count(a) != 1:
                raise SystemExit(f"{path}: anchor missing or repeated: {a[:70]!r}")
            text = text.replace(a, b)
        f.write_text(text)


def variant(build, dest, want_speed):
    shutil.copytree(build / "tab", dest / "tab")
    # The harness imports Draw and Model. It measures the work-in-progress
    # scan directly, independent of which canvas paints the frame marks.
    edits = {name: speed_patch.EDITS[name] for name in ("tab/draw", "tab/model")}
    has = speeded(build)
    if want_speed and not has:
        shutil.copy(LAB / "overlay/tab/speed.luau", dest / "tab/speed.luau")
        edit(dest, edits, undo=False)
    elif has and not want_speed:
        edit(dest, edits, undo=True)
    for f in (dest / "tab").glob("*.luau"):
        f.write_text(PRELUDE + f.read_text())


def luau(work, *args):
    r = subprocess.run(["luau", "-O2", *args], cwd=work / "harness", capture_output=True, text=True)
    if r.returncode != 0:
        raise SystemExit(f"luau {' '.join(args)} failed:\n{r.stdout[-2000:]}{r.stderr[-2000:]}")
    return r.stdout


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--build", type=Path, default=LAB / "build/design-lab")
    p.add_argument("--assets", type=Path, default=Path.home() / "Documents/dev/design-assets/out")
    p.add_argument("--rounds", type=int, default=3)
    p.add_argument("--keep", action="store_true", help="Leave the scratch folder")
    args = p.parse_args()
    if not (args.build / "tab/draw.luau").is_file():
        p.error(f"no assembled plugin at {args.build}")
    docs = sorted((args.assets / "data").glob(("*" + saved_names.EXT)))
    if not docs:
        p.error(f"no design file documents in {args.assets / 'data'}")
    base = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    base.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="speed-bench-", dir=base))
    try:
        shutil.copytree(HERE / "speed_bench", work / "harness")
        shutil.copy(HERE / "file_format/json.luau", work / "harness/json.luau")
        shutil.copytree(args.build / "engine", work / "engine")
        variant(args.build, work / "before", False)
        variant(args.build, work / "after", True)
        fx = work / "fx"
        fx.mkdir()
        names = []
        for d in docs:
            name = "doc_" + d.stem.replace(".", "_").replace("-", "_")
            (fx / f"{name}.luau").write_text("return [=========[" + d.read_text() + "]=========]\n")
            names.append(name)
        (fx / "all.luau").write_text("return {\n" + "".join(f'  {n} = require("./{n}"),\n' for n in names) + "}\n")

        a, b = luau(work, "bench.luau", "-a", "../before", "dump"), luau(work, "bench.luau", "-a", "../after", "dump")
        draws = sum(1 for line in a.splitlines() if line.startswith("== "))
        commands = sum(1 for line in a.splitlines() if not line.startswith("== "))
        if a != b:
            al, bl = a.splitlines(), b.splitlines()
            at = next((i for i, (x, y) in enumerate(zip(al, bl)) if x != y), min(len(al), len(bl)))
            print(f"DIFFERENT drawings at line {at + 1}:\n  before: {al[at] if at < len(al) else '<end>'}\n"
                  f"  after:  {bl[at] if at < len(bl) else '<end>'}")
            return 1
        print(f"same drawing: {draws} draws, {commands} commands, before and after")
        for r in range(1, args.rounds + 1):
            for v in ("before", "after"):
                print(f"--- {v} (round {r})")
                print(luau(work, "bench.luau", "-a", f"../{v}", "time"), end="")
                print(luau(work, "burst.luau", "-a", f"../{v}"), end="")
        return 0
    finally:
        if args.keep:
            print("scratch:", work)
        else:
            shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
