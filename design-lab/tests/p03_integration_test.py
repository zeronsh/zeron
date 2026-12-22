#!/usr/bin/env python3
"""Lane 03 with lanes 12, 20 and 26: recovery, packaging and mixed drops
on real modules with a mock host (tests/p03_integration_test.luau).

    python3 -B design-lab/tests/p03_integration_test.py [--src ASSEMBLED] [--plugin APPLIED] [--keep]

Without --plugin, applies lanes 01, 03, 12, 20 and 26 from this tree (lane
01's integration tree has them all) to a private copy of the assembled
plugin. With --plugin, uses an already applied design-lab folder, read only.
No dialogs, no display, no engine. Scratch goes under ~/Documents/dev/tmp.
"""
import argparse
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
DEFAULT_SRC = Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"
LANES = "01,03,09,12,20,26"
# tab/p12_host: lane 12's window services for the media clipboard (lane 03's file session among them),
# which the Shell attaches; the tests boot it as the Shell does and check the assembled Shell attaches it
WINDOW = ["tab/file_session", "tab/media_clipboard", "tab/ext/p20_dom", "tab/p12_host"]
NEEDS = ["engine/pen_check.luau", "engine/pen_project.luau", "engine/file_link.luau"] + [w + ".luau" for w in WINDOW]


def long_string(text):
    n = 1
    while ("]" + "=" * n + "]") in text:
        n += 1
    return "[" + "=" * n + "[\n" + text + "]" + "=" * n + "]"


def synthetic_font(family, fs_type, width=500):
    """A two-glyph TrueType font made here (fontTools), base64. `fs_type` is
    OS/2 embedding: 0 installable, 2 restricted, 4 preview and print.
    `width` changes the glyph, so the same family gets other bytes."""
    import base64
    import io
    from fontTools.fontBuilder import FontBuilder
    from fontTools.pens.ttGlyphPen import TTGlyphPen
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder([".notdef", "A"])
    fb.setupCharacterMap({65: "A"})
    pen = TTGlyphPen(None)
    pen.moveTo((0, 0))
    pen.lineTo((width, 0))
    pen.lineTo((width, 700))
    pen.closePath()
    glyph = pen.glyph()
    fb.setupGlyf({".notdef": glyph, "A": glyph})
    fb.setupHorizontalMetrics({".notdef": (width, 0), "A": (width, 0)})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable({"familyName": family, "styleName": "Regular"})
    fb.setupOS2(usWeightClass=400, fsType=fs_type, sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200)
    fb.setupPost()
    buf = io.BytesIO()
    fb.save(buf)
    return base64.b64encode(buf.getvalue()).decode()


def fonts_table(root):
    """Lane 09's fixtures, when the plugin has engine/type_fonts and fontTools is here."""
    if not (root / "engine/type_fonts.luau").exists():
        print("fonts: no engine/type_fonts in this plugin (lane 09 not applied): font cases skipped")
        return ""
    try:
        ttf = synthetic_font("Synthetic Sans", 0)
        locked = synthetic_font("Locked Serif", 2)
        preview = synthetic_font("Preview Serif", 4)
        changed = synthetic_font("Synthetic Sans", 0, width=640)
    except ImportError:
        print("fonts: fontTools missing: font cases skipped")
        return ""
    return ('\tfonts = { family = "Synthetic Sans", ttf = "%s", restricted_family = "Locked Serif", restricted_ttf = "%s",'
            ' preview_family = "Preview Serif", preview_ttf = "%s", changed_ttf = "%s" },\n'
            % (ttf, locked, preview, changed))


def main():
    p = argparse.ArgumentParser()
    p.add_argument("--src", type=Path, default=DEFAULT_SRC)
    p.add_argument("--plugin", type=Path, help="an applied design-lab folder (read only)")
    p.add_argument("--keep", action="store_true")
    p.add_argument("--overlay-base", type=Path, help="for a tree outside a git checkout: the overlay at the baseline's revision")
    a = p.parse_args()
    base = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
    base.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="p03-integration-", dir=base))
    try:
        if a.plugin:
            shutil.copytree(a.plugin, out / "design-lab", symlinks=True)
        else:
            r = subprocess.run([sys.executable, "-B", str(LAB / "parity/loader.py"), "--src", str(a.src),
                                "--out", str(out), "--only", LANES]
                               + (["--overlay-base", str(a.overlay_base)] if a.overlay_base else []), capture_output=True, text=True)
            print((r.stdout + r.stderr).strip())
            if r.returncode != 0:
                print("FAIL loader")
                return 1
        root = out / "design-lab"
        missing = [n for n in NEEDS if not (root / n).exists()]
        if missing:
            print("SKIP: this plugin lacks " + ", ".join(missing) + f" (needs lanes {LANES} in this tree, or --plugin)")
            return 2
        tests = out / "tests"
        tests.mkdir()
        shutil.copyfile(HERE / "review_support.luau", tests / "review_support.luau")
        shutil.copyfile(HERE / "p03_integration_test.luau", tests / "p03_integration_test.luau")
        with open(tests / "p03_sources.luau", "w") as f:
            f.write("return {\n")
            for w in WINDOW:
                f.write(f'\t["{w}"] = {long_string((root / (w + ".luau")).read_text())},\n')
            f.write(fonts_table(root))
            # the assembled Shell, read only: it must attach tab/p12_host (no test double stands in for it)
            f.write('\tshell_src = %s,\n' % long_string((root / "tab/shell.luau").read_text()))
            # lane 09's store as source, so a test can start a second, cold instance of it (a restart)
            if (root / "engine/type_fonts.luau").exists():
                f.write('\tengine_src = { type_fonts = %s },\n' % long_string((root / "engine/type_fonts.luau").read_text()))
            f.write("}\n")
        r = subprocess.run(["luau", str(tests / "p03_integration_test.luau")], capture_output=True, text=True, cwd=out)
        text = (r.stdout + r.stderr).strip()
        print(text)
        if r.returncode != 0 or "FAIL" in text:
            print("integration tests failed")
            return 1
        print("ALL PASS")
        return 0
    finally:
        if a.keep:
            print("kept", out)
        else:
            shutil.rmtree(out, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
