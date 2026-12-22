#!/usr/bin/env python3
"""Run lane 25's coverage probe (p25_coverage.luau) on lane 30's offline host.

    python3 -B design-lab/tests/p25_coverage.py --root <assembled design-lab> --harness <30>/design-lab/acceptance30

No engine, window or network: lane 30's Luau host shim only. The harness is staged
(copied) into a private folder inside --work-parent and removed afterwards; the
harness checkout and the assembled root are only read. Exit 1 when a check fails;
'absent' rows name what the offline host lacks.
"""
import argparse
import importlib.util
import json
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", required=True, type=Path)
    ap.add_argument("--harness", required=True, type=Path)
    ap.add_argument("--work-parent", type=Path, default=HERE.parents[2])
    a = ap.parse_args()
    spec = importlib.util.spec_from_file_location("accept30_run", a.harness / "run.py")
    run = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(run)
    work = Path(tempfile.mkdtemp(prefix="p25-cov-run-", dir=a.work_parent))
    try:
        staged = run.stage(a.root.resolve(), work)
        case = staged / "cases" / "p25_coverage.luau"
        shutil.copy(HERE / "p25_coverage.luau", case)
        p = subprocess.run(["luau", str(case.relative_to(staged))], cwd=staged, capture_output=True, text=True,
                           timeout=300)
        rows = [json.loads(l[9:]) for l in p.stdout.splitlines() if l.startswith("@@RESULT ")]
        for r in rows:
            print(f"{r['status']:7s} {','.join(r['ids']):4s} {r['name']}" + (f"\n        {r['error'][:300]}" if r.get("error") else ""))
        if p.returncode != 0:
            print(p.stderr[-800:], file=sys.stderr)
        failed = p.returncode != 0 or any(r["status"] == "fail" for r in rows)
        print(f"{sum(r['status'] == 'pass' for r in rows)} pass, {sum(r['status'] == 'absent' for r in rows)} absent, "
              f"{sum(r['status'] == 'fail' for r in rows)} fail")
        return 1 if failed else 0
    finally:
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
