#!/usr/bin/env python3
"""Fails if templates don't work in a packaged Zeron as they do in one run
from its folder: its interface is laid out (`<data>/templates/.zeron`,
`.live`), a template chosen before it starts or while it is open runs, an
edit to the one chosen is watched and runs, and going back is Zeron's own.

  check-packaged-templates.py <folder with the package's `zeron`> [--macos-app]

Run as scripts/check-packaged-opens.py runs it (its functions, and its rules:
no engine, nothing of the person's, no screen). Twice: the package as it is,
and the control, the same without its manifest (its `ui/` as any folder's).
Both must do each step, and say the same of it.
"""

import hashlib
import importlib.util
import os
import re
import shutil
import sys
import tempfile
import time

HERE = os.path.dirname(os.path.abspath(__file__))
spec = importlib.util.spec_from_file_location("opens", os.path.join(HERE, "check-packaged-opens.py"))
opens = importlib.util.module_from_spec(spec)
spec.loader.exec_module(opens)

# Fails as it loads, so what the app says names it (as any broken template).
MARKED = 'error("TEMPLATE RAN {}")\n'


def write(path, text):
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w") as file:
        file.write(text)


def files(root):
    """Each file under `root`, by its path there, and its hash."""
    out = {}
    for folder, _, names in os.walk(root):
        for name in names:
            path = os.path.join(folder, name)
            with open(path, "rb") as file:
                out[os.path.relpath(path, root)] = hashlib.sha256(file.read()).hexdigest()
    return out


def plant(templates, version):
    write(os.path.join(templates, "planted", "app.luau"), MARKED.format(version))
    write(
        os.path.join(templates, "planted", "zeron-template.json"),
        '{ "id": "planted", "name": "Planted", "author": "test", "zeron_version": "0.0.1" }\n',
    )


def choose(templates, name):
    write(os.path.join(templates, ".active"), name)


def steps(binary, root, work, display, macos, wrong):
    """Every step, and what was said of templates in each."""
    home = tempfile.mkdtemp(prefix="home-", dir=work)
    templates = os.path.join(home, "data", "templates")
    marker = "Library/Application Support/zeron" if macos else ".local/share/zeron"
    write(os.path.join(home, marker, "onboarded"), "")
    heard = []

    def run(name, *acts):
        """The app opened; each of `acts` (seconds, what to do, what it must then say)."""
        with opens.Running(binary, work, display, home) as app:
            if not app.waits_for_a_frame():
                wrong.append(f"{name}: no first frame:\n{app.said()[-1500:]}")
                return
            for act, must in acts:
                before = len(app.said())
                act and act()
                ended = time.monotonic() + 20
                while must and must not in app.said()[before if act else 0:] and time.monotonic() < ended:
                    time.sleep(0.2)
                time.sleep(2)
                if must and must not in app.said()[before if act else 0:]:
                    wrong.append(f"{name}: not said in 20 s: {must}")
            if not app.alive():
                wrong.append(f"{name}: it ended")
            said = app.said()
        if any(act for act, _ in acts) or name != "at rest":
            pass
        elif "template changed" in said:
            wrong.append(f"{name}: it said the template changed")
        lines = [line for line in said.splitlines() if "notice:" in line or "TEMPLATE RAN" in line]
        heard.append((name, sorted({re.sub(r"^.*?(notice:|TEMPLATE RAN)", r"\1", line).strip() for line in lines})))

    run("at rest", (None, None))
    ui, live = files(os.path.join(root, "ui")), files(os.path.join(templates, ".live"))
    if "app.luau" not in live:
        wrong.append("at rest: .live isn't laid out")
    if "zgx.json" in live:
        wrong.append("at rest: .live has the interface's zgx.json")
    other = [rel for rel in live if rel in ui and live[rel] != ui[rel]]
    if other:
        wrong.append(f"at rest: .live differs from the interface: {other[:5]}")
    # An official template, as it ships: its record of what it was made from.
    base = [rel for rel in ui if rel.startswith("templates/") and rel.endswith(".base.json")]
    if not base:
        wrong.append("the package carries no official template's .base.json")
    for rel in base:
        kept = files(templates).get(rel.removeprefix("templates/"))
        if kept != ui[rel]:
            wrong.append(f"at rest: {rel} isn't installed as it ships")
    plant(templates, 1)
    run("chosen while open", (lambda: choose(templates, "planted"), "TEMPLATE RAN 1"))
    run(
        "chosen before it starts, then edited",
        (None, "TEMPLATE RAN 1"),
        (lambda: plant(templates, 2), "TEMPLATE RAN 2"),
    )
    choose(templates, "zeron")
    run("Zeron's own again", (None, None))
    if heard and any("TEMPLATE RAN" in line for line in heard[-1][1]):
        wrong.append("Zeron's own again: the template ran")
    heard.append(("laid out", [f"{len(live)} files", hashlib.sha256(repr(sorted(live.items())).encode()).hexdigest()[:12]]))
    return heard


def main() -> int:
    macos = "--macos-app" in sys.argv
    package = [arg for arg in sys.argv[1:] if not arg.startswith("--")][0]
    work = tempfile.mkdtemp(prefix="zeron-templates-")
    screen = display = None
    wrong = []
    try:
        if not macos:
            screen, display = opens.screen()
        heard = {}
        for arm in ("package", "folder"):
            at = os.path.join(work, arm)
            os.makedirs(at)
            copy, binary, root = opens.copied(package, at, macos)
            manifest = os.path.join(root, "manifest.json")
            if arm == "package" and not os.path.exists(manifest):
                print(f"{package}: no manifest.json: nothing to compare", file=sys.stderr)
                return 1
            if arm == "folder":
                os.remove(manifest)
            found = []
            heard[arm] = steps(binary, root, at, display, macos, found)
            wrong += [f"{arm}: {what}" for what in found]
        if heard["package"] != heard["folder"]:
            wrong.append(f"they say different things:\n  package {heard['package']}\n  folder  {heard['folder']}")
        for name, said in heard["package"]:
            print(f"{package}: {name}: {said}")
        for what in wrong:
            print(f"{package}: {what}", file=sys.stderr)
        print(f"{package}: {len(wrong)} wrong")
        return 1 if wrong else 0
    finally:
        if screen:
            opens.end(screen)
        shutil.rmtree(work, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
