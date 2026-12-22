"""Assemble a private copy from lane 01's lane set with other lanes' *current* files.

Lane 01 carries merged (older) copies of every lane, and its loader refuses a second copy of a lane module. So
this stages lane 01's parity/ and overlay/ in scratch, replaces the named lanes' own parity modules and overlay
files with their worktrees' current ones (this branch's working tree for lane 23), and runs the staged loader
with --overlay-base. Shared files (parity_lib, loader, p01_integration, parity_ext) stay lane 01's.

    from p23_combo import assemble
    root, log = assemble(tmp, ["11", "12", "15"])   # 01 and 23 always included
"""
from pathlib import Path
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
SWARM = LAB.parent.parent
BASE = "734059718"  # the overlay as of the baseline assembly
SHARED = {"parity/__init__.py", "parity/loader.py", "parity/p01_integration.py", "parity/parity_lib.py",
          "overlay/engine/parity_ext.luau", "overlay/tab/parity_ext.luau"}


def git(cwd, *args):
    return subprocess.run(["git", "-C", str(cwd), *args], capture_output=True, text=True, check=True).stdout


def owned(lane):
    """Paths (under design-lab/) a lane changed since the baseline, committed or not; shared files, tests and build excluded."""
    wt = SWARM / lane
    names = set(git(wt, "diff", "--name-only", BASE, "--", "design-lab").split())
    for line in git(wt, "status", "--porcelain", "--untracked-files=all", "--", "design-lab").splitlines():
        names.add(line[3:].strip())
    out = []
    for n in sorted(names):
        rel = n.removeprefix("design-lab/")
        if rel in SHARED or "__pycache__" in rel or rel.split("/")[0] in ("tests", "build") or not (wt / n).is_file():
            continue
        out.append(rel)
    return out


def assemble(tmp: Path, lanes, analyze=True):
    tmp = Path(tmp)
    stage = tmp / "stage" / "design-lab"
    src01 = SWARM / "01" / "design-lab"
    shutil.copytree(src01, stage, ignore=lambda d, names: [n for n in names if n == "__pycache__"
                    or (Path(d) == src01 and n in ("build", "tests"))])
    heads = {"01": git(SWARM / "01", "rev-parse", "--short", "HEAD").strip()}
    for lane in [*lanes, "23"]:
        heads[lane] = git(SWARM / lane, "rev-parse", "--short", "HEAD").strip()
        for rel in owned(lane):
            dst = stage / rel
            dst.parent.mkdir(parents=True, exist_ok=True)
            shutil.copy(SWARM / lane / "design-lab" / rel, dst)
    base = tmp / "base"
    base.mkdir()
    arch = subprocess.run(["git", "-C", str(LAB.parent), "archive", BASE, "design-lab/overlay"], capture_output=True, check=True)
    subprocess.run(["tar", "-x", "-C", str(base)], input=arch.stdout, check=True)
    out = tmp / "out"
    out.mkdir()
    only = ",".join(sorted({"01", "23", *lanes}))
    cmd = [sys.executable, "-B", str(stage / "parity" / "loader.py"), "--out", str(out), "--only", only,
           "--overlay-base", str(base / "design-lab" / "overlay")]
    if analyze:
        cmd.append("--analyze")
    r = subprocess.run(cmd, capture_output=True, text=True, cwd=stage.parent)
    ok = r.returncode == 0 and (not analyze or "all Luau files compile" in r.stdout)
    return (out / "design-lab" if ok else None), {"heads": heads, "only": only, "stdout": r.stdout[-2500:], "stderr": r.stderr[-2500:]}
