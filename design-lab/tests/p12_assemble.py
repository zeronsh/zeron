"""Private assemblies of lane 12 with its neighbours, for the offline cross-lane tests.

`assemble(tmp, swap, only)` runs lane 01's loader (01's integration commit, P12_I01, committed files only) on the
read-only baseline into `tmp/out`. `swap` maps lanes to the commit to take them at, or None for this
checkout (lane 12): their parity modules replace 01's merged copies, with their own overlay files beside
them. Lanes not swapped come as 01 merged them. Nothing reads a real home, clipboard or app.
"""
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
REPO = LAB.parent
SRC = Path(os.environ.get("DESIGN_LAB_SRC", Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"))
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
REV_BASE = "734059718"  # the overlay at the baseline assembly
REV01 = os.environ.get("P12_I01", "091d21733")  # lane 01's integration

OWN12 = ["engine/ext/p12_media.luau", "engine/image_crop.luau", "engine/stroke_dash.luau", "tab/ext/p12_media.luau",
         "tab/image_crop_editor.luau", "tab/image_paint.luau", "tab/media_clipboard.luau", "tab/p12_host.luau",
         "tab/stroke_options.luau", "tab/stroke_paint.luau"]


def ready() -> bool:
    if not (SRC / "tab/canvas.luau").is_file() or shutil.which("luau") is None:
        return False
    try:
        rev01()
    except subprocess.CalledProcessError:
        return False
    return True


def git(*args) -> bytes:
    return subprocess.run(["git", "-C", str(REPO), *args], capture_output=True, check=True).stdout


def rev01() -> str:
    return git("rev-parse", "--verify", REV01 + "^{commit}").decode().strip()


def extract(rev: str, paths, dest: Path, strip: int):
    """`paths` of commit `rev` into `dest` (committed files only)."""
    dest.mkdir(parents=True, exist_ok=True)
    if not paths:
        return
    arc = git("archive", rev, *paths)
    subprocess.run(["tar", "-x", "-C", str(dest), f"--strip-components={strip}"], input=arc, check=True)


def own_files(lane: str, rev: str, base: str) -> list:
    """The overlay files lane `lane` changed in its commits after `base` (01's HEAD), as of `rev`."""
    names = git("log", "--no-merges", "--format=", "--name-only", f"{base}..{rev}", "--", "design-lab/overlay").decode().split()
    have = set(git("ls-tree", "-r", "--name-only", rev, "design-lab/overlay").decode().split())
    return sorted({n[len("design-lab/overlay/"):] for n in names if n in have})


def lane_folder(dest: Path, lane: str, rev, base: str) -> Path:
    (dest / "parity").mkdir(parents=True)
    if rev is None:
        for f in (LAB / "parity").glob(f"p{lane}_*.py"):
            shutil.copy2(f, dest / "parity" / f.name)
        for rel in OWN12:
            (dest / "overlay" / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(LAB / "overlay" / rel, dest / "overlay" / rel)
        return dest / "parity"
    mods = [n for n in git("ls-tree", "--name-only", rev, "design-lab/parity/").decode().split()
            if re.match(rf"design-lab/parity/p{lane}_.*\.py$", n)]
    if not mods:
        raise RuntimeError(f"lane {lane} has no parity module at {rev}")
    extract(rev, mods, dest / "parity", 2)
    extract(rev, [f"design-lab/overlay/{rel}" for rel in own_files(lane, rev, base)], dest / "overlay", 2)
    return dest / "parity"


def assemble(tmp: Path, swap: dict, only: str) -> Path:
    """The assembled plugin root (tmp/out/design-lab)."""
    base01 = rev01()
    home = tmp / "home"
    home.mkdir(parents=True)
    extract(base01, ["design-lab", ":(exclude)design-lab/tests"], home, 1)  # (its loader imports build.py)
    for lane, rev in swap.items():
        for f in (home / "parity").glob(f"p{lane}_*.py"):
            f.unlink()
        own = OWN12 if rev is None else own_files(lane, swap[lane], base01)
        for rel in own:  # (the lane folder brings its own copies)
            (home / "overlay" / rel).unlink(missing_ok=True)
    base = tmp / "base"
    extract(REV_BASE, ["design-lab/overlay"], base, 2)
    out = tmp / "out"
    cmd = [sys.executable, "-B", str(home / "parity/loader.py"), "--src", str(SRC), "--out", str(out),
           "--overlay-base", str(base), "--only", only]
    for lane, rev in swap.items():
        cmd += ["--lanes", str(lane_folder(tmp / f"l{lane}", lane, rev, base01))]
    r = subprocess.run(cmd, capture_output=True, text=True, timeout=900)
    if r.returncode != 0:
        raise RuntimeError("loader failed:\n" + r.stdout + r.stderr)
    shutil.rmtree(home)
    return out / "design-lab"
