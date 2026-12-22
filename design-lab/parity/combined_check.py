#!/usr/bin/env python3
"""Acceptance harness for the combined branch, without a host build.

1. applies every lane to a private copy of the baseline assembly (loader, compile check)
2. runs the UI audit on what the lanes added
3. runs the file format <-> Vu suite against the combined plugin
4. runs each lane's Python test (design-lab/tests/p*_test.py, *_test.py of lane 01)
   with --src pointing at the baseline when the test accepts it

    python3 -B design-lab/parity/combined_check.py --out SCRATCH [--skip-lane-tests] [--json REPORT]
"""
import sys as _sys, pathlib as _pl
_sys.path.insert(0, str(_pl.Path(__file__).resolve().parent / '..'))
import saved_names
import argparse
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import time

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
sys.path.insert(0, str(HERE))
from loader import BASELINE  # noqa: E402

OURS = ["parity_loader_test.py", "ui_audit_test.py", "native_hooks_test.py"]


def run(cmd, log, env=None, timeout=1800, cwd=None):
    t0 = time.time()
    with open(log, "w") as f:
        try:
            r = subprocess.run(cmd, stdout=f, stderr=subprocess.STDOUT, env=env, timeout=timeout, cwd=cwd or LAB.parent)
            code = r.returncode
        except subprocess.TimeoutExpired:
            code = "timeout"
    return dict(cmd=" ".join(map(str, cmd)), log=str(log), rc=code, seconds=round(time.time() - t0, 1))


PINNED = ("P08_REV01", "P08_REV12", "P12_I01", "P12_REV11")  # 11 is integrated (18f23fd2a)

# Lane tests that run from design-lab/tests with ../build/design-lab as the assembled plugin (cwd-relative
# luau requires): staged privately beside a byte-identical copy of this run's assembly.
STAGED = {"p11_html_accuracy_test"}

# Lane tests whose runner reports its luau check count as "(N checks)": the run fails unless that exact
# count is reported once, rc is 0, and no "FAIL" line appears (a partial or crashed luau run never passes).
# Lane 09's opt-out runners re-apply lanes 01 and 09 on the baseline themselves (--src, as passed below).
EXACT_CHECKS = {"p09_optout_cap_test": 225, "p09_optkeys_test": 115, "p09_optfail_test": 90, "p09_optlegacy_test": 95}


def exact_checks(result, want):
    text = Path(result["log"]).read_text(errors="replace")
    counts = re.findall(r"\((\d+) checks\)", text)
    fails = [l for l in text.splitlines() if l.lstrip().startswith("FAIL")]
    problems = []
    if counts != [str(want)]:
        problems.append(f"checks reported {counts or 'none'}, want exactly [{want}]")
    if fails:
        problems.append(f"{len(fails)} FAIL line(s)")
    if problems:
        result = dict(result, rc=result["rc"] or 1, exact=f"; ".join(problems))
    else:
        result = dict(result, exact=f"{want} checks")
    return result

# Runs a staged test; a failed luau call prints its command and stderr (the test hides them) and still fails.
SHOW_LUAU = """import runpy, subprocess, sys
sys.argv = [sys.argv[1]]
try:
    runpy.run_path(sys.argv[0], run_name="__main__")
except subprocess.CalledProcessError as e:
    print("luau failed:", e.cmd, "exit", e.returncode, file=sys.stderr)
    print(e.stderr or "", file=sys.stderr)
    sys.exit(1)
"""


def tree_hash(root):
    h = hashlib.sha256()
    for dp, dns, fns in os.walk(root):
        dns.sort()
        for fn in sorted(fns):
            p = os.path.join(dp, fn)
            h.update(os.path.relpath(p, root).encode() + b"\0")
            with open(p, "rb") as f:
                h.update(hashlib.sha256(f.read()).digest())
    return h.hexdigest()


def staged(test, plugin, work, log, env):
    """`test` in work/design-lab/tests beside work/design-lab/build/design-lab, a copy of `plugin` proven
    byte-identical before the run (else it fails without running)."""
    shutil.rmtree(work, ignore_errors=True)
    shutil.copytree(LAB / "tests", work / "design-lab/tests", ignore=shutil.ignore_patterns("__pycache__"))
    shutil.copytree(plugin, work / "design-lab/build/design-lab", symlinks=False)
    want, got = tree_hash(plugin), tree_hash(work / "design-lab/build/design-lab")
    if want != got:
        log.write_text(f"staged copy differs from the assembly: {got} != {want}\n")
        return {"rc": 3, "seconds": 0, "log": str(log), "input": want}
    r = run([sys.executable, "-B", "-c", SHOW_LUAU, test.name], log, env=env, cwd=work / "design-lab/tests")
    r["input"] = want
    shutil.rmtree(work, ignore_errors=True)
    return r


def pinned():
    """This integration's commit, and whether design-lab/ has uncommitted changes."""
    head = subprocess.run(["git", "rev-parse", "HEAD"], capture_output=True, text=True, cwd=LAB.parent, check=True).stdout.strip()
    dirty = subprocess.run(["git", "status", "--porcelain", "--", "design-lab"], capture_output=True, text=True,
                           cwd=LAB.parent).stdout.strip() != ""
    return {"head": head, "dirty": dirty}


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--out", type=Path, required=True)
    p.add_argument("--src", type=Path, default=BASELINE)
    p.add_argument("--skip-lane-tests", action="store_true")
    p.add_argument("--json", type=Path)
    a = p.parse_args(argv)
    out = a.out.resolve()
    logs = out / "logs"
    logs.mkdir(parents=True, exist_ok=True)
    py = [sys.executable, "-B"]
    results = {}
    pins = pinned()
    print(f"integration {pins['head']}" + (" (uncommitted changes: lane tests reading git objects see the commit only)"
                                           if pins["dirty"] else ""))
    results["loader"] = run(py + [HERE / "loader.py", "--src", a.src, "--out", out / "apply", "--analyze"], logs / "loader.log")
    plugin = out / "apply/design-lab"
    if results["loader"]["rc"] == 0:
        results["audit"] = run(py + [HERE / "ui_audit.py", "--root", plugin, "--base", a.src, "--json", out / "audit.json"], logs / "audit.log")
        doc_file = out / "format-run"
        shutil.rmtree(doc_file, ignore_errors=True)
        (doc_file / "design-lab/tests").mkdir(parents=True)
        (doc_file / "design-lab/build").mkdir()
        shutil.copytree(LAB / "tests/file_format", doc_file / "design-lab/tests/file_format")
        if (LAB / "tests/fixtures").is_dir():  # test_p06_metadata requires ../fixtures/p06_metadata
            shutil.copytree(LAB / "tests/fixtures", doc_file / "design-lab/tests/fixtures")
        shutil.copytree(plugin, doc_file / "design-lab/build/design-lab")  # luau require does not follow symlinks
        env = dict(os.environ, FORMAT_TEST_TMP=str(doc_file / "tmp"))
        results[saved_names.KEY] = run(["bash", doc_file / "design-lab/tests/file_format/run.sh"], logs / "format.log", env=env)
        shutil.rmtree(doc_file, ignore_errors=True)
    if not a.skip_lane_tests:
        # DESIGN_LAB_BUILD too: tests that default to the checkout's build/ would otherwise read
        # whatever an earlier build.py left there (already patched), not the baseline
        env = dict(os.environ, DESIGN_LAB_SRC=str(a.src), DESIGN_LAB_BASE=str(a.src), DESIGN_LAB_BUILD=str(a.src))
        # tests that rebuild from git objects (p08_combo, p12_assemble) take this integration's own
        # commit, never a hard-coded older one or a lane's live checkout; overridable for pinned reruns
        for k in PINNED:
            env[k] = os.environ.get(k) or pins["head"]
        # tests of an assembled plugin (lane 11's) take this run's assembly and a private stage, never the
        # checkout's build/design-lab or a fixed folder inside it
        env.update(P11_PLUGIN=str(plugin), P11_STAGE=str(out / "p11-svc"))
        # lane 22's export test on this assembly as a combined build (its modules as other lanes patched
        # them, lane 11's and 12's from the assembly), never another lane's live checkout
        env.update(DESIGN_LAB_PLUGIN=str(plugin), P22_COMBINED="1", P22_LANE11=str(plugin), P22_LANE12=str(plugin))
        for t in sorted((LAB / "tests").glob("p[0-9][0-9]*_test.py")) + [LAB / "tests" / n for n in OURS]:
            if not t.is_file():
                continue
            if t.stem in STAGED:
                results[t.stem] = staged(t, plugin, out / "staged" / t.stem, logs / (t.stem + ".log"), env)
                continue
            cmd = py + [t]
            if re.search(r"add_argument\(\s*[\"']--src[\"']", t.read_text()):
                cmd += ["--src", a.src]
            results[t.stem] = run(cmd, logs / (t.stem + ".log"), env=env)
            if t.stem in EXACT_CHECKS:
                results[t.stem] = exact_checks(results[t.stem], EXACT_CHECKS[t.stem])
    failed = [k for k, v in results.items() if v["rc"] != 0]
    for k, v in results.items():
        print(f"{'ok  ' if v['rc'] == 0 else 'FAIL'} {k:32} rc={v['rc']}  {v['seconds']}s  {v['log']}"
              + (f"  ({v['exact']})" if v.get('exact') else ''))
    print(f"{len(results) - len(failed)}/{len(results)} passed")
    if a.json:
        pins.update({k: env[k] for k in PINNED} if not a.skip_lane_tests else {})
        a.json.write_text(json.dumps(dict(results, _pins=pins), indent=2) + "\n")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
