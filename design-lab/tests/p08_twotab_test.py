"""One Design open in two tabs: focused Canvas Ctrl+V reaches its own tab's
editor (p08_twotab_harness.luau), on assemblies of lane 01's integration with
lanes 13 and 14 at given commits, taken by `git archive` into a private
scratch folder (their checkouts are only read).

  python3 -B design-lab/tests/p08_twotab_test.py [--i01 SHA] [--i13 SHA] [--i14 SHA] [--base08 SHA] [--keep]

Three assemblies:
  control   lane 08 at --base08 (before the fix), lane 14 as committed: the
            harness must fail its p08 and p14 checks (it sees the bug)
  nodelta   this checkout's lane 08, lane 14 as committed: every p08 check
            passes; p14's Canvas paste still asks in the wrong tab
  final     this checkout's lane 08, lane 14 with
            parity/deltas/p14_canvas_editor.patch: every check passes
On final also: the loader's --analyze, the UI audit, lane 14's linked suites,
lane 13's components suite and its lane 30 case (lane 30's runner from a
private copy of acceptance30), and lane 08's clip suite, canvas harness and
export test. No engine, window, dialog or network.
"""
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
sys.path.insert(0, str(HERE))
import p08_combo_test as combo  # noqa: E402

SWARM = combo.SWARM
OWN13 = ["tab/comp_nav.luau", "tab/ext/p13_components.luau", "engine/ext/p13_components.luau"]
OWN14 = ["engine/linked.luau", "engine/linked_ops.luau", "engine/ext/p14_libraries.luau", "engine/library_files.luau",
         "tab/libraries.luau", "tab/components_all.luau", "tab/ext/p14_libraries.luau", "tab/library_files.luau",
         "tab/library_nav.luau"]
DELTA14 = combo.LAB / "parity/deltas/p14_canvas_editor.patch"
combo.OWN["13"] = OWN13
combo.OWN["14"] = OWN14
failures = []


def run(cmd, cwd=None, timeout=900, env=None):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout, env=env)
    return r.returncode, r.stdout + r.stderr


def archive(repo: Path, sha: str, dest: Path, paths):
    dest.mkdir(parents=True)
    a = subprocess.run(["git", "-C", str(repo), "archive", sha] + paths, capture_output=True, check=True)
    subprocess.run(["tar", "-x", "-C", str(dest)], input=a.stdout, check=True)
    return dest / "design-lab"


def assemble(w: Path, name: str, i01: Path, base: Path, lanes, analyze=False):
    combo.PEER01 = i01
    home = w / f"home-{name}"
    combo.mirror(home, ("08", "13", "14"))
    out = w / f"out-{name}"
    cmd = [sys.executable, "-B", str(home / "parity/loader.py"), "--src", str(combo.SRC), "--out", str(out),
           "--overlay-base", str(base)]
    for f in lanes:
        cmd += ["--lanes", str(f)]
    if analyze:
        cmd.append("--analyze")
    code, log = run(cmd)
    shutil.rmtree(home)
    if code:
        raise SystemExit(f"{name}: loader failed\n{log[-3000:]}")
    return out / "design-lab", log


def twotab(root: Path, name: str):
    combo.fake_copy(root)
    shutil.copy2(HERE / "p08_twotab_harness.luau", root / "tab/p08_twotab_harness.luau")
    code, out = run(["luau", "tab/p08_twotab_harness.luau"], cwd=root, timeout=300)
    lines = [l for l in out.splitlines() if l.startswith(("FAIL", "twotab"))]
    print(f"{name}: " + (lines[-1] if lines else out[-500:]))
    p08 = sum(1 for l in lines if l.startswith("FAIL p08"))
    p14 = sum(1 for l in lines if l.startswith("FAIL p14"))
    return code, p08, p14, out


def suite(name, cmd, cwd, ok=lambda code, out: code == 0):
    code, out = run(cmd, cwd=cwd, timeout=600)
    tail = [l for l in out.splitlines() if re.search(r"\d+ (passed|ok|checks?|failed)|FAIL|pass\b|absent|fail\b", l)]
    print(f"  {name}: exit {code} | " + " | ".join(tail[-3:])[:400])
    if not ok(code, out):
        failures.append(f"{name}:\n{out[-2500:]}")


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--i01", default="1f89bb7b0")
    ap.add_argument("--i13", default="889cc971a")
    ap.add_argument("--i14", default="ea8bb34db")
    ap.add_argument("--base08", default="229b26fdf", help="lane 08 before the fix (the red control)")
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    combo.SCRATCH.mkdir(parents=True, exist_ok=True)
    w = Path(tempfile.mkdtemp(prefix="p08-twotab-", dir=combo.SCRATCH))
    try:
        i01 = archive(SWARM / "01", a.i01, w / "a01", ["design-lab"])
        i13 = archive(SWARM / "13", a.i13, w / "a13", ["design-lab/parity", "design-lab/overlay", "design-lab/tests"])
        i14 = archive(SWARM / "14", a.i14, w / "a14", ["design-lab/parity", "design-lab/overlay", "design-lab/tests"])
        old08 = archive(combo.LAB.parent, a.base08, w / "a08", ["design-lab/parity", "design-lab/overlay"])
        i14d = w / "a14d/design-lab"
        shutil.copytree(i14, i14d)
        code, log = run(["patch", "-p2", "-d", str(i14d), "-i", str(DELTA14)])
        if code:
            raise SystemExit("lane 14 delta doesn't apply:\n" + log)
        base = w / "base"
        base.mkdir()
        arc = subprocess.run(["git", "-C", str(combo.LAB.parent), "archive", "734059718", "design-lab/overlay"], capture_output=True, check=True)
        subprocess.run(["tar", "-x", "-C", str(base), "--strip-components=2"], input=arc.stdout, check=True)
        lf = combo.lane_folder
        f13 = lf(w / "l13", i13, "13", OWN13)
        f14 = lf(w / "l14", i14, "14", OWN14)
        f14d = lf(w / "l14d", i14d, "14", OWN14)
        f08old = lf(w / "l08old", old08, "08", combo.OWN08)
        f08 = lf(w / "l08", combo.LAB, "08", combo.OWN08)
        heads = {n: subprocess.run(["git", "-C", str(SWARM / n), "rev-parse", "--short", s], capture_output=True, text=True).stdout.strip()
                 for n, s in (("01", a.i01), ("13", a.i13), ("14", a.i14))}
        head08 = subprocess.run(["git", "-C", str(combo.LAB), "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()
        dirty = subprocess.run(["git", "-C", str(combo.LAB), "status", "--porcelain", "--", "."], capture_output=True, text=True).stdout.strip()
        print(f"01 {heads['01']}, 13 {heads['13']}, 14 {heads['14']} (+ delta for nodelta/final: no/yes); "
              f"08 control {a.base08}, 08 fix {head08}{' + uncommitted changes' if dirty else ''}")

        root, _ = assemble(w, "control", i01, base, [f08old, f13, f14])
        code, p08, p14, out = twotab(root, "control")
        if not (code != 0 and p08 > 0 and p14 > 0):
            failures.append("control: the harness didn't see the bug\n" + out[-2000:])
        else:
            print(f"  RED CONTROL: {p08} p08 and {p14} p14 checks fail before the fix")
        shutil.rmtree(root.parent)

        root, _ = assemble(w, "nodelta", i01, base, [f08, f13, f14])
        code, p08, p14, out = twotab(root, "nodelta")
        if not (p08 == 0 and p14 > 0):
            failures.append("nodelta: expected every p08 check to pass and lane 14's Canvas paste to still fail\n" + out[-2000:])
        shutil.rmtree(root.parent)

        root, log = assemble(w, "final", i01, base, [f08, f13, f14d], analyze=True)
        print("final: " + " | ".join(l for l in log.splitlines() if l.startswith(("all Luau", "applied")))[:300])
        applied = (root.parent / "parity-applied.json").read_text()
        for lane in ("p08_", "p12_", "p13_", "p14_"):
            if lane not in applied:
                failures.append(f"final: {lane} not applied")
        shell = (root / "tab/shell.luau").read_text()
        canvas = (root / "tab/canvas.luau").read_text()
        for what, ok in (("shell registers and releases its editor", "local p08_release = require(\"./canvas_p08\").set_ext_ctx(source, ext_ctx)" in shell and "\t\tp08_release()\n" in shell),
                         ("shell gives its Canvas the editor", "\t\tCanvas {\n\t\t\tsource = source,\n\t\t\teditor = ext_ctx," in shell),
                         ("canvas routes Ctrl+V by its editor", "CanvasP08.ext_paste(source, k, nil, props.editor)" in canvas),
                         ("lane 14's Canvas paste asks in its editor", 'require("./libraries").paste(require("./libraries").for_ctx(props.editor, source),' in canvas)):
            print(f"  {what}: {'yes' if ok else 'NO'}")
            if not ok:
                failures.append("final: " + what)
        code, audit = run([sys.executable, "-B", str(i01 / "parity/ui_audit.py"), "--root", str(root)])
        mine = [l for l in audit.splitlines() if l.startswith("error") and ("p08" in l or "canvas_p08" in l)]
        print("  ui audit: " + (audit.strip().splitlines() or ["?"])[-1] + f" | lane 08 errors: {len(mine)}")
        for l in audit.splitlines():
            if l.startswith("error") and l not in mine:
                print("    (another lane's) " + l[:240])
        if mine:
            failures.append("ui audit:\n" + "\n".join(mine))

        # lane 14's linked suites, as its p14_combined_test.py runs them
        t14 = root / "p14_tests"
        t14.mkdir()
        idx = (root / "engine/parity_ext_index.luau").read_text()
        got = sorted(set(re.findall(r'require\("\./ext/(p\d\d)_', idx)))
        (t14 / "lanes.luau").write_text("return {" + "".join(f" {p} = true," for p in got) + " }\n")
        for f in ("linked_test.luau", "linked_service_test.luau"):
            shutil.copy2(i14 / "tests" / f, t14 / f)
        shutil.copy2(i01 / "tests/review_support.luau", t14 / "review_support.luau")
        for f in ("linked_test.luau", "linked_service_test.luau"):
            suite(f"lane 14 {f}", ["luau", f"p14_tests/{f}"], root)
        shutil.rmtree(t14)
        # lane 13's components suite (tests/ beside build/design-lab) and its lane 30 case
        lay = w / "lay13"
        (lay / "build").mkdir(parents=True)
        shutil.move(str(root), str(lay / "build/design-lab"))  # (require doesn't follow a linked folder)
        (lay / "tests").mkdir()
        shutil.copy2(i13 / "tests/components_test.luau", lay / "tests")
        if (i13 / "tests/file_format").is_dir():
            shutil.copytree(i13 / "tests/file_format", lay / "tests/file_format")
        elif (i01 / "tests/file_format").is_dir():
            shutil.copytree(i01 / "tests/file_format", lay / "tests/file_format")
        suite("lane 13 components_test", ["luau", "tests/components_test.luau"], lay)
        shutil.move(str(lay / "build/design-lab"), str(root))
        acc = w / "acceptance30"
        shutil.copytree(SWARM / "30/design-lab/acceptance30", acc, ignore=shutil.ignore_patterns("out", "__pycache__"))
        shutil.copy2(i13 / "tests/acc30_lane13.luau", acc / "cases/lane13.luau")
        res = w / "res13.json"
        code, out = run([sys.executable, "-B", str(acc / "run.py"), "--root", str(root), "--label", "p08-twotab",
                         "--out", str(res), "--only", "lane13"], timeout=900)
        rows = []

        def walk(v):
            if isinstance(v, dict):
                if "ids" in v and ("status" in v or "ok" in v):
                    rows.append(v)
                for x in v.values():
                    walk(x)
            elif isinstance(v, list):
                for x in v:
                    walk(x)
        if res.is_file():
            walk(json.loads(res.read_text()))
        st = {}
        for r in rows:
            s = r.get("status", "ok" if r.get("ok") else "fail")
            st[s] = st.get(s, 0) + 1
        print(f"  lane 13 acc30 case (lane 30's runner): {st or out[-300:]}")
        if not rows or any(s not in ("pass", "ok") for s in st):
            failures.append(f"lane 13 acc30 case: {st}\n{out[-2000:]}")
        shutil.rmtree(lay)

        # lane 08's export test, then its harnesses under the fake host
        shutil.copy2(HERE / "p08_export_test.luau", root / "p08_export_test.luau")
        suite("lane 08 export", ["luau", "p08_export_test.luau"], root)
        code, p08, p14, out = twotab(root, "final")
        if code or p08 or p14:
            failures.append("final twotab:\n" + out[-2500:])
        media = (root / "tab/media_clipboard.luau").read_text()
        mode = "control" if "zeron.json.decode" in media else "final"
        shutil.copy2(HERE / "p08_clip_harness.luau", root / "tab/p08_clip_harness.luau")
        suite(f"lane 08 clip suite ({mode})", ["luau", "tab/p08_clip_harness.luau", "-a", "combo", mode], root,
              ok=lambda c, o: c == 0 and ("FINAL RETEST" in o if mode == "final" else "RED CONTROL" in o))
        shutil.copy2(HERE / "p08_canvas_harness.luau", root / "tab/p08_canvas_harness.luau")
        suite("lane 08 canvas harness", ["luau", "tab/p08_canvas_harness.luau", "-a", "combo"], root,
              ok=lambda c, o: c == 0 and "FAIL" not in o)
    finally:
        if a.keep:
            print("kept", w)
        else:
            shutil.rmtree(w, ignore_errors=True)
    if failures:
        raise SystemExit("FAILED\n" + "\n\n".join(failures))
    print("p08_twotab_test: ok")


if __name__ == "__main__":
    main()
