#!/usr/bin/env python3
"""Lane 27 acceptance for audit 200-204 on an already combined plugin tree, for
lane 30's ledger. Nothing is applied: the tree is copied as it is into a private
scratch folder and lane 27's existing offline suites run on it (the real engine
modules over the shared fake zeron.db; the Comments tab under a fake ui with the
assembled tab sources). Each test maps to the ledger clauses it proves.

  python3 -B design-lab/tests/p27_acceptance.py --root COMBINED/design-lab [--out result.json]

Offline: no engine, GUI, network or user data. The copy goes under $DEVTMP
(default ~/Documents/dev/tmp) and is removed afterwards. Exit 0 when every
mapped test passes."""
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

# test name prefix -> (suite, ids, clauses it proves)
MAP = [
    ("engine", "agents: list with filters and images, create on a layer, reply, resolve, reopen, attach",
     ["200", "205"], ["pin comments", "threaded replies", "resolve or reopen"]),
    ("engine", "bulk: resolve all open, reopen chosen", ["200", "201"], ["resolve or reopen", "resolve all"]),
    ("panel", "jump: a row reveals its layer", ["200"], ["jump to targets"]),
    ("panel", "row actions: apply one, resolve one, resolve all, mark all read, markers, refresh",
     ["200", "201", "203"], ["show or hide markers", "resolve all", "refresh", "apply one"]),
    ("panel", "capture: the exact selection and the target's appearance", ["200"], ["pin comments (selection and snapshot at pin time)"]),
    ("engine", "move: same id and number", ["201"], ["move pins"]),
    ("panel", "card: snapshot and images, add, remove, open large; reply images; move pin", ["201", "202"],
     ["move pins", "attach reference images to comments and replies"]),
    ("engine", "unread: someone else's activity after this device looked", ["201"], ["unread badges"]),
    ("engine", "unread: an agent's reply is unread until seen", ["201"], ["unread badges"]),
    ("panel", "list: open rows, unread lit then marked read, missing target, attachments", ["201"],
     ["unread badges", "missing targets"]),
    ("engine", "missing targets: a deleted layer keeps its context", ["201"], ["missing targets"]),
    ("engine", "filter and status: by layer (and inside it), Screen, status, missing", ["201"], ["open or resolved filters"]),
    ("panel", "filter: Resolved shows resolved ones and Reopen", ["201"], ["open or resolved filters"]),
    ("engine", "images: types, sizes and sides are checked with readable reasons", ["202"], ["attach reference images (checked)"]),
    ("engine", "attachments: up to 8 per comment and reply, validated, gone with their comment", ["202"],
     ["attach reference images to comments and replies"]),
    ("engine", "prompt: replies, per-thread [image N]", ["203"], ["apply through an agent (the brief)"]),
    ("engine", "brief direct: open threads only, replies and files, marked sent, nothing resolved", ["203", "204"],
     ["apply all open threads", "apply directly"]),
    ("panel", "apply: selected thread into the chat composer, then all on copies", ["203", "204"],
     ["apply selected", "apply all", "apply on copies"]),
    ("panel", "standalone board: the brief goes into the board's agent field", ["203"], ["apply through an agent (board)"]),
    ("engine", "copies: only affected Screens, beside the original", ["204"], ["apply on copies"]),
    ("engine", "remap and diff: changed, added, removed, order", ["204"], ["apply on copies (review the change)"]),
    ("engine", "revisions: diff, accept one change, accept added and removed, undo, close", ["204"],
     ["apply on copies (accept or discard)"]),
    ("engine", "revisions: the person's later edits to the original are kept", ["204"],
     ["apply on copies (newer original edits kept)"]),
    ("panel", "revisions: uncheck a change, accept selected, accept all, discard", ["204"], ["apply on copies (accept or discard)"]),
    ("panel", "mirrored pins: on the copy of their layer", ["204"], ["apply on copies (pins shown on the copy)"]),
]

CAPABILITY = {
    "200": "Pin comments, threaded replies, resolve or reopen, show or hide markers and jump to targets",
    "201": "Move pins, unread badges, missing targets, open or resolved filters, refresh and resolve all",
    "202": "Attach reference images to comments and replies",
    "203": "Apply one, selected or all open threads through an agent",
    "204": "Apply AI feedback on copies or directly",
}

# what these offline suites can't prove (feedback.md / 27-acceptance.md)
UNSUPPORTED = {
    "200": ["dropping a pin by clicking the live canvas (pin tool input is base step 7; checked here at capture and service level only)"],
    "201": ["badge pixels on the live left rail (the count and lit rows are checked under the fake ui)"],
    "202": ["the OS file picker (native dialogs are off limits); pictures arrive as base64 like a paste or drop"],
    "203": ["a real agent doing the work: the brief and its delivery are checked, not the agent's edits"],
    "204": ["a real agent's edits on the copy: synthetic edits stand in"],
}

NEEDS = ["engine/thread_feedback.luau", "engine/thread_rules.luau", "engine/ext/p27_feedback.luau",
         "tab/thread_panel.luau", "tab/ext/p27_feedback.luau"]


def run(cmd, **kw):
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=600, **kw)
    return r.returncode, r.stdout + r.stderr


def parse(out):
    res = {}
    for line in out.splitlines():
        m = re.match(r"^(ok|FAIL)\s+(.*)$", line)
        if m:
            res[m.group(2).strip()] = m.group(1) == "ok"
    return res


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--root", type=Path, required=True, help="the combined plugin folder (its zeron-plugin.json)")
    p.add_argument("--out", type=Path, help="write the JSON result here (default: print it)")
    a = p.parse_args()
    root = a.root.resolve()
    result = {"root": str(root), "ids": {}, "tests": {}, "errors": []}
    missing = [n for n in NEEDS if not (root / n).is_file()]
    if not (root / "zeron-plugin.json").is_file() or missing:
        result["errors"].append("lane 27 isn't in this tree: " + ", ".join(missing or ["zeron-plugin.json"]))
    else:
        scratch = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
        scratch.mkdir(parents=True, exist_ok=True)
        with tempfile.TemporaryDirectory(dir=scratch, prefix="p27-acc-") as tmp:
            tmp = Path(tmp)
            shutil.copytree(root, tmp / "build/design-lab", symlinks=False)
            (tmp / "tests").mkdir()
            for name in ("review_support.luau", "thread_feedback_test.luau"):
                shutil.copy(HERE / name, tmp / "tests" / name)
            code, out = run(["luau", "tests/thread_feedback_test.luau"], cwd=tmp)
            eng = parse(out)
            if not eng:
                result["errors"].append("engine suite didn't run: " + out[-1500:])
            tab = tmp / "build/design-lab/tab"
            code2, out2 = run(["luau", str(HERE / "thread_panel_test.luau"), "-a",
                               (tab / "thread_panel.luau").read_text(), (tab / "ext/p27_feedback.luau").read_text()])
            pan = parse(out2)
            if not pan:
                result["errors"].append("panel suite didn't run: " + out2[-1500:])
            suites = {"engine": eng, "panel": pan}
            for suite, prefix, ids, clauses in MAP:
                hit = [n for n in suites[suite] if n.startswith(prefix)]
                status = ("pass" if suites[suite][hit[0]] else "fail") if hit else "missing"
                result["tests"][f"{suite}: {prefix}"] = status
                for i in ids:
                    if i not in CAPABILITY:
                        continue
                    e = result["ids"].setdefault(i, {"capability": CAPABILITY[i], "checks": [], "clauses": [],
                                                    "unsupported": UNSUPPORTED[i]})
                    e["checks"].append({"suite": suite, "name": hit[0] if hit else prefix, "status": status})
                    for c in clauses:
                        if c not in e["clauses"]:
                            e["clauses"].append(c)
    for e in result["ids"].values():
        st = {c["status"] for c in e["checks"]}
        e["status"] = "fail" if "fail" in st else "missing" if "missing" in st else "pass"
    ok = not result["errors"] and all(e["status"] == "pass" for e in result["ids"].values()) and len(result["ids"]) == 5
    result["ok"] = ok
    text = json.dumps(result, indent=1)
    if a.out:
        a.out.write_text(text)
    else:
        print(text)
    for i in sorted(result["ids"]):
        e = result["ids"][i]
        print(f"{i} {e['status']:7} {len(e['checks'])} checks", file=sys.stderr)
    for err in result["errors"]:
        print("error:", err[:400], file=sys.stderr)
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
