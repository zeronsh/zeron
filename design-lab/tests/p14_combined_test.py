#!/usr/bin/env python3
"""Lane 14 together with every lane integration (01) has merged.

Runs 01's own loader over the baseline with 01's lanes plus this lane (a
scratch lanes folder holding only p14_libraries.py and lane 14's own overlay
files), compiles everything, runs the UI audit, then the Luau suites of lanes
02 (pages), 13 (components) and 14 against that one copy. 01's files are only
read.

    python3 -B design-lab/tests/p14_combined_test.py [--int DIR_OF_01] [--only 01,02,13,14] [--keep]
        [--overlay-base DIR]   (the overlay at the loader's BASE_REV; taken from this checkout's git
                                when omitted)

Also runs lane 03's (file_link, file_session) and lane 07's (vector edit,
inspector, path) headless suites when --int has them: fake hosts only, no
window, no native dialog.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
SWARM = LAB.parent.parent
OWN = ["engine/linked.luau", "engine/linked_ops.luau", "engine/ext/p14_libraries.luau", "engine/library_files.luau",
       "tab/libraries.luau", "tab/components_all.luau", "tab/ext/p14_libraries.luau", "tab/library_files.luau",
       "tab/library_nav.luau"]


def run(cmd, cwd=None, env=None):
    p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, timeout=900)
    return p.returncode, (p.stdout + p.stderr)



def write_lanes(root, tests):
    """p14_tests/lanes.luau: which lanes this copy applied (its generated
    extension index), so lane 13 cases run only where lane 13 is applied
    rather than where its files merely exist."""
    idx = (root / "engine/parity_ext_index.luau").read_text()
    applied = sorted(set(re.findall(r'require\("\./ext/(p\d\d)_', idx)))
    (tests / "lanes.luau").write_text("return {" + "".join(f" {p} = true," for p in applied) + " }\n")
    return applied

def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--int", type=Path, default=SWARM / "01/design-lab", help="lane 01's design-lab folder")
    ap.add_argument("--only", default="", help="lane ids for the loader, e.g. 01,02,13,14 (default: all)")
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--overlay-base", type=Path, help="passed to the loader")
    a = ap.parse_args()
    i01 = a.int.resolve()
    work = Path(tempfile.mkdtemp(prefix="p14-combined-", dir=Path.home() / "Documents/dev/tmp"))
    failures = []
    try:
        lanes = work / "lanes"
        (lanes / "parity").mkdir(parents=True)
        shutil.copy(LAB / "parity/p14_libraries.py", lanes / "parity")
        for rel in OWN:
            (lanes / "overlay" / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(LAB / "overlay" / rel, lanes / "overlay" / rel)
        # The lanes folder above is outside git, so the loader needs the
        # overlay as of its baseline commit: taken from this checkout's git
        # (read only) unless given.
        if not a.overlay_base:
            m = re.search(r'^BASE_REV = "([0-9a-f]+)"', (i01 / "parity/loader.py").read_text(), re.M)
            if not m:
                raise SystemExit("no BASE_REV in the loader: pass --overlay-base")
            base = work / "base"
            base.mkdir()
            top = subprocess.run(["git", "-C", str(LAB), "rev-parse", "--show-toplevel"],
                                 capture_output=True, text=True).stdout.strip() or str(LAB.parent)
            arch = subprocess.run(["git", "-C", top, "archive", m.group(1), "design-lab/overlay"],
                                  capture_output=True, timeout=300)
            if arch.returncode:
                raise SystemExit("git archive of the baseline overlay failed: pass --overlay-base\n"
                                 + arch.stderr.decode(errors="replace")[-500:])
            subprocess.run(["tar", "-x", "-C", str(base)], input=arch.stdout, check=True)
            a.overlay_base = base / "design-lab/overlay"
            print(f"overlay base: {m.group(1)} from this checkout")
        code, log = run([sys.executable, "-B", str(i01 / "parity/loader.py"), "--lanes", str(lanes / "parity"),
                         "--out", str(work / "build"), "--analyze"] + (["--only", a.only] if a.only else [])
                        + (["--overlay-base", str(a.overlay_base)] if a.overlay_base else []))
        print("\n".join(l for l in log.splitlines() if l.startswith(("parity", "applied", "all Luau"))))
        if code:
            raise SystemExit("loader failed:\n" + log[-3000:])
        lay = work / "lay"
        (lay / "tests").mkdir(parents=True)
        (lay / "build").mkdir()
        shutil.move(str(work / "build/design-lab"), str(lay / "build/design-lab"))
        root = lay / "build/design-lab"
        code, log = run([sys.executable, "-B", str(i01 / "parity/ui_audit.py"), "--root", str(root)])
        mine = [l for l in log.splitlines() if any(n in l for n in ("libraries", "components_all", "linked", "p14"))]
        print("ui audit:", log.strip().splitlines()[-1], "| lane 14 lines:", len(mine))
        others = [l for l in log.splitlines() if l.startswith("error") and l not in mine]
        for l in others:
            print("  (another lane's) " + l[:300])
        if any(l.startswith("error") for l in mine):
            failures.append("ui audit:\n" + "\n".join(mine))
        t01 = i01 / "tests"
        for f in ("review_support.luau", "p02_service_test.luau", "p02_tab_test.luau", "components_test.luau"):
            if (t01 / f).is_file():
                shutil.copy(t01 / f, lay / "tests" / f)
        if (t01 / "file_format").is_dir():
            shutil.copytree(t01 / "file_format", lay / "tests/file_format")

        def long(text):
            return "[========[" + text + "]========]"
        tabs = [n for n in ("page_source", "page_find", "page_nav") if (i01 / "overlay/tab" / f"{n}.luau").is_file()]
        (lay / "tests/p02_tab_src.luau").write_text(
            "return {\n" + "".join(f"\t{n} = {long((i01 / 'overlay/tab' / (n + '.luau')).read_text())},\n" for n in tabs) + "}\n")
        suites = [(lay, "tests/p02_tab_test.luau"), (lay, "tests/p02_service_test.luau"), (lay, "tests/components_test.luau")]
        (root / "p14_tests").mkdir()
        write_lanes(root, root / "p14_tests")
        for f in ("linked_test.luau", "linked_service_test.luau", "review_support.luau"):
            shutil.copy(HERE / f, root / "p14_tests" / f)
        suites += [(root, "p14_tests/linked_test.luau"), (root, "p14_tests/linked_service_test.luau")]
        args = {}
        # lane 03: beside the copy, as tests/p03_files_test.py places them
        if (root / "tab/file_session.luau").is_file():
            beside = root.parent  # <copy>/tests next to <copy>/design-lab
            (beside / "tests").mkdir(exist_ok=True)
            for f in ("review_support.luau", "file_link_test.luau", "file_session_test.luau"):
                if (t01 / f).is_file():
                    shutil.copy(t01 / f, beside / "tests" / f)
            for f in ("file_link_test.luau", "file_session_test.luau"):
                if (beside / "tests" / f).is_file():
                    suites.append((beside, "tests/" + f))
            args["tests/file_session_test.luau"] = ["-a", (root / "tab/file_session.luau").read_text()]
        # lane 07: as tests/vector_pen_test.py runs them
        if (root / "tab/vector_edit.luau").is_file() and (t01 / "vector_edit_test.luau").is_file():
            shutil.copy(t01 / "vector_edit_test.luau", root / "vector_edit_test.luau")
            suites.append((root, "vector_edit_test.luau"))
        if (root / "tab/ext/p07_vector.luau").is_file() and (t01 / "vector_inspector_test.luau").is_file():
            insp = work / "insp"
            shutil.copytree(root / "tab", insp / "tab")
            shutil.copytree(root / "engine", insp / "engine", ignore=shutil.ignore_patterns("pack"))
            shutil.copy(t01 / "vector_inspector_ui_stub.luau", insp / "tab/pointer.luau")
            shutil.copy(t01 / "vector_inspector_test.luau", insp / "vector_inspector_test.luau")
            suites.append((insp, "vector_inspector_test.luau"))
        if (root / "tab/vector_path.luau").is_file() and (t01 / "vector_path_test.luau").is_file():
            shutil.copy(t01 / "vector_path_test.luau", lay / "tests/vector_path_test.luau")
            suites.append((lay, "tests/vector_path_test.luau"))
            args["tests/vector_path_test.luau"] = ["-a", (root / "tab/vector_path.luau").read_text()]
        for cwd, t in suites:
            if not (cwd / t).is_file():
                print(f"{t}: not in 01 yet, skipped")
                continue
            code, log = run(["luau", t] + args.get(t, []), cwd=cwd)
            tail = [l for l in log.splitlines() if re.search(r"\d+ (passed|ok|checks?)\b.*\d* ?(failed)?|\b0 failed|all .* passed", l, re.I) or l.startswith("FAIL") or "(no lane" in l]
            print(f"{t}: exit {code} | " + " | ".join(tail[-3:]))
            if code or (tail and re.search(r"[1-9]\d* failed", tail[-1])):
                failures.append(f"{t}:\n{log[-2500:]}")
        shutil.rmtree(root / "p14_tests")
        if a.keep:
            print("plugin", root)
        if failures:
            raise SystemExit("FAILED\n" + "\n\n".join(failures))
        print("p14_combined_test: ok")
    finally:
        if not a.keep:
            shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    main()
