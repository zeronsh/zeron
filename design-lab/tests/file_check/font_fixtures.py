#!/usr/bin/env python3
"""Lane 26: lane 03's restricted-font fixture as a Luau module.

Writes `return { family, ttf, restricted_family, restricted_ttf, mixed_family,
mixed_ttf, mixed_restricted_ttf, optout_family, optout_ttf, source }`
(base64 TrueType) to the path given, or `return nil` without fontTools.
The fonts come from lane 03's own synthetic_font (tests/p03_integration_test.py)
when that file is in the same checkout (or at FILE_CHECK_P03); otherwise from the same recipe here.
OS/2 fsType 0 is installable, 2 is restricted.

    python3 -B font_fixtures.py OUT.luau
"""
import base64
import importlib.util
import io
import os
from pathlib import Path
import sys

P03 = Path(os.environ.get("FILE_CHECK_P03") or Path(__file__).resolve().parent.parent / "p03_integration_test.py")


def synthetic_font(family, fs_type):
    """The recipe of lane 03's synthetic_font: two glyphs, one OS/2 fsType."""
    from fontTools.fontBuilder import FontBuilder
    from fontTools.pens.ttGlyphPen import TTGlyphPen
    fb = FontBuilder(1000, isTTF=True)
    fb.setupGlyphOrder([".notdef", "A"])
    fb.setupCharacterMap({65: "A"})
    pen = TTGlyphPen(None)
    pen.moveTo((0, 0))
    pen.lineTo((500, 0))
    pen.lineTo((500, 700))
    pen.closePath()
    glyph = pen.glyph()
    fb.setupGlyf({".notdef": glyph, "A": glyph})
    fb.setupHorizontalMetrics({".notdef": (500, 0), "A": (500, 0)})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable({"familyName": family, "styleName": "Regular"})
    fb.setupOS2(usWeightClass=400, fsType=fs_type, sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200)
    fb.setupPost()
    buf = io.BytesIO()
    fb.save(buf)
    return base64.b64encode(buf.getvalue()).decode()


def main():
    out = Path(sys.argv[1])
    make, source = synthetic_font, "lane 26 copy of lane 03's recipe"
    if P03.is_file():
        spec = importlib.util.spec_from_file_location("p03_integration_test", P03)
        mod = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(mod)
        make, source = mod.synthetic_font, "lane 03 tests/p03_integration_test.py"
    try:
        faces = {
            "ttf": make("Synthetic Sans", 0), "restricted_ttf": make("Locked Serif", 2),
            # two faces of one family, one restricted; an installable face a style opts out of
            "mixed_ttf": make("Mixed Sans", 0), "mixed_restricted_ttf": make("Mixed Sans", 2),
            "optout_ttf": make("Opt Sans", 0),
        }
    except ImportError:
        out.write_text("return nil\n")
        print("font fixtures: fontTools missing")
        return
    body = "".join(f'{k} = "{v}", ' for k, v in faces.items())
    out.write_text('return { family = "Synthetic Sans", restricted_family = "Locked Serif", mixed_family = "Mixed Sans", '
                   'optout_family = "Opt Sans", %ssource = "%s" }\n' % (body, source))
    print(f"font fixtures: {source}")


if __name__ == "__main__":
    main()
