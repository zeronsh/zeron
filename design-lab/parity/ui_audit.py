#!/usr/bin/env python3
"""UI consistency and accessibility audit of what the parity lanes add.

Compares an assembled plugin against the baseline assembly and checks only
new files and new lines, so existing code does not drown the report:

  error  icon-only button without an accessible label (Kit.icon_btn / ui.button without label)
  error  a symbol typed as UI text (middle dot, bullet, arrows, check marks, multiplication sign)
  error  a new rail or top bar button (the toolbar stays compact: use palette, inspector, menus)
  error  the same element id defined in two files
  error  a palette key combo claimed twice, or one the editor already binds
  warn   a hard-coded colour in tab/ code (use L tokens so both themes work)
  warn   text smaller than 11

    python3 -B design-lab/parity/ui_audit.py --root PLUGIN [--base BASELINE] [--json OUT]
"""
import argparse
from collections import defaultdict
import json
from pathlib import Path
import re
import sys

BASELINE = Path("/home/user/Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab")
SYMBOLS = "·•→←↑↓✓✔✕✗×"
BOUND = {
    "ctrl+p", "ctrl+f", "?", "ctrl+z", "ctrl+shift+z", "ctrl+enter", "shift+space", "v", "r", "o", "l", "p", "t", "f", "h",
    "space", "ctrl+c", "ctrl+x", "ctrl+v", "ctrl+d", "ctrl+g", "ctrl+a", "alt+ctrl+g", "a+shift", "del", "[", "]",
    "ctrl+0", "1+shift", "2+shift", "c", "esc", "alt",
}
SKIP_COLOURS = ("tab/look.luau", "tab/gpu", "tab/icon_paths.luau", "engine/", "tab/draw.luau", "tab/sel_colors.luau")
UI_STRING = re.compile(r'(?:ui\.text\s*\{\s*|Kit\.text\(\s*L\s*,\s*|label\s*=\s*|title\s*=\s*|tip\s*=\s*)"([^"\n]*)"')
KEYS = re.compile(r"keys\s*=\s*\{([^}]*)\}")
IDS = re.compile(r'\bid\s*=\s*"([A-Za-z][\w-]{2,})"')
COLOUR = re.compile(r'\b(?:color|bg|border_color|fill)\s*=\s*"#[0-9a-fA-F]{6,8}"')
SMALL = re.compile(r"text_size\s*=\s*(\d+(?:\.\d+)?)")
RAIL = re.compile(r"\brail_btn\s*\(|\btop_btn\s*\(")


def combo(raw):
    parts = [p.strip().strip('"').lower() for p in raw.split(",") if p.strip()]
    parts = ["shift" if p == "⇧" else p for p in parts]
    return "+".join(sorted(parts))


def call_span(text, start):
    """The text of a call or table starting at an opening bracket."""
    depth = 0
    for i in range(start, min(len(text), start + 4000)):
        c = text[i]
        if c in "({":
            depth += 1
        elif c in ")}":
            depth -= 1
            if depth == 0:
                return text[start:i + 1]
    return text[start:start + 4000]


def new_lines(text, base_text):
    if base_text is None:
        return set(range(1, text.count("\n") + 2))
    old = set(base_text.splitlines())
    return {i for i, line in enumerate(text.splitlines(), 1) if line not in old}


def audit(root, base=BASELINE):
    root, base = Path(root), Path(base)
    findings = []
    ids = defaultdict(set)
    combos = defaultdict(list)

    def add(level, rel, line, msg):
        findings.append(dict(level=level, file=rel, line=line, message=msg))

    for f in sorted(root.rglob("*.luau")):
        rel = f.relative_to(root).as_posix()
        if "/pack/" in rel or rel.startswith("engine/pack") or rel.endswith("parity_ext_index.luau"):
            continue
        text = f.read_text()
        b = base / rel
        base_text = b.read_text() if b.is_file() else None
        fresh = new_lines(text, base_text)
        for m in IDS.finditer(text):
            line = text[text.rfind("\n", 0, m.start()) + 1:text.find("\n", m.end())]
            # element ids live in tab/ UI; page refs and data records ({ id, name }) are not elements
            if rel.startswith("tab/") and "plugin =" not in line and "name =" not in line:
                ids[m.group(1)].add(rel)
        if not fresh:
            continue

        def line_of(pos):
            return text.count("\n", 0, pos) + 1

        for m in re.finditer(r"Kit\.icon_btn\s*\(|ui\.button\s*\{", text):
            ln = line_of(m.start())
            if ln not in fresh:
                continue
            span = call_span(text, m.end() - 1)
            if not re.search(r"\blabel\s*=", span):
                add("error", rel, ln, "button without label (accessible name and tooltip)")
        for m in UI_STRING.finditer(text):
            ln = line_of(m.start())
            if ln in fresh and any(s in m.group(1) for s in SYMBOLS):
                add("error", rel, ln, f"symbol typed as UI text: {m.group(1)!r}")
        for m in RAIL.finditer(text):
            ln = line_of(m.start())
            if ln in fresh and rel == "tab/shell.luau":
                add("error", rel, ln, "new rail or top bar button; use the inspector, palette or a menu")
        for m in KEYS.finditer(text):
            ln = line_of(m.start())
            if ln in fresh and rel != "tab/shell.luau":
                combos[combo(m.group(1))].append(f"{rel}:{ln}")
        if rel.startswith("tab/") and not rel.startswith(SKIP_COLOURS):
            for m in COLOUR.finditer(text):
                ln = line_of(m.start())
                if ln in fresh and "#00000000" not in m.group(0):
                    add("warn", rel, ln, f"hard-coded colour {m.group(0)}; use an L token")
        for m in SMALL.finditer(text):
            ln = line_of(m.start())
            if ln in fresh and float(m.group(1)) < 11:
                add("warn", rel, ln, f"text_size {m.group(1)} is below 11")

    base_ids = defaultdict(set)
    if base.is_dir():
        for f in base.rglob("*.luau"):
            rel = f.relative_to(base).as_posix()
            btext = f.read_text()
            for m in IDS.finditer(btext):
                line = btext[btext.rfind("\n", 0, m.start()) + 1:btext.find("\n", m.end())]
                if rel.startswith("tab/") and "plugin =" not in line and "name =" not in line:
                    base_ids[m.group(1)].add(rel)
    for name, files in sorted(ids.items()):
        extra = files - base_ids.get(name, set())
        if extra and len(files) > 1:
            others = sorted(files - {sorted(extra)[0]})
            add("error", sorted(extra)[0], 0, f"element id {name!r} also defined in {', '.join(others)}")
    for c, where in sorted(combos.items()):
        if not c:
            continue
        if c in BOUND:
            add("error", where[0].split(":")[0], int(where[0].split(":")[1]), f"keys {c} are bound by the editor")
        if len(where) > 1:
            add("error", where[1].split(":")[0], int(where[1].split(":")[1]), f"keys {c} also claimed at {where[0]}")
    return findings


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    p.add_argument("--root", type=Path, required=True)
    p.add_argument("--base", type=Path, default=BASELINE)
    p.add_argument("--json", type=Path)
    a = p.parse_args(argv)
    findings = audit(a.root, a.base)
    for f in findings:
        print(f"{f['level']:5} {f['file']}:{f['line']}  {f['message']}")
    errors = sum(f["level"] == "error" for f in findings)
    print(f"{errors} errors, {len(findings) - errors} warnings")
    if a.json:
        a.json.write_text(json.dumps(findings, indent=2) + "\n")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
