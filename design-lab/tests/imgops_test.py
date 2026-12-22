#!/usr/bin/env python3
"""engine/imgops.luau: background removal, replacement and tracing on synthetic scenes.

    python3 -B design-lab/tests/imgops_test.py

Needs luau and Pillow. Fixtures are made in memory.
"""
import base64, io, random, re, subprocess, unittest
from pathlib import Path
from PIL import Image, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent
DRIVER = HERE / "imgops_driver.luau"


def run(mode, im, params="{}", bg=None, fmt="PNG"):
    b = io.BytesIO()
    im.save(b, fmt, **({"quality": 92} if fmt == "JPEG" else {}))
    args = ["luau", str(DRIVER), "-a", mode, base64.b64encode(b.getvalue()).decode(), params]
    if bg is not None:
        bb = io.BytesIO()
        bg.save(bb, "PNG")
        args.append(base64.b64encode(bb.getvalue()).decode())
    out = subprocess.run(args, capture_output=True, text=True, timeout=300).stdout.splitlines()
    if not out or out[0].startswith("ERROR"):
        return None, (out[0] if out else "no output")
    return out[0].split("\t"), base64.b64decode(out[1])


def scene(w=240, h=180, backdrop=(232, 228, 220), noise=6, seed=3):
    rnd = random.Random(seed)
    im = Image.new("RGB", (w, h))
    px = im.load()
    for y in range(h):
        for x in range(w):
            shade = int(18 * y / h)
            px[x, y] = tuple(max(0, min(255, c - shade + rnd.randint(-noise, noise))) for c in backdrop)
    truth = Image.new("L", (w, h), 0)
    d, t = ImageDraw.Draw(im), ImageDraw.Draw(truth)
    d.ellipse((60, 40, 150, 130), fill=(200, 40, 40))
    t.ellipse((60, 40, 150, 130), fill=255)
    d.rectangle((130, 90, 190, 150), fill=(30, 60, 160))
    t.rectangle((130, 90, 190, 150), fill=255)
    d.ellipse((90, 70, 110, 90), fill=backdrop)  # a hole-coloured spot inside, not connected to the border
    return im, truth


def alpha_of(png):
    return Image.open(io.BytesIO(png)).convert("RGBA").getchannel("A")


def iou(a, truth, thr=128):
    A = [v >= thr for v in a.getdata()]
    T = [v >= 128 for v in truth.getdata()]
    inter = sum(1 for x, y in zip(A, T) if x and y)
    union = sum(1 for x, y in zip(A, T) if x or y)
    return inter / union


class Cutout(unittest.TestCase):
    def test_removes_backdrop_keeps_subject(self):
        im, truth = scene()
        head, png = run("cutout", im)
        self.assertEqual(head[0], "OK", head)
        a = alpha_of(png)
        self.assertGreater(iou(a, truth), 0.97)
        self.assertLess(a.getpixel((5, 5)), 5)
        self.assertGreater(a.getpixel((100, 60)), 250)
        # enclosed backdrop-coloured spot is part of the subject with contiguous fill
        self.assertGreater(a.getpixel((100, 80)), 200)

    def test_non_contiguous_removes_enclosed(self):
        im, _ = scene()
        head, png = run("cutout", im, "{contiguous=false}")
        self.assertLess(alpha_of(png).getpixel((100, 80)), 30)

    def test_jpeg_source_and_soft_edges(self):
        im, truth = scene()
        head, png = run("cutout", im, "{feather=2}", fmt="JPEG")
        self.assertEqual(head[0], "OK", head)
        a = alpha_of(png)
        self.assertGreater(iou(a, truth), 0.95)
        partial = sum(1 for v in a.getdata() if 10 < v < 245)
        self.assertGreater(partial, 50)

    def test_strokes_erase_and_keep(self):
        im, truth = scene()
        # erase the blue box, keep a patch of backdrop at the top left
        params = "{strokes={{mode='erase', r=40, pts={160/240,120/180}}, {mode='keep', r=12, pts={20/240,20/180,40/240,20/180}}}}"
        head, png = run("cutout", im, params)
        a = alpha_of(png)
        self.assertLess(a.getpixel((165, 125)), 10)
        self.assertGreater(a.getpixel((30, 20)), 240)
        self.assertGreater(a.getpixel((100, 60)), 250)

    def test_preserves_existing_alpha(self):
        im, truth = scene()
        rgba = im.convert("RGBA")
        rgba.putalpha(Image.new("L", im.size, 128))
        head, png = run("cutout", rgba)
        a = alpha_of(png)
        self.assertLessEqual(a.getpixel((100, 60)), 130)
        self.assertGreaterEqual(a.getpixel((100, 60)), 120)

    def test_already_transparent(self):
        rgba = Image.new("RGBA", (120, 90), (0, 0, 0, 0))
        ImageDraw.Draw(rgba).ellipse((30, 20, 90, 70), fill=(10, 200, 10, 255))
        head, png = run("cutout", rgba)
        self.assertEqual(head[4], "clear")
        self.assertEqual(alpha_of(png).tobytes(), rgba.getchannel("A").tobytes())

    def test_decontaminates_edges(self):
        im = Image.new("RGB", (160, 120), (0, 255, 0))
        d = ImageDraw.Draw(im)
        d.ellipse((40, 30, 120, 90), fill=(250, 250, 250))
        im = im.filter(ImageFilter.GaussianBlur(1.5))
        head, png = run("cutout", im)
        out = Image.open(io.BytesIO(png)).convert("RGBA")
        greenish = [p for p in out.getdata() if 20 < p[3] < 235 and p[1] > p[0] + 40]
        self.assertLess(len(greenish), 15)


    def test_busy_backdrop_uses_the_subject_model(self):
        import imgedit_native_test as N
        im, truth = N.make_scene("busy")
        im, truth = im.resize((480, 360), Image.LANCZOS), truth.resize((480, 360), Image.LANCZOS)
        meta, png = run("cutout", im, fmt="JPEG")
        self.assertIsNotNone(meta, png)
        iou, _ = N.scores(alpha_of(png), truth)
        self.assertGreater(iou, 0.85, f"IoU {iou:.3f}")
        # a plain studio backdrop keeps the colour model (sharp, unmixed edges)
        im2, truth2 = N.make_scene("studio")
        im2, truth2 = im2.resize((480, 360), Image.LANCZOS), truth2.resize((480, 360), Image.LANCZOS)
        meta2, png2 = run("cutout", im2, fmt="JPEG")
        iou2, band2 = N.scores(alpha_of(png2), truth2)
        self.assertGreater(iou2, 0.97, f"IoU {iou2:.3f}")


class Replace(unittest.TestCase):
    def test_colour_and_picture(self):
        im, truth = scene()
        head, png = run("replace", im, "{color='#102030'}")
        out = Image.open(io.BytesIO(png)).convert("RGBA")
        self.assertEqual(out.getpixel((4, 4)), (16, 32, 48, 255))
        r, g, b, a = out.getpixel((100, 60))
        self.assertTrue(r > 180 and g < 70 and a == 255)
        bg = Image.new("RGB", (64, 32), (250, 200, 0))
        head, png = run("replace", im, "{}", bg=bg)
        out = Image.open(io.BytesIO(png)).convert("RGBA")
        self.assertEqual(out.size, im.size)
        self.assertEqual(out.getpixel((4, 170))[:3], (250, 200, 0))
        self.assertTrue(all(p[3] == 255 for p in out.getdata()))


def logo(w=200, h=200):
    im = Image.new("RGB", (w, h), (255, 255, 255))
    d = ImageDraw.Draw(im)
    d.ellipse((20, 20, 180, 180), fill=(20, 40, 120))
    d.ellipse((60, 60, 140, 140), fill=(255, 255, 255))
    d.rectangle((90, 30, 110, 170), fill=(230, 120, 20))
    return im


def polygons(d):
    out, cur = [], []
    toks = d.split()
    i = 0
    while i < len(toks):
        t = toks[i]
        if t == "M":
            cur = [(float(toks[i + 1]), float(toks[i + 2]))]
            i += 3
        elif t == "L":
            cur.append((float(toks[i + 1]), float(toks[i + 2])))
            i += 3
        elif t == "C":
            cur.append((float(toks[i + 5]), float(toks[i + 6])))
            i += 7
        elif t == "Z":
            out.append(cur)
            i += 1
        else:
            raise ValueError(t)
    return out


def raster(paths, w, h):
    im = Image.new("L", (w, h), 0)
    for poly in paths:
        mask = Image.new("L", (w, h), 0)
        ImageDraw.Draw(mask).polygon(poly, fill=255)
        im = Image.fromarray(None) if False else Image.eval(Image.merge("L", [im]), lambda v: v)
        # even-odd: xor
        a, b = im.load(), mask.load()
        for y in range(h):
            for x in range(w):
                if b[x, y]:
                    a[x, y] = 255 - a[x, y]
    return im


class Trace(unittest.TestCase):
    def test_logo_layers(self):
        im = logo()
        head, svg = run("trace", im, "{colors=4, detail=6}")
        self.assertEqual(head[0], "OK", head)
        svg = svg.decode()
        self.assertTrue(svg.startswith("<svg"))
        fills = re.findall(r'fill="(#[0-9a-f]{6})"', svg)
        self.assertEqual(head[4], "true")  # white backdrop dropped
        self.assertEqual(len(fills), 2)
        def near(hexs, rgb):
            c = tuple(int(hexs[i:i + 2], 16) for i in (1, 3, 5))
            return sum(abs(a - b) for a, b in zip(c, rgb)) < 30
        self.assertTrue(any(near(f, (20, 40, 120)) for f in fills))
        self.assertTrue(any(near(f, (230, 120, 20)) for f in fills))
        # the bottom (navy, stacked) layer: ring plus bar, with the hole
        ds = re.findall(r' d="([^"]+)"', svg)
        bottom = raster(polygons(ds[0]), 200, 200)
        self.assertEqual(bottom.getpixel((100, 25)), 255)  # bar top is covered by stacking
        self.assertEqual(bottom.getpixel((75, 100)), 0)    # hole stays open
        self.assertEqual(bottom.getpixel((30, 100)), 255)
        self.assertEqual(bottom.getpixel((5, 5)), 0)

    def test_keep_background_and_smooth_zero(self):
        head, svg = run("trace", logo(), "{colors=3, background='keep', smooth=0}")
        svg = svg.decode()
        self.assertEqual(head[4], "false")
        self.assertNotIn(" C ", svg)
        self.assertEqual(len(re.findall("<path", svg)), 3)

    def test_transparent_refused(self):
        head, err = run("trace", Image.new("RGBA", (64, 64), (0, 0, 0, 0)))
        self.assertIsNone(head)
        self.assertIn("transparent", err)


if __name__ == "__main__":
    unittest.main()
