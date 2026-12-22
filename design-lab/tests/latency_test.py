#!/usr/bin/env python3
"""latency_patch.py: applies cleanly, changes no result, and what it saves.

From an assembled plugin (with or without latency_patch in it) this makes a
version without and a version with the patch in a scratch folder on disk,
then
- checks every anchor applies once, through build.py's own ``patch``, after
  speed_patch, and that luau-analyze finds no new problem in the two files;
- checks the canvas edits: the index kept between builds, rotate drawn
  lifted, resize reading the kept lines;
- runs tests/latency_bench/check.luau: the patched index after 120 edits of
  every kind, snaps and guides on every Screen of the local the file format corpus, and
  the lifted rotate's commands, against the original;
- with ``--time``, the script time of both.

    python3 -B design-lab/tests/latency_test.py [--build DIR] [--assets DIR] [--time]

Also runs under ``unittest discover -p '*_test.py'`` (check only). Needs luau
and the design-assets documents; skips without them. Writes only under $DEVTMP
(default ~/Documents/dev/tmp).
"""
import sys as _sys, pathlib as _pl
_sys.path.insert(0, str(_pl.Path(__file__).resolve().parent / '..'))
import saved_names
import argparse
import os
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
sys.path.insert(0, str(LAB))
import latency_patch  # noqa: E402

BUILD = LAB / "build/design-lab"
ASSETS = Path.home() / "Documents/dev/design-assets/out"
PRELUDE = 'local ui = require("../../harness/stub").ui\n'


def build_patch(root, path, replacements):
    """build.py's patch, without importing build.py (it imports pack)."""
    src = (LAB / "build.py").read_text()
    start = src.index("def patch(")
    end = src.index("\ndef ", start + 1)
    scope = {}
    exec(src[start:end], scope)
    return scope["patch"](root, path, replacements)


def has_latency(tab):
    return latency_patch.MARK in (tab / "model.luau").read_text()


def undo(tab):
    """The original model and canvas from a build with any version of the patch."""
    mark = latency_patch.MARK
    f = tab / "model.luau"
    text = f.read_text()
    i = text.index("\n" + mark)
    f.write_text(text[:i] + "\nreturn M\n")
    f = tab / "canvas.luau"
    text = f.read_text()
    out, lines, k = [], text.split("\n"), 0
    while k < len(lines):
        line = lines[k]
        if mark + "the last index" in line:
            k += 2  # the comment and `local ix_kept`
            continue
        if "ix_kept = Model.index_from(" in line:
            out.append(line.replace(line.strip(), "ix_cur = Model.index(roots:peek(), ix_parts)"))
            k += 2  # and `ix_cur = ix_kept.ix`
            continue
        if mark + "made once per drag" in line:
            out.extend(latency_patch.RESIZE_OLD.rstrip("\n").split("\n"))
            k += 2
            continue
        if mark + "drawn lifted, as a resize" in line:
            # through the end of the `for _ = 1, 2 do` block at its indent
            j = k + 1
            while not lines[j].startswith("\t\tfor _ = 1, 2 do"):
                j += 1
            j += 1
            while lines[j] != "\t\tend":
                j += 1
            out.extend(latency_patch.ROTATE_OLD.rstrip("\n").split("\n"))
            k = j + 1
            continue
        out.append(line)
        k += 1
    text = "\n".join(out)
    if mark in text:
        raise SystemExit("canvas.luau: a latency edit left after undoing")
    f.write_text(text)


def variants(build, work):
    """work/before (no latency patch), work/after (patched), as the build makes them."""
    for name in ("before", "after"):
        shutil.copytree(build / "tab", work / name / "tab")
    # (a build may hold this patch, or an older version of it: the original
    # code is taken back out of it, and the current patch put on that)
    if has_latency(build / "tab"):
        undo(work / "before/tab")
        shutil.rmtree(work / "after/tab")
        shutil.copytree(work / "before/tab", work / "after/tab")
    latency_patch.integrate(work / "after", build_patch)
    return work / "before", work / "after"


def analyze(tab, names):
    """luau-analyze's problems for the named files, without line numbers."""
    if not shutil.which("luau-analyze"):
        return None
    out = {}
    for n in names:
        r = subprocess.run(["luau-analyze", str(tab / f"{n}.luau")], cwd=tab, capture_output=True, text=True)
        lines = []
        for line in (r.stdout + r.stderr).splitlines():
            # "./model.luau(12,3): TypeError: ..." (this file's own) → the message,
            # positions dropped ("at line N" too: the patch moves lines)
            if line.startswith(f"./{n}.luau("):
                msg = line.split("): ", 1)[-1]
                lines.append(re.sub(r"line \d+", "line N", msg))
        out[n] = sorted(lines)
    return out


def luau(work, *args):
    r = subprocess.run(["luau", "-O2", *args], cwd=work / "harness", capture_output=True, text=True)
    if r.returncode != 0:
        raise AssertionError(f"luau {' '.join(args)} failed:\n{r.stdout[-3000:]}{r.stderr[-3000:]}")
    return r.stdout


def prepare(build, assets, work):
    before, after = variants(build, work)
    problems = analyze_pair(before, after)
    shutil.copytree(HERE / "speed_bench", work / "harness")
    shutil.copy(HERE / "latency_bench/check.luau", work / "harness/check.luau")
    shutil.copy(HERE / "file_format/json.luau", work / "harness/json.luau")
    shutil.copytree(build / "engine", work / "engine")
    for v in (before, after):
        for f in (v / "tab").glob("*.luau"):
            f.write_text(PRELUDE + f.read_text())
    fx = work / "fx"
    fx.mkdir()
    names = []
    for d in sorted((assets / "data").glob(("*" + saved_names.EXT))):
        name = "doc_" + d.stem.replace(".", "_").replace("-", "_")
        (fx / f"{name}.luau").write_text("return [=========[" + d.read_text() + "]=========]\n")
        names.append(name)
    (fx / "all.luau").write_text("return {\n" + "".join(f'  {n} = require("./{n}"),\n' for n in names) + "}\n")
    return problems


def analyze_pair(before, after):
    a = analyze(before / "tab", ("model", "canvas"))
    b = analyze(after / "tab", ("model", "canvas"))
    if a is None:
        return None
    new = {}
    for n in a:
        extra = list(b[n])
        for line in a[n]:
            if line in extra:
                extra.remove(line)
        if extra:
            new[n] = extra
    return new


def scratch():
    base = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    base.mkdir(parents=True, exist_ok=True)
    return Path(tempfile.mkdtemp(prefix="latency-test-", dir=base))


@unittest.skipUnless(shutil.which("luau") and (BUILD / "tab/canvas.luau").is_file()
                     and any((ASSETS / "data").glob(("*" + saved_names.EXT))), "needs luau, an assembled plugin and design-assets")
class LatencyPatch(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.work = scratch()
        cls.problems = prepare(BUILD, ASSETS, cls.work)

    @classmethod
    def tearDownClass(cls):
        shutil.rmtree(cls.work, ignore_errors=True)

    def test_anchors_once_and_canvas_wiring(self):
        canvas = (self.work / "after/tab/canvas.luau").read_text()
        self.assertIn("ix_kept = Model.index_from(ix_kept, roots:peek(), ix_parts)", canvas)
        self.assertNotIn("ix_cur = Model.index(roots:peek(), ix_parts)", canvas)
        self.assertIn("local lines_x, lines_y = Model.snap_lines(d.T :: any)", canvas)
        rotate = canvas[canvas.index("local function rotate_to("):canvas.index("local function marquee_to(")]
        self.assertNotIn("live_for(", rotate)
        self.assertIn("lift(d, { n.id }, true)", rotate)
        # A second application fails loudly rather than patching twice.
        with self.assertRaises(ValueError):
            latency_patch.integrate(self.work / "after", build_patch)

    def test_requires_speed_patch(self):
        tmp = self.work / "nospeed"
        shutil.copytree(self.work / "before/tab", tmp / "tab")
        f = tmp / "tab/model.luau"
        f.write_text(f.read_text().replace("local key = root.nodes or root", "local key = root"))
        with self.assertRaises(ValueError):
            latency_patch.integrate(tmp, build_patch)

    def test_no_new_type_problems(self):
        if self.problems is None:
            self.skipTest("no luau-analyze")
        self.assertEqual(self.problems, {})

    def test_same_results_on_corpus(self):
        out = luau(self.work, "check.luau", "-a", "../before", "../after", "check")
        sys.stdout.write("\n" + out)
        self.assertIn("OK", out.splitlines()[-1])


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--build", type=Path, default=BUILD)
    p.add_argument("--assets", type=Path, default=ASSETS)
    p.add_argument("--time", action="store_true")
    p.add_argument("--keep", action="store_true")
    args = p.parse_args()
    work = scratch()
    try:
        problems = prepare(args.build, args.assets, work)
        print("luau-analyze, new problems:", problems if problems is not None else "(not installed)")
        print(luau(work, "check.luau", "-a", "../before", "../after", "check"), end="")
        if args.time:
            print(luau(work, "check.luau", "-a", "../before", "../after", "time"), end="")
        return 1 if problems else 0
    finally:
        if args.keep:
            print("scratch:", work)
        else:
            shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
