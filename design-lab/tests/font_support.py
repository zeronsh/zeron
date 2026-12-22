"""Shared helpers for the font tests: tiny synthetic SFNT files (no real font data)."""
import struct


def make_font(family, weight=400, italic=False, upem=1000, asc=900, desc=-250, gap=0, typo=None, sub=None):
    """A minimal TrueType file with head, hhea, OS/2 and name tables: enough for read_faces."""
    head = bytearray(54)
    struct.pack_into(">I", head, 0, 0x00010000)
    struct.pack_into(">I", head, 12, 0x5F0F3CF5)
    struct.pack_into(">H", head, 18, upem)
    struct.pack_into(">H", head, 44, 2 if italic else 0)
    hhea = bytearray(36)
    struct.pack_into(">I", hhea, 0, 0x00010000)
    struct.pack_into(">hhh", hhea, 4, asc, desc, gap)
    os2 = bytearray(96)
    struct.pack_into(">H", os2, 0, 4)
    struct.pack_into(">H", os2, 4, weight)
    sel = (1 if italic else 0) | (128 if typo else 0) | (0 if italic else 64)
    struct.pack_into(">H", os2, 62, sel)
    if typo:
        struct.pack_into(">hhh", os2, 68, *typo)
    sub = sub or ("Italic" if italic else "Regular")
    strings = [(1, family), (2, sub)]
    recs, data = b"", b""
    for nid, text in strings:
        enc = text.encode("utf-16-be")
        recs += struct.pack(">6H", 3, 1, 0x409, nid, len(enc), len(data))
        data += enc
    name = struct.pack(">HHH", 0, len(strings), 6 + len(recs)) + recs + data
    tables = sorted({b"head": bytes(head), b"hhea": bytes(hhea), b"OS/2": bytes(os2), b"name": name}.items())
    n = len(tables)
    out = struct.pack(">IHHHH", 0x00010000, n, 64, 2, 0)
    offset = 12 + 16 * n
    body = b""
    for tag, t in tables:
        out += struct.pack(">4sIII", tag, 0, offset + len(body), len(t))
        body += t + b"\0" * (-len(t) % 4)
    return out + body
