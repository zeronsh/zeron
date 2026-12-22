"""Lane 12's empty-clipboard Ctrl+V through lane 14's library paste, offline.

Assemblies of lane 01's integration with lanes 08, 13 and 14 at given commits (`git archive` copies in
a private scratch folder; other checkouts are only read), lane 14 with lane 08's one-line delta
parity/deltas/p14_canvas_editor.patch, and lane 12:

  control  lane 12 at --base12 (before the fix): tests/p12_libpaste_harness.luau must fail its "fix"
           checks (the fallback paste skips lane 14) and pass its "keep" checks
  cycle    lane 12 at --cycle12 (the first fix, which required lane 14's and lane 08's window code
           from the media clipboard): luau-analyze must report those requires as cycles
  final    lane 12 from this checkout: every check passes; lane 08's two-tab harness too; the
           Shell attaches lane 12's editor hooks; luau-analyze reports no cycle through
           tab/p12_host.luau and none at a media clipboard require other than the two that were
           there before the fix (lane 03's file session; tab/ia_clip, which lane 08's patch makes require
           canvas_p08)
  no14     lane 12 from this checkout, without lane 14: the plain paste, every check passes

Runs the real patched Canvas, lane 01's extension hub, lane 14's Dialogs and library_nav and the
engine's ops under lane 08's fake host: no engine, window, clipboard, browser or dialog.

  python3 -B design-lab/tests/p12_libpaste_test.py [--i01 SHA] [--i08 SHA] [--i13 SHA] [--i14 SHA] [--base12 SHA]
      [--cycle12 SHA] [--keep]
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
REPO = LAB.parent
SRC = Path(os.environ.get("DESIGN_LAB_SRC", Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"))
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
OWN = {
    "08": ["engine/icon_catalog_p08.luau", "engine/icon_sets_p08.luau", "tab/canvas_p08.luau", "tab/ext/p08_shapes.luau",
           "tab/icon_browser_p08.luau", "tab/shape_geom_p08.luau", "tab/shape_props_p08.luau"],
    "12": ["engine/ext/p12_media.luau", "engine/image_crop.luau", "engine/stroke_dash.luau", "tab/ext/p12_media.luau",
           "tab/image_crop_editor.luau", "tab/image_paint.luau", "tab/media_clipboard.luau", "tab/stroke_options.luau",
           "tab/stroke_paint.luau", "tab/p12_host.luau"],
    "13": ["tab/comp_nav.luau", "tab/ext/p13_components.luau", "engine/ext/p13_components.luau"],
    "14": ["engine/linked.luau", "engine/linked_ops.luau", "engine/ext/p14_libraries.luau", "engine/library_files.luau",
           "tab/libraries.luau", "tab/components_all.luau", "tab/ext/p14_libraries.luau", "tab/library_files.luau",
           "tab/library_nav.luau"],
}
FAKE_SKIP = ("pan_", "p08_fake", "p12_libpaste_harness", "p08_twotab_harness")
failures = []


def run(cmd, cwd=None, timeout=900):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout)
    return r.returncode, r.stdout + r.stderr


def archive(sha: str, dest: Path, paths) -> Path:
    dest.mkdir(parents=True)
    a = subprocess.run(["git", "-C", str(REPO), "archive", sha] + paths, capture_output=True, check=True)
    subprocess.run(["tar", "-x", "-C", str(dest)], input=a.stdout, check=True)
    return dest / "design-lab"


def lane_folder(dest: Path, lab: Path, lane: str) -> Path:
    """A --lanes folder: the lane's parity modules with copies of its own overlay files."""
    (dest / "parity").mkdir(parents=True)
    for f in (lab / "parity").glob(f"p{lane}_*.py"):
        shutil.copy2(f, dest / "parity" / f.name)
    for rel in OWN[lane]:
        if (lab / "overlay" / rel).is_file():
            (dest / "overlay" / rel).parent.mkdir(parents=True, exist_ok=True)
            shutil.copy2(lab / "overlay" / rel, dest / "overlay" / rel)
    return dest / "parity"


def assemble(w: Path, name: str, i01: Path, base: Path, lanes) -> Path:
    """Lane 01's integration with lanes 08, 12, 13 and 14 taken out, then `lanes` on top."""
    home = w / f"home-{name}"
    home.mkdir()
    for e in i01.iterdir():
        if e.name not in ("parity", "overlay", "__pycache__", "build", "tests"):
            (home / e.name).symlink_to(e)
    shutil.copytree(i01 / "parity", home / "parity", ignore=shutil.ignore_patterns("__pycache__"))
    shutil.copytree(i01 / "overlay", home / "overlay")
    for lane, own in OWN.items():
        for f in (home / "parity").glob(f"p{lane}_*.py"):
            f.unlink()
        for rel in own:
            (home / "overlay" / rel).unlink(missing_ok=True)
    out = w / f"out-{name}"
    cmd = [sys.executable, "-B", str(home / "parity/loader.py"), "--src", str(SRC), "--out", str(out), "--overlay-base", str(base)]
    for f in lanes:
        cmd += ["--lanes", str(f)]
    code, log = run(cmd)
    shutil.rmtree(home)
    if code:
        raise SystemExit(f"{name}: loader failed\n{log[-3000:]}")
    return out / "design-lab"


def fake_copy(root: Path, fake: Path):
    """Lane 08's fake host in place: modules reading `ui` take the fake's; engine and service modules
    reading `zeron` the fake service's (the window has none). Never writes through a link."""
    for f in ("pan_ui.luau", "p08_fake.luau"):
        shutil.copy2(fake / f, root / f)
    real = root.resolve()
    for f in root.rglob("*.luau"):
        if f.name.startswith(FAKE_SKIP) or f.is_symlink() or not f.resolve().is_relative_to(real):
            continue
        text = f.read_text()
        head = ""
        up = os.path.relpath(root / "p08_fake", f.parent)
        up = up if up.startswith(".") else "./" + up
        if re.search(r"(?<![.\w])ui\b", text) and not re.search(r"^local ui\b", text, re.M):
            head += f'local ui = require("{up}").ui\n'
        window = f.relative_to(root).parts[0] == "tab"
        if not window and re.search(r"(?<![.\w])zeron\b", text) and not re.search(r"^local zeron\b", text, re.M):
            head += f'local zeron = require("{up}").zeron\n'
        if head:
            f.unlink()
            f.write_text(head + text)


def harness(root: Path, fake: Path, name: str, extra=()):
    fake_copy(root, fake)
    shutil.copy2(HERE / "p12_libpaste_harness.luau", root / "tab/p12_libpaste_harness.luau")
    code, out = run(["luau", "tab/p12_libpaste_harness.luau"], cwd=root, timeout=300)
    print(f"--- {name}")
    print(out.strip())
    fix = sum(1 for l in out.splitlines() if l.startswith("FAIL fix"))
    keep = sum(1 for l in out.splitlines() if l.startswith("FAIL keep"))
    for f in extra:
        shutil.copy2(f, root / "tab" / f.name)
        c2, o2 = run(["luau", f"tab/{f.name}"], cwd=root, timeout=300)
        tail = [l for l in o2.splitlines() if l.startswith(("FAIL", "twotab"))]
        print(f"{name} {f.stem}: exit {c2} | " + " | ".join(tail[-4:]))
        if c2:
            failures.append(f"{name} {f.stem}:\n{o2[-2000:]}")
    return code, fix, keep, out


# requires the media clipboard had before lane 14's library paste was routed through it, whose
# cycles (with lane 03's file session and lane 08's ia_clip patch) are older than that fix; the
# Shell's tab/p12_host.luau now provides them too, so no cycle runs through the media clipboard
OLD_CYCLES = {"./file_session", "./ia_clip"}


def cycles(root: Path):
    """(modules required at media clipboard lines luau-analyze reports as cycles, cycle reports naming p12_host)."""
    files = [f for f in ("tab/shell.luau", "tab/media_clipboard.luau", "tab/ext/p12_media.luau", "tab/p12_host.luau") if (root / f).is_file()]
    _, out = run(["luau-analyze", *files], cwd=root, timeout=600)
    src = (root / "tab/media_clipboard.luau").read_text().splitlines()
    sites = set()
    host = []
    for line in out.splitlines():
        if "Cyclic dependencies" not in line:
            continue
        if "p12_host" in line:
            host.append(line)
        m = re.match(r"^(?:.*/)?tab/media_clipboard\.luau\((\d+),", line)
        if m:
            r = re.search(r'require\("([^"]+)"\)', src[int(m.group(1)) - 1])
            sites.add(r.group(1) if r else f"line {m.group(1)}")
    return sites, host


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--i01", default="091d21733")
    ap.add_argument("--i08", default="2a59003c3")
    ap.add_argument("--i13", default="889cc971a")
    ap.add_argument("--i14", default="ea8bb34db")
    ap.add_argument("--base12", default="5cb7fd535", help="lane 12 before the fix (the red control)")
    ap.add_argument("--cycle12", default="ae2822807", help="lane 12's first fix (the analyzer cycle)")
    ap.add_argument("--keep", action="store_true")
    a = ap.parse_args()
    if not (SRC / "tab/canvas.luau").is_file() or not shutil.which("luau"):
        raise SystemExit("needs the read-only assembled baseline and luau")
    SCRATCH.mkdir(parents=True, exist_ok=True)
    w = Path(tempfile.mkdtemp(prefix="p12-libpaste-", dir=SCRATCH))
    try:
        i01 = archive(a.i01, w / "a01", ["design-lab"])
        i08 = archive(a.i08, w / "a08", ["design-lab/parity", "design-lab/overlay", "design-lab/tests/p08_fake.luau",
                                         "design-lab/tests/pan_ui.luau", "design-lab/tests/p08_twotab_harness.luau"])
        i13 = archive(a.i13, w / "a13", ["design-lab/parity", "design-lab/overlay"])
        i14 = archive(a.i14, w / "a14", ["design-lab/parity", "design-lab/overlay"])
        old12 = archive(a.base12, w / "a12", ["design-lab/parity", "design-lab/overlay"])
        cyc12 = archive(a.cycle12, w / "a12c", ["design-lab/parity", "design-lab/overlay"])
        code, log = run(["patch", "-p2", "-d", str(i14), "-i", str(i08 / "parity/deltas/p14_canvas_editor.patch")])
        if code:
            raise SystemExit("lane 14 delta doesn't apply:\n" + log)
        base = archive("734059718", w / "base0", ["design-lab/overlay"]) / "overlay"
        f08 = lane_folder(w / "l08", i08, "08")
        f13 = lane_folder(w / "l13", i13, "13")
        f14 = lane_folder(w / "l14", i14, "14")
        f12old = lane_folder(w / "l12old", old12, "12")
        f12cyc = lane_folder(w / "l12cyc", cyc12, "12")
        f12 = lane_folder(w / "l12", LAB, "12")
        head = subprocess.run(["git", "-C", str(REPO), "rev-parse", "--short", "HEAD"], capture_output=True, text=True).stdout.strip()
        dirty = subprocess.run(["git", "-C", str(REPO), "status", "--porcelain", "--", "design-lab/overlay", "design-lab/parity"],
                               capture_output=True, text=True).stdout.strip()
        print(f"01 {a.i01}, 08 {a.i08}, 13 {a.i13}, 14 {a.i14} + p14_canvas_editor.patch; "
              f"12 control {a.base12}, 12 cycle {a.cycle12}, 12 fix {head}{' + uncommitted overlay/parity changes' if dirty else ''}")
        fake = i08 / "tests"

        root = assemble(w, "control", i01, base, [f08, f13, f14, f12old])
        code, fix, keep, out = harness(root, fake, "control")
        if not (code != 0 and fix > 0 and keep == 0):
            failures.append("control: expected the fix checks to fail and the keep checks to pass\n" + out[-2500:])
        else:
            print(f"RED CONTROL: {fix} fix checks fail before the fix, keep checks pass")
        shutil.rmtree(root.parent)

        root = assemble(w, "cycle", i01, base, [f08, f13, f14, f12cyc])
        sites, _ = cycles(root)
        print(f"cycle: media clipboard requires in cycles: {sorted(sites)}")
        if not {"./libraries", "./canvas_p08"} <= sites:
            failures.append(f"cycle: expected the analyzer to report the libraries and canvas_p08 requires, got {sorted(sites)}")
        else:
            print("RED CONTROL: the first fix's requires of lane 14's and lane 08's window code are cycles")
        shutil.rmtree(root.parent)

        root = assemble(w, "final", i01, base, [f08, f13, f14, f12])
        shell = (root / "tab/shell.luau").read_text()
        if 'ui.on_cleanup(require("./p12_host").attach(ext_ctx))' not in shell:
            failures.append("final: the Shell doesn't attach lane 12's editor hooks")
        media = (root / "tab/media_clipboard.luau").read_text()
        for mod in ("./libraries", "./canvas_p08", "./p12_host", *sorted(OLD_CYCLES)):
            if f'require("{mod}")' in media:
                failures.append(f"final: the media clipboard requires {mod}")
        sites, host = cycles(root)
        print(f"final: media clipboard requires in cycles: {sorted(sites)} (before: {sorted(OLD_CYCLES)}); p12_host cycles: {len(host)}")
        if sites or host:
            failures.append(f"final: cycles {sorted(sites)} {host[:3]}")
        applied = (root.parent / "parity-applied.json").read_text()
        for lane in ("p08_", "p12_", "p13_", "p14_"):
            if lane not in applied:
                failures.append(f"final: {lane} not applied")
        code, fix, keep, out = harness(root, fake, "final", extra=[fake / "p08_twotab_harness.luau"])
        if code or fix or keep:
            failures.append("final:\n" + out[-2500:])
        shutil.rmtree(root.parent)

        root = assemble(w, "no14", i01, base, [f08, f13, f12])
        if "p14_" in (root.parent / "parity-applied.json").read_text():
            failures.append("no14: lane 14 applied")
        code, fix, keep, out = harness(root, fake, "no14")
        if code or fix or keep or "(lane 14 not applied)" not in out:
            failures.append("no14:\n" + out[-2500:])
        shutil.rmtree(root.parent)
    finally:
        if a.keep:
            print("kept", w)
        else:
            shutil.rmtree(w, ignore_errors=True)
    if failures:
        raise SystemExit("FAILED\n" + "\n\n".join(failures))
    print("p12_libpaste_test: ok")


if __name__ == "__main__":
    main()
