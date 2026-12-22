"""Lane 11: the mesh layers in a private 01 + 11 + 12 + 15 + 23 assembly, at pinned commits.

Default (reproducible, every input a commit):
  - lane 01's integration tree at I01 (git archive), with lanes 15 and 23 as 01 integrated them;
  - lane 12's own files at PIN12, lane 11's at --rev11 (default HEAD, printed resolved; --worktree takes this
    checkout's uncommitted files instead);
  - 01's loader with --overlay-base (as lane 23's tests/p23_combo.py does). No anchor is patched.
Then, on the copy:
  - lane 23's tests/p23_mixed_probe.luau and tests/p23_shader_html_probe.luau, as 01 integrated them;
  - tests/p11_service_test.py's harness (the service's environment: no buffer, 2 s slices, Export.html
    awaiting in both of its runs while another document exports, errors in either run);
  - lane 12's tests/p12_export_mix_test.py read from PIN12 (crops beside meshes and shader effects in three
    assemblies of its own), with 01 at I01, 11 at --rev11 and 15 as 01 integrated it.
`--legacy` also runs the earlier configuration (01 091d21733, 12 ae2822807, 15 c07cefc6e, 23 957ce36ff), which
fails at lane 12's old export anchor, and its emulated-anchor trace, in folders of their own.
Lane files are only read from git: no other lane's worktree or files are touched.
Scratch: ~/Documents/dev/tmp/design-parity-4b15-MNYM/11-html/mixed-<label>/ (a label's own folder is replaced
when the same configuration runs again; other folders, such as earlier traces, are left alone).

    python3 -B design-lab/tests/p11_mixed_check.py [--rev11 SHA | --worktree] [--no-service] [--no-12] [--legacy]
"""
import argparse
import os
import shutil
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
REPO = LAB.parent
SCRATCH = Path.home() / "Documents/dev/tmp/design-parity-4b15-MNYM/11-html"
BASE = "734059718"  # the overlay as of the baseline assembly (lane 23's p23_combo.py)
I01 = "3f496fceb"  # lane 01's integration (15 and 23 as integrated there)
PIN12 = "562a178ab"  # lane 12 with its export anchor at the Scene.items calls
LEGACY = {"01": "091d21733", "12": "ae2822807", "15": "c07cefc6e", "23": "957ce36ff"}
SHARED = {"parity/__init__.py", "parity/loader.py", "parity/p01_integration.py", "parity/parity_lib.py",
          "overlay/engine/parity_ext.luau", "overlay/tab/parity_ext.luau"}


def git(*args, binary=False):
    r = subprocess.run(["git", "-C", str(REPO), *args], capture_output=True, check=True)
    return r.stdout if binary else r.stdout.decode()


def resolve(rev):
    return git("rev-parse", "--verify", rev + "^{commit}").strip()


def keep(rel):
    return not (rel in SHARED or "__pycache__" in rel or rel.split("/")[0] in ("tests", "build"))


def owned_at(sha, since=BASE):
    """design-lab paths a lane commit changed since `since` (no shared files, tests or build)."""
    out = []
    for n in git("diff", "--name-only", since, sha, "--", "design-lab").split():
        rel = n.removeprefix("design-lab/")
        if keep(rel):
            out.append(rel)
    return out


def lane11_files(rev, i01):
    """Lane 11's files changed in its own commits after 01's integration, as of `rev`."""
    names = git("log", "--no-merges", "--format=", "--name-only", f"{i01}..{rev}", "--",
                "design-lab/overlay", "design-lab/parity/p11_gradients.py").split()
    have = set(git("ls-tree", "-r", "--name-only", rev, "design-lab").split())
    return sorted({n.removeprefix("design-lab/") for n in names if n in have and keep(n.removeprefix("design-lab/"))})


def lane11_worktree(i01):
    names = set(git("diff", "--name-only", i01, "--", "design-lab/overlay", "design-lab/parity/p11_gradients.py").split())
    for line in git("status", "--porcelain", "--untracked-files=all", "--", "design-lab/overlay").splitlines():
        names.add(line[3:].strip())
    mine = set(lane11_files("HEAD", i01))
    return sorted(r for r in {n.removeprefix("design-lab/") for n in names} | mine
                  if keep(r) and (LAB / r).is_file() and (r in mine or "p11" in r or "mesh" in r))


def extract(sha, path, dest):
    dest.mkdir(parents=True, exist_ok=True)
    arch = git("archive", sha, path, binary=True)
    subprocess.run(["tar", "-x", "-C", str(dest)], input=arch, check=True)


def put(lab, sha, rel):
    try:
        data = git("show", f"{sha}:design-lab/{rel}", binary=True)
    except subprocess.CalledProcessError:
        return False  # (deleted at that commit)
    dst = lab / rel
    dst.parent.mkdir(parents=True, exist_ok=True)
    dst.write_bytes(data)
    return True


# The earlier configuration's emulated lane 12 anchor (kept for --legacy's trace only).
OLD_ANCHOR = '("\\topts = opts or {}\\n\\tXREG = nil", "\\topts = opts or {}\\n\\tlocal p12_sizes'
NEW_ANCHOR = '("\\tXREG = nil\\n\\tlocal tw = ", "\\tlocal p12_sizes'


def emulate_12_anchor(lab):
    p = lab / "parity" / "p12_media.py"
    s = p.read_text()
    if OLD_ANCHOR not in s:
        return False
    s = s.replace(OLD_ANCHOR, NEW_ANCHOR)
    s = s.replace('" + MARK + "\\n\\tXREG = nil"),', '" + MARK + "\\n\\tXREG = nil\\n\\tlocal tw = "),', 1)
    p.write_text(s)
    return True


def assemble(label, cfg):
    """cfg: i01, lanes {lane: sha} put over 01's tree, rev11 (sha or None for this worktree), anchor12."""
    root = SCRATCH / f"mixed-{label}"
    if root.exists():
        shutil.rmtree(root)
    stage = root / "stage"
    extract(cfg["i01"], "design-lab", stage)
    lab = stage / "design-lab"
    for d in ("build", "tests"):
        shutil.rmtree(lab / d, ignore_errors=True)
    counts = {}
    for lane, sha in cfg["lanes"].items():
        files = owned_at(sha)
        counts[lane] = sum(put(lab, sha, rel) for rel in files)
    if cfg.get("anchor12"):
        counts["12 anchor emulated"] = emulate_12_anchor(lab)
    if cfg["rev11"]:
        files = lane11_files(cfg["rev11"], cfg["i01"]) if not cfg.get("legacy") else owned_at(cfg["rev11"], "e08924a03")
        counts["11"] = sum(put(lab, cfg["rev11"], rel) for rel in files)
    else:
        files = lane11_worktree(cfg["i01"])
        for rel in files:
            dst = lab / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(LAB / rel, dst)
        counts["11 (worktree)"] = len(files)
    extract(BASE, "design-lab/overlay", root / "base")
    out = root / "out"
    out.mkdir()
    r = subprocess.run([sys.executable, "-B", str(lab / "parity" / "loader.py"), "--out", str(out), "--only",
                        "01,11,12,15,23", "--overlay-base", str(root / "base" / "design-lab" / "overlay"), "--analyze"],
                       capture_output=True, text=True, cwd=stage)
    ok = r.returncode == 0 and "all Luau files compile" in r.stdout
    return (out / "design-lab" if ok else None), counts, files, r


def probe(plugin, sha23, name):
    text = git("show", f"{sha23}:design-lab/tests/{name}")
    (plugin / "engine" / name).write_text(text)
    return subprocess.run(["luau", name], capture_output=True, text=True, cwd=plugin / "engine", timeout=600)


def service(plugin):
    """tests/p11_service_test.py's harness on the copy (its PLUGIN and STAGE pointed there)."""
    env = dict(os.environ, P11_PLUGIN=str(plugin), P11_STAGE=str(plugin.parent / "p11-svc"))
    return subprocess.run([sys.executable, "-B", str(HERE / "p11_service_test.py")], capture_output=True, text=True,
                          env=env, timeout=3600)


def lane12_mix(root, i01, rev11, rev15):
    """Lane 12's p12_export_mix_test.py as of PIN12, in a scratch copy of its design-lab (git read-only)."""
    tree = root / "lane12"
    if tree.exists():
        shutil.rmtree(tree)
    extract(PIN12, "design-lab", tree)
    common = git("rev-parse", "--path-format=absolute", "--git-common-dir").strip()
    env = dict(os.environ, GIT_DIR=common, DEVTMP=str(root), P12_I01=i01, P12_REV11=rev11, P12_REV15=rev15)
    return subprocess.run([sys.executable, "-B", "p12_export_mix_test.py"], cwd=tree / "design-lab" / "tests",
                          capture_output=True, text=True, env=env, timeout=3600)


def run(label, cfg, with_service, with12):
    desc = f"01 {cfg['i01']}, " + ", ".join(f"{k} {v}" for k, v in sorted(cfg["lanes"].items()))
    desc += f", 11 {cfg['rev11'] or 'working tree'}" + (", lane 12's anchor emulated in scratch" if cfg.get("anchor12") else "")
    print(f"== {label}: {desc}")
    plugin, counts, files, r = assemble(label, cfg)
    print("   files from lanes: " + ", ".join(f"{k}: {v}" for k, v in sorted(counts.items())))
    print("   lane 11 files: " + ", ".join(files))
    if not plugin:
        print("FAIL assembly\n" + r.stdout[-2500:] + r.stderr[-2500:])
        return False
    for line in r.stdout.splitlines():
        if line.startswith(("parity p", "applied")) and "not loaded" not in line:
            print("   " + line)
    ok = True
    exp = (plugin / "engine" / "export.luau").read_text()
    hooks = [l.strip() for l in exp.splitlines() if "(lane 11)" in l or "mesh_scene" in l or "export_sizes" in l]
    print("   export.luau lane 11/12 lines: " + " | ".join(h[:140] for h in hooks))
    for name in ("p23_mixed_probe.luau", "p23_shader_html_probe.luau"):
        pr = probe(plugin, cfg["sha23"], name)
        lines = [l for l in pr.stdout.splitlines() if l.startswith(("ok   ", "FAIL ", "  mesh in", "p23_"))]
        good = pr.returncode == 0 and "FAIL" not in pr.stdout
        print(f"{'ok  ' if good else 'FAIL'} {name}: " + (lines[-1] if lines else pr.stderr[-500:]))
        for l in lines:
            if l.startswith(("FAIL", "  mesh in")):
                print("      " + l)
        ok &= good
    if with_service:
        sr = service(plugin)
        (plugin.parent / "service.log").write_text(sr.stdout + sr.stderr)
        tail = [l for l in sr.stdout.splitlines() if l.startswith(("FAIL", "OK", "FAILED"))]
        good = sr.returncode == 0
        print(f"{'ok  ' if good else 'FAIL'} p11 service harness on the copy: " + (tail[-1] if tail else sr.stderr[-800:])
              + f" ({sum(1 for l in sr.stdout.splitlines() if l.startswith('ok   '))} checks; log {plugin.parent / 'service.log'})")
        for l in tail[:-1]:
            print("      " + l)
        ok &= good
    if with12 and cfg.get("mix12"):
        m = lane12_mix(plugin.parent.parent, cfg["i01"], cfg["mix12"]["rev11"], cfg["mix12"]["rev15"])
        (plugin.parent.parent / "lane12_mix.log").write_text(m.stdout + m.stderr)
        text = m.stdout + m.stderr
        tail = [l for l in text.splitlines() if l.startswith(("Ran ", "OK", "FAILED"))]
        good = m.returncode == 0 and "skipped" not in text.split("Ran ")[-1]
        print(f"{'ok  ' if good else 'FAIL'} lane 12's p12_export_mix_test.py at {PIN12} (11 {cfg['mix12']['rev11']}, "
              f"15 {cfg['mix12']['rev15']}): " + " ".join(tail) + ("" if good else "\n" + text[-2500:]))
        ok &= good
    return ok


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--rev11", default="HEAD", help="lane 11 at this commit (default HEAD)")
    ap.add_argument("--worktree", action="store_true", help="lane 11 from this checkout's files, uncommitted too")
    ap.add_argument("--no-service", action="store_true")
    ap.add_argument("--no-12", action="store_true", help="skip lane 12's p12_export_mix_test.py")
    ap.add_argument("--legacy", action="store_true", help="also the earlier 091d21733 configuration and its trace")
    a = ap.parse_args()
    i01, p12 = resolve(I01), resolve(PIN12)
    rev11 = None if a.worktree else resolve(a.rev11)
    print(f"pins: 01 {i01}, 12 {p12}, 11 {rev11 or 'working tree'}, 15 and 23 as 01 integrated them")
    cfg = {"i01": i01, "lanes": {"12": p12}, "rev11": rev11, "sha23": i01,
           "mix12": {"rev11": rev11, "rev15": i01} if rev11 else None}
    label = f"i01-{i01[:9]}-12-{p12[:9]}-11-{rev11[:9] if rev11 else 'worktree'}"
    ok = run(label, cfg, not a.no_service, not a.no_12)
    if a.legacy:
        old = {"i01": LEGACY["01"], "lanes": {k: LEGACY[k] for k in ("12", "15", "23")}, "rev11": rev11,
               "sha23": LEGACY["23"], "legacy": True}
        tag = rev11[:9] if rev11 else "worktree"
        legacy_ok = run(f"legacy-091d21733-11-{tag}", old, not a.no_service, False)
        trace_ok = run(f"legacy-091d21733-anchor-trace-11-{tag}", dict(old, anchor12=True), not a.no_service, False)
        print(f"   (legacy: {'passes' if legacy_ok else 'fails, as expected at 12 ae2822807'}; trace: "
              f"{'passes' if trace_ok else 'fails'}; neither counts toward the result)")
    print("OK" if ok else "FAILED")
    sys.exit(0 if ok else 1)


if __name__ == "__main__":
    main()
