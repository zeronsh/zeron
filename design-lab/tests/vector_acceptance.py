"""Lane 07 acceptance for audit 045-051 against any assembled Design Lab
output (a lane's own build or a combined one), offline: no engine, GUI,
user data or network.

It copies the output's tab/ and engine/ into a fresh folder under $DEVTMP
(the output itself is only read), runs lane 07's existing suites there with
a PASS line per check, and maps their named checks to each audit clause:

    python3 -B design-lab/tests/vector_acceptance.py --root <output>/design-lab [--json FILE] [--keep]

Suites: tests/vector_edit_test.luau (pen, point editing and edits driven by
pointer and key events through the real engine/edit, engine/ops,
engine/vector_op and the file format exporter), tests/vector_inspector_test.luau
(Vector section and palette rows against a ui stub that refuses userdata)
and tests/vector_path_test.luau (the path model). A clause passes when
every check mapped to it passed; "not run" means the output predates that
check (a SKIP or an earlier stop), not a failure of the flow.
Exit status: 0 when no mapped check failed.
"""
import argparse
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))

# Audit clause -> (suite, check names). Names are the suites' own check()
# labels, so a renamed check shows up as "not run" here rather than passing.
E, I, P = "vector_edit", "vector_inspector", "vector_path"
CLAUSES = {
    "045": [
        ("the file format clicks add corner points; clicking the first point closes", E,
         ["pen takes the press", "drafting", "closed and finished", "a path", "closed geometry"]),
        ("Enter or Esc finish an open path; a lone point is dropped", E,
         ["open path", "open path stroked, no fill", "single point dropped"]),
        ("Backspace removes the last point while drawing", E, ["backspace removes last"]),
        ("Subpixel: clicked coordinates keep their fractions", E,
         ["subpixel position", "first anchor where clicked", "pixel snap off: hundredths kept"]),
        ("Defaults: closed paths filled, open ones stroked; one undo step", E,
         ["closed gets a fill", "one undo step for the drawing", "tool back to move", "drawn path selected"]),
    ],
    "046": [
        ("Drag while placing a point draws a cubic segment", E, ["cubic segment"]),
        ("The drag pulls symmetric (mirrored) handles", E, ["mirrored handles from the drag"]),
        ("Dragging on the first point shapes the closing curve", E,
         ["closing drag closes", "closing drag shapes the closing curve", "closing handle follows the drag"]),
        ("Shift keeps a handle on 45 degrees", E, ["shift keeps a handle on 45°"]),
        ("The drawing is one undo step", E, ["one undo step for the drawing"]),
    ],
    "047": [
        ("Enter on a path enters point editing", E, ["Enter edits points", "loaded", "Enter edits the new path"]),
        ("Double-click enters a shape's points (edited in place as a path)", E,
         ["double-click enters a shape", "shape points", "dragged corner point", "converted in place",
          "shape keys gone", "converted corners stay on the board"]),
        ("Point selection: marquee, Shift to add, Ctrl+A", E, ["marquee", "shift adds", "select all"]),
        ("The mode stays through edits; Esc or a selection elsewhere exits; outside changes reload", E,
         ["esc exits", "selection elsewhere exits", "reloaded after an outside change"]),
        ("The overlay draws points, handles and the outline", E, ["overlay draws every point"]),
        ("Vector section: Edit points and the point controls", I,
         ["path with null fields renders", "edit points button", "live session shows its layer"]),
        ("Instances and missing Instances are not edited through the instance", E,
         ["inside an instance refused", "instance not editable", "missing instance not editable",
          "Enter on an instance does nothing", "a Component's own layer is editable"]),
        ("No Vector section or palette edit for Instances; a stale session is ignored", I,
         ["no section for i1", "no section for i2", "Edit points turned down on i1",
          "moved selection shows its layer", "edited layer gone: no section"]),
    ],
    "048": [
        ("Alt+click on a segment inserts a point, the curve unchanged", E,
         ["alt+click inserts", "insert keeps the curve"]),
        ("Delete points (a closed contour stays closed), a segment (opens it)", E,
         ["delete point keeps closed", "delete segment opens"]),
        ("Delete a handle alone", E, ["delete a handle keeps the point", "delete a handle removes only it"]),
        ("Move points by drag and arrows (Shift x10), one edit per gesture", E,
         ["moved point", "others stay (auto refit)", "one vector edit", "nudge", "nudge label"]),
        ("Ctrl+J joins ends or closes a contour", E, ["join closes"]),
        ("X or the scissors cut; Esc leaves cut mode", E, ["cut mode", "cut opens", "esc leaves cut"]),
        ("Reconnect: the pen resumes from an open end", E, ["pen resumes from an end", "pen added a point to the path"]),
        ("Ctrl+D duplicates points", E, ["duplicate points"]),
        ("Reverse path direction (selection follows, one step)", E,
         ["reverse is one vector edit", "reverse keeps every anchor on the board", "selection follows the point"]),
    ],
    "049": [
        ("Double-click a point toggles smooth and corner", E, ["double-click smooths", "smooth label"]),
        ("Selected points show their handles", E, ["handles shown for the selected point"]),
        ("Alt+drag a handle splits tangent symmetry (independent handles)", E, ["alt breaks symmetry", "handle label"]),
        ("Ctrl+drag a point pulls symmetric handles", E, ["ctrl pulls symmetric"]),
        ("Point type: Corner, Mirror (and Angle, Free) from the inspector", E, ["set mirror", "set corner"]),
        ("Handles keep their fractions (never pixel-rounded)", E, ["pixel snap: handles keep fractions"]),
        ("Mirror, angle and free handle maths", P, []),
    ],
    "050": [
        ("Ctrl+drag a segment bends it through the pointer, anchors kept", E,
         ["bend through the pointer", "bend keeps anchors", "bend label"]),
        ("Ctrl+Alt bends without moving the neighbours' handles (isolate)", E,
         ["isolated bend keeps the neighbour handle"]),
        ("Straighten a segment", E, ["straighten"]),
        ("Every drag previews live, then commits one undo step", E,
         ["live preview until the scene", "one vector edit"]),
    ],
    "051": [
        ("Nonzero and even-odd winding", E, ["even-odd", "nonzero clears"]),
        ("Auto viewBox refits; fixed keeps it; the file format export keeps the choice", E,
         ["auto refits", "fixed marked", "fixed keeps viewBox and box", "the file format export: auto viewBox",
          "the file format export keeps a fixed viewBox"]),
        ("Rotated layers: other points stay on the board", E, ["rotated: moved point", "rotated: others stay"]),
        ("Rectangle, ellipse, polygon to path in place", E, ["converted in place", "shape keys gone"]),
        ("the file format lines stay paths once their points change", E, ["edited line exports as a path", "untouched line exports as a line"]),
        ("Icons to paths with their paint", E,
         ["icon converted", "icon colour strokes the path", "icon points stay on the board (rotated)",
          "converted icon exports as a path", "filled icon keeps its fill"]),
    ],
}
# (049's path-model clause: every PASS of the path suite whose name says so)
MODEL_049 = ("mirror", "angle", "free", "set_mode", "handle")


def run(cmd, cwd):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=600)
    return r.returncode, r.stdout + r.stderr


def parse(out):
    res, skips, stop = {}, [], None
    for line in out.splitlines():
        if line.startswith("PASS "):
            res.setdefault(line[5:], "pass")
        elif line.startswith("FAIL "):
            name = line[5:].split(":", 1)[0]
            res[name] = "fail"
        elif line.startswith("SKIP "):
            skips.append(line[5:])
        elif "attempt to" in line or line.startswith("error"):
            stop = stop or line.strip()
    return res, skips, stop


def main():
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--root", type=Path, required=True, help="an assembled output's design-lab folder")
    ap.add_argument("--json", type=Path)
    ap.add_argument("--keep", action="store_true", help="keep the scratch copy")
    a = ap.parse_args()
    root = a.root.resolve()
    for need in ("tab/vector_edit.luau", "tab/vector_path.luau", "tab/ext/p07_vector.luau", "engine/vector_op.luau"):
        if not (root / need).is_file():
            sys.exit(f"{root} has no {need}: lane 07 isn't in this output")
    if 'RUN.vector = require("./vector_op")' not in (root / "engine/ops.luau").read_text():
        sys.exit(f"{root}/engine/ops.luau doesn't register the vector op: lane 07's patch isn't applied")
    if not shutil.which("luau"):
        sys.exit("needs luau on PATH")
    SCRATCH.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="vector-accept-", dir=SCRATCH))
    suites = {}
    try:
        plug = tmp / "plugin"
        for d in ("tab", "engine"):
            shutil.copytree(root / d, plug / d, symlinks=False)
        shutil.copy2(HERE / "vector_edit_test.luau", plug)
        suites[E] = run(["luau", "vector_edit_test.luau", "-a", "--verbose"], plug)
        insp = tmp / "inspector"
        shutil.copytree(plug, insp, symlinks=False)
        shutil.copy2(HERE / "vector_inspector_ui_stub.luau", insp / "tab/pointer.luau")
        shutil.copy2(HERE / "vector_inspector_test.luau", insp)
        suites[I] = run(["luau", "vector_inspector_test.luau", "-a", "--verbose"], insp)
        src = (root / "tab/vector_path.luau").read_text()
        suites[P] = run(["luau", str(HERE / "vector_path_test.luau"), "-a", src, "--verbose"], tmp)
    finally:
        if not a.keep:
            shutil.rmtree(tmp, ignore_errors=True)
    parsed = {k: parse(v[1]) for k, v in suites.items()}
    rows, failed = [], False
    for aid, clauses in CLAUSES.items():
        for text, suite, names in clauses:
            res = parsed[suite][0]
            if suite == P and not names:
                names = [n for n in res if any(w in n.lower() for w in MODEL_049)]
            states = [res.get(n, "not run") for n in names]
            if not names:
                verdict = "not run"
            elif "fail" in states:
                verdict, failed = "fail", True
            elif "not run" in states:
                verdict = "not run"
            else:
                verdict = "pass"
            rows.append({"id": aid, "clause": text, "suite": suite, "verdict": verdict,
                         "checks": dict(zip(names, states))})
    print(f"# Lane 07 acceptance: {root}\n")
    for k, (code, _) in suites.items():
        res, skips, stop = parsed[k]
        np_ = sum(1 for v in res.values() if v == "pass")
        nf = sum(1 for v in res.values() if v == "fail")
        extra = (f"; skipped: {', '.join(skips)}" if skips else "") + (f"; stopped: {stop}" if stop else "")
        print(f"- {k}: {np_} passed, {nf} failed (exit {code}){extra}")
    print("\n| ID | Clause | Suite | Result | Checks |\n|---|---|---|---|---|")
    for r in rows:
        bad = [f"{n}: {s}" for n, s in r["checks"].items() if s != "pass"]
        detail = "; ".join(bad) if bad else f"{len(r['checks'])} pass"
        print(f"| {r['id']} | {r['clause']} | {r['suite']} | {r['verdict']} | {detail} |")
    if a.json:
        a.json.write_text(json.dumps({"root": str(root), "rows": rows,
                                      "suites": {k: {"exit": v[0], "skips": parsed[k][1], "stop": parsed[k][2]}
                                                 for k, v in suites.items()}}, indent=1))
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
