#!/usr/bin/env python3
"""Lane 26: assemble the plugin the way build.py does, offline, and compare it
with the parity loader's output.

build.py runs the host build (desktop.build), packs design-assets (pack), builds
the GPU sources (gpu_build) and needs the renders index. None of that is run
here. Instead, the files those steps generate are taken byte for byte from the
read-only baseline assembly: engine/pack, catalog.luau, engine/presets.luau,
engine/local_icons.luau, engine/reference_index.luau, tab/gpu_src,
tab/gpu_index.luau, engine/image_effects.luau and tab/motion's M.stills line.
Every other step is build.py's own code, imported from --src: the pinned vu
archive, the overlay copy, integrate, manifest, generation_guides.integrate
and parity.loader.apply_all with every lane.

Then the parity loader assembles the same checkout from the baseline (all
lanes), and the two trees are compared file by file. The report lists every
difference and the SHA-256 of the file format modules in both trees.

    python3 build_parity.py --src CHECKOUT/design-lab --out SCRATCH [--report FILE]

SCRATCH gets build/design-lab (the emulated build.py output) and
loader/design-lab. Nothing outside SCRATCH is written.
"""
import argparse
import hashlib
import io
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tarfile

BASELINE = (Path(__file__).resolve().parents[2] / "build/design-lab")
VU_REPO = (Path(__file__).resolve().parents[2] / "build/vu")
GENERATED_DIRS = ["engine/pack", "tab/gpu_src"]
GENERATED_FILES = ["catalog.luau", "engine/presets.luau", "engine/local_icons.luau",
                   "engine/reference_index.luau", "tab/gpu_index.luau", "engine/image_effects.luau"]
DESIGN_FILE_MODULES = ["engine/design_file.luau", "engine/design_project.luau", "engine/design_file_check.luau",
               "engine/design_file_deps.luau", "engine/design_file_fidelity.luau", "engine/doc_pages.luau",
               "engine/type_fonts.luau", "engine/file_rules.luau", "engine/code_node.luau", "engine/comp_variants.luau",
               "engine/linked.luau"]
STILLS = re.compile(r"^M\.stills = \{[^\n]*\}", re.M)


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def take_generated(root, baseline):
    """Stand in for pack, gpu_build and the shader index steps."""
    for d in GENERATED_DIRS:
        if (root / d).exists():
            shutil.rmtree(root / d)
        shutil.copytree(baseline / d, root / d)
    for f in GENERATED_FILES:
        shutil.copy2(baseline / f, root / f)
    stills = STILLS.search((baseline / "tab/motion.luau").read_text())
    if not stills:
        raise ValueError("baseline tab/motion.luau has no M.stills line")
    return stills[0]


def build_emulated(src, out, baseline, vu_repo):
    sys.path.insert(0, str(src))
    import build  # build.py from the checkout under test
    import generation_guides
    from parity.loader import apply_all
    root = out / "design-lab"
    if root.exists():
        shutil.rmtree(root)
    archive = subprocess.check_output(["git", "-C", str(vu_repo), "archive", build.VU])
    with tarfile.open(fileobj=io.BytesIO(archive)) as tar:
        tar.extractall(root, filter="data")
    for path in root.glob(".*"):
        shutil.rmtree(path) if path.is_dir() else path.unlink()
    shutil.copytree(src / "overlay", root, dirs_exist_ok=True)
    build.integrate(root)
    build.manifest(root)
    stills = take_generated(root, baseline)
    generation_guides.integrate(root, build.patch)
    build.patch(root, "tab/motion", [("M.stills = {}", stills)])
    log = []
    apply_all(root, build.patch, log=lambda *a: log.append(" ".join(map(str, a))))
    paths = [f for f in root.rglob("*") if f.is_file()]
    size = sum(f.stat().st_size for f in paths)
    if len(paths) > 2000 or size > 50 * 1048576:
        raise ValueError("Plugin exceeds the host's package limits")
    return root, {"vu": build.VU, "files": len(paths), "mib": round(size / 1048576, 2), "lanes": log}


def build_loader(src, out, baseline):
    subprocess.run([sys.executable, "-B", str(src / "parity/loader.py"), "--src", str(baseline),
                    "--out", str(out)], check=True, stdout=subprocess.DEVNULL)
    return out / "design-lab"


def tree(root):
    return {str(p.relative_to(root)): p for p in root.rglob("*") if p.is_file()}


def compare(a, b):
    ta, tb = tree(a), tree(b)
    only_a = sorted(set(ta) - set(tb))
    only_b = sorted(set(tb) - set(ta))
    differ = sorted(k for k in set(ta) & set(tb) if ta[k].read_bytes() != tb[k].read_bytes())
    return {"only_build": only_a, "only_loader": only_b, "differ": differ,
            "same": len(set(ta) & set(tb)) - len(differ)}


def pack_summary(root):
    """Catalog and packed guide contents: counts, hashes, each guide's text."""
    import generation_guides as gg
    catalog = (root / "catalog.luau").read_text()
    rows = catalog.count("\n{") + catalog.startswith("{")
    guides = {}
    for m in gg.ROW.finditer(catalog):
        guides[m[1]] = hashlib.sha256(gg.read_blob(root / "engine/pack", m[2]).encode()).hexdigest()
    blobs = sorted((root / "engine/pack").iterdir())
    whole = hashlib.sha256()
    for f in blobs:
        whole.update(f.name.encode() + b"\0" + sha(f).encode() + b"\n")
    return {"catalog_sha256": sha(root / "catalog.luau"), "catalog_rows": rows,
            "guide_text_sha256": sha(root / "engine/guide_text.luau"),
            "guides": len(guides), "guides_sha256": hashlib.sha256(json.dumps(guides, sort_keys=True).encode()).hexdigest(),
            "pack_files": len(blobs), "pack_sha256": whole.hexdigest(), "_guides": guides}


def links(root, baseline):
    """Symlinks, hard links and inodes shared with the real baseline pack."""
    real = {(st.st_dev, st.st_ino) for st in (p.stat() for p in baseline.rglob("*") if p.is_file())}
    out = {"symlinks": [], "hardlinked": [], "shared_with_baseline": []}
    for p in root.rglob("*"):
        rel = str(p.relative_to(root))
        if p.is_symlink():
            out["symlinks"].append(rel)
            continue
        if p.is_file():
            st = p.lstat()
            if st.st_nlink > 1:
                out["hardlinked"].append(rel)
            if (st.st_dev, st.st_ino) in real:
                out["shared_with_baseline"].append(rel)
    return out


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--src", type=Path, required=True, help="a checkout's design-lab folder")
    p.add_argument("--out", type=Path, required=True, help="private scratch folder")
    p.add_argument("--baseline", type=Path, default=BASELINE)
    p.add_argument("--vu", type=Path, default=VU_REPO)
    p.add_argument("--report", type=Path, help="write the comparison as JSON here")
    p.add_argument("--clock-offset", type=float, default=0,
                   help="shift this process's clock by SECONDS during the build (time.time, time.time_ns), "
                        "to show the output does not depend on when it is built; combine with "
                        "SOURCE_DATE_EPOCH, which fontTools reads instead of the clock")
    p.add_argument("--build-only", action="store_true", help="skip the loader and the comparison")
    args = p.parse_args(argv)
    src, out = args.src.resolve(), args.out.resolve()
    out.mkdir(parents=True, exist_ok=True)
    if args.clock_offset:
        import time
        real, real_ns = time.time, time.time_ns
        time.time = lambda: real() + args.clock_offset
        time.time_ns = lambda: real_ns() + int(args.clock_offset * 1e9)
    built, info = build_emulated(src, out / "build", args.baseline, args.vu)
    if args.build_only:
        digest = hashlib.sha256()
        for rel, path in sorted(tree(built).items()):
            digest.update(rel.encode() + b"\0" + sha(path).encode() + b"\n")
        print(f"build emulation: {info['files']} files, {info['mib']} MiB, tree sha256 {digest.hexdigest()}")
        print(f"build: {built}")
        return
    loaded = build_loader(src, out / "loader", args.baseline)
    diff = compare(built, loaded)
    doc_file = {m: {"build": sha(built / m) if (built / m).is_file() else None,
               "loader": sha(loaded / m) if (loaded / m).is_file() else None} for m in DESIGN_FILE_MODULES}
    head = subprocess.run(["git", "-C", str(src), "rev-parse", "HEAD"], capture_output=True, text=True).stdout.strip()
    packs = {"build": pack_summary(built), "loader": pack_summary(loaded)}
    gb, gl = packs["build"].pop("_guides"), packs["loader"].pop("_guides")
    guide_diff = sorted(k for k in set(gb) | set(gl) if gb.get(k) != gl.get(k))
    linked = {"build": links(built, args.baseline), "loader": links(loaded, args.baseline)}
    report = {"src_head": head, "build": info, "compare": diff, "design_file_modules": doc_file, "packs": packs,
              "guides_differ": guide_diff, "links": linked, "build_dir": str(built), "loader_dir": str(loaded)}
    if args.report:
        args.report.write_text(json.dumps(report, indent=1) + "\n")
    print(f"src {head}")
    print(f"build emulation: {info['files']} files, {info['mib']} MiB, vu {info['vu'][:12]}")
    print(f"same {diff['same']}, differ {len(diff['differ'])}, only build {len(diff['only_build'])}, "
          f"only loader {len(diff['only_loader'])}")
    for k in ("differ", "only_build", "only_loader"):
        for f in diff[k]:
            print(f"  {k}: {f}")
    for m, h in doc_file.items():
        mark = "same" if h["build"] == h["loader"] else "DIFFERENT"
        print(f"  {m}: {mark} {(h['build'] or '-')[:16]} {(h['loader'] or '-')[:16]}")
    for k in packs["build"]:
        a, b = packs["build"][k], packs["loader"][k]
        print(f"  {k}: {'same' if a == b else 'DIFFERENT'} {str(a)[:16]} {str(b)[:16]}")
    print(f"  guides differing: {len(guide_diff)}" + "".join(f"\n    {g}" for g in guide_diff))
    for side, l in linked.items():
        print(f"  {side} links: symlinks {len(l['symlinks'])}, hard links {len(l['hardlinked'])}, "
              f"inodes shared with the baseline {len(l['shared_with_baseline'])}")
    print(f"build: {built}\nloader: {loaded}")


if __name__ == "__main__":
    main()
