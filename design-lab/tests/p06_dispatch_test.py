#!/usr/bin/env python3
"""Shared shortcut and context-menu dispatch, offline (lane 06 for the swarm).

Assembles a private copy with the loader (default lanes 01,02,04,05,06 on the
read-only baseline), makes a second copy where every module that reads the
global `ui` gets tests/pan_ui.luau's fake, and runs tests/p06_dispatch_harness.luau
in it. The harness mounts the real, patched tab/shell.luau and sends synthetic
keys the way the host does (the focused element's on_key first, then its
ancestors'), then opens the canvas context menu. No Zeron process, window or
engine is started.

    python3 design-lab/tests/p06_dispatch_test.py [--only 01,02,04,05,06] [--keep]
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
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))


def run(cmd, cwd=None, timeout=300):
    r = subprocess.run(cmd, cwd=cwd, capture_output=True, text=True, timeout=timeout)
    return r.returncode, r.stdout + r.stderr


def fake_copy(root, fake):
    shutil.copytree(root, fake, ignore=shutil.ignore_patterns("*.ttf", "*.otf", "*.png", "*.woff*", "*.jpg", "*.webp"))
    shutil.copy2(HERE / "pan_ui.luau", fake / "pan_ui.luau")
    for f in fake.rglob("*.luau"):
        if f.name.startswith(("pan_", "p06_dispatch")):
            continue
        text = f.read_text()
        if re.search(r"^local ui\b", text, re.M) or not re.search(r"(?<![.\w])ui\b", text):
            continue
        up = os.path.relpath(fake / "pan_ui", f.parent)
        up = up if up.startswith(".") else "./" + up
        f.write_text(f'local ui = require("{up}").ui\n' + text)
    # @ds (the app's design system) is not in the copy: each module a file
    # requires gets a stub that builds a plain node of its name, reached
    # through a .luaurc alias, so modules that draw with it (lane 06's Learn
    # sheet, lane 25's desk) load here as they do in the app
    names = set()
    for f in fake.rglob("*.luau"):
        names.update(re.findall(r'require\("@ds/([A-Za-z0-9_]+)"\)', f.read_text(errors="replace")))
    stub = fake / "ds_stub"
    stub.mkdir(exist_ok=True)
    for n in sorted(names):
        (stub / f"{n}.luau").write_text(
            "local function make(kind)\n"
            "\treturn setmetatable({}, {\n"
            "\t\t__call = function(_, p) return { kind = kind, props = p or {} } end,\n"
            "\t\t__index = function(_, k) return make(kind .. \".\" .. tostring(k)) end,\n"
            "\t})\n"
            "end\n"
            f'return make("ds:{n}")\n')
    (fake / ".luaurc").write_text('{"aliases": {"ds": "./ds_stub"}}\n')


APP_KEYS = Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/ui/screens/shell/keys.luau")
BROWSER = APP_KEYS.parent.parent / "panel/browser.luau"
CAP = {"ctrl": "cmd", "⌘": "cmd", "cmd": "cmd", "shift": "shift", "⇧": "shift", "alt": "alt", "⌥": "alt", "option": "alt"}


def combo(caps):
    mods, key = set(), None
    for c in caps:
        m = CAP.get(c.lower())
        if m:
            mods.add(m)
        else:
            key = {"−": "-", "–": "-", "＋": "+"}.get(c, c.lower())
    if key is None or "cmd" not in mods:
        return None  # (single keys and Shift+key never meet the app keymap)
    order = [m for m in ("cmd", "shift", "alt") if m in mods]
    return "+".join(order + [{"enter": "enter", "space": "space"}.get(key, key)])


def editor_combos(root):
    """Ctrl combos the editor lists (palette rows' and shortcut rows' keycaps)."""
    out = {}
    for f in sorted((root / "tab").rglob("*.luau")):
        text = f.read_text(errors="replace")
        for m in re.finditer(r'(?:label|title)\s*=\s*"([^"]+)"[^\n]{0,200}?keys\s*=\s*\{([^}]*)\}', text):
            caps = re.findall(r'"((?:\\.|[^"\\])*)"', m.group(2))
            caps = [c.replace("\\\\", "\\") for c in caps]
            c = combo(caps)
            if c:
                out.setdefault(c, m.group(1))
    return out


def app_keymap():
    """The main window's menu shortcuts (combo -> command id), each bound at
    the window's root: zgx resolves them before any node hears the key."""
    out = {}
    if APP_KEYS.is_file():
        text = APP_KEYS.read_text()
        for m in re.finditer(r'\{ id = "([^"]+)", title = "[^"]*", key = "([^"]+)"', text):
            out[m.group(2)] = m.group(1)
        if "shell.session_{i}" in text:
            for i in range(1, 10):
                out[f"cmd+{i}"] = f"shell.session_{i}"
    return out


def browser_keymap():
    """What panel/browser.luau binds as it loads (panel/init.luau requires it
    at load): zoom_command(id, title, "cmd+=", by), held while it is loaded."""
    out = {}
    if BROWSER.is_file():
        for m in re.finditer(r'zoom_command\("([^"]+)",[^\n]*?"(cmd\+[^"]+)"', BROWSER.read_text()):
            out[m.group(2)] = m.group(1)
    return out


def host_precedence(root):
    """Editor Ctrl combos the app keymap takes before a focused plugin node
    (reserved or not). The window's zoom keys are not among them: zgx zooms
    only for a key nothing took (macOS's menu bar aside)."""
    app = {}
    if APP_KEYS.is_file():
        for m in re.finditer(r'\{ id = "([^"]+)", title = "([^"]*)", key = "([^"]+)"([^}]*)\}', APP_KEYS.read_text()):
            scope = "reserved" if "reserved = true" in m.group(4) else ("elsewhere" if "elsewhere = true" in m.group(4) else "app")
            app[m.group(3)] = f"{m.group(1)} ({m.group(2)}, {scope})"
    for c, i in browser_keymap().items():
        app.setdefault(c, f"{i} (panel/browser.luau, while loaded)")
    app.setdefault("cmd++", app.get("cmd+="))
    rows = []
    for c, label in sorted(editor_combos(root).items()):
        if app.get(c):
            rows.append(f"  {c:16} editor: {label:28} app: {app[c]}")
    return rows


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--only", default="01,02,04,05,06")
    p.add_argument("--src", help="baseline assembly (default: the loader's)")
    p.add_argument("--root", type=Path, help="use an assembled design-lab folder instead of assembling")
    p.add_argument("--keep", action="store_true")
    a = p.parse_args()
    if not shutil.which("luau"):
        print("no luau on PATH")
        return 1
    SCRATCH.mkdir(parents=True, exist_ok=True)
    tmp = Path(tempfile.mkdtemp(prefix="p06-dispatch-", dir=SCRATCH))
    try:
        root = a.root
        if root is None:
            cmd = [sys.executable, "-B", str(LAB / "parity/loader.py"), "--out", str(tmp / "asm"), "--only", a.only]
            if a.src:
                cmd += ["--src", a.src]
            code, log = run(cmd)
            if code != 0:
                print(log[-4000:])
                print("p06_dispatch_test: the lanes did not assemble")
                return 1
            root = tmp / "asm/design-lab"
        fake = tmp / "fake"
        fake_copy(root, fake)
        dest = fake / "tab/p06_dispatch_harness.luau"
        shutil.copy2(HERE / "p06_dispatch_harness.luau", dest)
        keymap = "\t".join(f"{c} {i}" for c, i in app_keymap().items())
        browser = "\t".join(f"{c} {i}" for c, i in browser_keymap().items())
        code, out = run(["luau", str(dest), "-a", a.only, keymap, browser], cwd=fake)
        print(out.strip())
        rows = host_precedence(root)
        print("the app keymap takes these before the editor (reported, not failed):")
        print("\n".join(rows) if rows else "  none")
        print(f"p06_dispatch_test: lanes {a.only}: " + ("ok" if code == 0 else "FAILED"))
        return code
    finally:
        if a.keep:
            print("kept", tmp)
        else:
            shutil.rmtree(tmp, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
