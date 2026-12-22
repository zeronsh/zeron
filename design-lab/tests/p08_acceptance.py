"""Lane 30's acceptance cases 043 and 059 against a combined build with this
checkout's lane 08, plus lane 08's own fixture for what lane 30's 059 probe
gets wrong (reports/08-acceptance.md).

  python3 -B design-lab/tests/p08_acceptance.py [--keep]

1. Assembles lane 01's current integration (../01) with this checkout's
   lane 08 in place of 01's merged copy (as p08_combo_test.py does), into a
   private scratch folder. Nothing is injected: the plain assembled plugin.
2. Runs lane 30's runner unchanged on it, `--only shapes_layout`, writing
   its JSON here in the scratch folder (lane 30's checkout is only read).
3. Runs tests/p08_acceptance_fixture.luau at the plugin root: 043 through
   the agent's `code` HTML and lane 22's SVG/PDF writer, 059 with the format's
   property `layoutIncludeStroke` (lane 08's stroke arithmetic).
4. Runs tests/p08_stroke059_test.luau there too, with lane 01's
   tests/review_support.luau beside it (a fake database for Designs): the
   Properties control, one undo step, undo/redo, unrelated edits, Remove
   flex layout and the file format write/reopen.
Prints one line per ID. No engine, window or network.
"""
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE))
import p08_combo_test as combo  # noqa: E402

RUNNER = combo.SWARM / "30/design-lab/acceptance30/run.py"


def main():
    keep = "--keep" in sys.argv
    combo.SCRATCH.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="p08-accept-", dir=combo.SCRATCH))
    try:
        # (the combo test's assembly, without its unittest wrapper)
        t = combo.Combo08("test_combo")
        t.tmp = tmp
        base = tmp / "base"
        base.mkdir()
        arc = subprocess.run(["git", "-C", str(combo.LAB.parent), "archive", "734059718", "design-lab/overlay"],
                             capture_output=True, check=True)
        subprocess.run(["tar", "-x", "-C", str(base), "--strip-components=2"], input=arc.stdout, check=True)
        t.base = base
        t.mine = combo.lane_folder(tmp / "lanes08", combo.LAB, "08", combo.OWN08)
        root, _ = t.assemble("accept")
        head01 = subprocess.run(["git", "-C", str(combo.PEER01), "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()
        head08 = subprocess.run(["git", "-C", str(combo.LAB), "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()
        print(f"combined: lane 01 {head01} + lane 08 {head08}: {root}")

        out = tmp / "results-shapes_layout.json"
        r = subprocess.run([sys.executable, "-B", str(RUNNER), "--root", str(root), "--label", "p08-accept",
                            "--out", str(out), "--only", "shapes_layout"], capture_output=True, text=True, timeout=900)
        if not out.is_file():
            print(r.stdout[-3000:], r.stderr[-3000:])
            raise SystemExit("lane 30's runner wrote no results")
        res = json.loads(out.read_text())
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
        walk(res)
        for want in ("043", "059"):
            hits = [x for x in rows if want in (x.get("ids") or [])]
            for x in hits:
                msg = str(x.get("error") or x.get("message") or "")[:200]
                print(f"lane 30 {want}: {x.get('status', 'ok' if x.get('ok') else 'fail')} {msg}".rstrip())
            if not hits:
                print(f"lane 30 {want}: no result row")

        dest = root / "p08_acceptance_fixture.luau"
        shutil.copy2(HERE / "p08_acceptance_fixture.luau", dest)
        f = subprocess.run(["luau", dest.name], cwd=root, capture_output=True, text=True, timeout=300)
        print(f.stdout.strip())
        if f.returncode != 0:
            print(f.stderr.strip())
            raise SystemExit("lane 08 fixture failed")

        # 059 on Lab's side: the control, undo/redo, unrelated edits, the file format
        # write and reopen, with Designs over lane 01's fake database
        shutil.copy2(combo.PEER01 / "tests/review_support.luau", root / "review_support.luau")
        shutil.copy2(HERE / "p08_stroke059_test.luau", root / "p08_stroke059_test.luau")
        f = subprocess.run(["luau", "p08_stroke059_test.luau"], cwd=root, capture_output=True, text=True, timeout=300)
        print(f.stdout.strip())
        if f.returncode != 0:
            print(f.stderr.strip())
            raise SystemExit("lane 08 059 test failed")
    finally:
        if keep:
            print("kept", tmp)
        else:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    main()
