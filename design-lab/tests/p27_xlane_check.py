#!/usr/bin/env python3
"""Lane 27's reproducible cross-lane privacy check (27 + 28 + 29) on an
assembled Design Lab root, offline. For lanes 01 and 30 (reports/27-acceptance.md).

  python3 -B design-lab/tests/p27_xlane_check.py --root ASSEMBLED/design-lab \\
      --rev27 REV --rev28 REV --rev29 REV [--out DIR] [--git DIR]

The root is never written: it is copied into private run folders, and its
file list, sizes and contents are hashed before and after. Lane inputs come
from git objects only (`git show REV:path`, any worktree of the repo; --git
defaults to this checkout), never from a working tree. Output goes to --out,
default a fresh folder under $DEVTMP (~/Documents/dev/tmp); never inside the
root. No engine, GUI, browser or network: plain `luau` over the in-memory zeron.

Groups (all must pass; a skip counts as not passed):
  inputs    the root's lane 27/28/29 modules are byte-identical to --rev27/28/29
  prereq    crop (lane 12 geometry; export_sizes and both export call sites, each
            once; --legacy-p12-sizes for inputs before 562a178ab) and visibility symbols
  p27       200-204 through tests/p27_acceptance.py (lane 27's suites)
  guest     tests/p27_xlane_guest_probe.luau: guests, owner, malformed flag rows
            (with and without the hook) and the missing/raising-hook guard
  zreview   tests/p27_xlane_zreview_probe.luau: guest comments never in an ordinary or
            team .zreview (two links, withdrawn revision, guest replies on Lab
            threads, interrupted writes, merged and forged bundles), Lab content kept
  lane28    lane 28's review_accept_test and review_share_test at --rev28
  lane29    lane 29's web_workspace_privacy_test at --rev29
Exit 0 only when every group passes."""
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

INPUTS = {
    "27": ["engine/thread_feedback.luau", "engine/thread_rules.luau", "engine/ext/p27_feedback.luau",
           "tab/thread_panel.luau", "tab/ext/p27_feedback.luau"],
    "28": ["engine/review_share.luau", "engine/review_web.luau", "engine/ext/p28_review.luau",
           "tab/review_link.luau", "tab/ext/p28_review.luau"],
    "29": ["engine/web_workspace.luau", "engine/workspace.luau", "engine/ext/p29_workspace.luau",
           "tab/ext/p29_workspace.luau", "tab/workspace_lease.luau"],
}

PREREQ = [
    # lane 12 crops (lane 28's review page draws them); export sizes: see EXPORT_SIZES
    ("engine/image_crop.luau", "geometry"),
    # lane 27 visibility
    ("engine/thread_feedback.luau", "malformed flag row"),
    ("engine/thread_feedback.luau", "function F.premark"),
    ("engine/thread_feedback.luau", 'INSERT OR REPLACE INTO comment_visibility'),
    ("engine/review.luau", "local function team_ids(did: string)"),
    ("engine/review.luau", "mark_internal(d.did, pid)"),
    ("engine/review.luau", "private[t.id] and opts.internal ~= true"),
    # lane 28 reader
    ("engine/review_share.luau", "local function internal_of"),
    # all three extensions load
    ("engine/parity_ext_index.luau", "p27_feedback"),
    ("engine/parity_ext_index.luau", "p28_review"),
    ("engine/parity_ext_index.luau", "p29_workspace"),
]

# Lane 12's picture sizes in HTML export (562a178ab): image_crop's export_sizes, used at both
# Scene.items calls of export.luau, each exactly once (one export's sizes, found once per export).
# The second call may sit inside the shader lane's html_items wrap: recorded, not required.
SHADER_WRAP = 'entry.items or require("./lab_shader").html_items(Scene.items(root, { images = '

SIZES_CALL = 'images = require("./image_crop").export_sizes(doc, opts, screens), icons = opts.icons, screens = screens, vsets = vsets'
EXPORT_SIZES = [
    ("engine/image_crop.luau", "function M.export_sizes(doc: any, opts: any, per_call: any)", 1),
    ("engine/export.luau", "local its = Scene.items(rt, { " + SIZES_CALL, 1),
    ("engine/export.luau", "Scene.items(root, { " + SIZES_CALL, 1),  # entry.items or [lab_shader.html_items(]...
    ("engine/export.luau", SIZES_CALL, 2),
]
# Before 562a178ab (historical inputs only, with --legacy-p12-sizes): a p12_sizes local at the
# function's head, passed at both calls.
LEGACY_SIZES = [
    ("engine/export.luau", "local p12_sizes = require(\"./image_crop\").sizes_only(", 1),
    ("engine/export.luau", "local its = Scene.items(rt, { images = p12_sizes, icons = opts.icons", 1),
    ("engine/export.luau", "Scene.items(root, { images = p12_sizes, icons = opts.icons", 1),
]


def export_sizes(root, legacy=False):
    """{label: hit} for lane 12's export sizes: the current form, or with `legacy` the old one."""
    out = {}
    for f, s, n in (LEGACY_SIZES if legacy else EXPORT_SIZES):
        t = (root / f).read_text(errors="replace") if (root / f).is_file() else ""
        out[f"{f}: {s} (x{n})"] = t.count(s) == n
    return out


ZERON = 'return function() return require("../../tests/review_support").zeron end\n'


def run(cmd, timeout=900, **kw):
    try:
        r = subprocess.run(cmd, capture_output=True, text=True, timeout=timeout, **kw)
        return r.returncode, r.stdout + r.stderr
    except subprocess.TimeoutExpired as e:
        return 124, (e.stdout or "") + (e.stderr or "") + "\n(timed out)"


def git_show(git, rev, path):
    code, out = run(["git", "-C", str(git), "show", f"{rev}:design-lab/{path}"], timeout=60)
    return out if code == 0 else None


def git_bytes(git, rev, path):
    r = subprocess.run(["git", "-C", str(git), "show", f"{rev}:design-lab/{path}"], capture_output=True, timeout=60)
    return r.stdout if r.returncode == 0 else None


def tree_hash(root):
    h = hashlib.sha256()
    for dp, dns, fns in os.walk(root, followlinks=False):
        dns.sort()
        for fn in sorted(fns):
            p = Path(dp) / fn
            rel = str(p.relative_to(root))
            h.update(rel.encode() + b"\0")
            if p.is_symlink():
                h.update(b"L" + os.readlink(p).encode())
            else:
                with open(p, "rb") as f:
                    h.update(hashlib.sha256(f.read()).digest())
    return h.hexdigest()


def luau_results(out):
    res = {}
    for line in out.splitlines():
        m = re.match(r"^(ok|FAIL)\s+(.*)$", line)
        if m:
            res[m.group(2).strip()] = m.group(1) == "ok"
    m = re.search(r"(\d+) passed, (\d+) failed(?:, (\d+) skipped)?", out)
    totals = {"passed": int(m.group(1)), "failed": int(m.group(2)), "skipped": int(m.group(3) or 0)} if m else None
    return res, totals


def lay_out(root, dest):
    shutil.copytree(root, dest / "build/design-lab", symlinks=False)
    z = dest / "build/design-lab/zeron.luau"
    if z.exists() or z.is_symlink():
        z.unlink()
    z.write_text(ZERON)
    (dest / "tests").mkdir()


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--root", type=Path, required=True)
    p.add_argument("--rev27", required=True)
    p.add_argument("--rev28", required=True)
    p.add_argument("--rev29", required=True)
    p.add_argument("--git", type=Path, default=HERE)
    p.add_argument("--out", type=Path)
    p.add_argument("--legacy-p12-sizes", action="store_true",
                   help="historical inputs from before lane 12's 562a178ab: accept the old p12_sizes export form")
    a = p.parse_args()
    root = a.root.resolve()
    if not (root / "zeron-plugin.json").is_file():
        sys.exit(f"no assembled plugin at {root}")
    devtmp = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    devtmp.mkdir(parents=True, exist_ok=True)
    out = (a.out or Path(tempfile.mkdtemp(dir=devtmp, prefix="p27-xlane-"))).resolve()
    if out == root or root in out.parents:
        sys.exit("--out must be outside the root")
    out.mkdir(parents=True, exist_ok=True)
    res = {"root": str(root), "out": str(out), "groups": {}, "inputs": {}}

    def sha(rev):
        code, o = run(["git", "-C", str(a.git), "rev-parse", "--verify", rev + "^{commit}"], timeout=30)
        return o.strip() if code == 0 else None

    revs = {"27": sha(a.rev27), "28": sha(a.rev28), "29": sha(a.rev29)}
    code, check_rev = run(["git", "-C", str(HERE), "rev-parse", "HEAD"], timeout=30)
    dirty = run(["git", "-C", str(HERE), "status", "--porcelain", "--", "."], timeout=30)[1].strip()
    res["check"] = {"rev": check_rev.strip(), "tests_dirty": bool(dirty)}
    res["revisions"] = revs
    before = tree_hash(root)

    # inputs: the root carries exactly these revisions of each lane's modules
    g = {"pass": True, "files": {}}
    for lane, files in INPUTS.items():
        if not revs[lane]:
            g["pass"] = False
            g["files"][lane] = "unknown revision"
            continue
        for f in files:
            want = git_bytes(a.git, revs[lane], "overlay/" + f)
            have = (root / f).read_bytes() if (root / f).is_file() else None
            st = "match" if want is not None and have == want else ("absent at rev" if want is None else "differs" if have else "absent in root")
            g["files"][f"{lane}:{f}"] = st
            if st != "match":
                g["pass"] = False
    res["groups"]["inputs"] = g

    # prereq symbols
    g = {"pass": True, "symbols": {}}
    for f, s in PREREQ:
        t = (root / f).read_text(errors="replace") if (root / f).is_file() else ""
        hit = s in t
        g["symbols"][f"{f}: {s}"] = hit
        g["pass"] = g["pass"] and hit
    g["export_sizes_form"] = "legacy p12_sizes (historical input)" if a.legacy_p12_sizes else "export_sizes"
    ex = root / "engine/export.luau"
    g["shader_wrapped_export"] = ex.is_file() and SHADER_WRAP in ex.read_text(errors="replace")
    for label, hit in export_sizes(root, a.legacy_p12_sizes).items():
        g["symbols"][label] = hit
        g["pass"] = g["pass"] and hit
    ic = root / "engine/image_crop.luau"
    g["image_crop_lines"] = sum(1 for _ in open(ic)) if ic.is_file() else 0
    res["groups"]["prereq"] = g

    # p27: 200-204
    code, o = run([sys.executable, "-B", str(HERE / "p27_acceptance.py"), "--root", str(root), "--out", str(out / "p27-acceptance.json")],
                  env={**os.environ, "DEVTMP": str(out)}, timeout=1200)
    (out / "p27-acceptance.txt").write_text(o)
    ids = {}
    try:
        ids = {k: v["status"] for k, v in json.loads((out / "p27-acceptance.json").read_text())["ids"].items()}
    except Exception:
        pass
    res["groups"]["p27"] = {"pass": code == 0 and len(ids) == 5, "ids": ids}

    # guest probe + lane 28's suites, on one private copy laid out as lane 28's bridge wants
    r28 = out / "run28"
    lay_out(root, r28)
    missing = []
    for name, rev in (("review_support.luau", revs["28"]), ("review_host_bridge.luau", revs["28"]),
                      ("review_accept_test.luau", revs["28"]), ("review_share_test.luau", revs["28"]),
                      ("workspace_db.luau", revs["29"])):
        t = git_show(a.git, rev, "tests/" + name) if rev else None
        if t is None:
            missing.append(name)
        else:
            (r28 / "tests" / name).write_text(t)
    shutil.copy(HERE / "p27_xlane_guest_probe.luau", r28 / "tests")
    shutil.copy(HERE / "p27_xlane_zreview_probe.luau", r28 / "tests")
    ours = ("p27_xlane_guest_probe", "p27_xlane_zreview_probe")
    for suite, group in (("p27_xlane_guest_probe", "guest"), ("p27_xlane_zreview_probe", "zreview"), ("review_accept_test", "lane28"), ("review_share_test", "lane28")):
        if missing and suite not in ours and f"{suite}.luau" in missing:
            res["groups"].setdefault(group, {"pass": False, "suites": {}})["suites"][suite] = {"status": "absent"}
            res["groups"][group]["pass"] = False
            continue
        code, o = run(["luau", f"tests/{suite}.luau"], cwd=r28)
        (out / f"{suite}.out").write_text(o)
        tests, totals = luau_results(o)
        okk = code == 0 and totals is not None and totals["failed"] == 0 and totals["skipped"] == 0 and totals["passed"] > 0
        gg = res["groups"].setdefault(group, {"pass": True, "suites": {}})
        gg["suites"][suite] = {"totals": totals, "failed": [n for n, v in tests.items() if not v]}
        gg["pass"] = gg["pass"] and okk
    if missing:
        res["groups"]["guest"]["missing_support"] = missing
        res["groups"]["guest"]["pass"] = False

    # lane 29's privacy test, on its own copy with its own support files (acceptance29.sh layout)
    r29 = out / "run29"
    lay_out(root, r29)
    need29 = ["web_workspace_privacy_test.luau", "web_workspace_host.luau", "review_support.luau", "workspace_db.luau"]
    miss29 = []
    for name in need29:
        t = git_show(a.git, revs["29"], "tests/" + name) if revs["29"] else None
        if t is None:
            miss29.append(name)
        else:
            (r29 / "tests" / name).write_text(t)
    if miss29:
        res["groups"]["lane29"] = {"pass": False, "status": "absent at rev29: " + ", ".join(miss29)}
    else:
        code, o = run(["luau", "tests/web_workspace_privacy_test.luau"], cwd=r29)
        (out / "web_workspace_privacy_test.out").write_text(o)
        tests, totals = luau_results(o)
        okk = code == 0 and totals is not None and totals["failed"] == 0 and totals["skipped"] == 0 and totals["passed"] > 0
        res["groups"]["lane29"] = {"pass": okk, "totals": totals, "failed": [n for n, v in tests.items() if not v]}

    after = tree_hash(root)
    res["root_unchanged"] = before == after
    res["pass"] = res["root_unchanged"] and all(g.get("pass") for g in res["groups"].values())
    (out / "result.json").write_text(json.dumps(res, indent=1))
    lines = [f"root {root}", f"out  {out}", f"check {res['check']['rev'][:9]}{' (tests dirty)' if res['check']['tests_dirty'] else ''}",
             "revisions " + " ".join(f"{k}={(v or 'UNKNOWN')[:9]}" for k, v in revs.items())]
    for name, gr in res["groups"].items():
        extra = ""
        if name == "inputs":
            bad = [k for k, v in gr["files"].items() if v != "match"]
            extra = "all match" if not bad else "; ".join(f"{k} {gr['files'][k]}" for k in bad[:6])
        elif name == "prereq":
            bad = [k for k, v in gr["symbols"].items() if not v]
            extra = f"image_crop {gr['image_crop_lines']} lines" + ("" if not bad else "; missing " + "; ".join(bad))
        elif name == "p27":
            extra = " ".join(f"{k}:{v}" for k, v in sorted(gr["ids"].items()))
        elif "suites" in gr:
            extra = "; ".join(f"{s} {v.get('totals') or v.get('status')}" + (f" FAIL {v['failed'][:4]}" if v.get("failed") else "") for s, v in gr["suites"].items())
        else:
            extra = str(gr.get("totals") or gr.get("status")) + (f" FAIL {gr['failed'][:4]}" if gr.get("failed") else "")
        lines.append(f"{'PASS' if gr.get('pass') else 'FAIL'} {name:7} {extra}")
    lines.append(f"{'PASS' if res['root_unchanged'] else 'FAIL'} root unchanged")
    lines.append("RESULT " + ("PASS" if res["pass"] else "FAIL"))
    (out / "summary.txt").write_text("\n".join(lines) + "\n")
    print("\n".join(lines))
    sys.exit(0 if res["pass"] else 1)


if __name__ == "__main__":
    main()
