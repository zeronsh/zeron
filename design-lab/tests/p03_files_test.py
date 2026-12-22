#!/usr/bin/env python3
"""Lane 03 Files: apply parity lanes 01 and 03 to a private copy of an
assembled plugin, compile every Luau file, then run the lane's Luau tests
inside the copy.

    python3 -B design-lab/tests/p03_files_test.py [--src ASSEMBLED] [--keep]

The source stays read only. The copy goes to a fresh folder under
~/Documents/dev/tmp (never /tmp) and is removed unless --keep is given.
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
DEFAULT_SRC = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"
TESTS = ["file_link_test.luau", "file_session_test.luau"]


def run(cmd, **kw):
    r = subprocess.run(cmd, capture_output=True, text=True, **kw)
    return r.returncode, (r.stdout + r.stderr)


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--src", type=Path, default=DEFAULT_SRC)
    p.add_argument("--keep", action="store_true")
    p.add_argument("--overlay-base", type=Path, help="for a tree outside a git checkout: the overlay at the baseline's revision")
    a = p.parse_args()
    base = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    base.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="p03-files-", dir=base))
    failures = 0
    try:
        code, text = run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", str(a.src),
                          "--out", str(out), "--only", "01,03", "--analyze"]
                         + (["--overlay-base", str(a.overlay_base)] if a.overlay_base else []))
        print(text.strip())
        if code != 0:
            print("FAIL loader or compile")
            return 1
        root = out / "design-lab"
        # The patch must be idempotent and must leave the source alone.
        sys.path.insert(0, str(LAB / "parity"))
        sys.path.insert(0, str(LAB))
        import importlib.util
        spec = importlib.util.spec_from_file_location("p03", LAB / "parity/p03_files.py")
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        from build import patch
        mod.apply(root, patch)  # second run: a no-op
        print("p03 re-apply: ok")
        tests = out / "tests"
        tests.mkdir()
        shutil.copyfile(HERE / "review_support.luau", tests / "review_support.luau")
        for t in TESTS:
            src = HERE / t
            if not src.exists():
                continue
            shutil.copyfile(src, tests / t)
            cmd = ["luau", str(tests / t)]
            if t == "file_session_test.luau":
                cmd += ["-a", (root / "tab/file_session.luau").read_text()]
            code, text = run(cmd, cwd=out)
            print(f"--- {t}\n{text.strip()}")
            if code != 0 or "FAIL" in text:
                failures += 1
        print("ALL PASS" if failures == 0 else f"{failures} test file(s) failed")
        return 1 if failures else 0
    finally:
        if a.keep:
            print("kept", out)
        else:
            shutil.rmtree(out, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
