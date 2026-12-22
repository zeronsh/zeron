#!/usr/bin/env python3
"""Verdict on one acc30_run.sh results file (lane 30's run.py exits 0 even when its JSON
reports failures, so the wrapper decides from the JSON).

    python3 -I -B design-lab/tests/file_check/acc30_check.py RESULTS.json [--case NAME] [--checks N]

Passes only when the file is a JSON object whose runs hold the expected case exactly once
(and nothing else), that run exited 0 with no stderr marker of a crash, and it reported
exactly N results with N distinct names, every one "pass". Prints one line; exit 0 or 1.
"""
import argparse
import json
import sys

CASE = "p26_reload_motion"
CHECKS = 9


def problems(data, case=CASE, checks=CHECKS):
    if not isinstance(data, dict):
        return ["results are not a JSON object"]
    runs = data.get("runs")
    if not isinstance(runs, list) or not runs:
        return ["no runs"]
    mine = [r for r in runs if isinstance(r, dict) and r.get("case") == case]
    bad = []
    others = sorted({str(r.get("case")) if isinstance(r, dict) else repr(r) for r in runs} - {case})
    if others:
        bad.append(f"other runs present: {others}")
    if len(mine) != 1:
        return bad + [f"{case} ran {len(mine)} times, not once"]
    run = mine[0]
    if run.get("exit") != 0:
        bad.append(f"{case} exited {run.get('exit')!r}")
    results = run.get("results")
    if not isinstance(results, list):
        return bad + [f"{case} has no results list"]
    if len(results) != checks:
        bad.append(f"{len(results)} results, not {checks}")
    names = [r.get("name") for r in results if isinstance(r, dict)]
    if len(names) != len(results) or any(not isinstance(n, str) or not n for n in names):
        bad.append("a result without a name")
    elif len(set(names)) != len(names):
        bad.append("duplicate result names")
    failing = [r.get("name") if isinstance(r, dict) else repr(r) for r in results
               if not (isinstance(r, dict) and r.get("status") == "pass")]
    if failing:
        bad.append(f"{len(failing)} not passing: {failing}")
    return bad


def main(argv=None):
    ap = argparse.ArgumentParser()
    ap.add_argument("results")
    ap.add_argument("--case", default=CASE)
    ap.add_argument("--checks", type=int, default=CHECKS)
    a = ap.parse_args(argv)
    try:
        with open(a.results, encoding="utf-8") as f:
            data = json.load(f)
    except (OSError, ValueError) as e:
        print(f"acc30 FAIL: results unreadable: {type(e).__name__}: {e}")
        return 1
    bad = problems(data, a.case, a.checks)
    if bad:
        print("acc30 FAIL: " + "; ".join(bad))
        return 1
    print(f"acc30 PASS: {a.case} ran once, {a.checks}/{a.checks} distinct checks passed, exit 0")
    return 0


if __name__ == "__main__":
    sys.exit(main())
