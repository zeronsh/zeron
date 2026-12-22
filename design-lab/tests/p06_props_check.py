"""Lane 06's Canvas props contract on an assembled plugin (any subset of lanes with 06, or all of them):
Canvas declares `p06_editor` once, in its props type; the shell passes it once, to Canvas; the canvas's
Escape hook reads it once; with lane 08 applied its own `editor` before `on_preview` is still there; the
analyzer finds no key missing or unknown for p06_editor in canvas or shell, and tab/p06_learn_view.luau has
its Node type. Read-only on the assembly.

    python3 -B design-lab/tests/p06_props_check.py --root ASSEMBLED_PLUGIN [--self-test]

--self-test also runs the checks on private copies with the declaration dropped, doubled, the shell's prop
or the hook dropped, and the view's Node type dropped: each must fail. Copies go under $DEVTMP.
"""
import argparse
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile

SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
PROPS = re.compile(r"^return function\(props: \{.*\}\): Node$", re.M)
DECL = "p06_editor: any?, "
HOOK = 'require("./p06_learn").sheet(props.p06_editor)'
PASS = "\t\t\tp06_editor = ext_ctx, -- (lane 06, 017) whose Learn sheet a free Escape closes\n"
P08 = "editor: any?, on_preview: (() -> ())? }): Node"
NODE = "\ntype Node = any\n"


def analyze(root, rel):
    if not shutil.which("luau-analyze"):
        return None
    r = subprocess.run(["luau-analyze", rel], cwd=root, capture_output=True, text=True, timeout=900)
    return (r.stdout + r.stderr).splitlines()


def problems(root, deep=True):
    """What is wrong with the contract on this assembly: a list of strings, empty when it holds. deep: the
    analyzer too."""
    out = []
    canvas = (root / "tab/canvas.luau").read_text()
    shell = (root / "tab/shell.luau").read_text()
    view = (root / "tab/p06_learn_view.luau").read_text()
    props = PROPS.findall(canvas)
    if len(props) != 1:
        out.append(f"canvas: {len(props)} props types, expected 1")
    else:
        n = props[0].count("p06_editor")
        if n != 1 or props[0].count(DECL) != 1:
            out.append(f"canvas: the props type declares p06_editor {n} times, expected once as `{DECL.strip()}`")
        if "CanvasP08" in canvas and P08 not in props[0]:
            out.append("canvas: lane 08 applied but its `editor` before on_preview is gone")
    if canvas.count("p06_editor") != 2:
        out.append(f"canvas: p06_editor named {canvas.count('p06_editor')} times, expected 2 (the type, the hook)")
    if canvas.count(HOOK) != 1:
        out.append(f"canvas: the Escape hook reads the sheet {canvas.count(HOOK)} times, expected once")
    if shell.count("p06_editor") != 1 or shell.count(PASS) != 1:
        out.append(f"shell: p06_editor named {shell.count('p06_editor')} times, expected once, passed to Canvas")
    else:
        i = shell.index(PASS)
        if shell.rfind("\t\tCanvas {\n", 0, i) < shell.rfind("\n\t\t}", 0, i):
            out.append("shell: p06_editor isn't inside the Canvas { } props")
    if view.count(NODE) != 1 or view.index(NODE) > view.find("\nreturn "):
        out.append("p06_learn_view: no top-level `type Node = any` before its first return")
    if not deep:
        return out
    for rel in ("tab/canvas.luau", "tab/shell.luau"):
        lines = analyze(root, rel)
        if lines is None:
            out.append("luau-analyze missing")
            break
        bad = [ln for ln in lines if "'p06_editor'" in ln]
        if bad:
            out.append(f"luau-analyze {rel}: " + " | ".join(bad))
    lines = analyze(root, "tab/p06_learn_view.luau") or []
    bad = [ln for ln in lines if ln.startswith(("tab/p06_learn_view.luau", "./tab/p06_learn_view.luau"))
           and "Unknown type 'Node'" in ln]
    if bad:
        out.append(f"luau-analyze tab/p06_learn_view.luau: {len(bad)} Unknown type 'Node'")
    return out


def mutated(root, tmp, name, rel, old, new):
    """A private copy of the files the checks read (the rest linked read-only by path), one edit applied."""
    copy = tmp / name
    shutil.copytree(root, copy, ignore=shutil.ignore_patterns("*.ttf", "*.otf", "*.png", "*.woff*", "*.jpg", "*.webp", "pack"))
    f = copy / rel
    text = f.read_text()
    if text.count(old) != 1:
        raise SystemExit(f"self-test {name}: anchor {old!r} found {text.count(old)} times in {rel}")
    f.write_text(text.replace(old, new))
    return copy


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--root", type=Path, required=True)
    p.add_argument("--self-test", action="store_true")
    a = p.parse_args()
    root = a.root.resolve()
    if not (root / "tab/p06_learn.luau").is_file():
        print(f"FAIL lane 06's Learn isn't applied at {root}")
        return 1
    failed = 0
    probs = problems(root)
    for pr in probs:
        print("FAIL " + pr)
    print(("ok   " if not probs else "FAIL ") + f"p06 props contract on {root}")
    failed += bool(probs)
    if a.self_test:
        SCRATCH.mkdir(parents=True, exist_ok=True)
        tmp = Path(tempfile.mkdtemp(prefix="p06-props-", dir=SCRATCH))
        try:
            # (deep: the analyzer's own finding must be among them as well)
            for name, rel, old, new, deep in (
                    ("no-declaration", "tab/canvas.luau", DECL, "", True),
                    ("two-declarations", "tab/canvas.luau", DECL, DECL + DECL, False),
                    ("no-shell-prop", "tab/shell.luau", PASS, "", False),
                    ("no-hook", "tab/canvas.luau", HOOK, "nil", False),
                    ("no-node-type", "tab/p06_learn_view.luau", NODE, "\n", True)):
                got = problems(mutated(root, tmp, name, rel, old, new), deep)
                ok = bool(got) and (not deep or any(g.startswith("luau-analyze") for g in got))
                failed += not ok
                print(("ok   " if ok else "FAIL ") + f"self-test {name}: the checks fail ({' | '.join(got)[:300]})")
                shutil.rmtree(tmp / name)
        finally:
            shutil.rmtree(tmp, ignore_errors=True)
    print(f"p06_props_check: {'FAILED' if failed else 'passed'}")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
