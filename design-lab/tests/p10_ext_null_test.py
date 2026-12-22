#!/usr/bin/env python3
"""Run tests/p10_ext_null_test.luau: lane 10's window extension over frozen
service replies holding JSON nulls as userdata.

    python3 -B design-lab/tests/p10_ext_null_test.py [--keep]

Stages the extension, engine/composite.luau and a stub tab/pointer.luau in a
scratch folder under $DEVTMP (~/Documents/dev/tmp), as the plugin lays them
out, and runs the test there with the Luau CLI.
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

LAB = Path(__file__).resolve().parent.parent


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    devtmp = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    devtmp.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="p10-ext-null-", dir=devtmp))
    try:
        for src, dest in ((LAB / "overlay/tab/ext/p10_compositor.luau", "tab/ext/p10_compositor.luau"),
                          (LAB / "overlay/engine/composite.luau", "engine/composite.luau"),
                          (LAB / "tests/p10_ext_null_pointer.luau", "tab/pointer.luau"),
                          (LAB / "tests/p10_ext_null_test.luau", "test.luau")):
            (tmp / dest).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(src, tmp / dest)
        r = subprocess.run(["luau", "test.luau"], cwd=tmp, capture_output=True, text=True)
        print(r.stdout.strip())
        if r.returncode != 0:
            print(r.stderr.strip()[-2000:])
        return r.returncode
    finally:
        if a.keep:
            print("kept", tmp)
        else:
            shutil.rmtree(tmp)


if __name__ == "__main__":
    sys.exit(main())
