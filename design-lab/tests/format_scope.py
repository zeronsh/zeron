"""Which the file format converter tests (tests/file_format/test_*.luau) a composed plugin can run,
read from the lanes the loader applied and their hooks in the copy, never
from which files sit in it (the overlay brings every lane's files).

A lane runner checks its sparse copy (its own lanes) with the files whose
lanes are applied there, then runs the whole suite on a pinned composition
that applies every lane the suite needs. Every file must run and pass in at
least one of the two, and the pinned one must run them all.
"""
import json
from pathlib import Path
import shutil
import subprocess

# The lanes each the file format test file's cases need, besides 01.
NEEDS = {
    "test_corpus.luau": (),
    "test_edits.luau": (),
    "test_size.luau": (),
    "test_features.luau": ("11", "13"),  # mesh gradients (11); Components and variant sets (13)
    "test_fidelity.luau": ("13",),  # path and text Components
    "test_p06_metadata.luau": ("06",),  # layer metadata
    "test_p06_notes.luau": ("06",),  # the file format notes
}

# A lane counts as applied when the loader lists it and its hooks are in the copy.
HOOKS = {
    "06": [("engine/design_file.luau", "-- (lane 06)")],
    "11": [("engine/design_file.luau", "-- (lane 11)")],
    "13": [("engine/design_file.luau", "-- (lane 13)"),
           ("engine/parity_ext_index.luau", 'require("./ext/p13_components")')],
}

# Lanes for the pinned composition: 01 and every lane the suite needs.
SUITE_LANES = sorted({"01", *(lane for need in NEEDS.values() for lane in need)})


def applied(out):
    """Lane ids from the loader's parity-applied.json in ``out``."""
    recs = json.loads((Path(out) / "parity-applied.json").read_text())
    return {r["lane"][1:3] for r in recs}, recs


def lanes_in(root, out):
    """(lanes applied with their hooks, problems). A lane the loader applied
    without its hooks, or hooks with no applied lane, is a problem."""
    root = Path(root)
    lanes, _ = applied(out)
    ok, problems = set(), []
    for lane, hooks in HOOKS.items():
        present = [(rel, n) for rel, n in hooks if (root / rel).is_file() and n in (root / rel).read_text()]
        if lane in lanes and len(present) == len(hooks):
            ok.add(lane)
        elif lane in lanes:
            problems.append(f"lane {lane} applied but hooks missing: {sorted(set(hooks) - set(present))}")
        elif present:
            problems.append(f"lane {lane} not applied but its hooks are in the copy: {present}")
    return ok, problems


def plan(doc_file, root, out):
    """(files this copy can run, {file: lanes it lacks}, problems)."""
    names = sorted(p.name for p in Path(doc_file).glob("test_*.luau"))
    problems = [f"{n}: not in format_scope.NEEDS" for n in names if n not in NEEDS]
    problems += [f"{n}: in format_scope.NEEDS but missing from tests/file_format" for n in NEEDS if n not in names]
    have, why = lanes_in(root, out)
    problems += why
    run, lacking = [], {}
    for n in names:
        miss = [lane for lane in NEEDS.get(n, ()) if lane not in have]
        if miss:
            lacking[n] = miss
        else:
            run.append(n)
    return run, lacking, problems


def run_design_file(doc_file, tests, files, tmp):
    """Copy tests/file_format with only ``files`` (and tests/fixtures) into ``tests``,
    run run.sh there. Returns (exit code, output)."""
    doc_file, tests = Path(doc_file), Path(tests)
    dest = tests / "file_format"
    shutil.copytree(doc_file, dest, ignore=lambda d, names: [n for n in names
                                                         if n.startswith("test_") and n.endswith(".luau")
                                                         and n not in files and Path(d) == doc_file],
                    dirs_exist_ok=True)
    fixtures = doc_file.parent / "fixtures"
    if fixtures.is_dir() and not (tests / "fixtures").exists():
        shutil.copytree(fixtures, tests / "fixtures")
    env = dict(__import__("os").environ, FORMAT_TEST_TMP=str(tmp))
    r = subprocess.run(["bash", "run.sh"], cwd=dest, capture_output=True, text=True, env=env)
    return r.returncode, r.stdout + r.stderr


def summary(out):
    return [line for line in out.splitlines()
            if line.startswith("== ") or " passed, " in line or line.startswith("FAIL")]


def passed_files(out, files):
    """Files whose own summary line says 0 failed (run.sh stops at the first failure)."""
    done, cur = set(), None
    for line in out.splitlines():
        if line.startswith("== "):
            cur = line[3:].strip()
        elif cur and " passed, 0 failed" in line:
            done.add(cur)
    return [f for f in files if f in done]
