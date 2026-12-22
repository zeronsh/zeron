#!/usr/bin/env python3
"""live_patch.py on a scratch copy of the assembled plugin, then motion_test.luau.

    python3 -B design-lab/tests/motion_patch_test.py [--build DIR] [--keep]

Copies design-lab/build/design-lab (without the packed library) to a folder
under $DEVTMP (default ~/Documents/dev/tmp), adds overlay/tab/motion.luau,
applies live_patch.integrate with build.py's patch (undoing it first when
build.py already did), checks that only the four expected files changed and that a second
application is refused, then runs the Luau tests against the copy.
"""
import argparse
import hashlib
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(HERE))

import live_patch  # noqa: E402

CHANGED = {"engine/scene.luau", "tab/draw.luau", "tab/canvas.luau", "tab/shell.luau"}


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


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--build", type=Path, default=HERE / "build" / "design-lab")
    ap.add_argument("--keep", action="store_true")
    args = ap.parse_args()
    if not (args.build / "tab" / "draw.luau").is_file():
        sys.exit(f"no assembled plugin at {args.build}")
    base = Path(os.environ.get("DEVTMP") or Path.home() / "Documents/dev/tmp")
    base.mkdir(parents=True, exist_ok=True)
    scratch = Path(tempfile.mkdtemp(prefix="motion-test-", dir=base))
    try:
        lab = scratch / "design-lab"
        root = lab / "build" / "design-lab"
        shutil.copytree(args.build, root, ignore=shutil.ignore_patterns("pack", "fonts", "*.png", "*.jpg"))
        shutil.copytree(HERE / "overlay", lab / "overlay")
        (lab / "tests").mkdir()
        shutil.copy(HERE / "tests" / "motion_test.luau", lab / "tests")
        shutil.copy(HERE / "overlay" / "tab" / "motion.luau", root / "tab" / "motion.luau")
        patch = build_patch()
        if "playing = props.playing" in (root / "tab/canvas.luau").read_text():
            import play_fast
            play_fast.suspend_editor(root, lambda r, path, reps: patch(r, path, [(b, a) for a, b in reversed(reps)]))
        if "local wheel, cancel_wheel" in (root / "tab/canvas.luau").read_text():
            import load_patch
            patch(root, "tab/canvas", [(b, a) for a, b in reversed(load_patch.WHEEL)])
        if "local nativePaints" in (root / "tab" / "canvas.luau").read_text():
            import gpu_patch
            gpu_patch.integrate(root, lambda r,path,reps: patch(r,path,[(b,a) for a,b in reversed(reps)]))
        # Undo later transformations on this copy before testing the original anchors.
        import glyph_patch, timeline_patch
        for filename, marker, module in [
                ("engine/scene", "glyph/", glyph_patch),
                ("tab/canvas", 'require("./timeline")', timeline_patch),
                ]:
            if marker in (root / (filename + ".luau")).read_text():
                if module is timeline_patch:
                    for path, reps in timeline_patch.EDITS:
                        patch(root, path, [(b, a) for a, b in reversed(reps)])
                    continue
                module.integrate(root, lambda r, path, reps: patch(r, path, [(b, a) for a, b in reversed(reps)]))
        if 'require("./speed")' in (root / "tab/draw.luau").read_text():
            import speed_patch
            def undo_draw(r, path, reps):
                if path == "tab/draw":
                    patch(r, path, [(b, a) for a, b in reversed(reps)])
            speed_patch.integrate(root, undo_draw)
        already = "Motion.frame(p.live)" in (root / "tab" / "draw.luau").read_text()
        if already:
            # (build.py applied it: undo it on the copy, then apply it again)
            live_patch.integrate(root, lambda r, path, reps: patch(r, path, [(b, a) for a, b in reversed(reps)]))
            # Cold loading also checks board depth independently of live paints.
            reverted = (root / "tab" / "draw.luau").read_text()
            assert "Motion" not in reverted.replace("Motion.on_board()", ""), "live hooks left in draw.luau"
            print("build already had live_patch: reverted on the copy")
        before = digests(root)
        live_patch.integrate(root, patch)
        after = digests(root)
        changed = {k for k in after if before.get(k) != after[k]}
        assert changed == CHANGED, f"changed files: {sorted(changed)}"
        try:
            live_patch.integrate(root, patch)
        except ValueError:
            pass
        else:
            raise AssertionError("a second integrate went through")
        text = (root / "tab" / "shell.luau").read_text()
        assert text.count("Motion.Toggle(L, source, Kit)") == 1
        text = (root / "tab" / "canvas.luau").read_text()
        assert text.count("Motion.board(Draw.draw_root") == 2
        assert text.count("Motion.attach(") == 1
        print("live_patch: 4 files patched, second run refused")
        draw = (root / "tab" / "draw.luau").read_text()
        r = subprocess.run(["luau", "tests/motion_test.luau", "-a", draw], cwd=lab, capture_output=True, text=True)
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
