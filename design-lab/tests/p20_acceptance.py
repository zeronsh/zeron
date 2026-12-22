#!/usr/bin/env python3
"""Lane 20 acceptance for audit IDs 128-135 against an assembled plugin.

    python3 -B design-lab/tests/p20_acceptance.py --root <assembled>/design-lab [--out results-p20.json]
        [--work DIR] [--keep] [--skip-browser]

Runs lane 20's existing offline suites against the assembly at --root (never
writes there):
  luau  tests/dom_session_test.luau   window side: picker, promises, consent, relay, presentation
  luau  tests/dom_import_test.luau    capture -> layers, undo, pictures, placement, compare, agent tools
  node  tests/dom/bridge_test.cjs     the page script shipped in --root (engine/dom_bridge_js.luau)
                                      in isolated headless Chromium on tests/dom/fixture.html
  node  tests/dom/extension_test.cjs  the Chrome extension built from this checkout, loopback fixture
Nothing reaches a network, a real profile, a GUI or the engine: Chromium starts
as dom_bridge/launch.cjs says (browser binary, private HOME, resolver blocks all
but loopback).

The results file has lane 30's results shape ({runs: [{case, results: [{name,
status, ids, error}]}]}), so `ledger.py --results` can read it. Clauses lane
20 does not provide are listed as absent with a missing_api note.
"""
import argparse
import hashlib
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

# test name -> audit IDs (names as the suites print them)
MAP = {
    "dom_session": {
        "call: injects on first use, retries once and answers": ["128"],
        "promise calls: polled with take until their result arrives": ["130", "131"],
        "picker: events reach listeners until stop": ["128"],
        "agents: reads always, actions only with consent": ["132"],
        "relay: answers agents from the live page, with its gates": ["132"],
        "consent: one live session, its current origin, gone when the session changes": ["132"],
        "presentation: lane 19's sessions closed to agents, stale work dropped": ["132"],
        "placement: the selected Frame of the same Design, else beside the browser layer": ["129"],
        "drag: an inspected element dropped on the board, refused once the page changed": ["129"],
        "script: the generated page script is the bridge": ["128"],
    },
    "dom_import": {
        "convert: a page Frame with flattened wrappers, paints, text and sources": ["130"],
        "convert: rotation keeps the element's centre and true size": ["130"],
        "convert: pictures, vectors and fonts through callbacks": ["130"],
        "convert: responsive mode turns a verified flex row into auto layout": ["130"],
        "convert: rejects what isn't a capture and limits layers": ["130", "135"],
        "import: a new Design, one undo step, pictures stored, sources kept": ["130", "135"],
        "import: into a Frame of an existing Design, with version check": ["129", "130"],
        "import: onto the board right of what's there": ["130"],
        "import: refuses bad input without creating a Design": ["130"],
        "import: an element dropped on the board lands at the drop point, in one step": ["129", "130"],
        "picture: a screenshot becomes an image layer with its source": ["131"],
        "import: the extension's picture capture becomes one image layer": ["131", "134"],
        "agent tools: relay to the live window, gates, pictures and import": ["132"],
        "import: a preferred Frame when it can take it, else beside the browser layer": ["129"],
        "compare: same capture matches; a changed page reports what differs": ["133"],
        "compare: no imported layers and bad captures are errors": ["133"],
        "site: a published Design page beside the original, compared and iterated on both": ["133"],
    },
    "bridge": {
        "inspect: component, box model, typography, copied css": ["128"],
        "refs stay stable across calls": ["128"],
        "picker: trusted clicks select, synthetic ignored, Esc stops": ["128"],
        "measure between siblings and nested": ["129"],
        "capture page: structure, styles, text, images, svg, privacy": ["130"],
        "capture element and viewport": ["130"],
        "screenshot element via foreignObject": ["131"],
        "screenshot reports what it cannot show": ["131"],
        "agent actions: query, click, type, press, scroll, verify": ["132"],
        "compare overlay onion and diff": ["133"],
        "capture CLI: a file to a capture, element and picture modes, clear failures": ["135"],
    },
    "extension": "*134",  # every extension test
}

# Capability clauses lane 20 does not provide (status absent, ledger semantics).
ABSENT = [
    ("129", "drag an element from the page itself onto the canvas",
     "missing_api: a drag can't start on the page: the web view is a native view (no host on_drag over it) and "
     "the host's external drops carry file paths only (InputEvent::FilesDrop), so an in-page drag never reaches "
     "a drop target. The Inspect panel's element header drags to the exact drop point instead"),
]

FILES = ["review_support.luau", "dom_session_test.luau", "dom_import_test.luau"]


def bridge_from(root):
    """The page script in the assembly: engine/dom_bridge_js.luau is `return [==[...]==]`."""
    src = (root / "engine/dom_bridge_js.luau").read_text()
    m = re.search(r"return \[(=*)\[(.*)\]\1\]\s*$", src, re.S)
    if not m:
        raise SystemExit("engine/dom_bridge_js.luau: not the generated page script")
    return m.group(2)


def copy_tree(src, dst):
    # a real copy (not links), so nothing a suite does can reach --root
    shutil.copytree(src, dst, symlinks=False, ignore=shutil.ignore_patterns("__pycache__"))


def parse(out, known):
    """`ok   NAME` and `FAIL NAME[: error]` lines (names may hold colons, so a
    FAIL line is matched against the known names first)."""
    res, cur = [], None
    for line in out.splitlines():
        if line.startswith("ok   "):
            cur = {"name": line[5:].strip(), "status": "pass", "error": ""}
            res.append(cur)
        elif line.startswith("FAIL "):
            rest = line[5:].strip()
            name = max((k for k in known if rest.startswith(k)), key=len, default=None)
            err = rest[len(name):].lstrip(": ") if name else ""
            cur = {"name": name or rest[:120], "status": "fail", "error": err}
            res.append(cur)
        elif cur and cur["status"] == "fail" and line.startswith("     ") and len(cur["error"]) < 300:
            cur["error"] = (cur["error"] + " " + line.strip()).strip()
    return res


def run(cmd, cwd, env=None, timeout=300):
    p = subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)
    return p.returncode, p.stdout + p.stderr


def fingerprint(root):
    """Which lane-20 code the assembly has, against this checkout's overlay."""
    out = {}
    for rel in ["tab/dom_session.luau", "tab/dom_panel.luau", "tab/dom_drop.luau", "tab/ext/p20_dom.luau", "engine/ext/p20_dom.luau",
                "engine/dom_import.luau", "engine/dom_compare.luau"]:
        a, b = root / rel, LAB / "overlay" / rel
        out[rel] = "missing" if not a.exists() else ("same" if b.exists() and a.read_bytes() == b.read_bytes() else "differs")
    shipped = bridge_from(root)
    sys.path.insert(0, str(LAB / "parity"))
    try:
        from p20_dom_bridge import compact, BRIDGE  # noqa: E402
        out["engine/dom_bridge_js.luau"] = "same" if shipped == compact(BRIDGE.read_text()) else "differs"
    except Exception as e:  # noqa: BLE001
        out["engine/dom_bridge_js.luau"] = f"unchecked ({e})"
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--root", required=True, help="assembled plugin folder (…/design-lab with tab/ and engine/)")
    ap.add_argument("--out")
    ap.add_argument("--work", help="scratch folder (default: a new one under ~/Documents/dev/tmp)")
    ap.add_argument("--keep", action="store_true")
    ap.add_argument("--skip-browser", action="store_true", help="Luau suites only")
    a = ap.parse_args()
    root = Path(a.root).resolve()
    for rel in ["tab/dom_session.luau", "engine/ext/p20_dom.luau", "engine/dom_bridge_js.luau"]:
        if not (root / rel).exists():
            raise SystemExit(f"{root}: no {rel} (lane 20 not assembled)")
    base = Path(a.work) if a.work else Path(tempfile.mkdtemp(prefix="p20-accept-", dir=Path.home() / "Documents/dev/tmp"))
    base.mkdir(parents=True, exist_ok=True)
    lab = base / "design-lab"
    if lab.exists():
        shutil.rmtree(lab)
    (lab / "tests").mkdir(parents=True)
    copy_tree(root, lab / "build/design-lab")
    for f in FILES:
        shutil.copy2(HERE / f, lab / "tests" / f)
    shutil.copytree(HERE / "dom", lab / "tests/dom")
    for d in ["dom_bridge", "extension", "parity"]:
        shutil.copytree(LAB / d, lab / d, ignore=shutil.ignore_patterns("__pycache__"))
    combined_js = base / "bridge.combined.js"
    combined_js.write_text(bridge_from(root))

    runs = []
    suites = [("dom_session", ["luau", "design-lab/tests/dom_session_test.luau"], None),
              ("dom_import", ["luau", "design-lab/tests/dom_import_test.luau"], None)]
    if not a.skip_browser:
        env = dict(os.environ, BRIDGE_FILE=str(combined_js))
        suites += [("bridge", ["node", "design-lab/tests/dom/bridge_test.cjs"], env),
                   ("extension", ["node", "design-lab/tests/dom/extension_test.cjs"],
                    dict(os.environ, WORK=str(base / "ext-test")))]
    summary = []
    for name, cmd, env in suites:
        code, out = run(cmd, base, env)
        (base / f"{name}.log").write_text(out)
        m = MAP[name]
        got = parse(out, [] if m == "*134" else list(m))
        results = []
        for g in got:
            ids = ["134"] if m == "*134" else m.get(g["name"], [])
            if ids:
                results.append({"name": g["name"], "status": g["status"], "ids": ids, "error": g["error"][:300]})
        if m != "*134":
            seen = {g["name"] for g in got}
            for want, ids in m.items():
                if want not in seen:
                    results.append({"name": want, "status": "fail", "ids": ids,
                                    "error": f"did not run (suite exit {code}; see {base / (name + '.log')})"})
        runs.append({"case": f"p20:{name}", "results": results})
        summary.append(f"{name:12} {sum(r['status'] == 'pass' for r in results)}/{len(results)} mapped checks pass"
                       f" (suite exit {code})")
    runs.append({"case": "p20:clauses", "results": [
        {"name": n, "status": "absent", "ids": [i], "error": e} for i, n, e in ABSENT]})

    by = {}
    for r in runs:
        for x in r["results"]:
            for i in x["ids"]:
                by.setdefault(i, []).append(x["status"])
    rows = {}
    for i in ["128", "129", "130", "131", "132", "133", "134", "135"]:
        st = set(by.get(i, []))
        rows[i] = ("untested" if not st else "fail" if "fail" in st else "pass" if st == {"pass"}
                   else "partial" if "pass" in st else "absent")
    doc = {"label": "p20", "root": str(root), "lane20": fingerprint(root), "rows": rows, "runs": runs}
    out = Path(a.out) if a.out else base / "results-p20.json"
    out.write_text(json.dumps(doc, indent=2) + "\n")
    print("\n".join(summary))
    for k, v in doc["lane20"].items():
        if v != "same":
            print(f"lane 20 file {k}: {v} (the assembly is not this checkout's lane 20)")
    print("rows: " + ", ".join(f"{k} {v}" for k, v in rows.items()))
    print(f"results: {out}")
    if not a.keep and not a.work:
        shutil.rmtree(lab, ignore_errors=True)
    return 0 if all(v in ("pass", "partial") for v in rows.values()) else 1


if __name__ == "__main__":
    sys.exit(main())
