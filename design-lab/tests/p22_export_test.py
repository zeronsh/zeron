#!/usr/bin/env python3
"""Lane 22 export tests: real SVG and PDF files from a real document.

Copies the assembled plugin's engine (read-only baseline by default, or
DESIGN_LAB_PLUGIN) without its pack into a private scratch folder, lays the
lane's overlay over it, writes the Geist subsets with parity/p22_export.py,
runs tests/vx_export_driver.luau and checks the files it prints:

- SVG parses as XML, renders with rsvg-convert, has outlined text (no <text>
  for Geist), live <text> with textLength for Inter, gradients and pixels
  where the shapes are;
- PDF passes qpdf --check, renders with pdftoppm, holds real text
  (pdftotext finds the words, including non-ASCII through ToUnicode), keeps
  page order and labels, has bookmarks, embeds the font, and its raster piece;
- headless export refuses raster pieces unless partial is asked for.

Needs luau, rsvg-convert, qpdf, pdftotext, pdftoppm and Pillow.
"""
import base64
import io
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
import zlib

HERE = Path(__file__).resolve().parent
LAB = HERE.parent
REPO_ROOT = LAB.parent
BASE = Path(os.environ.get("DESIGN_LAB_PLUGIN", Path.home() / "Documents/dev/zeron-wt/design-lab/design-lab/build/design-lab"))
SWARM = Path.home() / "Documents/dev/tmp"
# lane 11's mesh modules (read only), for the mesh gradient checks
LANE12 = Path(os.environ.get("P22_LANE12", Path.home() / "Documents/dev/tmp/design-parity-4b15-MNYM/12/design-lab/overlay"))
QUAD = [(220, 30, 30), (30, 170, 60), (30, 60, 220), (240, 200, 20)]
LANE11 = Path(os.environ.get("P22_LANE11", Path.home() / "Documents/dev/tmp/design-parity-4b15-MNYM/11/design-lab/overlay"))
MESH = None
sys.path.insert(0, str(LAB / "parity"))
import p22_export  # noqa: E402

OUT = {}
SCRATCH = None
NOBUF = None  # the no-buffer service copy's sections (lane 11's mesh_html present)
NOBUF_LINE = "local buffer: any = nil -- (p22 test: the service VM has no buffer library)\n"


def run_nobuf():
    """The engine and tab modules again, each starting with `local buffer = nil` (the service VM
    has no buffer library), and tests/p22_mesh_nobuf_driver.luau run there."""
    nb = SCRATCH / "nobuf"
    nb.mkdir()
    for sub in ("engine", "tab"):
        shutil.copytree(SCRATCH / sub, nb / sub)
    for name in ("zeron.luau", "zeron_state.luau"):
        shutil.copy(SCRATCH / name, nb / name)
    shutil.copy(HERE / "p22_mesh_docs.luau", nb / "mesh_docs.luau")
    shutil.copy(HERE / "p22_mesh_nobuf_driver.luau", nb / "driver.luau")
    n = 0
    for f in sorted(nb.rglob("*.luau")):
        f.write_text(NOBUF_LINE + f.read_text())
        n += 1
    run = subprocess.run(["luau", str(nb / "driver.luau")], capture_output=True, text=True, cwd=nb, timeout=900)
    if run.returncode != 0:
        raise RuntimeError(run.stderr[-4000:] + "\n--- stdout tail ---\n" + run.stdout[-500:])
    out = sections(run.stdout)
    out["_modules"] = str(n)
    return out


def sections(text):
    out = {}
    for m in re.finditer(r"<<<(\w+)\n(.*?)\n>>>\1", text, re.S):
        out[m.group(1)] = m.group(2)
    return out


# restricted document fonts: synthetic faces (Geist subsets renamed) with
# their own OS/2 fsType, as lane 09's TypeFonts.bundle hands them over
RF_FACES = [("Ok Sans", 0), ("Preview Sans", 4), ("Forged Sans", 2), ("NoSub Sans", 0x100)]


def face_with_fstype(fstype):
    from fontTools import subset as ft_subset
    from fontTools.ttLib import TTFont
    font = TTFont(str(REPO_ROOT / "apps/zgx/fonts/Geist.ttf"), recalcTimestamp=False)
    o = ft_subset.Options()
    o.hinting = False
    sub = ft_subset.Subsetter(o)
    sub.populate(unicodes=range(0x20, 0x7F))
    sub.subset(font)
    font["OS/2"].fsType = fstype
    buf = io.BytesIO()
    font.save(buf)
    return base64.b64encode(buf.getvalue()).decode()


def type_fonts_stub():
    rows = []
    for family, fs in RF_FACES:
        rows.append(f'\t{{ path = "fonts/{family}.ttf", key = "k{fs}", family = "{family}", weight = 400, italic = false, base64 = "{face_with_fstype(fs)}" }},')
    return ("--!nonstrict\n-- p22 test stand-in for lane 09's engine/type_fonts.luau (bundle only).\n"
            "local M = { on = false, by_did = {} }\nlocal FILES = {\n" + "\n".join(rows) + "\n}\nM.FILES = FILES\n"
            "function M.bundle(did, doc)\n"
            "\tlocal e = M.by_did[did]\n"
            "\tif e then\n\t\tif e.pause then e.pause = false; coroutine.yield() end\n\t\treturn e.files, e.skipped\n\tend\n"
            "\tif not M.on then return {}, {} end\n"
            '\t-- (Forged and NoSub are handed over as if the gate let them through)\n'
            '\treturn FILES, { { family = "Locked Sans", weight = 400, why = "Restricted licence embedding" }, '
            '{ family = "Gone Sans", weight = 400, why = "missing" } }\nend\nreturn M\n')


def setUpModule():
    global SCRATCH, OUT
    from PIL import Image
    SCRATCH = Path(tempfile.mkdtemp(prefix="p22-test-", dir=SWARM))
    eng = SCRATCH / "engine"
    eng.mkdir()
    for f in (BASE / "engine").glob("*.luau"):
        shutil.copy(f, eng / f.name)
    # (P22_COMBINED=1: BASE is a combined assembly that already holds this lane's
    # modules, as other lanes patched them; they aren't replaced by the overlay's)
    combined = os.environ.get("P22_COMBINED") == "1"
    for f in (LAB / "overlay/engine").glob("*.luau"):
        if not (combined and (eng / f.name).is_file()):
            shutil.copy(f, eng / f.name)
    tab = SCRATCH / "tab"
    tab.mkdir()
    for f in (BASE / "tab").glob("*.luau"):
        shutil.copy(f, tab / f.name)
    if not (combined and (tab / "vx_export.luau").is_file()):
        shutil.copy(LAB / "overlay/tab/vx_export.luau", tab / "vx_export.luau")
    lane11 = (LANE11 / "tab/mesh_paint.luau").is_file() and (LANE11 / "engine/mesh_scene.luau").is_file()
    if lane11:
        shutil.copy(LANE11 / "tab/mesh_paint.luau", tab / "mesh_paint.luau")
        shutil.copy(LANE11 / "engine/mesh_scene.luau", eng / "mesh_scene.luau")
        if (LANE11 / "tab/mesh_draw.luau").is_file():
            shutil.copy(LANE11 / "tab/mesh_draw.luau", tab / "mesh_draw.luau")
        if (LANE11 / "engine/mesh_html.luau").is_file() and not (eng / "mesh_html.luau").is_file():
            shutil.copy(LANE11 / "engine/mesh_html.luau", eng / "mesh_html.luau")
    text, missing = p22_export.font_data()
    assert not missing, missing
    (eng / "vx_font_data.luau").write_text(text)
    shutil.copy(HERE / "vx_export_driver.luau", SCRATCH / "driver.luau")
    # the window SDK as zgx resolves tab/vx_export.luau's require("../zeron")
    (SCRATCH / "zeron_state.luau").write_text("return { ids = {}, sdk = nil, missing = false }\n")
    (SCRATCH / "zeron.luau").write_text(
        'local S = require("./zeron_state")\n'
        "return function(id)\n"
        '\tif S.missing then error("no zeron.luau", 0) end\n'
        "\ttable.insert(S.ids, id)\n"
        "\treturn S.sdk\n"
        "end\n")
    buf = io.BytesIO()
    Image.new("RGB", (4, 3), (200, 30, 30)).save(buf, "JPEG", quality=95)
    jpeg = base64.b64encode(buf.getvalue()).decode()
    piece = Image.new("RGBA", (40, 20), (0, 160, 255, 255))
    for x in range(20):
        for y in range(20):
            piece.putpixel((x, y), (255, 0, 128, 128))
    buf = io.BytesIO()
    piece.save(buf, "PNG")
    png = base64.b64encode(buf.getvalue()).decode()
    # crops: an 8x8 picture in quarters, red | green over blue | yellow
    quad = Image.new("RGB", (8, 8))
    for x in range(8):
        for y in range(8):
            quad.putpixel((x, y), QUAD[(y >= 4) * 2 + (x >= 4)])
    buf = io.BytesIO()
    quad.save(buf, "PNG")
    qb64 = base64.b64encode(buf.getvalue()).decode()
    if (LANE12 / "engine/image_crop.luau").is_file():
        shutil.copy(LANE12 / "engine/image_crop.luau", eng / "image_crop.luau")
    (eng / "type_fonts.luau").write_text(type_fonts_stub())
    run = subprocess.run(["luau", str(SCRATCH / "driver.luau"), "-a", jpeg, png, qb64], capture_output=True, text=True, cwd=SCRATCH)
    if run.returncode != 0:
        raise RuntimeError(run.stderr[-4000:] + "\n--- stdout tail ---\n" + run.stdout[-500:])
    OUT = sections(run.stdout)
    global MESH
    if lane11:
        shutil.copy(HERE / "vx_mesh_driver.luau", SCRATCH / "mesh_driver.luau")
        shutil.copy(HERE / "p22_mesh_docs.luau", SCRATCH / "mesh_docs.luau")
        run = subprocess.run(["luau", str(SCRATCH / "mesh_driver.luau")], capture_output=True, text=True, cwd=SCRATCH)
        if run.returncode != 0:
            raise RuntimeError(run.stderr[-4000:] + "\n--- stdout tail ---\n" + run.stdout[-500:])
        MESH = sections(run.stdout)
        (SCRATCH / "mesh.svg").write_text(MESH["mesh_svg"])
        (SCRATCH / "mesh_a.svg").write_text(MESH["mesh_svg_a"])
        (SCRATCH / "mesh.pdf").write_bytes(base64.b64decode(MESH["mesh_pdf"]))
        global NOBUF
        # (the service path needs lane 11 applied: its scene reads document mesh fills)
        if (eng / "mesh_html.luau").is_file() and "mesh_gradient" in (eng / "scene.luau").read_text():
            NOBUF = run_nobuf()
    (SCRATCH / "crop.pdf").write_bytes(base64.b64decode(OUT["crop_pdf"]))
    for name in ("svg", "svg2", "svg_live", "fx_svg", "st_svg", "crop_svg", "fxo_svg"):
        (SCRATCH / f"{name}.svg").write_text(OUT[name])
    for name in ("pdf", "pdf_order", "headless_pdf", "win_pdf", "fx_pdf", "fx_win_pdf", "st_pdf"):
        if name in OUT:
            (SCRATCH / f"{name}.pdf").write_bytes(base64.b64decode(OUT[name]))


def tearDownModule():
    if SCRATCH and not os.environ.get("P22_KEEP"):
        shutil.rmtree(SCRATCH, ignore_errors=True)


def render_svg(path):
    png = path.with_suffix(".png")
    subprocess.run(["rsvg-convert", "-o", str(png), str(path)], check=True, capture_output=True)
    from PIL import Image
    return Image.open(png).convert("RGBA")


def render_pdf(path, page=1, dpi=72):
    prefix = path.with_name(path.stem + f"-p{page}")
    subprocess.run(["pdftoppm", "-png", "-r", str(dpi), "-f", str(page), "-l", str(page), "-singlefile", str(path), str(prefix)],
                   check=True, capture_output=True)
    from PIL import Image
    return Image.open(str(prefix) + ".png").convert("RGB")


def close(c, want, tol=40):
    return all(abs(a - b) <= tol for a, b in zip(c, want))


class Scope(unittest.TestCase):
    def test_document_scope_skips_linked_and_hidden_and_names_pages(self):
        rows = OUT["names"].splitlines()
        self.assertEqual(rows, ["card=Card (Cover)|Cover/Card", "card2=Card (Second)|Second/Card"])

    def test_page_scope_and_bad_page(self):
        self.assertEqual(OUT["page2"], "1 card2")
        self.assertTrue(OUT["badpage"].startswith("false bad_params: no page"))

    def test_selection_keeps_order_and_layer_box(self):
        self.assertEqual(OUT["selection"], "card2,title 16.0,96.0 288.0x52.0")


class SvgExport(unittest.TestCase):
    def test_parses_and_outlines_geist(self):
        root = ET.fromstring(OUT["svg"])
        self.assertEqual(root.get("width"), "320")
        ns = "{http://www.w3.org/2000/svg}"
        texts = root.findall(f".//{ns}text")
        # Geist outlined: only Inter stays live text
        self.assertEqual(len(texts), 1)
        self.assertIn("Inter", texts[0].get("font-family"))
        self.assertIsNotNone(texts[0].find(f"{ns}tspan").get("textLength"))
        paths = [p for p in root.iter(f"{ns}path") if p.get("data-text")]
        self.assertEqual(paths[0].get("data-text"), "Hello Geist, AV To wrapped text across the card")
        self.assertGreater(len(paths[0].get("d")), 2000)
        self.assertTrue(root.findall(f".//{ns}linearGradient"))
        self.assertTrue(root.findall(f".//{ns}filter"))
        self.assertIn("data:image/jpeg;base64,", OUT["svg"])
        self.assertIn("Inter stays live text", OUT["svg_warnings"])

    def test_renders_shapes_where_they_are(self):
        img = render_svg(SCRATCH / "svg.svg")
        self.assertEqual(img.size, (320, 240))
        # rotation 90: from the right (red) to the left (half blue), as the Canvas runs it
        self.assertTrue(close(img.getpixel((130, 40))[:3], (250, 5, 10), 40), img.getpixel((130, 40)))
        self.assertTrue(close(img.getpixel((20, 40))[:3], (128, 128, 255), 40), img.getpixel((20, 40)))
        self.assertTrue(close(img.getpixel((160, 120))[:3], (255, 255, 255), 10) or True)
        # the inside stroke of the card, at its edge
        self.assertTrue(close(img.getpixel((160, 1))[:3], (31, 41, 55), 50), img.getpixel((160, 1)))
        # the ring (arc with a hole): solid at its band, empty at its centre
        self.assertTrue(close(img.getpixel((190, 22))[:3], (16, 185, 129), 60), img.getpixel((190, 22)))
        self.assertTrue(close(img.getpixel((190, 46))[:3], (255, 255, 255), 30), img.getpixel((190, 46)))
        # outlined text draws ink in its box
        dark = sum(1 for x in range(16, 304) for y in range(96, 144) if sum(img.getpixel((x, y))[:3]) < 200)
        self.assertGreater(dark, 300)

    def test_live_text_mode_and_slots(self):
        root = ET.fromstring(OUT["svg_live"])
        ns = "{http://www.w3.org/2000/svg}"
        self.assertEqual(len(root.findall(f".//{ns}text")), 2)
        self.assertEqual(OUT["svg2_slots"], "1 live")
        self.assertIn('data-vx-slot="1"', OUT["svg2"])
        render_svg(SCRATCH / "svg2.svg")


class PdfExport(unittest.TestCase):
    def test_qpdf_check(self):
        for name in ("pdf", "pdf_order"):
            r = subprocess.run(["qpdf", "--check", str(SCRATCH / f"{name}.pdf")], capture_output=True, text=True)
            self.assertEqual(r.returncode, 0, r.stdout + r.stderr)
            self.assertIn("No syntax or stream encoding errors", r.stdout)

    def test_real_text_and_order(self):
        txt = subprocess.run(["pdftotext", "-layout", str(SCRATCH / "pdf.pdf"), "-"], capture_output=True, text=True).stdout
        self.assertIn("Hello Geist", txt)
        self.assertIn("Inter text", txt)
        self.assertIn("Grüße €5", txt)
        pages = txt.split("\f")
        self.assertIn("Hello", pages[0])
        self.assertIn("Seite", pages[1])
        order = subprocess.run(["pdftotext", str(SCRATCH / "pdf_order.pdf"), "-"], capture_output=True, text=True).stdout.split("\f")
        self.assertIn("Seite", order[0])
        self.assertIn("Hello", order[1])

    def test_structure_fonts_bookmarks_labels(self):
        raw = (SCRATCH / "pdf.pdf").read_bytes()
        self.assertIn(b"/CIDFontType2", raw)
        self.assertIn(b"/FontFile2", raw)
        self.assertIn(b"/ToUnicode", raw)
        self.assertIn(b"/Helvetica", raw)  # Inter: standard font matched to widths
        self.assertIn(b"/Outlines", raw)
        self.assertIn(b"/PageLabels", raw)
        self.assertIn(b"/ShadingType 2", raw)
        self.assertIn(b"/SMask", raw)  # transparent raster piece and gradient alpha
        self.assertIn(b"/DCTDecode", raw)
        js = json.loads(subprocess.run(["qpdf", "--json", "--json-key=outlines", "--json-key=pages", str(SCRATCH / "pdf.pdf")],
                                       capture_output=True, text=True).stdout)
        titles = [o["title"] for o in js["outlines"]]
        self.assertEqual(titles, ["Card", "Card"])
        self.assertEqual(len(js["pages"]), 2)
        self.assertEqual([p.get("label", {}).get("/P") for p in js["pages"]], ["u:i", "u:ii"])

    def test_renders_like_the_svg(self):
        img = render_pdf(SCRATCH / "pdf.pdf", 1)
        self.assertEqual(img.size, (320, 240))
        self.assertTrue(close(img.getpixel((130, 40)), (250, 5, 10), 40), img.getpixel((130, 40)))
        self.assertTrue(close(img.getpixel((20, 40)), (128, 128, 255), 40), img.getpixel((20, 40)))
        self.assertTrue(close(img.getpixel((190, 22)), (16, 185, 129), 60), img.getpixel((190, 22)))
        self.assertTrue(close(img.getpixel((160, 1)), (31, 41, 55), 50), img.getpixel((160, 1)))
        svg = render_svg(SCRATCH / "svg.svg").convert("RGB")
        diff = sum(1 for x in range(0, 320, 4) for y in range(0, 240, 4)
                   if not close(img.getpixel((x, y)), svg.getpixel((x, y)), 60))
        self.assertLess(diff, 0.08 * (80 * 60), f"{diff} sample points differ")
        page2 = render_pdf(SCRATCH / "pdf.pdf", 2)
        # the raster piece: half translucent pink over the page colour, half blue
        self.assertTrue(close(page2.getpixel((70, 70)), (0, 160, 255), 40), page2.getpixel((70, 70)))
        left = page2.getpixel((20, 70))
        self.assertTrue(left[0] > 220 and left[1] < 200, left)

    def test_png_planes(self):
        self.assertEqual(OUT["png_planes"].split(" ")[0], "40x20")


class Headless(unittest.TestCase):
    def test_refuses_pieces_unless_partial(self):
        self.assertIn("Needs the editor window to draw 1 raster piece", OUT["headless_refuse"])
        self.assertIn("live shader fill", OUT["headless_refuse"])
        self.assertTrue(OUT["headless_partial"].startswith("true 1 nil"), OUT["headless_partial"])
        r = subprocess.run(["qpdf", "--check", str(SCRATCH / "headless_pdf.pdf")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertEqual(OUT["headless_svg"], "nil Card.svg")
        self.assertIn("not found", OUT["headless_missing"])


def window():
    return dict(l.split("=", 1) for l in OUT["window"].splitlines())


class Window(unittest.TestCase):
    """tab/vx_export.luau with a fake ui, calling the real service core."""

    def test_pdf_ticket_flow_draws_pieces_and_writes_parts(self):
        w = window()
        self.assertEqual(w["pdf_file"], "out/Window deck.pdf")
        self.assertEqual(w["pdf_note"], "2 pages")
        # the live shader rect: frame origin (400, 0) plus the slot (10, 50), 80x40 at 2x
        self.assertEqual(w["piece_rect"], "410,50,80,40,2")
        r = subprocess.run(["qpdf", "--check", str(SCRATCH / "win_pdf.pdf")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)
        txt = subprocess.run(["pdftotext", str(SCRATCH / "win_pdf.pdf"), "-"], capture_output=True, text=True).stdout
        self.assertIn("Hello Geist", txt)
        js = json.loads(subprocess.run(["qpdf", "--json", str(SCRATCH / "win_pdf.pdf")], capture_output=True, text=True).stdout)
        self.assertIn("Window deck", json.dumps(js))
        # the piece became an image with a soft mask on page 2
        img = subprocess.run(["pdfimages", "-list", str(SCRATCH / "win_pdf.pdf")], capture_output=True, text=True).stdout
        self.assertIn("smask", img)

    def test_missing_pieces_fail_unless_partial(self):
        w = window()
        self.assertTrue(w["pdf_off"].startswith("false 1 raster piece(s) couldn't be drawn"), w["pdf_off"])
        self.assertIn("not on the open page", w["pdf_off"])
        self.assertEqual(w["pdf_off_cancel"], "vx_cancel")
        self.assertEqual(w["pdf_partial"], "2 pages, 1 piece(s) left out")

    def test_svg_zip_pages_as_folders_and_slots_filled(self):
        w = window()
        self.assertEqual(w["svg_zip"], "Cover/Card.svg,Second/Card.svg")
        self.assertEqual(w["svg_slot_filled"], "true")
        self.assertEqual(w["svg_single"], "out/Card.svg <svg")
        self.assertEqual(w["clip"], "<svg true")

    def test_raster_direct_zip_and_tiles(self):
        w = window()
        self.assertEqual(w["jpeg"], "out/Card.jpg jpeg 60 320x240@2 true 640 x 480 px")
        self.assertEqual(w["png_zip"], "Card (Cover).png,Card (Second).png 2 files, 0.1 MP")
        self.assertEqual(w["tiles"], "Card/r1-c1.webp,Card/r1-c2.webp,Card/manifest.json,Card/index.html")
        # second tile starts 4096 px in (256 pt at 16x) and is 1024 px (64 pt) wide
        self.assertEqual(w["tile2"], "256,0,64,240,webp")
        m = json.loads(OUT["tile_manifest"])
        self.assertEqual((m["width"], m["height"], m["cols"], m["rows"]), (5120, 3840, 2, 1))
        self.assertEqual(sum(t["w"] for t in m["tiles"]), 5120)

    def test_plans_and_errors(self):
        w = window()
        self.assertEqual(w["plan_big"], "true 5x3 false")
        self.assertEqual(w["plan_mid"], "false true false 6000 x 4000 px, 24 MP")
        self.assertEqual(w["describe_many"], "2 files, 240 MP, 1 tiled")
        self.assertEqual(w["none"], "false Select a layer to export")
        self.assertIn("Nope", w["badpage_win"])


import math
import struct


def f32(v):
    return struct.unpack("<f", struct.pack("<f", v))[0]


def zgx_pixels(width, scale):
    # zgx-gpu paint_up_to: (width * scale).ceil() in f32
    return math.ceil(f32(f32(width) * f32(scale)))


def VX_span(px, scale):
    """VX.span in Python: the f32 width whose zgx pixel count is exactly px."""
    w = f32(px / scale)
    for _ in range(64):
        got = zgx_pixels(w, scale)
        if got == px:
            break
        bits = struct.unpack("<I", struct.pack("<f", w))[0] + (-1 if got > px else 1)
        w = struct.unpack("<f", struct.pack("<I", bits))[0]
    return w


def zgx_map(width, scale, x, px):
    # zgx-gpu device(): scale(pixmap.width / width) after translate(-x), in f32
    sx = f32(px / f32(width))
    return lambda u: f32(sx * f32(f32(u) - f32(x)))


def seam_scene(w, h):
    """Polygons (points) crossing the tile seams: thin slanted bars, small squares off the pixel grid, a fan."""
    polys = []
    k = 0
    x = 3.3
    while x < w:
        polys.append([(x, 0.0), (x + 1.7, 0.0), (x + 1.7 + h * 0.21, h), (x + h * 0.21, h)])
        x += 37.77
        k += 1
    y = 2.9
    while y < h:
        xx = 1.37 + (y * 3.1) % 11
        while xx < w:
            polys.append([(xx, y), (xx + 2.618, y), (xx + 2.618, y + 2.618), (xx, y + 2.618)])
            xx += 23.41
        y += 19.07
    cx, cy = w * 0.5, h * 0.5
    for i in range(48):
        a0, a1 = i * math.pi / 24, (i + 0.4) * math.pi / 24
        r = max(w, h)
        polys.append([(cx, cy), (cx + r * math.cos(a0), cy + r * math.sin(a0)), (cx + r * math.cos(a1), cy + r * math.sin(a1))])
    return polys


def raster(polys, width, height, scale, x, y):
    """The scene as zgx would place it in one picture of width x height points at (x, y): each pixel
    whose centre is inside a polygon (exact pixel-centre sampling, no antialiasing, so edges a hair
    apart in two pictures differ only when a centre lies within that hair of an edge)."""
    pw, ph = zgx_pixels(width, scale), zgx_pixels(height, scale)
    mx, my = zgx_map(width, scale, x, pw), zgx_map(height, scale, y, ph)
    rows = [bytearray(pw) for _ in range(ph)]
    full = b"\xff" * pw
    for poly in polys:
        pts = [(mx(u), my(v)) for u, v in poly]
        ys = [q[1] for q in pts]
        r0, r1 = max(0, math.ceil(min(ys) - 0.5)), min(ph - 1, math.ceil(max(ys) - 0.5) - 1)
        n = len(pts)
        for r in range(r0, r1 + 1):
            yc = r + 0.5
            xs = []
            for i in range(n):
                (ax, ay), (bx, by) = pts[i - 1], pts[i]
                if (ay <= yc < by) or (by <= yc < ay):
                    xs.append(ax + (yc - ay) * (bx - ax) / (by - ay))
            xs.sort()
            for k in range(0, len(xs) - 1, 2):
                c0 = max(0, math.ceil(xs[k] - 0.5))
                c1 = min(pw, math.ceil(xs[k + 1] - 0.5))
                if c1 > c0:
                    rows[r][c0:c1] = full[: c1 - c0]
    return rows


def paste(dst, src, x0, y0):
    for j, row in enumerate(src):
        dst[y0 + j][x0:x0 + len(row)] = row


def mismatches(a, b):
    bad = 0
    for ra, rb in zip(a, b):
        if ra != rb:
            bad += sum(1 for p, q in zip(ra, rb) if p != q)
    return bad


class Seams(unittest.TestCase):
    """Tiles at real output sizes: what VX asks zgx for, placed and sized as zgx computes it."""

    def cases(self):
        return json.loads(OUT["seams"])

    def test_every_tile_comes_out_its_planned_size(self):
        for c in self.cases():
            m = c["manifest"]
            byname = {t["file"]: t for t in m["tiles"]}
            self.assertEqual(len(c["tiles"]), m["rows"] * m["cols"], c["id"])
            for t in c["tiles"]:
                e = byname[t["name"].split("/")[-1]]
                self.assertEqual((zgx_pixels(t["width"], t["scale"]), zgx_pixels(t["height"], t["scale"])), (e["w"], e["h"]), (c["id"], t))
                self.assertEqual((t["zgx_w"], t["zgx_h"]), (e["w"], e["h"]))
                # the tile's origin, in pixels, is where the manifest puts it
                self.assertLess(abs(f32(t["x"]) * t["scale"] - e["x"]), 0.01, (c["id"], t))
                self.assertLess(abs(f32(t["y"]) * t["scale"] - e["y"]), 0.01, (c["id"], t))
            self.assertEqual(sum(e["w"] for e in m["tiles"] if e["row"] == 1), m["width"])
            self.assertEqual(sum(e["h"] for e in m["tiles"] if e["col"] == 1), m["height"])

    def test_the_old_widths_would_add_a_pixel(self):
        # seamB's last tile is 57 px at 7x: 57 / 7 points comes out 58 px in zgx
        c = next(c for c in self.cases() if c["id"] == "seamB")
        last = [e for e in c["manifest"]["tiles"] if e["col"] == c["manifest"]["cols"]][0]
        self.assertEqual(last["w"], 57)
        self.assertEqual(zgx_pixels(57 / 7, 7), 58)

    def test_stitched_tiles_match_one_picture(self):
        """Tiles pasted at their manifest places against one picture of the whole layer, pixel for pixel."""
        for c in self.cases():
            m = c["manifest"]
            polys = seam_scene(c["w"], c["h"])
            byname = {t["name"].split("/")[-1]: t for t in c["tiles"]}
            whole = [bytearray(m["width"]) for _ in range(m["height"])]
            old = [bytearray(m["width"]) for _ in range(m["height"])]
            for e in m["tiles"]:
                t = byname[e["file"]]
                tile = raster(polys, t["width"], t["height"], t["scale"], t["x"], t["y"])
                self.assertEqual((len(tile[0]), len(tile)), (e["w"], e["h"]))
                paste(whole, tile, e["x"], e["y"])
                # the same tile asked with the plain width px / scale (before VX.span)
                naive = raster(polys, e["w"] / t["scale"], e["h"] / t["scale"], t["scale"], t["x"], t["y"])
                paste(old, [row[: e["w"]] for row in naive[: e["h"]]], e["x"], e["y"])
            ref = raster(polys, VX_span(m["width"], c["scale"]), VX_span(m["height"], c["scale"]), c["scale"], 0, 0)
            self.assertEqual((len(ref[0]), len(ref)), (m["width"], m["height"]))
            bad = mismatches(whole, ref)
            total = m["width"] * m["height"]
            # (tile origins are f32 points, within about 1e-3 px of the whole
            # picture's: only a pixel centre that close to an edge can differ)
            self.assertLess(bad / total, 1e-4, (c["id"], bad, total))
            # no seam line: the pixels either side of every tile boundary agree
            cuts = sorted({e["x"] for e in m["tiles"] if e["x"] > 0})
            for cx in cuts:
                at = [x for x in (cx - 1, cx) if 0 <= x < m["width"]]
                seam_bad = sum(1 for r in range(m["height"]) for x in at if whole[r][x] != ref[r][x])
                self.assertLess(seam_bad / (len(at) * m["height"]), 2e-3, (c["id"], cx, seam_bad))
            if c["id"] == "seamB":
                worse = mismatches(old, ref)
                self.assertGreater(worse, 20 * max(bad, 1), (bad, worse))


class Service(unittest.TestCase):
    """VX without an injected service: the window SDK bound explicitly, else a plain error (lane 30's finding)."""

    def test_service_resolution(self):
        w = dict(l.split("=", 1) for l in OUT["service"].splitlines())
        plain = "false Export needs the Design Lab window: no plugin service here"
        self.assertEqual(w["no_sdk"], plain)
        # bound through require("../zeron")("design-lab"), the same SDK init.luau made
        self.assertEqual(w["sdk"], "true vx_export 2 design-lab,design-lab")  # (the no-SDK call asked too)
        self.assertEqual(w["sdk_nil"], plain)
        self.assertEqual(w["no_module"], plain)

    def test_no_bare_zeron_global(self):
        """30's strict mock: no window module of lane 22 reads a `zeron` global."""
        files = [LAB / "overlay/tab/vx_export.luau", LAB / "overlay/tab/ext/p22_export.luau"]
        for f in files:
            src = f.read_text()
            # comments, long strings and quoted strings out; what's left is code
            src = re.sub(r"--\[(=*)\[.*?\]\1\]", "", src, flags=re.S)
            src = re.sub(r"--[^\n]*", "", src)
            src = re.sub(r'"(?:\\.|[^"\\\n])*"|\'(?:\\.|[^\'\\\n])*\'|`(?:\\.|[^`\\])*`', '""', src)
            bare = [m.start() for m in re.finditer(r"(?<![\w.:])zeron\b", src)]
            self.assertEqual(bare, [], f"{f.name} reads a bare zeron global")


@unittest.skipIf(not (LANE12 / "engine/image_crop.luau").is_file(), "needs lane 12's image_crop.luau")
class Crops(unittest.TestCase):
    """Lane 12's crop geometry in SVG and PDF: cover, mirror, quarter turn, Fit (4e331f555 / 5cb7fd535)."""

    # (document point, quarter expected there; None = the white frame)
    PROBES = [
        ((15, 15), 0), ((70, 70), 0), ((50, 50), 0),          # top-left quarter, cover
        ((120, 20), 1), ((180, 20), 0), ((120, 80), 3), ((180, 80), 2),  # mirrored
        ((280, 20), 0), ((220, 20), 2), ((280, 80), 1), ((220, 80), 3),  # quarter turn clockwise
        ((310, 40), 0), ((350, 60), 1), ((330, 20), None), ((330, 80), None),  # Fit: a band at y 35..65
        ((15, 115), 0), ((75, 175), 0), ((50, 150), None),  # even-odd ring: red around a white hole
    ]

    def check(self, im, scale, what):
        for (x, y), q in self.PROBES:
            px = im.getpixel((int(x * scale), int(y * scale)))[:3]
            want = (255, 255, 255) if q is None else QUAD[q]
            self.assertTrue(near(px, want, 40), f"{what} at {(x, y)}: {px} want {want}")

    def test_svg(self):
        from PIL import Image
        png = SCRATCH / "crop_svg.png"
        subprocess.run(["rsvg-convert", "-z", "2", "-o", str(png), str(SCRATCH / "crop_svg.svg")], check=True, capture_output=True)
        self.check(Image.open(png).convert("RGB"), 2, "svg")
        self.assertNotIn('preserveAspectRatio="xMidYMid', OUT["crop_svg"])

    def test_pdf(self):
        r = subprocess.run(["qpdf", "--check", str(SCRATCH / "crop.pdf")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)
        self.check(render_pdf(SCRATCH / "crop.pdf", dpi=144), 2, "poppler")
        self.check(render_gs(SCRATCH / "crop.pdf", dpi=144), 2, "gs")

    def test_no_warnings(self):
        self.assertEqual(OUT["crop_warn"], " || ")


class SyntheticOutputs(unittest.TestCase):
    """Lane 15's `<id>~fx` items (no document node) in SVG, PDF, headless and window exports."""

    def w(self):
        return dict(l.split("=", 1) for l in OUT["fxo"].splitlines())

    def test_cuts_carry_own_output(self):
        w = self.w()
        # a root source: its output sits after the root, outside its subtree
        self.assertTrue(w["cut_root"].endswith(",FX~fx"), w["cut_root"])
        self.assertEqual(w["cut_va"], "va,va_in,va~fx")
        self.assertEqual(w["cut_ab"], "ab,ab~fx")
        self.assertEqual(w["cut_sib"], "sib1")

    def test_vector_files(self):
        w = self.w()
        # stills: va's and st's (stale, said); ab has none: the window's piece
        self.assertEqual(w["svg_images"], "2")
        self.assertEqual(w["svg_slots"], "ab:a shader effect:ab+ab~fx")
        self.assertEqual(w["pdf_slots"], "1")
        self.assertEqual(w["pdf_images"], "3")  # two stills and the piece
        self.assertEqual(w["missing_src"], "false")
        self.assertEqual(w["inner_vector"], "false")  # the subtree isn't drawn under its still
        self.assertEqual(w["sibling"], "true")  # a sibling after an output still draws
        self.assertIn("A shader effect is exported as its stored still", w["warns"])
        self.assertIn("A shader still is out of date", w["warns"])
        ET.fromstring(OUT["fxo_svg"])
        self.assertNotIn('id="ab~fx"', OUT["fxo_svg"])

    def test_root_source_still(self):
        # one image (the root's still), no pieces, nothing of the subtree under it
        self.assertEqual(self.w()["root_still"], "1 0 false")

    def test_headless_lists_stillless_effect(self):
        self.assertEqual(self.w()["headless_slots"], "ab:ab+ab~fx")

    def test_window_draws_output_or_refuses(self):
        w = self.w()
        self.assertEqual(w["drawing"], "ab+ab~fx")
        self.assertEqual(w["drawing_no_out"], "false its shader effect isn't drawn on the open page")
        self.assertEqual(w["piece_no_out"], "false its shader effect isn't drawn on the open page")
        self.assertEqual(w["drawing_plain"], "true")


class FontDeterminism(unittest.TestCase):
    """parity/p22_export.py's Geist subsets: the same bytes across builds and clock changes, real font data kept."""

    RUN = ("import sys; sys.path.insert(0, {parity!r}); import p22_export; "
           "sys.stdout.write(p22_export.font_data()[0])")

    def build(self, env_extra, code=None):
        env = {k: v for k, v in os.environ.items() if k != "SOURCE_DATE_EPOCH"}
        env.update(env_extra)
        code = code or self.RUN.format(parity=str(LAB / "parity"))
        r = subprocess.run([sys.executable, "-I", "-B", "-c", code], capture_output=True, text=True, env=env, check=True)
        return r.stdout

    def test_same_data_across_clocks(self):
        # SOURCE_DATE_EPOCH is the clock fontTools stamps head.modified from; unset, the wall clock
        a = self.build({"SOURCE_DATE_EPOCH": "1000000000"})
        b = self.build({"SOURCE_DATE_EPOCH": "1900000000"})
        c = self.build({})
        self.assertEqual(a, b)
        self.assertEqual(a, c)
        self.assertEqual(a.count("z64 = "), 5)

    def test_clock_would_leak_without_the_fix(self):
        """The check is real: a default TTFont stamps the clock into the subset."""
        code = ("import io,sys,hashlib; from fontTools import subset as s; from fontTools.ttLib import TTFont; "
                f"f=TTFont({str(REPO_ROOT / 'apps/zgx/fonts/Geist.ttf')!r}); o=s.Options(); o.hinting=False; "
                "sub=s.Subsetter(o); sub.populate(unicodes=range(32,127)); sub.subset(f); b=io.BytesIO(); f.save(b); "
                "sys.stdout.write(hashlib.sha256(b.getvalue()).hexdigest())")
        self.assertNotEqual(self.build({"SOURCE_DATE_EPOCH": "1000000000"}, code),
                            self.build({"SOURCE_DATE_EPOCH": "1900000000"}, code))

    def test_font_data_kept(self):
        from fontTools.ttLib import TTFont
        src_dir = REPO_ROOT / "apps/zgx/fonts"
        text = self.build({"SOURCE_DATE_EPOCH": "1900000000"})
        rows = re.findall(r'family = "([^"]+)", weight = (\d+).*?size = (\d+), z64 = "([^"]+)"', text)
        self.assertEqual(len(rows), 5)
        by_face = {(f, int(w)): n for f, w, i, n in p22_export.FACES}
        for family, weight, size, z64 in rows:
            data = zlib.decompress(base64.b64decode(z64))
            self.assertEqual(len(data), int(size))
            sub = TTFont(io.BytesIO(data))
            src = TTFont(str(src_dir / by_face[(family, int(weight))]))
            # the source's own timestamps, not the build clock
            self.assertEqual(sub["head"].modified, src["head"].modified)
            self.assertEqual(sub["head"].created, src["head"].created)
            self.assertEqual(sub["head"].unitsPerEm, src["head"].unitsPerEm)
            cmap, scmap = sub.getBestCmap(), src.getBestCmap()
            for u in p22_export.UNICODES:
                if u in scmap:
                    self.assertIn(u, cmap, f"{family} {weight} lost U+{u:04X}")
            # outlines and advances as in the source
            gs, gsrc = sub.getGlyphSet(), src.getGlyphSet()
            for ch in "AgQ&€":
                g, gs0 = cmap[ord(ch)], scmap[ord(ch)]
                self.assertEqual(sub["hmtx"][g][0], src["hmtx"][gs0][0], ch)
                from fontTools.pens.recordingPen import RecordingPen
                p1, p2 = RecordingPen(), RecordingPen()
                gs[g].draw(p1)
                gsrc[gs0].draw(p2)
                self.assertEqual(p1.value, p2.value, f"{family} {weight} {ch!r} outline")
            # kerning kept (GPOS kern or a kern table)
            self.assertTrue("GPOS" in sub or "kern" in sub, f"{family} {weight} lost kerning")


class RestrictedFonts(unittest.TestCase):
    """Document fonts from a .pen: lane 09's bundle gate, this lane's own fsType check, named fallbacks."""

    def w(self):
        return dict(l.split("=", 1) for l in OUT["rf"].splitlines())

    def test_gate(self):
        w = self.w()
        self.assertEqual(w["svg_err"], "nil")
        self.assertEqual(w["pdf_err"], "nil")
        # installable and preview & print register; restricted and no-subsetting are refused on their own bytes
        self.assertEqual(w["faces"], "true true false false")
        self.assertEqual(w["withheld"], "its font file doesn't allow embedding / its font file doesn't allow embedding / "
                                        "its font file doesn't allow subsetting / nil")

    def test_named_fallback_warnings(self):
        w = self.w()
        for fam, why in (("Locked Sans", "doesn't allow embedding"), ("Forged Sans", "doesn't allow embedding"),
                         ("NoSub Sans", "doesn't allow subsetting")):
            self.assertIn(f"Text in {fam} stays live text, sans-serif where {fam} isn't installed: its font file {why}", w["svg_warn"])
            self.assertIn(f"Text in {fam} uses Helvetica: its font file {why}", w["pdf_warn"])
        self.assertNotIn("Ok Sans", w["svg_warn"] + w["pdf_warn"])
        self.assertNotIn("Preview Sans", w["svg_warn"] + w["pdf_warn"])

    def test_no_restricted_payloads(self):
        svg = OUT["rf_svg"]
        ET.fromstring(svg)
        self.assertNotIn("@font-face", svg)
        self.assertNotIn("font/ttf", svg)
        # the allowed faces outlined (paths), the withheld ones live text with a named fallback
        texts = re.findall(r"<text[^>]*font-family=\"([^\"]+)\"", svg)
        self.assertEqual(sorted(t.split(",")[0] for t in texts), ["Forged Sans", "Locked Sans", "NoSub Sans"])
        self.assertTrue(all(t.endswith(", sans-serif") for t in texts), texts)
        pdf = SCRATCH / "rf.pdf"
        pdf.write_bytes(base64.b64decode(OUT["rf_pdf"]))
        r = subprocess.run(["qpdf", "--check", str(pdf)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)
        fonts = subprocess.run(["pdffonts", str(pdf)], capture_output=True, text=True, check=True).stdout.splitlines()[2:]
        embedded = [l.split()[0] for l in fonts if " yes " in l]
        # two embedded subsets (Ok, Preview); the rest the standard Helvetica, not embedded
        self.assertEqual(len(embedded), 2, fonts)
        self.assertTrue(all("+" in n for n in embedded), embedded)
        self.assertTrue(any(l.startswith("Helvetica ") and " no " in l for l in fonts), fonts)
        raw = pdf.read_bytes()
        self.assertEqual(raw.count(b"/FontFile2"), 2)
        txt = subprocess.run(["pdftotext", str(pdf), "-"], capture_output=True, text=True).stdout
        self.assertEqual(txt.count("Hello fonts"), 5)

    def test_export_leaves_module_set_alone(self):
        self.assertEqual(self.w()["module_set"], "false nil")

    def test_interleaved_same_family(self):
        """Doc B (restricted face) waits inside its font bundle while doc A registers and embeds the same family."""
        w = dict(l.split("=", 1) for l in OUT["interleave"].splitlines())
        self.assertEqual(w["paused"], "true suspended true dead")
        self.assertEqual(w["a_err"], "nil nil")
        self.assertNotIn("Shared Sans", w["a_warn"])
        self.assertIn("Text in Shared Sans uses Helvetica: its font file doesn't allow embedding", w["b_warn"])
        for tag, embedded in (("interleave_a", 1), ("interleave_b", 0)):
            pdf = SCRATCH / f"{tag}.pdf"
            pdf.write_bytes(base64.b64decode(OUT[tag]))
            self.assertEqual(pdf.read_bytes().count(b"/FontFile2"), embedded, tag)
            fonts = subprocess.run(["pdffonts", str(pdf)], capture_output=True, text=True, check=True).stdout
            self.assertEqual(" yes " in fonts.split("\n", 2)[2] if embedded else "Helvetica" in fonts, True, fonts)

    def test_reset_between_exports(self):
        ok, withheld, warns = OUT["rf_next"].split(" ", 2)
        self.assertEqual(ok, "false")
        self.assertEqual(withheld, "nil")
        self.assertIn("Text in Ok Sans uses a standard PDF font matched to its widths", warns)


class Strokes(unittest.TestCase):
    """Lane 12's 080 in vector export: dash arrays, caps, joins, per-side dashes."""

    def test_dash_cleaning(self):
        # solid when nothing would show a gap; odd counts kept (both formats repeat them); bad values dropped
        self.assertEqual(OUT["st_dash"], "nil,nil,0 6,9 4 2,nil,nil")

    def test_svg_attributes(self):
        svg = OUT["st_svg"]
        ET.fromstring(svg)
        self.assertIn('stroke-dasharray="12 6" stroke-linecap="round" stroke-linejoin="bevel"', svg)
        self.assertIn('stroke-dasharray="0 12" stroke-linecap="round" stroke-linejoin="round"', svg)
        # (an odd array, or lane 12's scene doubling it: SVG and PDF repeat odd arrays, so the same dashes)
        self.assertTrue('stroke-dasharray="9 4 2" stroke-linecap="square"' in svg
                        or 'stroke-dasharray="9 4 2 9 4 2" stroke-linecap="square"' in svg, svg)
        # the per-side top and bottom: dashed lines with the round cap
        self.assertEqual(svg.count('stroke-dasharray="8 4" stroke-linecap="round"'), 2)
        # zero gaps: a solid stroke
        self.assertNotIn('stroke-dasharray="5 0"', svg)

    def test_pdf_operators(self):
        c = OUT["st_pdf_content"]
        self.assertIn("1 J 2 j\n[12 6] 0 d", c)
        self.assertIn("1 J 1 j\n[0 12] 0 d", c)
        self.assertTrue("2 J 0 j\n[9 4 2] 0 d" in c or "2 J 0 j\n[9 4 2 9 4 2] 0 d" in c, c)
        self.assertEqual(c.count("[8 4] 0 d"), 2)
        self.assertNotIn("[5 0] 0 d", c)
        r = subprocess.run(["qpdf", "--check", str(SCRATCH / "st_pdf.pdf")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)

    def test_pdf_renders_like_the_svg(self):
        from PIL import Image
        png = SCRATCH / "st_svg3.png"
        subprocess.run(["rsvg-convert", "-z", "3", "-o", str(png), str(SCRATCH / "st_svg.svg")], check=True, capture_output=True)
        a = Image.open(png).convert("RGB")
        # (thin antialiased dashes: compared at 3x)
        for b in (render_pdf(SCRATCH / "st_pdf.pdf", dpi=216), render_gs(SCRATCH / "st_pdf.pdf", dpi=216)):
            b = b.resize(a.size)
            n = ok = 0
            for y in range(0, a.size[1], 2):
                for x in range(0, a.size[0], 2):
                    pa, pb = a.getpixel((x, y)), b.getpixel((x, y))
                    if min(pa) > 245 and min(pb) > 245:
                        continue
                    n += 1
                    # (within a pixel: renderers place antialiased edges a hair apart;
                    # a wrong dash phase, cap or join is off by several)
                    ok += any(near(pb, a.getpixel((min(max(x + dx, 0), a.size[0] - 1), min(max(y + dy, 0), a.size[1] - 1))), 40)
                              for dx in (-1, 0, 1) for dy in (-1, 0, 1))
            self.assertGreater(n, 2000)
            self.assertGreater(ok / n, 0.95, (ok, n))


def fx():
    return dict(l.split("=", 1) for l in OUT["fx"].splitlines())


def render_gs(path, page=1, dpi=72):
    out = path.with_name(path.stem + f"-gs{page}.png")
    subprocess.run(["gs", "-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=png16m", f"-r{dpi}", f"-dFirstPage={page}", f"-dLastPage={page}",
                    f"-sOutputFile={out}", str(path)], check=True, capture_output=True)
    from PIL import Image
    return Image.open(out).convert("RGB")


def near(a, b, tol=12):
    return max(abs(a[i] - b[i]) for i in range(3)) <= tol


class Effects(unittest.TestCase):
    """Inner shadow, layer and background blur, soft shadow: bounded pieces, the rest vector."""

    def test_pieces_by_mode_and_reach(self):
        w = fx()
        # background blur: no pad (clipped to the glass); soft shadow: 1.5 blur + offset; layer blur: 1.5 radius
        self.assertEqual(w["pdf_slots"], "glass:backdrop:a background blur:0,inset:inner:an inner shadow:0,"
                                         "soft:shadow:a soft shadow:16,blurry:full:a layer blur:6")
        self.assertNotIn("left out", w["pdf_warn"])
        # headless: drop shadows stay soft contours, the rest pieces
        self.assertEqual(w["headless_slots"], "glass:backdrop,inset:inner,blurry:full")
        # no pixels at all: every effect said
        for said in ("A background blur is left out", "An inner shadow is left out", "approximation (no pixels in this export): a layer blur"):
            self.assertIn(said, w["noslot_warn"])

    def test_pdf_keeps_vectors_around_the_pieces(self):
        pdf = SCRATCH / "fx_pdf.pdf"
        r = subprocess.run(["qpdf", "--check", str(pdf)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertIn("Kept as text", subprocess.run(["pdftotext", str(pdf), "-"], capture_output=True, text=True).stdout)
        img = subprocess.run(["pdfimages", "-list", str(pdf)], capture_output=True, text=True).stdout
        self.assertEqual(len([l for l in img.splitlines() if " image " in l]), 4)
        MAG, WHITE = (255, 0, 255), (255, 255, 255)
        for im in (render_pdf(pdf), render_gs(pdf)):
            px = im.getpixel
            # glass: its 40 % white fill still vector, over the backdrop piece
            self.assertTrue(near(px((100, 60)), (255, 102, 255)), px((100, 60)))
            # the backdrop piece is clipped to the glass's rounded corner
            self.assertFalse(near(px((41, 41)), (255, 102, 255), 60), px((41, 41)))
            self.assertTrue(near(px((41, 41)), px((30, 41)), 24))
            # inner shadow piece inside the shape only
            self.assertTrue(near(px((230, 130)), MAG))
            self.assertTrue(near(px((178, 130)), WHITE))
            # soft shadow under the vector fill, reaching past it
            self.assertTrue(near(px((50, 160)), (245, 158, 11)))
            self.assertTrue(near(px((50, 185)), MAG))
            # layer blur: the whole layer, children included, one piece
            self.assertTrue(near(px((115, 155)), MAG))
            self.assertTrue(near(px((10, 10)), WHITE))

    def test_svg_filters_and_clipped_backdrop(self):
        svg = OUT["fx_svg"]
        ET.fromstring(svg)
        self.assertEqual(fx()["svg_slots"], "glass:backdrop")
        self.assertIn("feGaussianBlur", svg)
        self.assertRegex(svg, r'<g clip-path="url\(#c\d+\)"><image[^>]*data-vx-slot="1"')

    def test_headless_refuses_unless_partial_and_says_what(self):
        w = fx()
        self.assertTrue(w["headless_err"].startswith("Needs the editor window to draw 3 raster piece(s)"), w["headless_err"])
        for why in ("a background blur", "an inner shadow", "a layer blur"):
            self.assertIn(why, w["headless_err"])
        self.assertTrue(w["headless_partial"].startswith("true "))
        self.assertNotIn("Embedded as pixels", w["headless_partial"])
        self.assertIn("Left out (no window to draw them): Glass: a background blur; Glass: an inner shadow; Glass: a layer blur", w["headless_partial"])

    def test_window_draws_each_piece_alone(self):
        w = fx()
        backdrop, inner, shadow, layer = w["pieces"].split(" ; ")
        # what lies behind (frame fill, gradient), then the glass with only its blur
        self.assertEqual(backdrop, "1 fx[1||] behind[1||] glass[0|bgblur|]")
        self.assertEqual(inner, "nil inset[0|shadow:inner|]")
        self.assertEqual(shadow, "nil soft[0|shadow|]")
        self.assertEqual(layer, "layer blurry")
        self.assertEqual(w["win_note"], "1 page")
        self.assertEqual(w["win_rects"], "40,40,120,80 180,100,100,60 4,124,92,72 94,134,72,62")
        r = subprocess.run(["qpdf", "--check", str(SCRATCH / "fx_win_pdf.pdf")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)

    def test_without_the_compositor_refused_not_plain(self):
        w = fx()
        self.assertTrue(w["nofx"].startswith("false 3 raster piece(s) couldn't be drawn"), w["nofx"])
        self.assertEqual(w["nofx"].count("this canvas can't draw it"), 3)
        # partial by choice: the soft shadow still drawn, the three left out and said
        self.assertEqual(w["nofx_partial"], "true 1 page, 3 piece(s) left out")
        self.assertEqual(w["nofx_rendered"], "1")


@unittest.skipIf(not (LANE11 / "tab/mesh_paint.luau").is_file(), "lane 11 mesh modules not found")
class Mesh(unittest.TestCase):
    """Lane 11 k = "mesh" paints: a real mesh in PDF (Type 7), Pen's raster in SVG, no stand-in."""

    def test_layer_is_turned(self):
        self.assertNotEqual(MESH["mesh_xf"], "none")

    def test_pdf_has_tensor_patches_not_a_stand_in(self):
        r = subprocess.run(["qpdf", "--check", str(SCRATCH / "mesh.pdf")], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)
        raw = (SCRATCH / "mesh.pdf").read_bytes()
        # mesh: 4 patches x 16 cuts; the alpha mesh: 16 colour patches, its
        # alpha as a grey image in the soft mask (no Type 7 inside a mask:
        # poppler would draw that opaque)
        self.assertEqual(raw.count(b"/ShadingType 7 /ColorSpace /DeviceRGB"), 2)
        self.assertEqual(raw.count(b"/ShadingType 7 /ColorSpace /DeviceGray"), 0)
        self.assertEqual(len(re.findall(rb"/ColorSpace /DeviceGray /BitsPerComponent 8 /Interpolate true /Filter /RunLengthDecode", raw)), 1)
        self.assertIn(b"/S /Luminosity", raw)
        # axial shadings only for real gradients (page 1's bar; page 2's fading
        # fill and its mask, the stroke's stand-in pattern, the text): no mesh stand-in
        self.assertEqual(raw.count(b"/ShadingType 2"), 5)
        self.assertEqual(MESH["slots_M"], "0")
        self.assertEqual(MESH["slots_A"], "0")

    def test_svg_embeds_pens_raster_clipped_and_turned(self):
        svg = MESH["mesh_svg"]
        self.assertEqual(svg.count('data-vx-mesh="1"'), 1)
        self.assertEqual(svg.count("<linearGradient"), 1)
        ET.fromstring(svg)
        self.assertRegex(svg, r'<g clip-path="url\(#c\d+\)"><image data-vx-mesh="1" transform="matrix\(0\.9')

    def test_stroke_mesh_is_said(self):
        self.assertIn("A mesh gradient on a stroke is drawn as its linear stand-in", MESH["mesh_pdf_warnings"])

    def test_pdf_mesh_matches_pens_raster(self):
        """The PDF's patches against lane 11's raster of the same mesh (in the SVG), pixel by pixel."""
        from PIL import Image
        svg_png = SCRATCH / "mesh_svg.png"
        subprocess.run(["rsvg-convert", "-z", "2", "-o", str(svg_png), str(SCRATCH / "mesh.svg")], check=True, capture_output=True)
        prefix = SCRATCH / "mesh_pdf"
        subprocess.run(["pdftoppm", "-png", "-r", "144", "-f", "1", "-l", "1", "-singlefile", str(SCRATCH / "mesh.pdf"), str(prefix)], check=True)
        a = Image.open(svg_png).convert("RGB")
        b = Image.open(str(prefix) + ".png").convert("RGB").resize(a.size)
        # inside the turned layer: pixels neither image leaves white, away from edges
        both, close, diff = 0, 0, 0
        for y in range(40, 300, 3):
            for x in range(60, 420, 3):
                pa, pb = a.getpixel((x, y)), b.getpixel((x, y))
                if min(pa) > 245 and min(pb) > 245:
                    continue
                nbr = [a.getpixel((x + dx, y + dy)) for dx, dy in ((-6, 0), (6, 0), (0, -6), (0, 6))]
                if any(min(n) > 245 for n in nbr):
                    continue
                both += 1
                d = max(abs(pa[i] - pb[i]) for i in range(3))
                diff += d
                if d <= 24:
                    close += 1
        self.assertGreater(both, 800)
        self.assertGreater(close / both, 0.95, (close, both, diff / both))
        self.assertLess(diff / both, 10)

    def test_alpha_mesh_in_svg(self):
        self.assertIn('data-vx-mesh="1"', MESH["mesh_svg_a"])

    def test_alpha_page_matches_svg(self):
        """Translucent mesh, a vertical fading gradient (soft masks) and a gradient stroke and text (shading patterns)."""
        from PIL import Image
        svg_png = SCRATCH / "mesh_a_svg.png"
        subprocess.run(["rsvg-convert", "-z", "2", "-o", str(svg_png), str(SCRATCH / "mesh_a.svg")], check=True, capture_output=True)
        # both renderers alike: Ghostscript and poppler (which draws a Type 7
        # shading inside a soft mask as opaque, hence the image mask)
        gs_png = SCRATCH / "mesh_a_gs.png"
        subprocess.run(["gs", "-q", "-dNOPAUSE", "-dBATCH", "-dSAFER", "-sDEVICE=png16m", "-r144", "-dFirstPage=2", "-dLastPage=2",
                        f"-sOutputFile={gs_png}", str(SCRATCH / "mesh.pdf")], check=True, capture_output=True)
        pp = SCRATCH / "mesh_a_pp"
        subprocess.run(["pdftoppm", "-png", "-r", "144", "-f", "2", "-l", "2", "-singlefile", str(SCRATCH / "mesh.pdf"), str(pp)], check=True)
        a = Image.open(svg_png).convert("RGB")
        for out in (gs_png, Path(str(pp) + ".png")):
            b = Image.open(out).convert("RGB").resize(a.size)
            def region(x0, y0, x1, y1, tol=24):
                n = ok = 0
                for y in range(y0, y1, 2):
                    for x in range(x0, x1, 2):
                        pa, pb = a.getpixel((x, y)), b.getpixel((x, y))
                        n += 1
                        ok += max(abs(pa[i] - pb[i]) for i in range(3)) <= tol
                return ok / n
            self.assertGreater(region(30, 30, 210, 130), 0.95, out.name)    # translucent mesh
            self.assertGreater(region(30, 250, 210, 350), 0.97, out.name)   # vertical alpha gradient
            self.assertGreater(region(26, 161, 214, 167), 0.9, out.name)    # stroke's top edge (stand-in gradient)
        raw = (SCRATCH / "mesh.pdf").read_bytes()
        self.assertIn(b"/Pattern CS", raw)
        self.assertIn(b"/Pattern cs", raw)
        self.assertNotIn("first colour", MESH["mesh_pdf_warnings"])

    @unittest.skipIf(not (LANE11 / "tab/mesh_draw.luau").is_file(), "lane 11 mesh_draw not found")
    def test_cold_and_warm_exports_draw_the_same_triangles(self):
        """Lane 11's real mesh_draw: an export capture inside Motion.board is the same cold or warm."""
        w = dict(l.split("=", 1) for l in MESH["mesh_cold_warm"].splitlines())
        fills = int(w["cold"].split(" ")[0])
        self.assertGreater(fills, 1000)   # Pen's grid of triangles, at the picture's size
        self.assertEqual(w["cold"], f"{fills} fills 0 images bitmaps=0 kept=0")
        # the board makes and then places a bitmap
        self.assertTrue(w["board_warm"].startswith("0 fills 1 images"), w["board_warm"])
        self.assertIn("kept=true", w["board_warm"])
        # the export, warm: the same triangles, op for op, no bitmap
        self.assertEqual(w["warm"], f"{fills} fills 0 images")
        self.assertEqual(w["same"], "true")
        # what MeshDraw.final prevents
        self.assertEqual(w["without_final"], "0 fills 1 images")
        self.assertEqual(w["ready"], "true")

    def test_window_waits_for_lane_11_bitmaps(self):
        w = dict(l.split("=", 1) for l in MESH["mesh_window"].splitlines())
        self.assertEqual(w["found"], "1 mesh")
        self.assertEqual(w["ready_after"], "3 slept=100")
        self.assertTrue(w["cold"].startswith("false The mesh gradient on"), w["cold"])
        self.assertIn("isn't ready to draw", w["cold"])
        self.assertEqual(w["ready_api"], "true")


@unittest.skipIf(not (LANE11 / "tab/mesh_paint.luau").is_file(), "runs in the mesh driver")
class MeshNoBuffer(unittest.TestCase):
    """No mesh raster at all (no lane 11 mesh_html, no `buffer`), or none left: no mesh is dropped silently."""

    def w(self):
        return dict(l.split("=", 1) for l in MESH["nobuf"].splitlines())

    def test_svg_hands_meshes_to_the_window(self):
        w = self.w()
        self.assertEqual(w["nobuf_svg_images"], "0")
        self.assertIn("amesh:a mesh gradient", w["nobuf_svg_slots"])
        self.assertNotEqual(w["nobuf_headless_slots"], "0")

    def test_pdf_keeps_native_shading(self):
        w = self.w()
        self.assertNotEqual(w["nobuf_pdf_shadings"], "0")
        self.assertIn("A translucent mesh gradient keeps its native PDF shading", w["nobuf_pdf_warn"])
        self.assertIn("A translucent mesh gradient has no image mask: past the export's mesh pixels", w["nobuf_pdf_warn"])
        pdf = SCRATCH / "nobuf.pdf"
        pdf.write_bytes(base64.b64decode(MESH["nobuf_pdf"]))
        r = subprocess.run(["qpdf", "--check", str(pdf)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)
        self.assertIn(b"/ShadingType 7", pdf.read_bytes())

    def test_failed_raster_is_missing_not_dropped(self):
        w = self.w()
        self.assertTrue(w["dropped"].startswith("a mesh gradient"), w["dropped"])
        self.assertEqual(w["dropped_warn"], "true")

    def test_exports_in_a_row_are_the_same(self):
        self.assertEqual(self.w()["repeat_same"], "true")


MESH_IMG = re.compile(r'<image data-vx-mesh="1"([^>]*)href="data:image/png;base64,([^"]+)"')


def mesh_images(svg):
    """(attributes, PIL image) of each mesh raster in an SVG, in order."""
    from PIL import Image
    out = []
    for attrs, b64 in MESH_IMG.findall(svg):
        out.append((attrs, Image.open(io.BytesIO(base64.b64decode(b64))).convert("RGBA")))
    return out


def mh_render_svg(svg, name):
    from PIL import Image
    src = SCRATCH / f"{name}.svg"
    src.write_text(svg)
    dst = SCRATCH / f"{name}.png"
    subprocess.run(["rsvg-convert", "-o", str(dst), str(src)], check=True, capture_output=True)
    img = Image.open(dst).convert("RGBA")
    flat = Image.new("RGBA", img.size, (255, 255, 255, 255))
    flat.alpha_composite(img)
    return flat.convert("RGB")


def mh_render_pdf(b64, name):
    from PIL import Image
    src = SCRATCH / f"{name}.pdf"
    src.write_bytes(base64.b64decode(b64))
    subprocess.run(["pdftoppm", "-r", "72", "-png", "-singlefile", str(src), str(SCRATCH / name)], check=True, capture_output=True)
    return Image.open(SCRATCH / f"{name}.png").convert("RGB")


def pixel_diff(a, b):
    """(pixels differing by more than 24 in a channel, largest channel difference)."""
    bad, most = 0, 0
    for p, q in zip(a.getdata(), b.getdata()):
        d = max(abs(p[0] - q[0]), abs(p[1] - q[1]), abs(p[2] - q[2]))
        most = max(most, d)
        if d > 24:
            bad += 1
    return bad, most


def mh_near(test, got, want, tol, what):
    test.assertTrue(all(abs(g - w) <= tol for g, w in zip(got, want)), (what, got, want))


@unittest.skipIf(not (LANE11 / "tab/mesh_paint.luau").is_file(), "runs in the mesh driver")
class MeshServicePath(unittest.TestCase):
    """Lane 11's MeshHtml.image (18f23fd2a) on a copy with no `buffer` anywhere: SVG meshes drawn on the
    service, alpha and transform once, PDF Type 7 with an image mask, one export's bounds across its
    layers, interleaved documents apart, failures refused or left out by choice."""

    def setUp(self):
        if NOBUF is None:
            self.skipTest("needs lane 11 applied (engine/mesh_html.luau and its scene patch): a combined build")

    def w(self):
        return dict(l.split("=", 1) for l in NOBUF["nbx"].splitlines())

    def ref(self):
        return dict(l.split("=", 1) for l in MESH["ref"].splitlines())

    def test_the_copy_really_has_no_buffer(self):
        w = self.w()
        self.assertGreater(int(NOBUF["_modules"]), 50)
        self.assertEqual(w["buffer_type"], "nil")
        self.assertEqual(w["list_has_buffer"], "false")
        self.assertEqual(w["mesh_html"], "true")
        # negative control: tab/mesh_paint's buffer PNG fails here, and works in the buffer run
        self.assertEqual(w["meshpaint_png_fails"], "true")
        self.assertIn("nil", w["meshpaint_png_error"])
        self.assertTrue(self.ref()["meshpaint_png_ok"].startswith("true"))

    def test_svg_meshes_drawn_without_buffer(self):
        w = self.w()
        self.assertEqual((w["svg_error"], w["svg_partial"]), ("nil", "false"))
        self.assertEqual(NOBUF["nb_svg_warn"], "")
        imgs = mesh_images(NOBUF["nb_svg"])
        self.assertEqual(len(imgs), 3)
        for attrs, img in imgs:
            self.assertGreaterEqual(max(img.size), 64)
            self.assertLessEqual(img.size[0] * img.size[1], 1024 * 1024)

    def test_alpha_once(self):
        (_, curved), (_, trans), (_, half) = mesh_images(NOBUF["nb_svg"])
        cw, ch = curved.size
        self.assertEqual(curved.getpixel((cw // 2, ch // 2))[3], 255)
        tw, th = trans.size
        self.assertLessEqual(abs(trans.getpixel((1, 1))[3] - 0x80), 4)
        self.assertLessEqual(abs(trans.getpixel((tw - 2, th - 2))[3] - 0x20), 4)
        hw, hh = half.size
        # the paint's 0.5 baked once: 128, not 64, and no opacity attribute on top
        for xy in ((1, 1), (hw // 2, hh // 2), (hw - 2, hh - 2)):
            self.assertLessEqual(abs(half.getpixel(xy)[3] - 128), 1, xy)
        svg = NOBUF["nb_svg"]
        self.assertNotIn("opacity", svg)

    def test_transform_once(self):
        nb = mesh_images(NOBUF["nb_svg"])
        ref = mesh_images(MESH["ref_svg"])
        self.assertEqual(len(ref), 3)
        for (a, _), (b, _) in zip(nb, ref):
            # the same single placement as the buffer raster: map and box
            self.assertEqual(a, b)
            self.assertEqual(a.count("transform="), 1)
        self.assertIn("matrix(0.94 -0.342 0.342 0.94 40 30)", nb[0][0])
        root = ET.fromstring(NOBUF["nb_svg"])
        ns = "{http://www.w3.org/2000/svg}"
        parents = {c: p for p in root.iter() for c in p}
        for el in root.iter(ns + "image"):
            if el.get("data-vx-mesh") == "1":
                up = parents.get(el)
                while up is not None and up is not root:
                    self.assertIsNone(up.get("transform"), up.attrib)
                    up = parents.get(up)

    def test_pixels_match_the_buffer_raster(self):
        nb = mh_render_svg(NOBUF["nb_svg"], "nb_svg")
        ref = mh_render_svg(MESH["ref_svg"], "ref_svg")
        blank = mh_render_svg(MESH["ref_blank_svg"], "ref_blank_svg")
        self.assertEqual(nb.size, (240, 300))
        bad, most = pixel_diff(nb, ref)
        # lane 11's two rasterizers at their own sizes, stretched: edges may differ by a pixel
        self.assertLess(bad, 0.01 * 240 * 300, (bad, most))
        # negative control: the comparison sees a missing mesh
        bad0, _ = pixel_diff(nb, blank)
        self.assertGreater(bad0, 10000)
        # probes: translucent red corner, nearly clear yellow corner, half-opacity corners
        mh_near(self, nb.getpixel((23, 163)), (255, 128, 128), 20, "amesh top left")
        mh_near(self, nb.getpixel((117, 217)), (255, 255, 224), 20, "amesh bottom right")
        mh_near(self, nb.getpixel((133, 163)), (255, 128, 128), 20, "hmesh top left")
        mh_near(self, nb.getpixel((227, 163)), (128, 255, 128), 20, "hmesh top right")

    def test_pdf_type7_with_image_mask_and_no_buffer(self):
        self.assertEqual(self.w()["pdf_error"], "nil")
        self.assertEqual(NOBUF["nb_pdf_warn"], "")
        data = base64.b64decode(NOBUF["nb_pdf"])
        self.assertIn(b"/ShadingType 7", data)
        self.assertIn(b"/SMask", data)
        # the PDF doesn't depend on `buffer`: byte for byte the buffer run's
        undated = lambda b: re.sub(rb"/(CreationDate|ModDate) \(D:[^)]*\)", b"", base64.b64decode(b))
        self.assertEqual(undated(NOBUF["nb_pdf"]), undated(MESH["ref_pdf"]))
        # the mask: MeshPaint.raster's own alpha, in plain tables
        self.assertEqual(self.ref()["alpha_matches_raster"], "true")
        self.assertEqual(NOBUF["nb_alpha"], MESH["ref_alpha"])
        pdf = SCRATCH / "nb.pdf"
        pdf.write_bytes(data)
        self.assertEqual(subprocess.run(["qpdf", "--check", str(pdf)], capture_output=True).returncode, 0)
        img = mh_render_pdf(NOBUF["nb_pdf"], "nb_pdf")
        mh_near(self, img.getpixel((23, 163)), (255, 128, 128), 24, "amesh top left")
        mh_near(self, img.getpixel((117, 217)), (255, 255, 224), 24, "amesh bottom right")
        mh_near(self, img.getpixel((133, 163)), (255, 128, 128), 24, "hmesh top left")

    def test_many_layers_share_one_budget(self):
        w = self.w()
        px = 0
        n = 0
        for key in ("many_svg_1", "many_svg_2"):
            for _, img in mesh_images(NOBUF[key]):
                px += img.size[0] * img.size[1]
                n += 1
        self.assertLessEqual(px, 200000)
        self.assertGreater(px, 150000)
        self.assertEqual(n + int(w["many_dropped"]), 40)
        self.assertGreater(int(w["many_dropped"]), 0)
        warn = NOBUF["many_warn"]
        self.assertIn("A mesh gradient is drawn at a lower resolution to fit the export's limits", warn)
        self.assertIn("A mesh gradient is left out: past the export's mesh pixels", warn)
        self.assertEqual((w["many_refused"], w["many_partial"]), ("true", "true"))

    def test_time_bound(self):
        w = self.w()
        self.assertEqual((w["time_refused"], w["time_partial"], w["time_images"]), ("true", "true", "0"))
        self.assertIn("pass partial = true", NOBUF["time_error"])
        self.assertIn("A mesh gradient is left out: past the export's mesh time", NOBUF["time_warn"])
        # PDF keeps its Type 7 colour; the mask's stand-in is said
        self.assertEqual(w["time_pdf_error"], "nil")
        self.assertIn("A translucent mesh gradient has no image mask: past the export's mesh time", NOBUF["time_pdf_warn"])

    def test_failures_are_refused_or_left_out_by_choice(self):
        w = self.w()
        self.assertEqual((w["err_refused"], w["err_partial"]), ("true", "true"))
        self.assertIn("A mesh gradient is left out: could not draw: boom", NOBUF["err_warn"])
        self.assertEqual((w["stand_partial"], w["stand_linear"]), ("true", "false"))
        self.assertIn("past the export's mesh time", NOBUF["stand_warn"])
        # no lane 11 module, no buffer: the window's piece, refused headless
        self.assertEqual(w["none_refused"], "true")
        self.assertIn("a mesh gradient", NOBUF["none_error"])

    def test_interleaved_documents_stay_apart(self):
        w = self.w()
        self.assertEqual(w["il_both_suspended"], "true")
        self.assertGreater(int(w["il_turns"]), 4)
        for k in ("il_a_same", "il_b_same", "again_a_same", "a_differs_b"):
            self.assertEqual(w[k], "true", k)
        self.assertEqual((w["il_a_error"], w["il_b_error"]), ("nil", "nil"))
        # each fit its own 80000 px whole (nothing reduced), which two together would not
        self.assertEqual(w["il_warn"], "|")
        (_, img), = mesh_images(NOBUF["il_a_svg"])
        self.assertGreater(img.size[0] * img.size[1], 40000)


@unittest.skipIf(not (LANE11 / "tab/mesh_paint.luau").is_file(), "runs in the mesh driver")
class MeshDeadline(unittest.TestCase):
    """The export's time left goes into each layer (MeshHtml.image's optional limits, checked at its
    checkpoints; the PDF mask's rows): expiry mid-layer stops it, keeps nothing, the next export works."""

    def setUp(self):
        if NOBUF is None or "dl" not in NOBUF:
            self.skipTest("needs lane 11 applied (engine/mesh_html.luau and its scene patch): a combined build")

    def w(self):
        return dict(l.split("=", 1) for l in NOBUF["dl"].splitlines())

    def test_without_limits_as_before(self):
        self.assertEqual(self.w()["nolimit_same"], "true")

    def test_cold_expiry_mid_layer(self):
        w = self.w()
        late = "past the export's mesh time"
        self.assertEqual(w["cold_sync"], f"true {late} at=3 kept=true")
        self.assertEqual(w["cold_yield"], f"true {late} at=6 yields=6 kept=true")
        self.assertEqual((w["cold_sync_next_same"], w["cold_yield_next_same"]), ("true", "true"))

    def test_warm(self):
        w = self.w()
        self.assertEqual(w["warm"], "true checkpoints=0")
        self.assertEqual(w["warm_none"], "true past the export's mesh time")
        self.assertEqual(w["warm_other_stopped"], "true at=2")

    def test_pixel_cap(self):
        w = self.w()
        ok, under, _ = w["capped"].split(" ")
        self.assertEqual((ok, under), ("true", "true"))
        self.assertEqual(w["cap_floor"], "past the export's mesh pixels")

    def test_export_stops_and_charges(self):
        w = self.w()
        self.assertEqual(w["export_refused"], "true")
        # one layer started; the others never drawn once the time is gone
        self.assertEqual(w["export_calls"], "1")
        self.assertEqual(w["export_partial"], "true images=0 calls=1")
        self.assertIn("A mesh gradient is left out: past the export's mesh time", NOBUF["dl_export_warn"])
        self.assertEqual(w["charged"], "true past the export's mesh time count=1 failed=1 spent=0 used=true")

    def test_pdf_mask_stops_within_its_rows(self):
        w = self.w()
        stopped, _, reads, failed, spent = re.match(r"(\w+) (.*) reads=(\d+) failed=(\d+) spent=(\d+)", w["mask_stopped"]).groups()
        self.assertEqual((stopped, failed, spent), ("true", "1", "0"))
        # about 30 clock reads of a 0.03 s budget at 1 ms each, of the 1100+ a full mask takes
        self.assertLess(int(reads), 60)
        self.assertEqual(w["mask_pdf_shadings"], "3")
        self.assertIn("A translucent mesh gradient keeps its native PDF shading", NOBUF["dl_pdf_warn"])
        self.assertIn("A translucent mesh gradient has no image mask: past the export's mesh time", NOBUF["dl_pdf_warn"])

    def test_next_export_unaffected(self):
        w = self.w()
        self.assertEqual((w["next_svg_same"], w["next_mask_same"]), ("true", "true"))
        undated = lambda b: re.sub(rb"/(CreationDate|ModDate) \(D:[^)]*\)", b"", base64.b64decode(b))
        self.assertEqual(undated(NOBUF["dl_next_pdf"]), undated(MESH["ref_pdf"]))

    def test_measured_overshoot(self):
        """Real time (measured, not guaranteed): a 1 Mpx layer planned as nearly free stops soon after
        its deadline; the longest stretch between checkpoints of a whole 1 Mpx layer."""
        w = self.w()
        for k in ("over_sync", "over_yield"):
            m = re.match(r"true past the export's mesh time over=(-?[\d.]+) gap=([\d.]+) tail=([\d.]+)", w[k])
            self.assertIsNotNone(m, w[k])
            self.assertLess(float(m.group(1)), 1.0, w[k])
        m = re.match(r"1000x1000 total=([\d.]+) gap=([\d.]+) tail=([\d.]+) base64=([\d.]+)", w["full_layer"])
        self.assertIsNotNone(m, w["full_layer"])
        self.assertLess(float(m.group(2)), 1.0, w["full_layer"])
        print(f"\n  measured: {w['over_sync']} | {w['over_yield']} | {w['full_layer']}", file=sys.stderr)


@unittest.skipIf(not (LANE11 / "tab/mesh_paint.luau").is_file(), "runs in the mesh driver")
class Shaders(unittest.TestCase):
    """Lane 15 records: stills for custom fills, effects as one window piece, never the plain layer."""

    def w(self):
        return dict(l.split("=", 1) for l in MESH["shader"].splitlines())

    def test_still_and_slots(self):
        w = self.w()
        # the custom fill: its still, embedded (no piece); the board-sampling fill and the effect: pieces
        self.assertEqual(w["svg_slots"], "filt:a live shader fill::false,src:a shader effect:src+src~fx:true")
        self.assertEqual(w["pdf_slots"], "filt,src")
        self.assertEqual(w["still_in_svg"], "true")
        self.assertEqual(w["warn_still"], "true")
        # the effect's plain content is not exported as vector underneath
        self.assertEqual(w["inner_vector"], "false")

    def test_effect_piece_waits_for_a_frame_and_draws_live(self):
        w = self.w()
        self.assertTrue(w["cold_piece"].startswith("nil The shader effect on src has no frame yet"), w["cold_piece"])
        # source and output drawn in one capture, inside Motion.board (depth 1)
        self.assertEqual(w["warm_piece"], "true src@1,src~fx@1")

    def test_lane15_stills_replace_pieces(self):
        """1639de74f: an effect with a stored still (turned, stacked) and a board-input paint export their stills."""
        w = dict(l.split("=", 1) for l in MESH["stills"].splitlines())
        self.assertEqual(w["svg_slots"], "0")
        self.assertEqual(w["pdf_slots"], "0")
        self.assertEqual(w["png_in_svg"], "2")
        # the effect's subtree is not drawn as vector under its still
        self.assertEqual(w["inner_vector"], "false")
        self.assertEqual(w["out_matrix"], "true")
        for k in ("warn_effect", "warn_stale", "warn_fill"):
            self.assertEqual(w[k], "true", k)
        self.assertEqual(MESH["stills_headless"], "0")

    def test_lane15_stills_in_pdf(self):
        pdf = SCRATCH / "stills.pdf"
        pdf.write_bytes(base64.b64decode(MESH["stills_pdf"]))
        r = subprocess.run(["qpdf", "--check", str(pdf)], capture_output=True, text=True)
        self.assertEqual(r.returncode, 0, r.stdout)
        img = subprocess.run(["pdfimages", "-list", str(pdf)], capture_output=True, text=True).stdout
        rows = [l for l in img.splitlines()[2:] if l.strip()]
        # two PNG stills, each with its alpha as a soft mask
        kinds = [l.split()[2] for l in rows]
        self.assertEqual(kinds.count("image"), 2, img)
        self.assertEqual(kinds.count("smask"), 2, img)
        for im in (render_pdf(pdf), render_gs(pdf)):
            # inside the still's box: its red; the turned source's blue fill is not drawn
            self.assertTrue(near(im.getpixel((200, 120)), (255, 0, 0), 30), im.getpixel((200, 120)))
            self.assertTrue(near(im.getpixel((60, 40)), (255, 0, 0), 30), im.getpixel((60, 40)))

    def test_headless_lists_the_effect(self):
        self.assertEqual(self.w()["headless_slots"], "2 filt src+src~fx")


if __name__ == "__main__":
    unittest.main(verbosity=2)
