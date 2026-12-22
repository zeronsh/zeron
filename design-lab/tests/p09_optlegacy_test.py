#!/usr/bin/env python3
"""Lane 09: older opt-out entries against flat variable faces
(tests/p09_optlegacy_test.luau), on a private copy of the baseline with
lanes 01 and 09 applied. Reuses p09_typography_test's synthetic fixtures;
scratch goes under ~/Documents/dev/tmp (never /tmp) and is removed unless
--keep is given.

    python3 -B design-lab/tests/p09_optlegacy_test.py [--src ASSEMBLED] [--keep]
"""
import argparse
import importlib.util
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

TESTS = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("p09_typography_test", TESTS / "p09_typography_test.py")
base = importlib.util.module_from_spec(spec)
spec.loader.exec_module(base)


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", type=Path, default=base.DEFAULT_SRC)
    ap.add_argument("--keep", action="store_true")
    args = ap.parse_args()
    base.SCRATCH.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="p09-optlegacy-", dir=base.SCRATCH))
    ok = False
    try:
        run = subprocess.run([sys.executable, "-B", str(base.HERE / "parity/loader.py"), "--src", str(args.src),
                              "--out", str(out), "--only", "01,09"], capture_output=True, text=True)
        if run.returncode != 0:
            print(run.stdout[-1500:], run.stderr[-1500:])
            raise SystemExit("loader failed")
        root = out / "design-lab"
        base.fixtures(root)
        for name in ("type_fakedb.luau", "p09_optlegacy_test.luau"):
            shutil.copy(TESTS / name, root / "tests" / name)
        shutil.copy(TESTS / "file_format/json.luau", root / "tests" / "p09_json.luau")
        r = subprocess.run(["luau", "tests/p09_optlegacy_test.luau"], cwd=root, capture_output=True, text=True, timeout=1200)
        text = r.stdout + r.stderr
        for line in text.splitlines():
            if not line.startswith("ok "):
                print("    " + line)
        n_ok = sum(1 for l in text.splitlines() if l.startswith("ok "))
        ok = r.returncode == 0 and "all passed" in text
        print(f"{'ok  ' if ok else 'FAIL'} p09_optlegacy_test.luau ({n_ok} checks)")
    finally:
        if args.keep:
            print("kept", out)
        else:
            shutil.rmtree(out, ignore_errors=True)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
