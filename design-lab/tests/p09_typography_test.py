"""Lane 09 Typography: assembles a private copy (parity lanes 01 and 09 over
an assembled baseline), checks the patched anchors, builds font fixtures and
runs the lane's Luau tests inside the copy. Run from the repo root:
    python3 -B design-lab/tests/p09_typography_test.py [--src BUILT_PLUGIN] [--keep]
The baseline is only read; the copy goes to $DEVTMP and is removed after.
"""
import argparse
import hashlib
import importlib.util
import io
import os
from pathlib import Path
import random
import re
import shutil
import struct
import subprocess
import sys
import tempfile
import zlib

HERE = Path(__file__).resolve().parent.parent
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
DEFAULT_SRC = (Path(__file__).resolve().parents[1] / "build/design-lab")
LUAU_TESTS = ["type_sfnt_test.luau", "type_fonts_test.luau", "type_draw_test.luau", "type_file_test.luau", "type_ui_test.luau", "type_scope_test.luau", "type_coldstart_test.luau"]
UI_STUBS = {  # last: the window modules against tests/type_ui.luau's fake ui and zeron
    "tab/pointer.luau": 'return { ui = require("../tests/type_ui").ui }\n',
    "zeron.luau": 'return function(_id)\n\treturn require("./tests/type_ui").zeron\nend\n',
}
SMALL_TTF = "fonts/lab/dm-mono-400.ttf"
VARIABLE = [Path("/usr/share/fonts/Adwaita/AdwaitaSans-Regular.ttf")]

failures = []


def check(ok, what):
    print(("ok   " if ok else "FAIL ") + what)
    if not ok:
        failures.append(what)


def luau_str(s):
    if isinstance(s, str):
        s = s.encode("utf-8")
    out = []
    for b in s:
        ch = chr(b)
        if ch == '"' or ch == "\\":
            out.append("\\" + ch)
        elif 32 <= b < 127:
            out.append(ch)
        else:
            out.append("\\%d" % b)
    return '"' + "".join(out) + '"'


def b64(data):
    import base64
    return base64.b64encode(data).decode("ascii")


def raw_deflate(data, level=9, strategy=zlib.Z_DEFAULT_STRATEGY):
    c = zlib.compressobj(level, zlib.DEFLATED, -15, 9, strategy)
    return c.compress(data) + c.flush()


def woff(sfnt, compress=True):
    flavor, num = struct.unpack(">IH", sfnt[:6])
    tables = []
    for i in range(num):
        tag, chk, off, ln = struct.unpack(">4sIII", sfnt[12 + 16 * i:28 + 16 * i])
        tables.append((tag, chk, sfnt[off:off + ln]))
    tables.sort()
    start = 44 + 20 * num
    total = 12 + 16 * num + sum((len(t[2]) + 3) & ~3 for t in tables)
    dirs, data, off = b"", b"", start
    for tag, chk, raw in tables:
        z = zlib.compress(raw, 9) if compress else raw
        if len(z) >= len(raw):
            z = raw
        dirs += struct.pack(">4sIIII", tag, off, len(z), len(raw), chk)
        pad = (-len(z)) % 4
        data += z + b"\0" * pad
        off += len(z) + pad
    header = struct.pack(">4sIIHHIHHIIIII", b"wOFF", flavor, start + len(data), num, 0, total, 1, 0, 0, 0, 0, 0, 0)
    return header + dirs + data


def cff_font(family, weight, italic=False):
    """A small CFF (OpenType .otf) face: a box for every glyph, `family` at `weight`."""
    from fontTools.fontBuilder import FontBuilder
    from fontTools.pens.t2CharStringPen import T2CharStringPen
    style = {400: "Regular", 700: "Bold"}.get(weight, "Regular") + (" Italic" if italic else "")
    glyphs = [".notdef", "space"] + [chr(c) for c in range(ord("A"), ord("Z") + 1)] + [chr(c) for c in range(ord("a"), ord("z") + 1)]
    fb = FontBuilder(1000, isTTF=False)
    fb.setupGlyphOrder(glyphs)
    fb.setupCharacterMap({ord(g): g for g in glyphs if len(g) == 1} | {32: "space"})
    adv = 520 + (weight - 400) // 5
    def box(w):
        pen = T2CharStringPen(w, None)
        if w:
            stem = 60 + (weight - 400) // 4
            pen.moveTo((40, 0)); pen.lineTo((40, 700)); pen.lineTo((40 + stem, 700)); pen.lineTo((40 + stem, 0)); pen.closePath()
        return pen.getCharString()
    charstrings = {g: (box(0) if g == "space" else box(adv)) for g in glyphs}
    ps = (family + "-" + style).replace(" ", "")
    fb.setupCFF(ps, {"FullName": f"{family} {style}"}, charstrings, {})
    fb.setupHorizontalMetrics({g: (250 if g == "space" else adv, 40) for g in glyphs})
    fb.setupHorizontalHeader(ascent=800, descent=-200)
    fb.setupNameTable({"familyName": family, "styleName": style, "psName": ps})
    fb.setupOS2(usWeightClass=weight, fsType=0, sTypoAscender=800, sTypoDescender=-200, usWinAscent=800, usWinDescent=200,
                fsSelection=(0x01 if italic else 0) | (0x20 if weight >= 700 else 0) | (0x40 if weight == 400 and not italic else 0))
    fb.setupPost()
    buf = io.BytesIO()
    fb.save(buf)
    return buf.getvalue()


def fixtures(root):
    from fontTools.ttLib import TTFont, TTCollection
    rng = random.Random(9)
    words = [b"type", b"font", b"axis", b"weight", b"glyph", b"kern", b"serif", b"sans"]
    long_text = b" ".join(rng.choice(words) for _ in range(30000))
    cases = {
        "dynamic": (long_text[:6000], {}),
        "far": (long_text + bytes(rng.getrandbits(8) for _ in range(2000)) + long_text[:40000], {}),
        "fixed": (b"hello hello hello, fixed huffman codes", {"strategy": zlib.Z_FIXED}),
        "stored": (bytes(rng.getrandbits(8) for _ in range(70000)), {"level": 0}),
        "random": (bytes(rng.getrandbits(8) for _ in range(3000)), {}),
        "empty": (b"", {}),
    }
    lines = ["-- generated by p09_typography_test.py", "return {", "\tdeflate = {"]
    for name, (raw, kw) in cases.items():
        z = raw_deflate(raw, **kw)
        lines.append(f"\t\t{name} = {{ raw = {luau_str(b64(raw))}, z = {luau_str(b64(z))} }},")
    lines.append("\t},")
    ttf_path = root / SMALL_TTF
    ttf = ttf_path.read_bytes()
    f = TTFont(str(ttf_path))
    family = f["name"].getDebugName(16) or f["name"].getDebugName(1)
    lines.append(f"\tttf = {luau_str(b64(ttf))},")
    lines.append(f"\tttf_family = {luau_str(family)},")
    lines.append(f"\tttf_weight = {f['OS/2'].usWeightClass},")
    lines.append(f"\twoff = {luau_str(b64(woff(ttf)))},")
    lines.append(f"\twoff_stored = {luau_str(b64(woff(ttf, False)))},")
    buf = io.BytesIO()
    col = TTCollection()
    col.fonts = [TTFont(str(ttf_path)), TTFont(str(ttf_path))]
    col.save(buf)
    lines.append(f"\tttc = {luau_str(b64(buf.getvalue()))},")
    # CFF (.otf) faces named "Brand", unlike DM Mono's bytes, and a collection of them (.otc)
    brand = cff_font("Brand", 400)
    brand_bold = cff_font("Brand", 700)
    lines.append(f"\totf_brand = {luau_str(b64(brand))},")
    lines.append(f"\totf_brand_bold = {luau_str(b64(brand_bold))},")
    buf = io.BytesIO()
    col = TTCollection()
    col.fonts = [TTFont(io.BytesIO(brand)), TTFont(io.BytesIO(brand_bold))]
    col.save(buf)
    lines.append(f"\totc_brand = {luau_str(b64(buf.getvalue()))},")
    # embedding permission (OS/2 fsType): 2 restricted, 0 installable, 8 editable
    def with_fs(data, fs, family):
        t = TTFont(io.BytesIO(data))
        t["OS/2"].fsType = fs
        for rec in t["name"].names:
            if rec.nameID in (1, 4, 16):
                rec.string = family
        out = io.BytesIO()
        t.save(out)
        return out.getvalue()
    locked = with_fs(ttf, 2, "Locked")
    lines.append(f"\tttf_locked = {luau_str(b64(locked))},")
    lines.append(f"\tttf_open = {luau_str(b64(with_fs(ttf, 0, 'Open')))},")
    lines.append(f"\tttf_preview = {luau_str(b64(with_fs(ttf, 4, 'Preview')))},")
    lines.append(f"\tttf_editable = {luau_str(b64(with_fs(ttf, 8, 'Editable')))},")
    lines.append(f"\totf_locked = {luau_str(b64(with_fs(brand, 2, 'Brand')))},")
    buf = io.BytesIO()
    col = TTCollection()
    col.fonts = [TTFont(io.BytesIO(with_fs(brand, 0, "Mixed"))), TTFont(io.BytesIO(with_fs(brand_bold, 2, "Mixed")))]
    col.save(buf)
    lines.append(f"\totc_mixed = {luau_str(b64(buf.getvalue()))},")
    from fontTools.ttLib.tables.DefaultTable import DefaultTable
    # OS/2 edge cases: several usage bits by table version, no table, a truncated one
    def os2_variant(version=None, fs=None, drop=False, raw=None, family="Edge"):
        t = TTFont(io.BytesIO(with_fs(ttf, 0, family)))
        if drop:
            del t["OS/2"]
        elif raw is not None:
            d = DefaultTable("OS/2")
            d.data = raw
            t["OS/2"] = d
        else:
            t["OS/2"].version = version
            t["OS/2"].fsType = fs
        o = io.BytesIO()
        t.save(o)
        return o.getvalue()
    lines.append(f"\tos2_v4_mixed = {luau_str(b64(os2_variant(4, 0x000C, family='Mixed Four')))},")  # 8|4, malformed from v3
    lines.append(f"\tos2_v1_mixed = {luau_str(b64(os2_variant(1, 0x0006, family='Mixed One')))},")  # 4|2, least restrictive
    lines.append(f"\tos2_v4_reserved = {luau_str(b64(os2_variant(4, 0x0001, family='Reserved')))},")
    lines.append(f"\tos2_absent = {luau_str(b64(os2_variant(drop=True, family='No Table')))},")
    lines.append(f"\tos2_short = {luau_str(b64(os2_variant(raw=bytes([0, 4, 1, 144, 0, 5]), family='Short Table')))},")
    # a ~8 MB WOFF-compressed face (a private table of text), for the slice measurement
    from fontTools.ttLib.tables.DefaultTable import DefaultTable
    big = TTFont(io.BytesIO(with_fs(ttf, 0, "Heavy Woff")))
    pad = DefaultTable("zpad")
    pad.data = b" ".join(rng.choice(words) for _ in range(1_300_000))[: 8 * 1024 * 1024]
    big["zpad"] = pad
    out = io.BytesIO()
    big.save(out)
    lines.append(f"\twoff_heavy = {luau_str(b64(woff(out.getvalue())))},")
    var = next((p for p in VARIABLE if p.exists()), None)
    if var:
        vf = TTFont(str(var))
        axes = [a for a in vf["fvar"].axes if not (a.flags & 1)]
        lines.append(f"\tvar = {luau_str(b64(var.read_bytes()))},")
        lines.append("\tvar_axes = { " + ", ".join(f"{a.axisTag} = {{ {a.minValue}, {a.maxValue} }}" for a in axes) + " },")
        lines.append(f"\tvar_instances = {len(vf['fvar'].instances)},")
    lines.append("}")
    (root / "tests").mkdir(exist_ok=True)
    (root / "tests/type_fixtures.luau").write_text("\n".join(lines) + "\n")
    return family, var


def digest(root):
    h = {}
    for p in sorted(root.rglob("*")):
        if p.is_file() and "tests" not in p.relative_to(root).parts:
            h[str(p.relative_to(root))] = hashlib.sha1(p.read_bytes()).hexdigest()
    return h


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--src", type=Path, default=DEFAULT_SRC)
    ap.add_argument("--keep", action="store_true", help="keep the assembled copy")
    args = ap.parse_args()
    SCRATCH.mkdir(parents=True, exist_ok=True)
    out = Path(tempfile.mkdtemp(prefix="p09-typography-", dir=SCRATCH))
    try:
        run = subprocess.run(
            [sys.executable, "-B", str(HERE / "parity/loader.py"), "--src", str(args.src), "--out", str(out),
             "--only", "01,09", "--analyze"],
            capture_output=True, text=True)
        print(run.stdout[-1500:], run.stderr[-1500:])
        check(run.returncode == 0, "loader applies lanes 01 and 09")
        check("all Luau files compile" in run.stdout + run.stderr, "every Luau file compiles")
        root = out / "design-lab"
        read = lambda rel: (root / rel).read_text()
        props, draw = read("tab/props.luau"), read("tab/draw.luau")
        check("TypePanel.family(type_ctx)" in props and "TypePanel.rows(type_ctx)" in props, "props: family picker and typography rows")
        check(props.count('add(sec("Typography"') == 1, "props: one Typography section")
        check("TypeDraw.wanted(t)" in draw, "draw: decorated and justified text drawn by type_draw")
        check("href" in read("engine/scene.luau"), "scene: text href")
        check("fontVariations" in read("engine/edit.luau"), "edit: fontVariations accepted")
        exp = read("engine/export.luau")
        check("font-variation-settings" in exp and "underline line-through" in exp and "font_face_css" in exp, "export: variations, both decorations, @font-face")
        design_file_src = read("engine/design_file.luau")
        check("from_design_file_fonts(doc.fonts)" in design_file_src and "copy(doc.fonts)" not in design_file_src and "apply_optout(design.fonts" in design_file_src, "file: doc.fonts read through TypeFonts, never copied unchecked")
        pp = read("engine/design_project.luau")
        check("export_design_file" in pp and "link_assets" in pp, "file project: fonts bundled and linked")
        check("item.font" in read("tab/project_files.luau"), "project archive: font files")
        check("design_fonts" in read("zeron-plugin.json"), "manifest: design_fonts tool")
        meta = read("engine/type_font_meta.luau")
        check("families" in meta and "wght" in meta, "type_font_meta generated with axes")
        check("p09_typography" in read("tab/parity_ext_index.luau") and "p09_typography" in read("engine/parity_ext_index.luau"), "extension indexes list lane 09")
        bad = [p for p in (root / "engine").rglob("*.luau") if "pcall(require" in p.read_text()] + \
              [p for p in (root / "tab").rglob("type_*.luau") if "pcall(require" in p.read_text()]
        check(not [p for p in bad if "type_" in p.name or "p09" in p.name], "no pcall(require, ...) in lane 09 code")
        mine = list((root / "engine").glob("type_*.luau")) + [root / "engine/ext/p09_typography.luau"]
        check(not [p for p in mine if re.search(r"\bbuffer\.", re.sub(r"--[^\n]*", "", p.read_text()))],
              "no buffer library in service code (the engine's Luau lacks it)")
        # Lane modules are copied even into builds without lane 09, so their
        # element ids must not repeat any id the baseline's windows define.
        idre = re.compile(r'\bid\s*=\s*"([\w-]+)"')
        base_ids = set()
        for p in (Path(args.src) / "tab").rglob("*.luau"):
            base_ids |= set(idre.findall(p.read_text(errors="ignore")))
        clash = sorted({i for p in (root / "tab").glob("type_*.luau") for i in idre.findall(p.read_text())} & base_ids)
        check(not clash, f"lane element ids are not baseline ids {clash or ''}")

        # applying the lane twice changes nothing
        sys.path.insert(0, str(HERE))
        sys.path.insert(0, str(HERE / "parity"))
        from build import patch
        spec = importlib.util.spec_from_file_location("p09_typography", HERE / "parity/p09_typography.py")
        lane = importlib.util.module_from_spec(spec)
        spec.loader.exec_module(lane)
        before = digest(root)
        lane.apply(root, patch)
        check(digest(root) == before, "apply is idempotent")

        family, var = fixtures(root)
        print(f"fixtures: {SMALL_TTF} ({family}), variable: {var or 'none'}")
        for name in LUAU_TESTS + ["type_ui.luau", "type_fakedb.luau", "type_file_shape.luau"]:
            shutil.copy(HERE / "tests" / name, root / "tests" / name)
        for name in LUAU_TESTS:
            if name == "type_ui_test.luau":
                for rel, text in UI_STUBS.items():
                    (root / rel).write_text(text)
            r = subprocess.run(["luau", f"tests/{name}"], cwd=root, capture_output=True, text=True, timeout=300)
            text = r.stdout + r.stderr
            for line in text.splitlines():
                if not line.startswith("ok ") or line.endswith(" s)"):  # (and timings)
                    print("    " + line)
            n_ok = sum(1 for l in text.splitlines() if l.startswith("ok "))
            check(r.returncode == 0 and "all passed" in text, f"{name} ({n_ok} checks)")
    finally:
        if args.keep:
            print("kept", out)
        else:
            shutil.rmtree(out, ignore_errors=True)
    print("p09 typography: " + ("all passed" if not failures else f"{len(failures)} failed"))
    sys.exit(1 if failures else 0)


if __name__ == "__main__":
    main()
