#!/usr/bin/env python3
"""Lane 06's suites against any assembled Design Lab (lane 30's combined
output included), mapped to audit IDs 002, 038, 039, 053 and 054.

The root is only read: it is staged by hard links (as lane 30's runner does)
in a scratch dir on disk, and each existing lane 06 suite runs against the
staged copy's own modules, not against this branch's overlay:

  engine    p06_patch_test.ENGINE on the root's engine/edit, engine/ops and
            tab/p06_controls (note insert, eyedropper op, metadata removal)
  controls  tests/p06_controls_test.luau with ../overlay/* = the root's files
            (Hide UI gating, eyedropper apply ops, note tool, metadata rows,
            gallery views, sort and kinds)
  ext       tests/p06_ext_test.luau with the root's extension modules
            (Note and Metadata sections, Draft message, palette and menu rows)
  file       tests/file_format/test_p06_notes + test_p06_metadata on the staged copy
            (the file format notes and metadata import, duplicate, export, round trip)
  dispatch  tests/p06_dispatch_test.py --root (the real shell: Ctrl+\\, the
            palette's Hide UI, Esc, N, context menu rows, host key order)
  probe     tests/p06_accept30_probe.luau: lane 30's 053/054 probe shapes
            beside the file format and Lab shapes, through the same insert path

No engine, window, network or user data is touched.

  python3 design-lab/tests/p06_accept30.py --root PATH/TO/design-lab [--keep] [--json OUT]
"""
import sys as _sys, pathlib as _pl
_sys.path.insert(0, str(_pl.Path(__file__).resolve().parent / '..'))
import saved_names
import argparse
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))

# suite -> the IDs its checks speak for
IDS = {
    "engine": ["039", "053", "054"],
    "controls": ["002", "038", "039", "053", "054"],
    "ext": ["038", "039", "053", "054"],
    saved_names.KEY: ["053", "054"],
    "dispatch": ["038", "053"],
    "probe": ["053", "054"],
}


def run(cmd, cwd=None, env=None, timeout=600):
    r = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)
    return r.returncode, r.stdout + r.stderr


def stage(root, dest):
    """A hard-linked copy (no disk cost, the originals never written: only
    new files are added); a symlinked engine/pack becomes a hard-linked copy
    of its target, since Luau's require can't walk through the link."""
    dest.parent.mkdir(parents=True, exist_ok=True)
    code, log = run(["cp", "-al", str(root), str(dest)])
    if code != 0:
        shutil.copytree(root, dest, ignore=shutil.ignore_patterns("fonts", "gpu_src"))
    pack = dest / "engine" / "pack"
    if pack.is_symlink():
        target = pack.resolve()
        pack.unlink()
        run(["cp", "-al", str(target), str(pack)])


def summary(log):
    lines = [l for l in log.strip().splitlines() if re.search(r"checks|passed|failed|FAIL|error", l)]
    return lines[-3:] if lines else log.strip().splitlines()[-2:]


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--root", type=Path, required=True, help="an assembled design-lab folder (read only)")
    p.add_argument("--keep", action="store_true")
    p.add_argument("--json", type=Path)
    a = p.parse_args()
    root = a.root.resolve()
    if not (root / "tab/shell.luau").is_file():
        print(f"not an assembled design-lab: {root}")
        return 2
    has06 = (root / "tab/ext/p06_editor_controls.luau").is_file()
    SCRATCH.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="p06-accept30-", dir=SCRATCH))
    results = {}
    try:
        staged = tmp / "file_format/build/design-lab"
        stage(root, staged)

        # engine
        sys.path.insert(0, str(HERE))
        import p06_patch_test  # noqa: E402  (ENGINE only)
        eng = staged / "p06_accept30_engine.luau"
        eng.write_text(p06_patch_test.ENGINE)
        code, log = run(["luau", str(eng)], cwd=staged)
        results["engine"] = (code == 0 and "p06 engine checks passed" in log, summary(log))

        # probe: lane 30's 053/054 probe shapes beside the format's and the Lab's
        probe = staged / "p06_accept30_probe.luau"
        shutil.copy2(HERE / "p06_accept30_probe.luau", probe)
        code, log = run(["luau", str(probe)], cwd=staged)
        results["probe"] = (code == 0, [l for l in log.strip().splitlines() if l.strip()][-3:])

        # controls: the unit test's ../overlay/* are the root's files
        t = tmp / "controls"
        for rel, src in (("overlay/tab/p06_controls.luau", "tab/p06_controls.luau"),
                         ("overlay/p06_gallery.luau", "p06_gallery.luau"),
                         ("overlay/engine/p06_designs.luau", "engine/p06_designs.luau"),
                         ("overlay/tab/p06_calc.luau", "tab/p06_calc.luau")):
            if (root / src).is_file():
                (t / rel).parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(root / src, t / rel)
        (t / "tests").mkdir(parents=True, exist_ok=True)
        shutil.copy2(HERE / "p06_controls_test.luau", t / "tests/p06_controls_test.luau")
        code, log = run(["luau", str(t / "tests/p06_controls_test.luau")], cwd=t)
        results["controls"] = (code == 0, summary(log))

        # ext: the root's extension modules
        srcs = []
        for f in (root / "tab/ext/p06_editor_controls.luau", root / "tab/p06_controls.luau", root / "tab/p06_calc.luau",
                  HERE / "fixtures/p06_metadata.luau", HERE / "file_format/json.luau"):
            srcs.append(f.read_text() if f.is_file() else "")
        if (root / "tab/p06_learn.luau").is_file():  # (audit 017; older roots have none)
            srcs.append((root / "tab/p06_learn.luau").read_text())
        code, log = run(["luau", str(HERE / "p06_ext_test.luau"), "-a", *srcs])
        results["ext"] = (code == 0, summary(log))

        # file: lane 06's two the file format tests on the staged copy
        tests = tmp / "file_format/tests"
        shutil.copytree(HERE / "file_format", tests / "file_format")
        for f in (tests / "file_format").glob("test_*.luau"):
            if f.name not in ("test_p06_notes.luau", "test_p06_metadata.luau"):
                f.unlink()
        shutil.copytree(HERE / "fixtures", tests / "fixtures")
        env = dict(os.environ, FORMAT_TEST_TMP=str(tmp / "format-fixtures"))
        code, log = run(["bash", str(tests / "file_format/run.sh")], env=env)
        results[saved_names.KEY] = (code == 0 and "test_p06_notes:" in log and "test_p06_metadata:" in log, summary(log))

        # dispatch: the real shell, the host's key order
        code, log = run([sys.executable, "-B", str(HERE / "p06_dispatch_test.py"), "--root", str(staged)])
        results["dispatch"] = (code == 0, summary(log))
    finally:
        if a.keep:
            print("kept", tmp)
        else:
            shutil.rmtree(tmp, ignore_errors=True)

    print(f"root: {root}" + ("" if has06 else "  (no lane 06 extension in it)"))
    for name, (ok, lines) in results.items():
        print(f"{'ok  ' if ok else 'FAIL'} {name:9} IDs {','.join(IDS[name])}")
        for l in lines:
            print("       " + l.strip()[:200])
    by_id = {}
    for name, (ok, _) in results.items():
        for i in IDS[name]:
            by_id.setdefault(i, []).append((name, ok))
    print("by ID:")
    for i in sorted(by_id):
        print(f"  {i}: " + ", ".join(f"{n} {'pass' if ok else 'fail'}" for n, ok in by_id[i]))
    if a.json:
        a.json.write_text(json.dumps({"root": str(root), "suites": {k: {"ok": v[0], "log": v[1]} for k, v in results.items()},
                                      "ids": {i: {n: ok for n, ok in v} for i, v in by_id.items()}}, indent=2))
    return 0 if all(ok for ok, _ in results.values()) else 1


if __name__ == "__main__":
    sys.exit(main())
