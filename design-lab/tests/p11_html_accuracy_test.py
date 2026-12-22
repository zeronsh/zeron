"""Lane 11: the HTML export's mesh layers (engine/mesh_html.luau) against
the format's raster at the export's device pixels. tests/p11_html_test.luau -a dump
prints a layer's PNG, the old 128 px export and the reference; here the PNGs
are decoded with zlib (the deflate encoder must be valid), stretched over
the box the way a browser does (bilinear, pixel centres) and compared.
Synthetic fixtures; run from design-lab/tests on an assembled plugin.
`--save DIR` writes the decoded layers and references as PNGs."""
import base64
import struct
import subprocess
import sys
import zlib

import numpy as np

CASES = [  # box w, h, scale, fixture
    (400, 300, 2, "curved"),
    (400, 300, 1, "curved"),
    (1000, 1000, 2, "soft"),
    (400, 300, 2, "dented"),
    (600, 450, 1, "big"),
]


LEVELS = []  # --levels N: the density target to try


def decode(png):
    assert png[:8] == b"\x89PNG\r\n\x1a\n"
    i, idat = 8, b""
    w = h = None
    while i < len(png):
        n = struct.unpack(">I", png[i:i + 4])[0]
        kind = png[i + 4:i + 8]
        body = png[i + 8:i + 8 + n]
        crc = struct.unpack(">I", png[i + 8 + n:i + 12 + n])[0]
        assert zlib.crc32(png[i + 4:i + 8 + n]) == crc, f"{kind} crc"
        if kind == b"IHDR":
            w, h, depth, ctype = struct.unpack(">IIBB", body[:10])
            assert depth == 8 and ctype == 6
        elif kind == b"IDAT":
            idat += body
        i += 12 + n
    raw = zlib.decompress(idat)
    stride = w * 4
    assert len(raw) == (stride + 1) * h
    out = np.zeros((h, stride), np.int32)
    prev = np.zeros(stride, np.int32)
    for y in range(h):
        f = raw[y * (stride + 1)]
        line = np.frombuffer(raw, np.uint8, stride, y * (stride + 1) + 1).astype(np.int32)
        cur = np.zeros(stride, np.int32)
        for x in range(stride):
            a = cur[x - 4] if x >= 4 else 0
            b = prev[x]
            c = prev[x - 4] if x >= 4 else 0
            if f == 0:
                p = 0
            elif f == 1:
                p = a
            elif f == 2:
                p = b
            elif f == 3:
                p = (a + b) // 2
            else:
                pp = a + b - c
                pa, pb, pc = abs(pp - a), abs(pp - b), abs(pp - c)
                p = a if pa <= pb and pa <= pc else (b if pb <= pc else c)
            cur[x] = (line[x] + p) & 255
        out[y] = cur
        prev = cur
    return out.reshape(h, w, 4).astype(np.float64)


def stretch(img, W, H):
    """Bilinear over W x H with pixel centres and clamped edges (a browser's
    `background-size: 100% 100%`), premultiplied."""
    h, w, _ = img.shape
    pm = img.copy()
    pm[..., :3] *= pm[..., 3:4] / 255
    xs = (np.arange(W) + 0.5) * w / W - 0.5
    ys = (np.arange(H) + 0.5) * h / H - 0.5
    x0 = np.clip(np.floor(xs).astype(int), 0, w - 1)
    y0 = np.clip(np.floor(ys).astype(int), 0, h - 1)
    x1 = np.clip(x0 + 1, 0, w - 1)
    y1 = np.clip(y0 + 1, 0, h - 1)
    fx = np.clip(xs - np.floor(xs), 0, 1)[None, :, None]
    fy = np.clip(ys - np.floor(ys), 0, 1)[:, None, None]
    top = pm[y0][:, x0] * (1 - fx) + pm[y0][:, x1] * fx
    bot = pm[y1][:, x0] * (1 - fx) + pm[y1][:, x1] * fx
    return top * (1 - fy) + bot * fy


def premul(img):
    out = img.copy()
    out[..., :3] *= out[..., 3:4] / 255
    return out


def stats(a, ref):
    d = np.abs(a - ref).max(axis=2)
    inner = d[2:-2, 2:-2]
    return float(inner.mean()), float(np.percentile(inner, 99)), float(inner.max())


def run(case, save=None):
    w, h, scale, fx = case
    out = subprocess.run(["luau", "p11_html_test.luau", "-a", "dump", str(w), str(h), str(scale), fx] + LEVELS,
                         capture_output=True, text=True, check=True).stdout.split("\n")
    rec = {}
    for i, line in enumerate(out):
        k, _, v = line.partition(" ")
        if k in ("TIME", "TAG", "PNG", "OLD"):
            rec[k] = v
        elif k == "REF":
            rw, rh, _ = map(int, v.split())
            rec["REF"] = np.frombuffer(base64.b64decode(out[i + 1]), np.uint8).reshape(rh, rw, 4).astype(np.float64)
    ref = rec["REF"]
    RH, RW, _ = ref.shape
    new_png = base64.b64decode(rec["PNG"])
    old_png = base64.b64decode(rec["OLD"])
    new = decode(new_png)
    old = decode(old_png)
    rp = premul(ref)
    sn, so = stats(stretch(new, RW, RH), rp), stats(stretch(old, RW, RH), rp)
    if save:
        import os
        os.makedirs(save, exist_ok=True)
        tag = f"{fx}_{w}x{h}@{scale}"
        for name, img in (("new", stretch(new, RW, RH)), ("old", stretch(old, RW, RH)), ("ref", rp)):
            write_png(os.path.join(save, f"{tag}_{name}.png"), img)
    return {
        "case": f"{fx} {w}x{h} @{scale}",
        "layer": f"{new.shape[1]}x{new.shape[0]}",
        "bytes": len(new_png),
        "old_bytes": len(old_png),
        "time": float(rec["TIME"]),
        "new": sn,
        "old": so,
    }


def write_png(path, img):
    a = np.clip(img, 0, 255).astype(np.uint8)
    h, w, _ = a.shape
    raw = b"".join(b"\x00" + a[y].tobytes() for y in range(h))

    def chunk(k, d):
        return struct.pack(">I", len(d)) + k + d + struct.pack(">I", zlib.crc32(k + d))
    open(path, "wb").write(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 6, 0, 0, 0))
                           + chunk(b"IDAT", zlib.compress(raw, 9)) + chunk(b"IEND", b""))


def main():
    save = sys.argv[sys.argv.index("--save") + 1] if "--save" in sys.argv else None
    if "--levels" in sys.argv:
        LEVELS.append(sys.argv[sys.argv.index("--levels") + 1])
    bad = 0
    print(f"{'case':24} {'layer':>10} {'KiB':>6} {'s':>5}  new mean/p99/max     old mean/p99/max")
    for case in CASES:
        r = run(case, save)
        n, o = r["new"], r["old"]
        print(f"{r['case']:24} {r['layer']:>10} {r['bytes'] / 1024:6.0f} {r['time']:5.2f}  "
              f"{n[0]:5.2f} {n[1]:5.1f} {n[2]:5.0f}    {o[0]:5.2f} {o[1]:5.1f} {o[2]:5.0f}")
        # within a level on average, two at the 99th and at most, and never
        # worse than the old 128 px layer at its worst
        if not (n[0] <= 1.0 and n[1] <= 2 and n[2] <= max(2, o[2])):
            print(f"FAIL {r['case']}")
            bad += 1
    print("FAILED" if bad else "OK")
    sys.exit(1 if bad else 0)


if __name__ == "__main__":
    main()
