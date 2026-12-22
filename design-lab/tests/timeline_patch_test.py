#!/usr/bin/env python3
"""timeline_patch.py on a scratch copy of the assembled plugin, then timeline_test.luau.

    python3 -B design-lab/tests/timeline_patch_test.py [--build DIR] [--keep]

Copies design-lab/build/design-lab (without the packed library) under $DEVTMP
(default ~/Documents/dev/tmp), adds overlay/tab/timeline.luau, applies
timeline_patch.integrate with build.py's patch (undoing it first when build.py
already did), checks that only draw, canvas and shell changed, that a second
application is refused and that luau-analyze reports no new problems in the
patched files, then runs the Luau tests with the patched draw.luau.
"""
import argparse
import hashlib
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))

import timeline_patch  # noqa: E402


def build_patch():
    try:
        from build import patch
        return patch
    except ImportError as e:  # build.py imports pack (Pillow); the helper is small
        print("using a copy of build.patch:", e)

    def patch(root, path, replacements):
        f = root / (path + ".luau")
        text = f.read_text()
        for before, after in replacements:
            if isinstance(before, tuple):
                start, end = before
                i = text.index(start)
                j = text.index(end, i + len(start))
                before = text[i:j]
            if text.count(before) != 1:
                raise ValueError(f"{path}: ambiguous or missing anchor {before[:80]}")
            text = text.replace(before, after)
        f.write_text(text)
    return patch


def digests(root):
    return {str(p.relative_to(root)): hashlib.sha256(p.read_bytes()).hexdigest()
            for p in root.rglob("*.luau")}


def analyze(root, rel, own_only=False):
    """luau-analyze problems of one file, without line numbers (to compare)."""
    if not shutil.which("luau-analyze"):
        return None
    r = subprocess.run(["luau-analyze", rel], cwd=root, capture_output=True, text=True)
    out = set()
    for line in (r.stdout + r.stderr).splitlines():
        m = re.match(r"^(.*?)\(\d+,\d+(?:-\d+(?:,\d+)?)?\): (.*)$", line)
        if m and (not own_only or m.group(1).endswith(rel)):
            out.add(re.sub(r"at line \d+", "at line N", m.group(2)))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--build", type=Path, default=HERE / "build" / "design-lab")
    ap.add_argument("--keep", action="store_true")
    args = ap.parse_args()
    if not (args.build / "tab" / "draw.luau").is_file():
        sys.exit(f"no assembled plugin at {args.build}")
    base = Path(os.environ.get("DEVTMP") or Path.home() / "Documents/dev/tmp")
    base.mkdir(parents=True, exist_ok=True)
    scratch = Path(tempfile.mkdtemp(prefix="timeline-test-", dir=base))
    try:
        lab = scratch / "design-lab"
        root = lab / "build" / "design-lab"
        shutil.copytree(args.build, root, ignore=shutil.ignore_patterns("pack", "fonts", "*.png", "*.jpg"))
        shutil.copytree(HERE / "overlay", lab / "overlay")
        (lab / "tests").mkdir()
        shutil.copy(HERE / "tests" / "timeline_test.luau", lab / "tests")
        shutil.copy(HERE / "overlay" / "tab" / "timeline.luau", root / "tab" / "timeline.luau")
        patch = build_patch()
        if "playing = props.playing" in (root / "tab/canvas.luau").read_text():
            import play_fast
            play_fast.suspend_editor(root, lambda r, path, reps: patch(r, path, [(b, a) for a, b in reversed(reps)]))
        if "local nativePaints" in (root / "tab" / "canvas.luau").read_text():
            import gpu_patch
            gpu_patch.integrate(root, lambda r,path,reps: patch(r,path,[(b,a) for a,b in reversed(reps)]))
        revert = lambda r, path, reps: patch(r, path, [(b, a) for a, b in reversed(reps)])  # noqa: E731
        if "Timeline.drawer(" in (root / "tab" / "canvas.luau").read_text():
            for path, reps in timeline_patch.EDITS:
                revert(root, path, reps)
            print("build already had timeline_patch: reverted on the copy")
        files = sorted(timeline_patch.CHANGED)
        problems_before = {f: analyze(root, f) for f in files}
        before = digests(root)
        timeline_patch.integrate(root, patch)
        after = digests(root)
        changed = {k for k in after if before.get(k) != after[k]}
        assert changed == timeline_patch.CHANGED, f"changed files: {sorted(changed)}"
        try:
            timeline_patch.integrate(root, patch)
        except ValueError:
            pass
        else:
            raise AssertionError("a second integrate went through")
        shell = (root / "tab" / "shell.luau").read_text()
        assert shell.count("Timeline.Button(L, source, Kit),\n\t\tMotion.Toggle(L, source, Kit)") == 1, "button before Motion.Toggle"
        assert shell.count("Timeline.Panel(") == 1
        canvas = (root / "tab" / "canvas.luau").read_text()
        assert canvas.count("Motion.board(Timeline.drawer((source :: any).did)") == 1
        assert canvas.count("Timeline.attach(") == 1
        assert "local pose_ops = live and (live :: any).ops" in (root / "tab" / "draw.luau").read_text()
        print("timeline_patch: 3 files patched, second run refused")
        for f in files:
            b, a = problems_before[f], analyze(root, f)
            if a is None:
                print("luau-analyze missing: type check skipped")
                break
            new = a - b
            if new:
                for p in sorted(new):
                    print(f"  {f}: {p}")
                sys.exit(f"luau-analyze: new problems in {f}")
        own = analyze(root, "tab/timeline.luau", own_only=True)
        # (zgx gives tabs the `ui` global, which the analyzer doesn't know)
        own = {p for p in own or () if "Unknown global 'ui'" not in p}
        if own:
            for p in sorted(own):
                print("  tab/timeline.luau:", p)
            sys.exit("luau-analyze: problems in tab/timeline.luau")
        print("luau-analyze: no new problems")
        draw = (root / "tab" / "draw.luau").read_text()
        speed = (root / "tab" / "speed.luau").read_text()
        r = subprocess.run(["luau", "tests/timeline_test.luau", "-a", draw, speed], cwd=lab, capture_output=True, text=True)
        sys.stdout.write(r.stdout)
        sys.stderr.write(r.stderr)
        if r.returncode != 0:
            sys.exit(r.returncode)
        if "assembled checks ran" not in r.stdout:
            sys.exit("assembled checks did not run")
        print("ok")
    finally:
        if args.keep:
            print("kept", scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)


if __name__ == "__main__":
    main()
