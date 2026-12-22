#!/usr/bin/env python3
"""Lane 10 compositor: apply parity/p10_compositor.py to a scratch copy of the
assembled plugin's affected files, check the patch, then run
tests/compositor_test.luau with the patched draw.luau (and the unpatched one
as the "before" column).

    python3 -B design-lab/tests/p10_compositor_test.py [--src ASSEMBLED] [--keep]

--src defaults to the read-only baseline assembly. Nothing is written there:
the files are copied under $DEVTMP (~/Documents/dev/tmp).
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent.parent
BASE = Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab")
FILES = ["tab/draw.luau", "tab/speed.luau", "engine/scene.luau", "engine/export.luau",
         "engine/edit.luau", "engine/pen.luau", "engine/guide_text.luau"]


def build_patch(root, path, replacements):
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


def parity_lib_path():
    for cand in (HERE / "parity", HERE.parent.parent / "01/design-lab/parity"):
        if (cand / "parity_lib.py").is_file():
            return cand
    return None


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", type=Path, default=BASE)
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    lib = parity_lib_path()
    if lib:
        sys.path.insert(0, str(lib))
    else:  # the helpers p10 uses, as parity_lib has them
        import types
        m = types.ModuleType("parity_lib")
        m.has = lambda root, rel, needle: (Path(root) / rel).is_file() and needle in (Path(root) / rel).read_text()

        def patch_text(root, rel, reps):
            f = Path(root) / rel
            t = f.read_text()
            for b, af in reps:
                assert t.count(b) == 1, (rel, b[:60])
                t = t.replace(b, af)
            f.write_text(t)
        m.patch_text = patch_text
        sys.modules["parity_lib"] = m
    sys.path.insert(0, str(HERE / "parity"))
    import p10_compositor
    devtmp = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    devtmp.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="p10-test-", dir=devtmp))
    failed = False
    try:
        root = tmp / "design-lab"
        for rel in FILES:
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(a.src / rel, root / rel)
        for rel in ("tab/fx.luau", "engine/composite.luau"):
            shutil.copy(HERE / "overlay" / rel, root / rel)
        p10_compositor.apply(root, build_patch)
        try:
            p10_compositor.apply(root, build_patch)
            print("FAIL second application was accepted")
            failed = True
        except ValueError:
            print("ok   second application refused")
        draw = (root / "tab/draw.luau").read_text()
        for needle in ("Fx.begin(root)", "Fx.enter(c, it, m, i)", "Fx.over(c, it, m, my_op, i)", "Fx.finish(c)", "Fx.bind(M)"):
            if needle not in draw:
                print("FAIL draw.luau lacks", needle)
                failed = True
        for rel, needle in (("engine/scene.luau", "made.mclip"), ("engine/export.luau", "Composite.css(item, false)"),
                            ("engine/edit.luau", "mask = true"), ("engine/pen.luau", "VU_ONLY = { mask = true")):
            if needle not in (root / rel).read_text():
                print("FAIL", rel, "lacks", needle)
                failed = True
        if shutil.which("luau-compile"):
            for rel in FILES + ["tab/fx.luau", "engine/composite.luau"]:
                r = subprocess.run(["luau-compile", "--null", str(root / rel)], capture_output=True, text=True)
                if r.returncode != 0:
                    print("FAIL compile", rel, r.stderr.strip()[:300])
                    failed = True
            print("ok   patched files compile")
        r = subprocess.run(["luau", str(HERE / "tests/compositor_test.luau"), "-a", draw,
                            (root / "tab/speed.luau").read_text(), (a.src / "tab/draw.luau").read_text(),
                            (root / "tab/fx.luau").read_text()], cwd=HERE, capture_output=True, text=True)
        print(r.stdout)
        if r.returncode != 0:
            print(r.stderr[-2000:])
            failed = True
    finally:
        if a.keep:
            print("kept", tmp)
        else:
            shutil.rmtree(tmp)
    sys.exit(1 if failed else 0)


if __name__ == "__main__":
    main()
