#!/usr/bin/env python3
"""Lane 02 combined with the lanes it works with (01 hub, 04 camera, 05 selection,
13 components) as lane 01 merged them, plus this checkout's lane 02 files.

    python3 -B design-lab/tests/p02_combined_test.py [--base-ref lab-4b15/01] [--keep]

1. `git archive <base-ref> design-lab` into a private scratch folder, then this
   checkout's lane 02 overlay, patch module and tests over it.
2. That tree's loader applies 01,02,04,05,13 to a copy of the read-only baseline
   assembly; every Luau file must compile.
3. Lane 02's Luau tests run against the combined copy, then the real patched
   Canvas runs under pan_ui's fake `ui` with p02_combined_harness.luau (page
   switches mid-glide, selection per page, first-open view) and lane 05's own
   canvas harness (its page-scoped selection with lane 02's filter).
Scratch goes under ~/Documents/dev/tmp (never /tmp); removed unless --keep.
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
BASE = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"
DEVTMP = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
LANES = "01,02,04,05,13"
MINE = ["overlay/engine/doc_pages.luau", "overlay/engine/page_state.luau", "overlay/engine/ext/p02_pages.luau",
        "overlay/engine/pen.luau", "overlay/tab/page_source.luau", "overlay/tab/page_nav.luau",
        "overlay/tab/page_find.luau", "overlay/tab/ext/p02_pages.luau", "parity/p02_pages.py"]


def run(cmd, cwd=None, timeout=600):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout)
    return r.returncode, (r.stdout + r.stderr).strip()


def fake_ui_copy(root, dest):
    """A copy where every module reading the global `ui` gets pan_ui's fake (as
    lane 05's p05_selection_test.py makes it)."""
    shutil.copytree(root, dest, ignore=shutil.ignore_patterns("*.ttf", "*.otf", "*.png", "*.woff*", "pack"))
    shutil.copy2(HERE / "pan_ui.luau", dest / "pan_ui.luau")
    for f in dest.rglob("*.luau"):
        if f.name.startswith(("pan_", "p05_canvas", "p02_combined")):
            continue
        text = f.read_text()
        if re.search(r"^local ui\b", text, re.M) or not re.search(r"(?<![.\w])ui\b", text):
            continue
        up = os.path.relpath(dest / "pan_ui", f.parent)
        up = up if up.startswith(".") else "./" + up
        f.write_text(f'local ui = require("{up}").ui\n' + text)


# Editor shortcuts the Zeron app's own keymap binds: an app binding takes the key
# before a focused zgx node (zgx docs: only capture_keys stops that), so these never
# reach the editor. Known ones are listed; a new one fails the run.
HOST_KEYS = BASE.parent / "ui/screens/shell/keys.luau"
KNOWN_SHADOWED = {"cmd+f": "Find layers (app: shell.find, no route to plugin tabs)",
                  "cmd+d": "Duplicate (app: shell.dictate, bound where the composer is)"}


def shadowed(shell_text):
    host = {}
    for m in re.finditer(r'\{ id = "([^"]+)", title = "[^"]*", key = "([^"]+)"', HOST_KEYS.read_text()):
        host[m.group(2).lower()] = m.group(1)
    out = {}
    for m in re.finditer(r'label = "([^"]+)", keys = \{ ([^}]*) \}', shell_text):
        keys = [k.strip().strip('"').lower() for k in m.group(2).split(",")]
        mods = [n for n, names in (("cmd", ("ctrl", "cmd")), ("shift", ("shift", "\u21e7")), ("alt", ("alt",))) if any(k in names for k in keys)]
        rest = [k for k in keys if k not in ("ctrl", "cmd", "shift", "\u21e7", "alt")]
        combo = "+".join(mods + rest[-1:])
        if combo in host:
            out[combo] = (m.group(1), host[combo])
    return out


def write_flags(fake):
    wired = 'require("./page_source")' in (fake / "tab/service_source.luau").read_text()
    (fake / "tab/p02_flags.luau").write_text(f"return {{ pages = {'true' if wired else 'false'} }}\n")


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--base-ref", default="lab-4b15/01")
    p.add_argument("--src", type=Path, default=BASE)
    p.add_argument("--keep", action="store_true")
    a = p.parse_args()
    DEVTMP.mkdir(parents=True, exist_ok=True)
    scratch = Path(tempfile.mkdtemp(prefix="p02-combined-", dir=DEVTMP))
    failures = []
    try:
        src = scratch / "src"
        src.mkdir()
        arch = subprocess.run(["git", "-C", str(REPO), "archive", a.base_ref, "design-lab"], capture_output=True, check=True)
        subprocess.run(["tar", "-x", "-C", str(src)], input=arch.stdout, check=True)
        tree = src / "design-lab"
        for rel in MINE:
            shutil.copyfile(LAB / rel, tree / rel)
        for f in HERE.glob("p02_*"):
            shutil.copyfile(f, tree / "tests" / f.name)
        base_sha = run(["git", "-C", str(REPO), "rev-parse", "--short", a.base_ref])[1]
        print(f"base {a.base_ref} {base_sha} + this checkout's lane 02 files")
        out = scratch / "out"
        # the archived overlay has no git: give the loader the overlay the baseline was built from
        obase = scratch / "overlay-base"
        obase.mkdir()
        rev = re.search(r'BASE_REV = "(\w+)"', (tree / "parity/loader.py").read_text())
        cmd = [sys.executable, "-B", str(tree / "parity/loader.py"), "--src", str(a.src), "--out", str(out), "--only", LANES]
        if rev:
            arch = subprocess.run(["git", "-C", str(REPO), "archive", rev.group(1), "design-lab/overlay"],
                                  capture_output=True, check=True)
            subprocess.run(["tar", "-x", "-C", str(obase)], input=arch.stdout, check=True)
            cmd += ["--overlay-base", str(obase / "design-lab/overlay")]
        code, log = run(cmd)
        print("\n".join(line for line in log.splitlines() if line.startswith(("parity", "applied", "skip", "warning"))))
        if code:
            print(log)
            raise SystemExit("loader failed")
        root = out / "design-lab"
        # (an older loader only added overlay files the baseline lacks; this one merges the rest)
        if not rev:
            for rel in MINE:
                if rel.startswith("overlay/"):
                    shutil.copyfile(LAB / rel, root / rel[len("overlay/"):])
        files = sorted(str(f) for f in root.rglob("*.luau"))
        code, log = run(["luau-compile", "--null", *files])
        if code:
            failures.append("compile: " + log[-2000:])
        else:
            print(f"compiled {len(files)} Luau files")
        canvas = (root / "tab/canvas.luau").read_text()
        shell = (root / "tab/shell.luau").read_text()
        if HOST_KEYS.is_file():
            sh = shadowed(shell)
            for combo, (label, app) in sorted(sh.items()):
                print(f"host keymap takes {combo}: editor's {label!r} goes to the app's {app}")
            new = sorted(set(sh) - set(KNOWN_SHADOWED))
            if new:
                failures.append("editor shortcuts newly shadowed by the app keymap: " + ", ".join(new))
        for needle, text, what in (('require("./cam")', canvas, "04 camera"), ("P05.box(", canvas, "05 selection"),
                                   ('require("./page_nav").keep_view(source', shell, "02 keep_view"),
                                   ('require("./page_nav").Panel', shell, "02 pages panel")):
            if needle not in text:
                failures.append(f"missing {what}: {needle}")
        # lane 02's Luau tests on the combined copy
        lay = scratch / "lay"
        (lay / "tests").mkdir(parents=True)
        (lay / "build").mkdir()
        shutil.copytree(root, lay / "build/design-lab", ignore=shutil.ignore_patterns("pack"))
        for f in ("review_support.luau", "p02_service_test.luau", "p02_history_test.luau"):
            shutil.copyfile(tree / "tests" / f, lay / "tests" / f)
        for name in ("p02_service_test", "p02_history_test"):
            code, log = run(["luau", f"tests/{name}.luau"], cwd=lay)
            lines = [line for line in log.splitlines() if not line.startswith("SQL\t")]
            print(f"{name}: " + (lines[-1] if lines else ""))
            if code:
                failures.append(name + ":\n" + "\n".join(lines[-30:]))
        # the real Canvas with 02 + 04 + 05 under the fake ui
        fake = scratch / "fake"
        fake_ui_copy(root, fake)
        for harness in ("p02_combined_harness.luau", "p05_canvas_harness.luau", "p02_first_view_harness.luau"):
            dest = fake / "tab" / harness
            shutil.copy2(tree / "tests" / harness, dest)
            write_flags(fake)
            code, log = run(["luau", str(dest)], cwd=fake)
            print(log if harness.startswith("p02") else (log.splitlines()[-1] if log else ""))
            if code or "FAIL" in log:
                failures.append(f"{harness}:\n{log[-3000:]}")
        # lane 17's build: 01 alone, the same first-view orderings
        out01 = scratch / "out01"
        cmd01 = [c if c != LANES else "01" for c in cmd]
        cmd01[cmd01.index(str(out))] = str(out01)
        code, log = run(cmd01)
        if code:
            failures.append("loader --only 01:\n" + log[-2000:])
        else:
            fake01 = scratch / "fake01"
            fake_ui_copy(out01 / "design-lab", fake01)
            write_flags(fake01)
            dest = fake01 / "tab" / "p02_first_view_harness.luau"
            shutil.copy2(tree / "tests" / "p02_first_view_harness.luau", dest)
            code, log = run(["luau", str(dest)], cwd=fake01)
            # (a comparison: the problems 04 fixes show here, not a gate)
            print("01 alone (comparison, not a gate):\n" + log)
    finally:
        if a.keep:
            print("kept", scratch)
        else:
            shutil.rmtree(scratch, ignore_errors=True)
    if failures:
        print("\nFAILURES:\n  " + "\n  ".join(failures))
        return 1
    print("\np02 combined (01+02+04+05+13): all checks passed")
    return 0


if __name__ == "__main__":
    sys.exit(main())
