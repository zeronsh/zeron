#!/usr/bin/env python3
"""Lane 13 (Components) on a private copy of the assembled plugin.

    python3 -B design-lab/tests/p13_test.py [--src DIR] [--keep] [--no-pen]

Applies lanes 01 and 13 with parity/loader.py (--analyze compiles every Luau
file) into a fresh folder under ~/Documents/dev/tmp, checks that a second
application changes nothing, then runs tests/components_test.luau and the
Pen converter suite (tests/pen): on that copy, the files whose lanes are
applied there (tests/pen_scope.py reads the loader's index and the hooks),
then all of it on a pinned composition of this checkout's lanes 01, 13 and
every lane the suite needs.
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
SRC = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"
DEVTMP = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))


def digest(root):
    h = hashlib.sha256()
    for p in sorted(root.rglob("*.luau")):
        if "pack" in p.parts:
            continue
        h.update(str(p.relative_to(root)).encode())
        h.update(p.read_bytes())
    return h.hexdigest()


def pen_suite(src, work, root, out, tests):
    """tests/pen on the sparse 01+13 copy with the files whose lanes are
    applied there (pen_scope reads the loader's index and the hooks), then all
    of it on a pinned composition of this checkout's lanes 01, 13 and every
    lane the suite needs (06, 11). Raises on any failure."""
    sys.path.insert(0, str(HERE / "tests"))
    import pen_scope as P
    pen = HERE / "tests/pen"
    files, lacking, problems = P.plan(pen, root, out)
    assert not problems, f"pen scope (01+13): {problems}"
    print(f"pen on 01+13: {', '.join(files)}")
    for f, miss in lacking.items():
        print(f"pen on 01+13: {f} needs lane(s) {', '.join(miss)}: run on the pinned composition")
    code, log = P.run_pen(pen, tests, files, work / "pen-tmp")
    print(log)
    assert code == 0 and P.passed_files(log, files) == files, "pen suite failed on 01+13"
    lanes = sorted({"13", *P.SUITE_LANES})
    pin = work / "pin"
    head = subprocess.run(["git", "-C", str(HERE), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
    subprocess.run([sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(src),
                    "--out", str(pin / "build"), "--only", ",".join(lanes)], check=True)
    _, recs = P.applied(pin / "build")
    print(f"pen pinned composition at {head}: " + ", ".join(f"{r['lane']} {r['sha256']}" for r in recs))
    pfiles, placking, problems = P.plan(pen, pin / "build/design-lab", pin / "build")
    assert not problems, f"pen scope (pinned): {problems}"
    assert not placking, f"pinned composition lacks lanes: {placking}"
    (pin / "tests").mkdir()
    code, log = P.run_pen(pen, pin / "tests", pfiles, pin / "pen-tmp")
    print(log)
    assert code == 0 and P.passed_files(log, pfiles) == pfiles, "pen suite failed on the pinned composition"
    never = sorted(set(P.NEEDS) - set(files) - set(pfiles))
    assert not never, f"pen files run on neither copy: {never}"


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", type=Path, default=SRC)
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--no-pen", action="store_true")
    a = ap.parse_args()
    DEVTMP.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="p13-test-", dir=DEVTMP))
    try:
        out = work / "build"
        subprocess.run([sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(a.src),
                        "--out", str(out), "--only", "01,13", "--analyze"], check=True)
        root = out / "design-lab"
        before = digest(root)
        sys.path.insert(0, str(HERE / "parity"))
        try:
            from build import patch  # noqa: E402  (build.py's own helper)
        except ImportError:  # build.py imports pack (Pillow): the same helper
            import parity_lib

            def patch(root, path, replacements):
                parity_lib.patch_text(root, path + ".luau", replacements)
        import importlib.util
        spec = importlib.util.spec_from_file_location("p13", HERE / "parity/p13_components.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        mod.apply(root, patch)
        assert digest(root) == before, "a second application changed the plugin"
        print("second application: no change")
        tests = work / "tests"
        tests.mkdir()
        shutil.copy(HERE / "tests/components_test.luau", tests)
        (tests / "pen").mkdir()
        shutil.copy(HERE / "tests/pen/json.luau", tests / "pen")  # (components_test reads ./pen/json)
        subprocess.run(["luau", str(tests / "components_test.luau")], check=True, cwd=work)
        if not a.no_pen:
            pen_suite(a.src, work, root, out, tests)
        print("p13 ok")
    finally:
        if a.keep:
            print("kept", work)
        else:
            shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.path.insert(0, str(HERE))
    main()
