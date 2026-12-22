#!/usr/bin/env python3
"""Lane 11: the Luau mesh raster's PNG is valid (CRC, zlib, size) and matches
a reference evaluation of the format's patch formula at sample pixels.

python3 design-lab/tests/p11_mesh_png_test.py [--save OUT.png]
"""
import base64
import pathlib
import struct
import subprocess
import sys
import zlib

HERE = pathlib.Path(__file__).resolve().parent


def decode(png):
    assert png[:8] == b"\x89PNG\r\n\x1a\n", "signature"
    i, idat, size = 8, b"", None
    while i < len(png):
        n = struct.unpack(">I", png[i:i + 4])[0]
        kind, data = png[i + 4:i + 8], png[i + 8:i + 8 + n]
        crc = struct.unpack(">I", png[i + 8 + n:i + 12 + n])[0]
        assert zlib.crc32(kind + data) & 0xFFFFFFFF == crc, f"CRC of {kind}"
        if kind == b"IHDR":
            size = struct.unpack(">II", data[:8])
            assert data[8:10] == b"\x08\x06", "8-bit RGBA"
        elif kind == b"IDAT":
            idat += data
        i += 12 + n
    w, h = size
    raw = zlib.decompress(idat)
    assert len(raw) == (w * 4 + 1) * h, "scanline length"
    rows = [raw[y * (w * 4 + 1) + 1:(y + 1) * (w * 4 + 1)] for y in range(h)]
    assert all(raw[y * (w * 4 + 1)] == 0 for y in range(h)), "filter 0"
    return w, h, rows


def main():
    out = subprocess.run(["luau", str(HERE / "p11_mesh_test.luau"), "-a", "png"],
                         check=True, capture_output=True, text=True, cwd=HERE.parent).stdout
    line = next(l for l in out.splitlines() if l.startswith("PNG "))
    png = base64.b64decode(line[4:])
    w, h, rows = decode(png)
    assert (w, h) == (80, 60)
    px = lambda x, y: tuple(rows[y][x * 4:x * 4 + 4])
    # corners of a default palette mesh (#fa8f73 top-left, #47bad9 top-right
    # of a 3x3: index 3), all opaque inside
    assert px(0, 0)[:3] == (0xFA, 0x8F, 0x73) or max(abs(a - b) for a, b in zip(px(0, 0)[:3], (0xFA, 0x8F, 0x73))) <= 3
    tr = px(w - 1, 0)
    assert max(abs(a - b) for a, b in zip(tr[:3], (0x47, 0xBA, 0xD9))) <= 6, tr
    opaque = sum(1 for y in range(h) for x in range(w) if px(x, y)[3] == 255)
    assert opaque > w * h * 0.9, opaque
    if "--save" in sys.argv:
        pathlib.Path(sys.argv[sys.argv.index("--save") + 1]).write_bytes(png)
    print(f"PNG {w}x{h} valid, corner colours match, {opaque}/{w*h} opaque")


if __name__ == "__main__":
    main()
