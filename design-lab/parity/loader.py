#!/usr/bin/env python3
"""Discover and apply the Pen parity lane patches.

Each lane owns exactly one module ``design-lab/parity/pNN_<name>.py`` that
defines ``apply(root, patch)``. ``root`` is the assembled plugin directory
(a ``pathlib.Path``) and ``patch`` is ``build.patch``. build.py calls
``apply_all`` after every other integration step and immediately before it
enumerates the plugin's files, so lanes see the final assembled tree.

Lane modules are applied in sorted file-name order (p01 first). A lane that
raises stops the build with its file name in the error. Run this file
directly to apply the lanes to a private copy of an assembled plugin:

    python3 -B /home/user/Documents/dev/tmp/design-parity-4b15-MNYM/01/design-lab/parity/loader.py \
        --lanes "$PWD/design-lab/parity" --out SCRATCH [--only 01,05] [--analyze]
"""
import argparse
import hashlib
import importlib.util
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys

HERE = Path(__file__).resolve().parent
LANE = re.compile(r"^p(\d\d)_[a-z0-9_]+\.py$")
BUDGET = 150 * 1024  # soft per-lane growth budget, bytes
# The engine refuses a plugin over these (crates/engine/src/plugins/files.rs).
HOST_MAX_BYTES = 50 * 1024 * 1024
HOST_MAX_FILES = 2_000


class LaneError(RuntimeError):
    pass


def discover(folder=HERE, only=None):
    """Sorted lane modules from one folder or several. ``only`` is an optional
    set of two-digit ids. The same lane in two folders must be byte-identical
    (a lane branch that merged 01 carries the same p01)."""
    folders = [folder] if isinstance(folder, (str, Path)) else list(folder)
    found = {}
    for d in folders:
        for f in sorted(Path(d).iterdir()):
            m = LANE.match(f.name)
            if not m or not f.is_file():
                continue
            if only and m.group(1) not in only:
                continue
            lane = m.group(1)
            if lane in found:
                if found[lane].read_bytes() == f.read_bytes():
                    continue
                raise LaneError(f"More than one parity module for lane {lane}: {found[lane]} and {f}")
            found[lane] = f
    return [found[k] for k in sorted(found)]


def load(path):
    name = "design_lab_parity_" + path.stem
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    if not callable(getattr(module, "apply", None)):
        raise LaneError(f"{path.name} has no apply(root, patch)")
    return module


def tree_size(root):
    return sum(f.stat().st_size for f in root.rglob("*") if f.is_file())


def apply_all(root, patch, folder=HERE, only=None, log=print):
    """Apply every lane to ``root``. Returns one record per lane."""
    root = Path(root)
    if str(HERE) not in sys.path:
        sys.path.insert(0, str(HERE))  # lanes import parity_lib
    records = []
    for path in discover(folder, only):
        before = tree_size(root)
        try:
            load(path).apply(root, patch)
        except Exception as e:
            raise LaneError(f"{path.name}: {type(e).__name__}: {e}") from e
        grew = tree_size(root) - before
        rec = dict(lane=path.name, bytes=grew,
                   sha256=hashlib.sha256(path.read_bytes()).hexdigest()[:16])
        if grew > BUDGET:
            rec["warning"] = f"grew the plugin by {grew // 1024} KiB (budget {BUDGET // 1024} KiB)"
        records.append(rec)
        log(f"parity {path.name}: {grew / 1024:+.1f} KiB" + (f"  WARNING {rec['warning']}" if "warning" in rec else ""))
    json.loads((root / "zeron-plugin.json").read_text())  # the manifest must still parse
    lanes = None if not only else set(only)
    write_indexes(root, log, lanes)
    guard_relative_requires(root)
    check_host_limits(root, log)
    return records


def check_host_limits(root, log=print):
    """The whole plugin must stay installable: fail over the host's limits, warn past 90%."""
    files = [f for f in Path(root).rglob("*") if f.is_file()]
    size = sum(f.stat().st_size for f in files)
    line = (f"parity plugin size {size / 1048576:.1f} of {HOST_MAX_BYTES // 1048576} MiB, "
            f"{len(files)} of {HOST_MAX_FILES} files")
    if size > HOST_MAX_BYTES or len(files) > HOST_MAX_FILES:
        raise LaneError(line + ": over the host's install limits")
    near = size > HOST_MAX_BYTES * 0.9 or len(files) > HOST_MAX_FILES * 0.9
    log(line + ("  WARNING near the host's install limits" if near else ""))
    return size, len(files)


# pcall(require, "./x") loses the calling module's context in Zeron, so the
# relative path resolves against the wrong folder and silently fails. Wrap it:
# pcall(function() return require("./x") end). Upstream lines that probe
# optional dev files are known and allowed.
PCALL_REQUIRE = re.compile(r'pcall\(\s*require\s*,\s*["\']\.\.?/([^"\']*)["\']')
ALLOWED_PCALL = {("init.luau", "./dev/pulse_zdesign"), ("init.luau", "./dev/extra_zdesign"),
                 ("init.luau", "./dev/parity_zdesign")}


def guard_relative_requires(root):
    bad = []
    for f in sorted(Path(root).rglob("*.luau")):
        rel = f.relative_to(root).as_posix()
        for m in PCALL_REQUIRE.finditer(f.read_text()):
            target = m.group(0).split(",", 1)[1].strip().strip("\"'")
            if (rel, target) not in ALLOWED_PCALL:
                line = f.read_text().count("\n", 0, m.start()) + 1
                bad.append(f"{rel}:{line} {m.group(0)}")
    if bad:
        raise LaneError("Relative pcall(require, ...) loses module context; use "
                        "pcall(function() return require(\"./x\") end): " + "; ".join(bad))


EXT = re.compile(r"^p\d\d_[a-z0-9_]+\.luau$")


def index_source(modules):
    rows = "".join(f'\tfunction() return require("./ext/{m}") end,\n' for m in modules)
    return ("-- Generated by design-lab/parity/loader.py. Do not edit.\n"
            "local out = {}\n"
            "for _, load in {\n" + rows + "} do\n"
            "\tlocal ok, m = pcall(load)\n"
            "\tif ok then table.insert(out, m) else print(\"Design Lab extension failed to load: \" .. tostring(m)) end\n"
            "end\n"
            "return out\n")


def write_indexes(root, log=print, lanes=None):
    """List tab/ext/pNN_*.luau and engine/ext/pNN_*.luau for the extension hubs.
    ``lanes``: the lane ids applied (an --only run); other lanes' extension
    files may sit in the copy (the overlay brings them) but are not loaded."""
    for side in ("tab", "engine"):
        if not (root / side / "parity_ext.luau").is_file():
            continue
        folder = root / side / "ext"
        names = sorted(f.stem for f in folder.iterdir() if EXT.match(f.name)) if folder.is_dir() else []
        if lanes is not None:
            skipped = [n for n in names if n[1:3] not in lanes]
            names = [n for n in names if n[1:3] in lanes]
            if skipped:
                log(f"parity {side} extensions not loaded (lane not applied): {', '.join(skipped)}")
        (root / side / "parity_ext_index.luau").write_text(index_source(names))
        if names:
            log(f"parity {side} extensions: {', '.join(names)}")


def analyze(root):
    """Compile every Luau file in ``root``. Returns a list of failures."""
    luauc = shutil.which("luau-compile")
    if not luauc:
        return ["luau-compile not on PATH"]
    bad = []
    files = sorted(str(f) for f in root.rglob("*.luau") if "pack" not in f.relative_to(root).parts)
    for i in range(0, len(files), 200):
        r = subprocess.run([luauc, "--null", *files[i:i + 200]], capture_output=True, text=True)
        if r.returncode != 0:
            bad += [line for line in (r.stdout + r.stderr).splitlines() if "Compiled" not in line]
    return bad


BASE_REV = "734059718"  # the commit the read-only baseline assembly was built from


def overlay_baseline(overlay, rev=BASE_REV, base_dir=None):
    """A function rel -> bytes|None giving each overlay file as the baseline assembly
    saw it (None: the file is new since then). From ``base_dir`` (a copy of the
    overlay at the baseline) when given, else from git at ``rev``. Raises
    LaneError when neither can answer: lane edits must never be dropped silently."""
    if base_dir is not None:
        base_dir = Path(base_dir)
        if not base_dir.is_dir():
            raise LaneError(f"--overlay-base {base_dir} is not a folder")
        return lambda rel: (base_dir / rel).read_bytes() if (base_dir / rel).is_file() else None
    top = subprocess.run(["git", "-C", str(overlay), "rev-parse", "--show-toplevel"],
                         capture_output=True, text=True)
    if top.returncode != 0:
        raise LaneError(f"{overlay} is not in a git checkout, so its edits to files the baseline "
                        f"already has cannot be merged; pass --overlay-base DIR (the overlay at {rev}) "
                        "or --no-overlay")
    repo = Path(top.stdout.strip())
    if subprocess.run(["git", "-C", str(repo), "cat-file", "-e", f"{rev}^{{commit}}"],
                      capture_output=True).returncode != 0:
        raise LaneError(f"{repo} lacks the baseline commit {rev}; fetch it or pass --overlay-base DIR")
    prefix = overlay.resolve().relative_to(repo).as_posix()

    def old(rel):
        spec = f"{rev}:{prefix}/{rel}"
        if subprocess.run(["git", "-C", str(repo), "cat-file", "-e", spec], capture_output=True).returncode != 0:
            return None
        r = subprocess.run(["git", "-C", str(repo), "show", spec], capture_output=True)
        if r.returncode != 0:
            raise LaneError(f"git show {spec} failed: {r.stderr.decode(errors='replace').strip()}")
        return r.stdout
    return old


def merge_changed_overlay(overlay, root, rev=BASE_REV, base_dir=None):
    """Bring lane edits to overlay files the baseline already has into the copy.
    build.py copies the overlay before integrate() patches some of those files,
    so the assembled file is a patched old version: three-way merge the lane's
    change (old overlay -> new overlay) into it with git merge-file. A file new
    since the baseline that the assembly nevertheless has, with other content,
    is a conflict too (copy_new_overlay would otherwise skip it silently)."""
    merged, conflicts = [], []
    if not overlay.is_dir():
        return merged, conflicts
    baseline = overlay_baseline(overlay, rev, base_dir)
    for f in sorted(overlay.rglob("*")):
        if not f.is_file():
            continue
        rel = f.relative_to(overlay).as_posix()
        dest = root / rel
        if not dest.is_file():
            continue
        new = f.read_bytes()
        old = baseline(rel)
        if old is None:
            if dest.read_bytes() != new:
                conflicts.append(rel + " (new since the baseline, yet the assembly has another version)")
            continue
        if old == new:
            continue
        work = root.parent / ".overlay-merge"
        work.mkdir(exist_ok=True)
        (work / "old").write_bytes(old)
        (work / "new").write_bytes(new)
        r = subprocess.run(["git", "merge-file", "-p", "-L", "assembled", "-L", "baseline overlay", "-L", "lane overlay",
                            str(dest), str(work / "old"), str(work / "new")], capture_output=True)
        shutil.rmtree(work, ignore_errors=True)
        if r.returncode != 0:
            conflicts.append(rel)
            continue
        dest.write_bytes(r.stdout)
        merged.append(rel)
    return merged, conflicts


def copy_new_overlay(overlay, root):
    """Copy overlay files that ``root`` lacks. Existing files stay as assembled,
    because build.py patches several overlay files after copying them."""
    added = []
    if not overlay.is_dir():
        return added
    for f in sorted(overlay.rglob("*")):
        if f.is_file():
            dest = root / f.relative_to(overlay)
            if not dest.exists():
                dest.parent.mkdir(parents=True, exist_ok=True)
                shutil.copyfile(f, dest)
                added.append(str(f.relative_to(overlay)))
    return added


BASELINE = Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab")
MARKER = ".parity-scratch"


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--src", type=Path, default=BASELINE,
                   help="assembled plugin, read only (default: the original baseline assembly)")
    p.add_argument("--out", type=Path, help="private scratch folder; its design-lab/ is created here")
    p.add_argument("--lanes", type=Path, action="append", default=[],
                   help="a parity/ folder to take lanes from (repeatable; 01's folder is always added)")
    p.add_argument("--overlay", type=Path, action="append", default=[],
                   help="extra overlay folder (repeatable; each --lanes folder's ../overlay is added)")
    p.add_argument("--overlay-base", type=Path,
                   help=f"the overlay as of the baseline assembly ({BASE_REV}), for overlays outside git")
    p.add_argument("--only", default="", help="comma separated lane ids, e.g. 01,05")
    p.add_argument("--analyze", action="store_true", help="compile every Luau file afterwards")
    p.add_argument("--list", action="store_true", help="only list the discovered lanes")
    p.add_argument("--no-overlay", action="store_true",
                   help="skip copying overlay files that the assembled plugin lacks (new lane modules)")
    a = p.parse_args(argv)
    only = {s.strip().zfill(2) for s in a.only.split(",") if s.strip()} or None
    folders = [d.resolve() for d in a.lanes]
    if HERE not in folders:
        folders.append(HERE)
    if a.list:
        for f in discover(folders, only):
            print(f)
        return 0
    if a.out is None:
        p.error("--out is required")
    src = a.src.resolve()
    if not (src / "zeron-plugin.json").is_file():
        p.error(f"{src} is not an assembled plugin")
    out = a.out.resolve()
    root = out / "design-lab"
    if src == root or root in src.parents or src in root.parents or out == src:
        p.error("--out must be outside --src")
    if root.is_symlink():
        p.error(f"{root} is a symlink; choose an empty --out")
    if root.exists():
        if not (root / MARKER).is_file():
            p.error(f"{root} exists and was not made by this loader; choose an empty --out")
        shutil.rmtree(root)
    out.mkdir(parents=True, exist_ok=True)
    # A real copy (symlinks resolved), so nothing a lane writes can reach --src.
    shutil.copytree(src, root, symlinks=False)
    (root / MARKER).write_text("made by design-lab/parity/loader.py\n")
    if not a.no_overlay:
        overlays = [d.parent / "overlay" for d in folders] + [d.resolve() for d in a.overlay]
        seen = set()
        for ov in overlays:
            if ov in seen or not ov.is_dir():
                continue
            seen.add(ov)
            try:
                changed, conflicts = merge_changed_overlay(ov, root, base_dir=a.overlay_base)
            except LaneError as e:
                p.error(str(e))
            if conflicts:
                p.error(f"{ov}: lane edits to {', '.join(conflicts)} conflict with the assembled files")
            if changed:
                print(f"{ov}: merged lane edits into {len(changed)} assembled file(s): {', '.join(changed)}")
            added = copy_new_overlay(ov, root)
            if added:
                print(f"{ov}: added {len(added)} file(s) the assembly lacks: {', '.join(added[:8])}" + (" …" if len(added) > 8 else ""))
    sys.path.insert(0, str(HERE.parent))
    from build import patch
    records = apply_all(root, patch, folder=folders, only=only)
    (out / "parity-applied.json").write_text(json.dumps(records, indent=2) + "\n")
    print(f"applied {len(records)} lane(s) to {root}")
    if a.analyze:
        bad = analyze(root)
        for b in bad:
            print("COMPILE", b)
        if bad:
            return 1
        print("all Luau files compile")
    return 0


if __name__ == "__main__":
    sys.exit(main())
