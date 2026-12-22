#!/usr/bin/env python3
"""engine/imgcodec.luau against Pillow: PNG/JPEG decode and PNG encode.

    python3 -B design-lab/tests/imgcodec_test.py

Needs luau on PATH and Pillow. Fixtures are made in memory, never written.
"""
import base64, io, random, subprocess, unittest
from pathlib import Path
from PIL import Image

HERE = Path(__file__).resolve().parent
DRIVER = HERE / "imgcodec_driver.luau"


def run(mode, data, cap=None):
    args = ["luau", str(DRIVER), "-a", mode, base64.b64encode(data).decode()]
    if cap:
        args.append(str(cap))
    out = subprocess.run(args, capture_output=True, text=True, timeout=120).stdout.splitlines()
    if out and out[0].startswith("ERROR"):
        return None, out[0][6:]
    head = out[0].split()
    return (int(head[0]), int(head[1]), int(head[2]), base64.b64decode(out[1])), None


def picture(w=67, h=45, mode="RGBA"):
    rnd = random.Random(7)
    im = Image.new("RGBA", (w, h))
    px = im.load()
    for y in range(h):
        for x in range(w):
            px[x, y] = ((x * 255) // w, (y * 255) // h, (x * y) % 256,
                        255 if (x // 8 + y // 8) % 3 else rnd.randrange(256))
    return im.convert(mode) if mode != "RGBA" else im


def photo(w=96, h=64):
    im = Image.new("RGB", (w, h))
    px = im.load()
    for y in range(h):
        for x in range(w):
            px[x, y] = (128 + int(100 * ((x / w) - 0.5)), (x * 3 + y * 2) % 256, 200 if (x - 40) ** 2 + (y - 30) ** 2 < 300 else 40)
    return im


def png(im, **kw):
    b = io.BytesIO()
    im.save(b, "PNG", **kw)
    return b.getvalue()


def jpeg(im, **kw):
    b = io.BytesIO()
    im.save(b, "JPEG", **kw)
    return b.getvalue()


def rgba_bytes(im):
    return im.convert("RGBA").tobytes()


class Decode(unittest.TestCase):
    def exact(self, data, ref):
        res, err = run("decode", data)
        self.assertIsNone(err)
        w, h, scale, raw = res
        self.assertEqual((w, h, scale), (ref.width, ref.height, 1))
        self.assertEqual(raw, rgba_bytes(ref))

    def test_png_rgba(self):
        im = picture()
        self.exact(png(im), im)

    def test_png_rgb_gray_la_palette(self):
        for mode in ("RGB", "L", "LA", "P"):
            im = picture(mode=mode)
            with self.subTest(mode=mode):
                self.exact(png(im), im)

    def test_png_bilevel_and_16bit(self):
        im = picture(mode="1")
        self.exact(png(im), im)
        im16 = picture(mode="RGB").convert("I;16") if False else None
        # 16-bit RGBA via raw chunk writer: Pillow saves "I;16" grayscale
        g = Image.new("I;16", (33, 21))
        g.putdata([(i * 997) % 65536 for i in range(33 * 21)])
        res, err = run("decode", png(g))
        self.assertIsNone(err)
        w, h, _, raw = res
        expect = bytes(v for i in range(33 * 21) for v in (((i * 997) % 65536) >> 8,) * 3 + (255,))
        self.assertEqual(raw, expect)

    def test_png_interlaced(self):
        im = picture()
        # Pillow can't write Adam7; use a known interlaced fixture built by the encoder below
        try:
            import zlib, struct
        except ImportError:
            self.skipTest("no zlib")
        w, h = im.size
        data = rgba_bytes(im)
        passes = [(0, 0, 8, 8), (4, 0, 8, 8), (0, 4, 4, 8), (2, 0, 4, 4), (0, 2, 2, 4), (1, 0, 2, 2), (0, 1, 1, 2)]
        raw = b""
        for x0, y0, dx, dy in passes:
            xs = list(range(x0, w, dx))
            if not xs:
                continue
            for y in range(y0, h, dy):
                raw += b"\0" + b"".join(data[(y * w + x) * 4:(y * w + x) * 4 + 4] for x in xs)

        def chunk(t, d):
            return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d))
        f = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 1)) + \
            chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b"")
        self.assertEqual(Image.open(io.BytesIO(f)).convert("RGBA").tobytes(), data)
        self.exact(f, im)

    def close(self, data, ref, mean=3.0):
        res, err = run("decode", data)
        self.assertIsNone(err, err)
        w, h, scale, raw = res
        self.assertEqual((w, h), ref.size)
        want = rgba_bytes(ref)
        diff = [abs(a - b) for a, b in zip(raw, want)]
        self.assertLess(sum(diff) / len(diff), mean)
        return raw

    def test_jpeg_baseline_variants(self):
        im = photo()
        for sub in (0, 1, 2):
            with self.subTest(subsampling=sub):
                self.close(jpeg(im, quality=92, subsampling=sub), Image.open(io.BytesIO(jpeg(im, quality=92, subsampling=sub))))

    def test_jpeg_odd_size_gray_restart(self):
        im = photo(53, 37)
        d = jpeg(im, quality=90)
        self.close(d, Image.open(io.BytesIO(d)))
        g = jpeg(im.convert("L"), quality=90)
        self.close(g, Image.open(io.BytesIO(g)))
        # restart markers (Pillow passes restart_marker_blocks to libjpeg)
        r = jpeg(im, quality=90, restart_marker_blocks=2)
        self.assertIn(b"\xff\xdd", r)
        self.close(r, Image.open(io.BytesIO(r)))

    def test_jpeg_progressive(self):
        im = photo(101, 70)
        for sub in (0, 2):
            d = jpeg(im, quality=88, progressive=True, subsampling=sub)
            with self.subTest(subsampling=sub):
                self.close(d, Image.open(io.BytesIO(d)))

    def test_jpeg_exif_orientation(self):
        im = photo(40, 24)
        ex = Image.Exif()
        ex[0x0112] = 6
        d = jpeg(im, quality=95, exif=ex.tobytes())
        res, err = run("decode", d)
        self.assertIsNone(err)
        self.assertEqual(res[:2], (24, 40))
        from PIL import ImageOps
        ref = ImageOps.exif_transpose(Image.open(io.BytesIO(d)))
        self.close(d, ref)

    def test_large_is_downscaled(self):
        im = photo(200, 120)
        res, err = run("decode", png(im), cap=5000)
        self.assertIsNone(err)
        self.assertEqual(res[:3], (50, 30, 4))

    def test_refusals(self):
        b = io.BytesIO()
        Image.new("RGB", (8, 8)).save(b, "WEBP")
        self.assertIn("WebP", run("decode", b.getvalue())[1])
        self.assertIn("isn't a PNG or JPEG", run("decode", b"hello world")[1])
        bad = png(picture())
        self.assertIsNotNone(run("decode", bad[:len(bad) // 2])[1])


class Encode(unittest.TestCase):
    def test_round_trip_exact(self):
        for im in (picture(), photo().convert("RGBA")):
            res, err = run("png", png(im))
            self.assertIsNone(err)
            out = Image.open(io.BytesIO(res[3]))
            out.load()
            self.assertEqual(out.mode, "RGBA")
            self.assertEqual(out.tobytes(), rgba_bytes(im))

    def test_compresses_flat_areas(self):
        im = Image.new("RGBA", (300, 200), (0, 0, 0, 0))
        im.paste((200, 30, 30, 255), (100, 50, 200, 150))
        res, err = run("png", png(im))
        self.assertIsNone(err)
        self.assertLess(len(res[3]), 6000)
        self.assertEqual(Image.open(io.BytesIO(res[3])).convert("RGBA").tobytes(), im.tobytes())


if __name__ == "__main__":
    unittest.main()
