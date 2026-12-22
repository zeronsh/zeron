#!/usr/bin/env python3
"""Assemble the Zeron Design capture extension into a folder Chrome can load
(chrome://extensions, Developer mode, Load unpacked) or zip for a store.

    python3 design-lab/extension/build.py --out DIR [--zip FILE]

Adds the page script (design-lab/dom_bridge/bridge.js, compacted the same way
as for the plugin) and draws the icons. --grant PATTERN adds a host permission;
only the tests use it, to script a local page without a toolbar click.
"""
import argparse
import json
import shutil
import struct
import sys
import zipfile
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
sys.path.insert(0, str(HERE.parent / "parity"))
from p20_dom_bridge import BRIDGE, compact  # noqa: E402

FILES = ["popup.html", "popup.css", "popup.js", "background.js"]


def png(size):
    """A rounded accent square with a frame mark, as RGBA PNG bytes."""
    accent = (79, 107, 255)
    r = size * 0.22
    rows = []
    for y in range(size):
        row = bytearray([0])
        for x in range(size):
            cx, cy = x + 0.5, y + 0.5
            # rounded-rectangle coverage
            dx = max(r - cx, 0, cx - (size - r))
            dy = max(r - cy, 0, cy - (size - r))
            d = (dx * dx + dy * dy) ** 0.5
            a = max(0.0, min(1.0, r - d + 0.5)) if (dx or dy) else 1.0
            col = accent
            # white frame corners in the middle
            m = size * 0.28
            t = max(1.0, size * 0.09)
            inner = m <= cx <= size - m and m <= cy <= size - m
            edge = inner and (cx < m + t or cx > size - m - t or cy < m + t or cy > size - m - t)
            mid = abs(cx - size / 2) < size * 0.14 and abs(cy - size / 2) < size * 0.14
            if edge and not (abs(cx - size / 2) < size * 0.12 or abs(cy - size / 2) < size * 0.12):
                col = (255, 255, 255)
            elif mid:
                col = (255, 255, 255)
            row += bytes([col[0], col[1], col[2], int(a * 255)])
        rows.append(bytes(row))
    raw = zlib.compress(b"".join(rows), 9)

    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data) & 0xFFFFFFFF)

    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", size, size, 8, 6, 0, 0, 0))
            + chunk(b"IDAT", raw) + chunk(b"IEND", b""))


def build(out: Path, grant=None):
    out.mkdir(parents=True, exist_ok=True)
    manifest = json.loads((HERE / "manifest.json").read_text())
    if grant:
        manifest["host_permissions"] = list(grant)
    (out / "manifest.json").write_text(json.dumps(manifest, indent=2) + "\n")
    for f in FILES:
        shutil.copyfile(HERE / f, out / f)
    (out / "bridge.js").write_text(compact(BRIDGE.read_text()))
    for s in (16, 32, 48, 128):
        (out / f"icon{s}.png").write_bytes(png(s))
    return out


def main():
    ap = argparse.ArgumentParser()
    ap.add_argument("--out", required=True)
    ap.add_argument("--zip")
    ap.add_argument("--grant", action="append")
    a = ap.parse_args()
    out = build(Path(a.out), a.grant)
    if a.zip:
        with zipfile.ZipFile(a.zip, "w", zipfile.ZIP_DEFLATED) as z:
            for p in sorted(out.iterdir()):
                z.write(p, p.name)
    print(f"extension in {out}")


if __name__ == "__main__":
    main()
