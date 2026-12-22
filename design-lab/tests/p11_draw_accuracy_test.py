#!/usr/bin/env python3
"""Lane 11: the mesh as tab/mesh_draw.luau draws it (triangles, each a
linear gradient plus a fading second one) against the format's own raster of the
same curved 3x3 six-colour mesh (mesh_paint.luau's reference), at 1x, at 4x
and turned 30 degrees. The draw commands come from
tests/p11_draw_test.luau -a dump; they are rasterized here with numpy at
pixel centres (no antialiasing), composited in order.

python3 design-lab/tests/p11_draw_accuracy_test.py [--save DIR]
"""
import pathlib
import subprocess
import sys
import unittest

import numpy as np

HERE = pathlib.Path(__file__).resolve().parent
SAVE = None


def dump(scale, deg):
    out = subprocess.run(["luau", "p11_draw_test.luau", "-a", "dump", str(scale), str(deg)],
                         cwd=HERE, capture_output=True, text=True, check=True).stdout.splitlines()
    w = h = None
    mp = None
    cmds = []
    ref = []
    i = 0
    while i < len(out):
        line = out[i]
        if line.startswith("SIZE "):
            w, h = map(int, line.split()[1:])
        elif line.startswith("MAP "):
            mp = list(map(float, line.split()[1:]))
        elif line.startswith("S ") or line.startswith("G "):
            cmds.append(line.split())
        elif line.startswith("REF "):
            rw, rh = map(int, line.split()[1:])
            for r in out[i + 1:i + 1 + rh]:
                ref.append([int(r[k:k + 2], 16) for k in range(0, len(r), 2)])
            ref = np.array(ref, dtype=np.float64).reshape(rh, rw, 4)
            break
        i += 1
    return w, h, mp, cmds, ref


def color(hx):
    return np.array([int(hx[k:k + 2], 16) for k in (1, 3, 5, 7)], dtype=np.float64)


def rasterize(w, h, cmds):
    img = np.zeros((h, w, 4))  # premultiplied, 0..1
    for c in cmds:
        pts = np.array(list(map(float, c[1:7]))).reshape(3, 2)
        x0, y0 = np.floor(pts.min(0)).astype(int)
        x1, y1 = np.ceil(pts.max(0)).astype(int)
        x0, y0, x1, y1 = max(x0, 0), max(y0, 0), min(x1 + 1, w), min(y1 + 1, h)
        if x0 >= x1 or y0 >= y1:
            continue
        ys, xs = np.mgrid[y0:y1, x0:x1] + 0.5
        inside = np.ones(xs.shape, bool)
        u, v = pts[1] - pts[0], pts[2] - pts[0]
        area = u[0] * v[1] - u[1] * v[0]
        for k in range(3):
            a, b = pts[k], pts[(k + 1) % 3]
            e = (b[0] - a[0]) * (ys - a[1]) - (b[1] - a[1]) * (xs - a[0])
            inside &= (e * np.sign(area)) >= 0
        if not inside.any():
            continue
        if c[0] == "S":
            col = np.broadcast_to(color(c[7]) / 255, xs.shape + (4,))
        else:
            gx1, gy1, gx2, gy2 = map(float, c[7:11])
            dx, dy = gx2 - gx1, gy2 - gy1
            t = np.clip(((xs - gx1) * dx + (ys - gy1) * dy) / (dx * dx + dy * dy), 0, 1)[..., None]
            c0, c1 = color(c[11]) / 255, color(c[12]) / 255
            col = c0 + (c1 - c0) * t
        a = col[..., 3:4]
        src = np.concatenate([col[..., :3] * a, a], -1)
        region = img[y0:y1, x0:x1]
        region[inside] = src[inside] + region[inside] * (1 - src[inside][..., 3:4])
    out = img.copy()
    al = np.maximum(out[..., 3:4], 1e-9)
    out[..., :3] = out[..., :3] / al
    return out * 255


def compare(scale, deg, name):
    w, h, mp, cmds, ref = dump(scale, deg)
    got = rasterize(w, h, cmds)
    a, b, c, d, e, f = mp
    # each picture pixel back into the box, the format's raster there
    ys, xs = np.mgrid[0:h, 0:w] + 0.5
    det = a * d - b * c
    bx = (d * (xs - e) - c * (ys - f)) / det
    by = (-b * (xs - e) + a * (ys - f)) / det
    rh, rw = ref.shape[:2]
    margin = 2.0  # box units off the edges (outline antialiasing aside)
    ok = (bx > margin) & (by > margin) & (bx < rw - margin) & (by < rh - margin)
    ix = np.clip(np.floor(bx).astype(int), 0, rw - 1)
    iy = np.clip(np.floor(by).astype(int), 0, rh - 1)
    want = ref[iy, ix]
    ok &= want[..., 3] >= 255
    diff = np.abs(got[..., :3] - want[..., :3]).max(-1)[ok]
    covered = (got[..., 3] >= 254.5)[ok].mean()
    if SAVE:
        from PIL import Image
        SAVE.mkdir(parents=True, exist_ok=True)
        Image.fromarray(np.clip(got, 0, 255).astype(np.uint8), "RGBA").save(SAVE / f"{name}.png")
    return diff, covered, len(cmds)


class Accuracy(unittest.TestCase):
    def check(self, scale, deg, name, mean_max, p99_max):
        diff, covered, n = compare(scale, deg, name)
        mean, p99 = diff.mean(), np.percentile(diff, 99)
        print(f"{name}: {n} fills, mean {mean:.2f}, p99 {p99:.1f}, max {diff.max():.0f} levels, covered {covered:.4f}")
        self.assertGreater(covered, 0.9999, "no holes between triangles")
        self.assertLess(mean, mean_max)
        self.assertLess(p99, p99_max)

    # (the format's raster is sampled at one point per pixel in the box; at 4x and
    # turned, nearest sampling of it adds its own step to the difference)
    def test_1x(self):
        self.check(1, 0, "mesh_1x", 1.5, 6)

    def test_4x(self):
        self.check(4, 0, "mesh_4x", 3.0, 12)

    def test_turned(self):
        self.check(1, 30, "mesh_turned30", 3.0, 12)


if __name__ == "__main__":
    if "--save" in sys.argv:
        k = sys.argv.index("--save")
        SAVE = pathlib.Path(sys.argv[k + 1])
        del sys.argv[k:k + 2]
    unittest.main()
