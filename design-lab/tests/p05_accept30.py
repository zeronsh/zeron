#!/usr/bin/env python3
"""Lane 05's reproductions for lane 30's ledger rows 019, 023, 026 and 028.

Runs tests/p05_accept30_case.luau with lane 30's own runner pieces (its
run.py's stage() and run_case(), imported, not edited) on an assembled
plugin, and writes a results file in lane 30's format, so its ledger reads
it:

    python3 -B design-lab/tests/p05_accept30.py --root ASSEMBLED/design-lab \
        [--acceptance DIR | --acceptance-rev REV] [--out results-p05.json]
    python3 -B ACCEPTANCE/ledger.py --results results-p05.json

--acceptance: a checkout's design-lab/acceptance30 (read only). Without it,
the folder is taken from --acceptance-rev (default 9276e15cb, lane 30's
ledger commit) with `git archive`. The work dir is under $DEVTMP and
removed afterwards; the assembled plugin is hard-linked and never written.
"""
import argparse
import importlib.util
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
DEVTMP = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
CASE = HERE / "p05_accept30_case.luau"


def main() -> int:
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", required=True, help="an assembled design-lab folder (with lane 05)")
    ap.add_argument("--acceptance", help="lane 30's acceptance30 folder")
    ap.add_argument("--acceptance-rev", default="9276e15cb")
    ap.add_argument("--out", help="results JSON in lane 30's format")
    ap.add_argument("--label", default="p05-repro")
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    root = Path(a.root).resolve()
    if not (root / "service.luau").is_file():
        print(f"not an assembled plugin: {root}", file=sys.stderr)
        return 2
    DEVTMP.mkdir(parents=True, exist_ok=True)
    work = Path(tempfile.mkdtemp(prefix="p05-accept30-", dir=DEVTMP))
    try:
        acc = Path(a.acceptance).resolve() if a.acceptance else None
        if acc is None:
            arch = subprocess.run(["git", "-C", str(LAB.parent), "archive", a.acceptance_rev, "design-lab/acceptance30"],
                                  capture_output=True, timeout=120)
            if arch.returncode != 0:
                print(arch.stderr.decode(), file=sys.stderr)
                return 2
            (work / "src").mkdir()
            subprocess.run(["tar", "-x", "-C", str(work / "src")], input=arch.stdout, check=True)
            acc = work / "src/design-lab/acceptance30"
        spec = importlib.util.spec_from_file_location("accept30_run", acc / "run.py")
        run = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(run)
        staged = run.stage(root, work / "run")
        case = staged / "cases/p05_repro.luau"
        shutil.copy2(CASE, case)
        r = run.run_case(staged, case, 300)
        counts = {}
        for x in r["results"]:
            counts[x["status"]] = counts.get(x["status"], 0) + 1
            line = f"{x['status']:7s} {','.join(x['ids']):4s} {x['name']}"
            if x["status"] != "pass":
                line += f": {x.get('error', '')[:400]}"
            elif x.get("note"):
                line += f" ({x['note']})"
            print(line)
        print(f"p05_accept30: {counts} (exit {r['exit']})")
        if a.out:
            Path(a.out).write_text(json.dumps({"label": a.label, "root": str(root), "runs": [r]}, indent=1))
            print("wrote", a.out)
        ok = r["exit"] == 0 and counts.get("pass", 0) == len(r["results"]) and r["results"]
        return 0 if ok else 1
    finally:
        if a.keep:
            print("kept", work)
        else:
            shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
