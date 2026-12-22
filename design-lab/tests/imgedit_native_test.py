#!/usr/bin/env python3
"""Native image path (crates/imgedit) against the Luau path and ground truth.

    IMGEDIT_CLI=<target>/release/examples/imgedit_cli python3 -B design-lab/tests/imgedit_native_test.py

Builds the CLI first if needed:
    CARGO_TARGET_DIR=... cargo build --release -p zeron-imgedit --example imgedit_cli
Needs luau and Pillow. Scenes are made in memory, scratch goes under ~/Documents/dev/tmp.
Prints timings and edge scores (IoU, mean alpha error in the edge band) per scene.
"""
import base64
import io
import json
import os
from pathlib import Path
import random
import subprocess
import tempfile
import time
import unittest

from PIL import Image, ImageChops, ImageDraw, ImageFilter

HERE = Path(__file__).resolve().parent
DRIVER = HERE / "imgedit_native_driver.luau"
OPS_DRIVER = HERE / "imgops_driver.luau"
SCRATCH = Path(os.environ.get("DEVTMP", Path.home() / "Documents/dev/tmp"))
CLI = Path(os.environ.get("IMGEDIT_CLI", SCRATCH / "lane18/target/release/examples/imgedit_cli"))


class Native:
    def __init__(self):
        self.p = subprocess.Popen([str(CLI)], stdin=subprocess.PIPE, stdout=subprocess.PIPE, text=True)

    def call(self, **args):
        self.p.stdin.write(json.dumps(args) + "\n")
        self.p.stdin.flush()
        r = json.loads(self.p.stdout.readline())
        if "error" in r:
            raise RuntimeError(r["error"])
        return r["ok"], r["ms"]

    def close(self):
        self.p.stdin.close()
        self.p.wait(timeout=10)


def b64(im, fmt="JPEG"):
    b = io.BytesIO()
    im.save(b, fmt, **({"quality": 92} if fmt == "JPEG" else {}))
    return base64.b64encode(b.getvalue()).decode()


def lua_table(gr):
    def arr(xs):
        return "{" + ",".join(f"{x:g}" for x in xs) + "}"
    return (f"return {{w={gr['w']},h={gr['h']},sx={gr['sx']},sy={gr['sy']},"
            f"r={arr(gr['r'])},g={arr(gr['g'])},b={arr(gr['b'])},a={arr(gr['a'])}}}")


def soft(draw_fn, w, h, k=3):
    """A drawn shape's anti-aliased mask (supersampled)."""
    big = Image.new("L", (w * k, h * k), 0)
    draw_fn(ImageDraw.Draw(big), k)
    return big.resize((w, h), Image.LANCZOS)


def subject(d, k, fill):
    """A portrait-like subject: head, neck, shoulders and a few loose strands."""
    s = lambda *v: [x * k for x in v]
    d.ellipse(s(640, 220, 960, 600), fill=fill)
    d.rectangle(s(730, 560, 870, 700), fill=fill)
    d.rounded_rectangle(s(470, 660, 1130, 1200), radius=180 * k, fill=fill)
    for i in range(9):
        x = 650 + i * 36
        d.line(s(x, 250, x - 40 + i * 9, 150 + (i % 3) * 20), fill=fill, width=3 * k)


def make_scene(kind, w=1600, h=1200, seed=7):
    rnd = random.Random(seed)
    if kind == "studio":
        bg = Image.linear_gradient("L").resize((w, h)).convert("RGB")
        bg = Image.merge("RGB", [bg.getchannel(0).point(lambda v: 200 + v // 8)] * 2 + [bg.getchannel(0).point(lambda v: 215 + v // 10)])
    else:
        # busy: warm-to-cool gradient, bokeh discs, foliage-like blobs, grain
        bg = Image.new("RGB", (w, h))
        px = bg.load()
        for y in range(0, h, 4):
            for x in range(0, w, 4):
                c = (int(90 + 120 * x / w), int(120 + 60 * y / h), int(170 - 100 * x / w))
                for dy in range(4):
                    for dx in range(4):
                        px[x + dx, y + dy] = c
        d = ImageDraw.Draw(bg)
        for _ in range(260):
            r = rnd.randint(8, 70)
            x, y = rnd.randint(-r, w), rnd.randint(-r, h)
            col = rnd.choice([(250, 220, 120), (90, 160, 70), (40, 90, 50), (230, 120, 60), (160, 200, 230), (60, 60, 90)])
            d.ellipse((x, y, x + r * 2, y + r), fill=col)
        bg = bg.filter(ImageFilter.GaussianBlur(3))
    truth = soft(lambda d, k: subject(d, k, 255), w, h)
    face = Image.new("RGB", (w, h), (176, 92, 70))
    # shading on the subject
    shade = Image.linear_gradient("L").rotate(90).resize((w, h)).point(lambda v: v // 5)
    face = ImageChops.subtract(face, Image.merge("RGB", [shade] * 3))
    im = Image.composite(face, bg, truth)
    if kind == "busy":
        noise = Image.effect_noise((w, h), 10).convert("L")
        im = ImageChops.add(im, Image.merge("RGB", [noise.point(lambda v: v // 12)] * 3), 1, -10)
    return im, truth


def scores(alpha, truth):
    a, t = alpha.load(), truth.load()
    w, h = truth.size
    inter = union = 0
    band_err = band_n = 0
    edge = truth.filter(ImageFilter.MaxFilter(9)).point(lambda v: 255 if v > 0 else 0)
    inner = truth.filter(ImageFilter.MinFilter(9)).point(lambda v: 255 if v == 255 else 0)
    e, i_ = edge.load(), inner.load()
    for y in range(0, h, 2):
        for x in range(0, w, 2):
            ia, it = a[x, y] > 127, t[x, y] > 127
            inter += ia and it
            union += ia or it
            if e[x, y] and not i_[x, y]:
                band_err += abs(a[x, y] - t[x, y])
                band_n += 1
    return inter / max(1, union), band_err / max(1, band_n) / 255


@unittest.skipUnless(CLI.is_file(), f"native CLI not built at {CLI}")
class NativePath(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        SCRATCH.mkdir(parents=True, exist_ok=True)
        cls.tmp = Path(tempfile.mkdtemp(prefix="imgedit-native-", dir=SCRATCH))
        (cls.tmp / "tests").mkdir()
        (cls.tmp / "overlay/engine").mkdir(parents=True)
        for name in ("imgops.luau", "imgcodec.luau"):
            (cls.tmp / "overlay/engine" / name).write_bytes((HERE.parent / "overlay/engine" / name).read_bytes())
        (cls.tmp / "tests/driver.luau").write_bytes(DRIVER.read_bytes())
        cls.n = Native()
        cls.report = []

    @classmethod
    def tearDownClass(cls):
        cls.n.close()
        import shutil
        shutil.rmtree(cls.tmp, ignore_errors=True)
        for line in cls.report:
            print(line)

    def native_cutout(self, im, params="{}"):
        n = self.n
        t0 = time.perf_counter()
        d, ms_d = n.call(action="decode", base64=b64(im))
        gr, ms_g = n.call(action="grid", token=d["token"], side=512)
        (self.tmp / "tests/grid.luau").write_text(lua_table(gr))
        out = subprocess.run(["luau", str(self.tmp / "tests/driver.luau"), "-a", str(d["w"]), str(d["h"]), params],
                             capture_output=True, text=True, timeout=300).stdout.splitlines()
        self.assertTrue(out and out[0].startswith("OK"), out[:1])
        mask_s = float(out[0].split("\t")[2])
        res, ms_a = n.call(action="apply", token=d["token"], mask=json.loads(out[1]))
        total = time.perf_counter() - t0
        n.call(action="release", token=d["token"])
        png = base64.b64decode(res["base64"])
        return Image.open(io.BytesIO(png)).convert("RGBA"), dict(decode=ms_d, grid=ms_g, mask=mask_s * 1000, apply=ms_a, total=total * 1000)

    def luau_cutout(self, im, params="{}"):
        t0 = time.perf_counter()
        out = subprocess.run(["luau", "-O2", str(OPS_DRIVER), "-a", "cutout", b64(im), params],
                             capture_output=True, text=True, timeout=600).stdout.splitlines()
        self.assertTrue(out and out[0].startswith("OK"), out[:1])
        return Image.open(io.BytesIO(base64.b64decode(out[1]))).convert("RGBA"), (time.perf_counter() - t0) * 1000

    def test_studio_2mp_matches_luau_and_truth(self):
        im, truth = make_scene("studio")
        nat, t = self.native_cutout(im)
        self.assertEqual(nat.size, (1600, 1200), "full size kept")
        lua, lt = self.luau_cutout(im)
        iou, band = scores(nat.getchannel("A"), truth)
        diff = ImageChops.difference(nat.getchannel("A"), lua.getchannel("A"))
        mean = sum(i * c for i, c in enumerate(diff.histogram())) / (1600 * 1200)
        self.report.append(f"studio 2MP native ms {t} | luau total ms {lt:.0f} | IoU {iou:.4f} band err {band:.3f} | native-vs-luau mean alpha diff {mean:.2f}")
        self.assertGreater(iou, 0.97)
        self.assertLess(band, 0.12)
        self.assertLess(mean, 2.0, "the native pass follows the Luau one")
        self.assertLess(t["apply"], 1500)

    def test_busy_photo_edges(self):
        im, truth = make_scene("busy")
        nat, t = self.native_cutout(im)
        iou, band = scores(nat.getchannel("A"), truth)
        self.report.append(f"busy 2MP native ms {t} | IoU {iou:.4f} band err {band:.3f}")
        self.assertGreater(iou, 0.9, "a busy backdrop falls back to the subject model")
        # brush strokes still apply on top: a keep stroke down the neck, an erase stroke on the backdrop
        strokes = "{strokes={{mode='keep',r=30,pts={0.5,0.4, 0.5,0.6}},{mode='erase',r=60,pts={0.1,0.2, 0.2,0.3}}}}"
        fixed, _ = self.native_cutout(im, strokes)
        iou2, band2 = scores(fixed.getchannel("A"), truth)
        self.report.append(f"busy 2MP + keep strokes IoU {iou2:.4f} band err {band2:.3f}")
        self.assertGreater(iou2, iou - 0.01)

    def test_large_picture_keeps_full_size(self):
        im = Image.new("RGB", (6000, 4000), (230, 230, 230))
        ImageDraw.Draw(im).ellipse((2000, 1000, 4000, 3000), fill=(30, 30, 200))
        nat, t = self.native_cutout(im)
        self.assertEqual(nat.size, (6000, 4000), "24 MP edited at full size")
        self.report.append(f"24MP native ms {t}")


if __name__ == "__main__":
    unittest.main()
