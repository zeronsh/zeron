#!/usr/bin/env python3
"""Write Figma fixtures in the real binary formats, without Figma.

A Kiwi binary schema (Figma's field names, types and enums for the parts the
importer reads) and a message are encoded exactly as kiwi does, compressed
with CPython's zlib (raw DEFLATE) and libzstd, framed as a `fig-kiwi`
archive, and wrapped like Figma's own exports: a ZIP with canvas.fig,
meta.json, thumbnail.png and images/<sha1>. The clipboard fixture follows
Figma's text/html clipboard layout. Every fixture is also written as a Luau
module holding base64 (the Luau CLI has no file I/O, and long strings would
rewrite CR LF inside binary data).

    python3 -I make_fixtures.py OUT_DIR
"""
import base64
import hashlib
import io
import json
import math
import random
import struct
import sys
import zipfile
import zlib
from compression import zstd
from pathlib import Path

# ── kiwi encoding ──────────────────────────────────────────────────────────
BUILTIN = ["bool", "byte", "int", "uint", "float", "string", "int64", "uint64"]


def varuint(v):
    out = bytearray()
    v &= 0xFFFFFFFF
    while True:
        b = v & 127
        v >>= 7
        if v:
            out.append(b | 128)
        else:
            out.append(b)
            return bytes(out)


def varint(v):
    return varuint(((v << 1) ^ (v >> 31)) & 0xFFFFFFFF)


def varuint64(v):
    out = bytearray()
    for i in range(8):
        b = v & 127
        v >>= 7
        if v:
            out.append(b | 128)
        else:
            out.append(b)
            return bytes(out)
    out.append(v & 255)
    return bytes(out)


def kfloat(v):
    bits = struct.unpack("<I", struct.pack("<f", v))[0]
    bits = ((bits >> 23) | (bits << 9)) & 0xFFFFFFFF
    if bits & 255 == 0:
        return b"\0"
    return struct.pack("<I", bits)


def kstr(s):
    return s.encode() + b"\0"


class Schema:
    def __init__(self, defs):
        # defs: [(name, kind, [(field, type, is_array)])]; values are 1-based
        self.defs = defs
        self.index = {d[0]: i for i, d in enumerate(defs)}

    def binary(self):
        out = bytearray(varuint(len(self.defs)))
        kinds = {"ENUM": 0, "STRUCT": 1, "MESSAGE": 2}
        for name, kind, fields in self.defs:
            out += kstr(name) + bytes([kinds[kind]]) + varuint(len(fields))
            for i, f in enumerate(fields):
                if kind == "ENUM":
                    fname, value = f
                    out += kstr(fname) + varint(0) + b"\0" + varuint(value)
                    continue
                fname, ftype, arr = f
                t = ~BUILTIN.index(ftype) if ftype in BUILTIN else self.index[ftype]
                out += kstr(fname) + varint(t) + bytes([1 if arr else 0]) + varuint(i + 1)
        return bytes(out)

    def encode(self, tname, value):
        name, kind, fields = self.defs[self.index[tname]]
        if kind == "ENUM":
            for fname, v in fields:
                if fname == value:
                    return varuint(v)
            raise KeyError(f"{tname}.{value}")
        out = bytearray()
        for i, (fname, ftype, arr) in enumerate(fields):
            if kind == "STRUCT":
                out += self.one(ftype, arr, value[fname])
            elif fname in value and value[fname] is not None:
                out += varuint(i + 1) + self.one(ftype, arr, value[fname])
        if kind == "MESSAGE":
            out += varuint(0)
        unknown = set(value) - {f[0] for f in fields}
        if unknown:
            raise KeyError(f"{tname} has no {sorted(unknown)}")
        return bytes(out)

    def one(self, ftype, arr, v):
        if arr:
            if ftype == "byte":
                return varuint(len(v)) + bytes(v)
            return varuint(len(v)) + b"".join(self.one(ftype, False, x) for x in v)
        if ftype == "bool":
            return b"\1" if v else b"\0"
        if ftype == "byte":
            return bytes([v])
        if ftype == "int":
            return varint(v)
        if ftype == "uint":
            return varuint(v)
        if ftype == "float":
            return kfloat(v)
        if ftype == "string":
            return kstr(v)
        if ftype == "int64":
            return varuint64(((v << 1) ^ (v >> 63)) & 0xFFFFFFFFFFFFFFFF)
        if ftype == "uint64":
            return varuint64(v)
        return self.encode(ftype, v)


def enum(name, values, start=0):
    return (name, "ENUM", [(v, i + start) for i, v in enumerate(values)])


S = "STRUCT"
MSG = "MESSAGE"
FIGMA = Schema([
    enum("MessageType", ["JOIN_START", "NODE_CHANGES", "USER_CHANGES"]),
    enum("NodeType", ["NONE", "DOCUMENT", "CANVAS", "GROUP", "FRAME", "BOOLEAN_OPERATION", "VECTOR", "STAR", "LINE",
                      "ELLIPSE", "RECTANGLE", "REGULAR_POLYGON", "ROUNDED_RECTANGLE", "TEXT", "SLICE", "SYMBOL",
                      "INSTANCE", "STICKY", "SHAPE_WITH_TEXT", "CONNECTOR", "CODE_BLOCK", "WIDGET", "STAMP", "MEDIA",
                      "HIGHLIGHT", "SECTION", "SECTION_OVERLAY", "WASHI_TAPE", "VARIABLE"]),
    enum("PaintType", ["SOLID", "GRADIENT_LINEAR", "GRADIENT_RADIAL", "GRADIENT_ANGULAR", "GRADIENT_DIAMOND", "IMAGE",
                       "EMOJI", "VIDEO"]),
    enum("BlendMode", ["PASS_THROUGH", "NORMAL", "DARKEN", "MULTIPLY", "LINEAR_BURN", "COLOR_BURN", "LIGHTEN", "SCREEN",
                       "LINEAR_DODGE", "COLOR_DODGE", "OVERLAY", "SOFT_LIGHT", "HARD_LIGHT", "DIFFERENCE", "EXCLUSION",
                       "HUE", "SATURATION", "COLOR", "LUMINOSITY"]),
    enum("ImageScaleMode", ["STRETCH", "FIT", "FILL", "TILE"]),
    enum("EffectType", ["INNER_SHADOW", "DROP_SHADOW", "FOREGROUND_BLUR", "BACKGROUND_BLUR"]),
    enum("StackMode", ["NONE", "HORIZONTAL", "VERTICAL"]),
    enum("StackAlign", ["MIN", "CENTER", "MAX", "BASELINE"]),
    enum("StackCounterAlign", ["MIN", "CENTER", "MAX", "STRETCH", "AUTO", "BASELINE"]),
    enum("StackJustify", ["MIN", "CENTER", "MAX", "SPACE_EVENLY", "SPACE_BETWEEN"]),
    enum("StackSize", ["FIXED", "RESIZE_TO_FIT", "RESIZE_TO_FIT_WITH_IMPLICIT_SIZE"]),
    enum("StackPositioning", ["AUTO", "ABSOLUTE"]),
    enum("StrokeAlign", ["CENTER", "INSIDE", "OUTSIDE"]),
    enum("StrokeJoin", ["MITER", "BEVEL", "ROUND"]),
    enum("StrokeCap", ["NONE", "ROUND", "SQUARE", "ARROW_LINES", "ARROW_EQUILATERAL"]),
    enum("TextAlignHorizontal", ["LEFT", "CENTER", "RIGHT", "JUSTIFIED"]),
    enum("TextAlignVertical", ["TOP", "CENTER", "BOTTOM"]),
    enum("TextAutoResize", ["NONE", "WIDTH_AND_HEIGHT", "HEIGHT"]),
    enum("NumberUnits", ["RAW", "PIXELS", "PERCENT"]),
    enum("WindingRule", ["NONZERO", "ODD"]),
    enum("StyleType", ["NONE", "FILL", "STROKE", "TEXT", "EFFECT", "EXPORT", "GRID"]),
    ("GUID", S, [("sessionID", "uint", False), ("localID", "uint", False)]),
    ("Color", S, [("r", "float", False), ("g", "float", False), ("b", "float", False), ("a", "float", False)]),
    ("Vector", S, [("x", "float", False), ("y", "float", False)]),
    ("Matrix", S, [("m00", "float", False), ("m01", "float", False), ("m02", "float", False),
                   ("m10", "float", False), ("m11", "float", False), ("m12", "float", False)]),
    ("ParentIndex", S, [("guid", "GUID", False), ("position", "string", False)]),
    ("Number", S, [("value", "float", False), ("units", "NumberUnits", False)]),
    ("FontName", S, [("family", "string", False), ("style", "string", False), ("postscript", "string", False)]),
    ("ArcData", S, [("startingAngle", "float", False), ("endingAngle", "float", False), ("innerRadius", "float", False)]),
    ("ColorStop", S, [("color", "Color", False), ("position", "float", False)]),
    ("Image", MSG, [("hash", "byte", True), ("name", "string", False)]),
    ("Paint", MSG, [("type", "PaintType", False), ("color", "Color", False), ("opacity", "float", False),
                    ("visible", "bool", False), ("blendMode", "BlendMode", False), ("stops", "ColorStop", True),
                    ("transform", "Matrix", False), ("image", "Image", False), ("imageScaleMode", "ImageScaleMode", False),
                    ("rotation", "float", False), ("originalImageWidth", "uint", False),
                    ("originalImageHeight", "uint", False)]),
    ("Effect", MSG, [("type", "EffectType", False), ("color", "Color", False), ("offset", "Vector", False),
                     ("radius", "float", False), ("visible", "bool", False), ("blendMode", "BlendMode", False),
                     ("spread", "float", False)]),
    ("TextData", MSG, [("characters", "string", False), ("characterStyleIDs", "uint", True),
                       ("styleOverrideTable", "NodeChange", True)]),
    ("VectorData", MSG, [("vectorNetworkBlob", "uint", False), ("normalizedSize", "Vector", False)]),
    ("Path", MSG, [("windingRule", "WindingRule", False), ("commandsBlob", "uint", False), ("styleID", "uint", False)]),
    ("AssetRef", MSG, [("key", "string", False), ("version", "string", False)]),
    ("StyleId", MSG, [("guid", "GUID", False), ("assetRef", "AssetRef", False)]),
    ("GUIDPath", MSG, [("guids", "GUID", True)]),
    ("FontVariation", MSG, [("axisTag", "uint", False), ("axisName", "string", False), ("value", "float", False)]),
    ("NodeChange", MSG, [
        ("guid", "GUID", False), ("parentIndex", "ParentIndex", False), ("type", "NodeType", False),
        ("name", "string", False), ("visible", "bool", False), ("locked", "bool", False), ("opacity", "float", False),
        ("blendMode", "BlendMode", False), ("size", "Vector", False), ("transform", "Matrix", False),
        ("fillPaints", "Paint", True), ("strokePaints", "Paint", True), ("strokeWeight", "float", False),
        ("strokeAlign", "StrokeAlign", False), ("strokeJoin", "StrokeJoin", False), ("strokeCap", "StrokeCap", False),
        ("dashPattern", "float", True), ("effects", "Effect", True), ("cornerRadius", "float", False),
        ("rectangleTopLeftCornerRadius", "float", False), ("rectangleTopRightCornerRadius", "float", False),
        ("rectangleBottomLeftCornerRadius", "float", False), ("rectangleBottomRightCornerRadius", "float", False),
        ("frameMaskDisabled", "bool", False), ("resizeToFit", "bool", False), ("stackMode", "StackMode", False),
        ("stackSpacing", "float", False), ("stackHorizontalPadding", "float", False),
        ("stackVerticalPadding", "float", False), ("stackPaddingRight", "float", False),
        ("stackPaddingBottom", "float", False), ("stackPrimaryAlignItems", "StackJustify", False),
        ("stackCounterAlignItems", "StackAlign", False), ("stackPrimarySizing", "StackSize", False),
        ("stackCounterSizing", "StackSize", False), ("stackChildPrimaryGrow", "float", False),
        ("stackChildAlignSelf", "StackCounterAlign", False), ("stackPositioning", "StackPositioning", False),
        ("textData", "TextData", False), ("fontName", "FontName", False), ("fontSize", "float", False),
        ("letterSpacing", "Number", False), ("lineHeight", "Number", False),
        ("textAlignHorizontal", "TextAlignHorizontal", False), ("textAlignVertical", "TextAlignVertical", False),
        ("textAutoResize", "TextAutoResize", False), ("paragraphSpacing", "float", False),
        ("vectorData", "VectorData", False),
        ("fillGeometry", "Path", True), ("strokeGeometry", "Path", True), ("arcData", "ArcData", False),
        ("count", "uint", False), ("symbolData", "SymbolData", False), ("overriddenSymbolID", "GUID", False),
        ("derivedSymbolData", "NodeChange", True), ("styleIdForFill", "StyleId", False),
        ("styleIdForStrokeFill", "StyleId", False), ("styleIdForText", "StyleId", False),
        ("styleIdForEffect", "StyleId", False), ("styleType", "StyleType", False), ("key", "string", False),
        ("mask", "bool", False), ("guidPath", "GUIDPath", False), ("overrideKey", "GUID", False),
        ("borderStrokeWeightsIndependent", "bool", False), ("borderTopWeight", "float", False),
        ("borderRightWeight", "float", False), ("borderBottomWeight", "float", False),
        ("borderLeftWeight", "float", False), ("exportSettings", "uint", True), ("styleID", "uint", False),
        ("componentKey", "string", False), ("fontVariations", "FontVariation", True),
    ]),
    ("SymbolData", MSG, [("symbolID", "GUID", False), ("symbolOverrides", "NodeChange", True),
                         ("uniformScaleFactor", "float", False)]),
    ("Blob", MSG, [("bytes", "byte", True)]),
    ("Message", MSG, [("type", "MessageType", False), ("sessionID", "uint", False), ("ackID", "uint", False),
                      ("nodeChanges", "NodeChange", True), ("blobs", "Blob", True), ("pasteFileKey", "string", False),
                      ("originFileKey", "string", False)]),
])


# ── scene ──────────────────────────────────────────────────────────────────
def guid(s, l):
    return {"sessionID": s, "localID": l}


def color(hexs):
    h = hexs.lstrip("#")
    r, g, b = (int(h[i:i + 2], 16) / 255 for i in (0, 2, 4))
    a = int(h[6:8], 16) / 255 if len(h) == 8 else 1.0
    return {"r": r, "g": g, "b": b, "a": a}


def solid(hexs, **kw):
    p = dict(type="SOLID", color=color(hexs), opacity=1.0, visible=True, blendMode="NORMAL")
    p.update(kw)
    return p


def ident(x=0.0, y=0.0, angle=0.0):
    c, s = math.cos(angle), math.sin(angle)
    return {"m00": c, "m01": -s, "m02": x, "m10": s, "m11": c, "m12": y}


def png(w, h, rgb):
    raw = b"".join(b"\0" + bytes(rgb) * w for _ in range(h))

    def chunk(t, d):
        return struct.pack(">I", len(d)) + t + d + struct.pack(">I", zlib.crc32(t + d) & 0xFFFFFFFF)
    return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", w, h, 8, 2, 0, 0, 0))
            + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))


def vector_network():
    # A triangle with one curved edge, one region (nonzero) of one loop.
    verts = [(0, 0.0, 0.0), (0, 100.0, 0.0), (0, 50.0, 80.0)]
    segs = [(0, 0, 0, 0, 1, 0, 0), (0, 1, 0, 30, 2, 20, -10), (0, 0, 0, 0, 2, 0, 0)]
    out = struct.pack("<III", len(verts), len(segs), 1)
    for v in verts:
        out += struct.pack("<Iff", *v)
    for s in segs:
        out += struct.pack("<IIffIff", s[0], s[1], s[2], s[3], s[4], s[5], s[6])
    out += struct.pack("<II", (0 << 1) | 1, 1) + struct.pack("<I", 3) + struct.pack("<III", 0, 1, 2)
    return out


def commands(*cmds):
    out = bytearray()
    for c in cmds:
        op, *xs = c
        out.append({"Z": 0, "M": 1, "L": 2, "Q": 3, "C": 4}[op])
        for x in xs:
            out += struct.pack("<f", x)
    return bytes(out)


def scene(image_hash, filler=0):
    pos = (f"~{i:05d}" for i in range(1, 100000))

    def node(s, l, parent, t, name, **kw):
        n = dict(guid=guid(s, l), type=t, name=name, visible=True, opacity=1.0)
        if parent:
            n["parentIndex"] = {"guid": guid(*parent), "position": next(pos)}
        n.update(kw)
        return n

    blobs = [{"bytes": vector_network()},
             {"bytes": commands(("M", 0, 0), ("L", 60, 0), ("L", 60, 60), ("L", 0, 60), ("Z",),
                                ("M", 20, 20), ("L", 40, 20), ("L", 40, 40), ("L", 20, 40), ("Z",))},
             {"bytes": commands(("M", 0, 10), ("C", 0, 0, 10, 0, 10, 0), ("L", 30, 0), ("Q", 40, 0, 40, 10), ("Z",))}]
    nc = [
        node(0, 0, None, "DOCUMENT", "Document"),
        node(0, 1, (0, 0), "CANVAS", "Cover"),
        node(0, 2, (0, 0), "CANVAS", "Components"),
        node(0, 3, (0, 0), "CANVAS", "Internal Only Canvas", visible=False),
        # a fill style, kept on the hidden canvas as Figma does
        node(1, 50, (0, 3), "RECTANGLE", "Brand/Primary", styleType="FILL", key="style-brand-primary",
             fillPaints=[solid("#7c3aed")], size={"x": 10, "y": 10}, transform=ident()),
        node(1, 2, (0, 1), "FRAME", "Hero", size={"x": 400, "y": 300}, transform=ident(0, 0),
             fillPaints=[solid("#ffffff")], strokePaints=[solid("#e5e7eb")], strokeWeight=1.0, strokeAlign="INSIDE",
             cornerRadius=16.0, rectangleTopLeftCornerRadius=16.0, rectangleTopRightCornerRadius=16.0,
             rectangleBottomLeftCornerRadius=16.0, rectangleBottomRightCornerRadius=16.0,
             stackMode="VERTICAL", stackSpacing=12.0, stackHorizontalPadding=24.0, stackVerticalPadding=20.0,
             stackPaddingRight=24.0, stackPaddingBottom=28.0, stackCounterAlignItems="CENTER",
             stackPrimaryAlignItems="MIN", stackPrimarySizing="FIXED", stackCounterSizing="FIXED",
             effects=[{"type": "DROP_SHADOW", "color": color("#0000003f"), "offset": {"x": 0, "y": 4},
                       "radius": 16.0, "visible": True, "blendMode": "NORMAL", "spread": 2.0}]),
        node(1, 3, (1, 2), "TEXT", "Title", size={"x": 220, "y": 40}, transform=ident(90, 20),
             textData={"characters": "Hello Figma"}, fontName={"family": "Inter", "style": "Bold", "postscript": ""},
             fontSize=32.0, letterSpacing={"value": -2.0, "units": "PERCENT"},
             lineHeight={"value": 40.0, "units": "PIXELS"}, textAlignHorizontal="CENTER",
             textAutoResize="WIDTH_AND_HEIGHT", fillPaints=[solid("#111827")],
             styleIdForFill={"assetRef": {"key": "style-brand-primary", "version": "1"}}),
        node(1, 4, (1, 2), "RECTANGLE", "Photo", size={"x": 200, "y": 120}, transform=ident(24, 72),
             cornerRadius=8.0, stackChildAlignSelf="STRETCH",
             fillPaints=[dict(type="IMAGE", opacity=1.0, visible=True, blendMode="NORMAL",
                              image={"hash": image_hash, "name": "photo"}, imageScaleMode="FILL",
                              originalImageWidth=4, originalImageHeight=4)]),
        node(1, 5, (1, 2), "INSTANCE", "Buy button", size={"x": 140, "y": 40}, transform=ident(130, 210),
             symbolData={"symbolID": guid(2, 10), "symbolOverrides": [
                 {"guidPath": {"guids": [guid(2, 12)]}, "textData": {"characters": "Buy now"}}]}),
        node(1, 6, (0, 1), "ELLIPSE", "Arc", size={"x": 120, "y": 120}, transform=ident(460, 0),
             arcData={"startingAngle": 0.0, "endingAngle": math.pi, "innerRadius": 0.5},
             fillPaints=[dict(type="GRADIENT_LINEAR", opacity=0.8, visible=True, blendMode="NORMAL",
                              transform={"m00": 1, "m01": 0, "m02": 0, "m10": 0, "m11": 1, "m12": 0},
                              stops=[{"color": color("#f97316"), "position": 0.0},
                                     {"color": color("#ec4899"), "position": 1.0}])]),
        node(1, 7, (0, 1), "VECTOR", "Triangle", size={"x": 200, "y": 160}, transform=ident(620, 40, math.radians(30)),
             vectorData={"vectorNetworkBlob": 0, "normalizedSize": {"x": 100, "y": 80}},
             fillPaints=[solid("#22c55e")], strokePaints=[solid("#14532d")], strokeWeight=2.0, strokeJoin="ROUND",
             strokeCap="ROUND", dashPattern=[4.0, 0.0]),
        node(1, 8, (0, 1), "BOOLEAN_OPERATION", "Ring", size={"x": 60, "y": 60}, transform=ident(460, 160),
             fillGeometry=[{"windingRule": "ODD", "commandsBlob": 1, "styleID": 0}], fillPaints=[solid("#0ea5e9")]),
        node(1, 20, (1, 8), "RECTANGLE", "Outer", size={"x": 60, "y": 60}, transform=ident(0, 0)),
        node(1, 21, (1, 8), "RECTANGLE", "Inner", size={"x": 20, "y": 20}, transform=ident(20, 20)),
        node(1, 9, (0, 1), "LINE", "Divider", size={"x": 300, "y": 0}, transform=ident(0, 340),
             strokePaints=[solid("#9ca3af")], strokeWeight=1.0),
        node(1, 10, (0, 1), "RECTANGLE", "Hidden note", size={"x": 50, "y": 50}, transform=ident(0, 400),
             visible=False, fillPaints=[solid("#ff0000", visible=False)]),
        node(1, 12, (0, 1), "INSTANCE", "Library card", size={"x": 160, "y": 90}, transform=ident(700, 300),
             symbolData={"symbolID": guid(9, 99)}),
        node(1, 13, (0, 1), "FRAME", "Group", resizeToFit=True, size={"x": 80, "y": 30}, transform=ident(0, 460)),
        node(1, 14, (1, 13), "TEXT", "Caption", size={"x": 80, "y": 30}, transform=ident(0, 0),
             textData={"characters": "Grouped"}, fontName={"family": "Inter", "style": "Semi Bold Italic",
                                                          "postscript": ""},
             fontSize=14.0, textAutoResize="NONE", fillPaints=[solid("#374151")],
             lineHeight={"value": 150.0, "units": "PERCENT"}, textAlignVertical="CENTER"),
        node(2, 10, (0, 2), "SYMBOL", "Button", size={"x": 120, "y": 40}, transform=ident(0, 0),
             fillPaints=[solid("#2563eb")], cornerRadius=8.0, stackMode="HORIZONTAL", stackSpacing=8.0,
             stackHorizontalPadding=24.0, stackVerticalPadding=12.0, stackPaddingRight=24.0, stackPaddingBottom=12.0,
             stackPrimaryAlignItems="CENTER", stackCounterAlignItems="CENTER", stackPrimarySizing="RESIZE_TO_FIT",
             stackCounterSizing="RESIZE_TO_FIT_WITH_IMPLICIT_SIZE"),
        node(2, 12, (2, 10), "TEXT", "Label", size={"x": 60, "y": 16}, transform=ident(24, 12),
             textData={"characters": "Button"}, fontName={"family": "Inter", "style": "Medium", "postscript": ""},
             fontSize=14.0, textAutoResize="WIDTH_AND_HEIGHT", fillPaints=[solid("#ffffff")]),
        node(2, 13, (0, 2), "REGULAR_POLYGON", "Hexagon", size={"x": 64, "y": 64}, transform=ident(200, 0), count=6,
             fillPaints=[dict(type="GRADIENT_RADIAL", opacity=1.0, visible=True, blendMode="MULTIPLY",
                              transform={"m00": 1, "m01": 0, "m02": 0, "m10": 0, "m11": 1, "m12": 0},
                              stops=[{"color": color("#fde047"), "position": 0.0},
                                     {"color": color("#a16207"), "position": 1.0}])]),
        node(2, 14, (0, 2), "STAR", "Star", size={"x": 50, "y": 50}, transform=ident(300, 0),
             fillGeometry=[{"windingRule": "NONZERO", "commandsBlob": 2, "styleID": 0}], fillPaints=[solid("#facc15")]),
        node(2, 15, (0, 2), "FRAME", "Blurred", size={"x": 100, "y": 60}, transform=ident(0, 100),
             fillPaints=[solid("#ffffff80"), dict(type="GRADIENT_ANGULAR", opacity=1.0, visible=True,
                                                   blendMode="NORMAL",
                                                   transform={"m00": 1, "m01": 0, "m02": 0, "m10": 0, "m11": 1,
                                                              "m12": 0},
                                                   stops=[{"color": color("#000000"), "position": 0.25},
                                                          {"color": color("#ffffff"), "position": 0.75}])],
             effects=[{"type": "BACKGROUND_BLUR", "radius": 20.0, "visible": True},
                      {"type": "INNER_SHADOW", "color": color("#00000080"), "offset": {"x": 1, "y": 2},
                       "radius": 4.0, "visible": False}],
             borderStrokeWeightsIndependent=True, borderTopWeight=1.0, borderBottomWeight=3.0,
             strokePaints=[solid("#000000")], frameMaskDisabled=True),
        # mixed text: one line, auto width, a bold red run in the middle (the é is two UTF-8 bytes)
        node(2, 20, (0, 2), "TEXT", "Sale line", size={"x": 120, "y": 20}, transform=ident(0, 200),
             textData={"characters": "Café sale $19 today", "characterStyleIDs": [0] * 10 + [1] * 3,
                       "styleOverrideTable": [{"styleID": 1, "fontName": {"family": "Inter", "style": "Bold",
                                                                           "postscript": ""},
                                               "fillPaints": [solid("#dc2626")]}]},
             fontName={"family": "Inter", "style": "Regular", "postscript": ""}, fontSize=16.0,
             textAutoResize="WIDTH_AND_HEIGHT", fillPaints=[solid("#111827")]),
        # mixed text over two lines: mostly the semibold 18 run
        node(2, 21, (0, 2), "TEXT", "Body copy", size={"x": 200, "y": 60}, transform=ident(0, 240),
             textData={"characters": "Intro\nMostly semibold body", "characterStyleIDs": [0] * 6 + [2] * 20,
                       "styleOverrideTable": [{"styleID": 2, "fontName": {"family": "Inter", "style": "Semi Bold",
                                                                           "postscript": ""}, "fontSize": 18.0}]},
             fontName={"family": "Inter", "style": "Regular", "postscript": ""}, fontSize=14.0,
             textAutoResize="HEIGHT", fillPaints=[solid("#374151")]),
        # growing text over lines: a mixed line, an empty line, a bold line; centred, 4 px between paragraphs
        node(2, 22, (0, 2), "TEXT", "Card copy", size={"x": 140, "y": 70}, transform=ident(0, 320),
             textData={"characters": "Price $5 only\n\nBold line",
                       "characterStyleIDs": [0] * 6 + [1] * 2 + [0] * 7 + [1] * 9,
                       "styleOverrideTable": [{"styleID": 1, "fontName": {"family": "Inter", "style": "Bold",
                                                                           "postscript": ""},
                                               "fontSize": 20.0, "fillPaints": [solid("#dc2626")]}]},
             fontName={"family": "Inter", "style": "Regular", "postscript": ""}, fontSize=14.0,
             textAutoResize="WIDTH_AND_HEIGHT", textAlignHorizontal="CENTER", paragraphSpacing=4.0,
             fillPaints=[solid("#111827")]),
        # wrapping text over lines, its second line mixed
        node(2, 23, (0, 2), "TEXT", "Wrapped mix", size={"x": 200, "y": 80}, transform=ident(0, 420),
             textData={"characters": "Lead in\nSome bold words inside",
                       "characterStyleIDs": [0] * 8 + [0] * 5 + [1] * 4,
                       "styleOverrideTable": [{"styleID": 1, "fontName": {"family": "Inter", "style": "Bold",
                                                                           "postscript": ""}}]},
             fontName={"family": "Inter", "style": "Regular", "postscript": ""}, fontSize=14.0,
             textAutoResize="HEIGHT", fillPaints=[solid("#374151")]),
    ]
    # bulk rows: make the data chunk large and repetitive like a real file
    for i in range(filler):
        nc.append(node(3, 1000 + i, (0, 2), "TEXT", f"Row {i}", size={"x": 300, "y": 20},
                       transform=ident(0, 200 + i * 24), textData={"characters": f"Row {i}: the quick brown fox "
                                                                                 f"{'jumps ' * (i % 7)}over {i * 37 % 101}"},
                       fontName={"family": "Inter", "style": "Regular", "postscript": ""}, fontSize=13.0,
                       fillPaints=[solid("#334155")]))
    return {"type": "NODE_CHANGES", "sessionID": 1, "ackID": 0, "nodeChanges": nc, "blobs": blobs}


def axes(**kw):
    return [{"axisTag": int.from_bytes(t.encode(), "big"), "axisName": t, "value": float(v)} for t, v in kw.items()]


def library(keyed=True, changed=False, chip_key="ck-chip"):
    """Two components with keys (Figma's componentKey) and a page of their
    instances, for imports into a design that has them already. changed: the
    Chip gains a layer and the second instance uses another variant."""
    pos = (f"~{i:05d}" for i in range(1, 100000))
    inter = {"family": "Inter", "style": "Regular", "postscript": ""}

    def node(s, l, parent, t, name, **kw):
        n = dict(guid=guid(s, l), type=t, name=name, visible=True, opacity=1.0)
        if parent:
            n["parentIndex"] = {"guid": guid(*parent), "position": next(pos)}
        if not keyed:
            kw.pop("componentKey", None)
        n.update(kw)
        return n

    def chip(l, name, key, label, x):
        return [node(5, l, (0, 1), "SYMBOL", name, componentKey=key, size={"x": 100, "y": 32}, transform=ident(x, 0),
                     fillPaints=[solid("#e0e7ff")], cornerRadius=16.0),
                node(5, l + 1, (5, l), "TEXT", "Label", size={"x": 40, "y": 16}, transform=ident(28, 8),
                     textData={"characters": label}, fontName=inter, fontSize=14.0, textAutoResize="WIDTH_AND_HEIGHT",
                     fillPaints=[solid("#1e3a8a")]),
                node(5, l + 2, (5, l), "ELLIPSE", "Dot", size={"x": 8, "y": 8}, transform=ident(12, 12),
                     fillPaints=[solid("#22c55e")])]
    nc = [node(0, 0, None, "DOCUMENT", "Document"), node(0, 1, (0, 0), "CANVAS", "Components"),
          node(0, 2, (0, 0), "CANVAS", "Screens")]
    nc += chip(10, "Chip", chip_key, "Chip", 0) + chip(20, "Chip active", "ck-chip-active", "Active", 140)
    if changed:
        nc.append(node(5, 13, (5, 10), "RECTANGLE", "Badge", size={"x": 6, "y": 6}, transform=ident(90, 2),
                       fillPaints=[solid("#ef4444")]))
        nc += chip(40, "Chip hover", "ck-chip-hover", "Hover", 280)
    nc += [
        node(6, 1, (0, 2), "INSTANCE", "Chip one", size={"x": 100, "y": 32}, transform=ident(0, 0),
             symbolData={"symbolID": guid(5, 10), "symbolOverrides": [
                 {"guidPath": {"guids": [guid(5, 11)]}, "textData": {"characters": "Hello"}}]}),
        node(6, 2, (0, 2), "INSTANCE", "Chip two", size={"x": 100, "y": 32}, transform=ident(0, 60),
             symbolData={"symbolID": guid(5, 40 if changed else 20)}),
        # variable axes: weight, width and slant, and a run with its own width
        node(6, 3, (0, 2), "TEXT", "Axis text", size={"x": 120, "y": 20}, transform=ident(0, 120),
             textData={"characters": "Variable"}, fontName=inter, fontSize=16.0, textAutoResize="WIDTH_AND_HEIGHT",
             fontVariations=axes(wght=650, wdth=87.5, slnt=-8), fillPaints=[solid("#111827")]),
        node(6, 4, (0, 2), "TEXT", "Axis runs", size={"x": 120, "y": 20}, transform=ident(0, 160),
             textData={"characters": "Wide narrow", "characterStyleIDs": [0] * 5 + [1] * 6,
                       "styleOverrideTable": [{"styleID": 1, "fontVariations": axes(wdth=75)}]},
             fontName=inter, fontSize=16.0, textAutoResize="WIDTH_AND_HEIGHT", fontVariations=axes(wdth=110),
             fillPaints=[solid("#111827")]),
    ]
    return {"type": "NODE_CHANGES", "sessionID": 1, "ackID": 0, "nodeChanges": nc, "blobs": []}


def deflate_raw(data):
    c = zlib.compressobj(9, zlib.DEFLATED, -15)
    return c.compress(data) + c.flush()


def archive(message, data_codec="zstd", prelude=b"fig-kiwi", version=48):
    schema = deflate_raw(FIGMA.binary())
    body = FIGMA.encode("Message", message)
    data = zstd.compress(body, level=3) if data_codec == "zstd" else deflate_raw(body)
    return prelude + struct.pack("<I", version) + struct.pack("<I", len(schema)) + schema + \
        struct.pack("<I", len(data)) + data


def write_luau(out, name, data):
    (out / f"{name}.luau").write_text("return \"" + base64.b64encode(data).decode() + "\"\n")


def codec_cases(out):
    rnd = random.Random(7)
    words = [b"frame", b"text", b"vector", b"layout", b"padding", b"figma", b"kiwi", b"zstd", b"\x00\x01", b"node"]
    text = b" ".join(rnd.choice(words) for _ in range(60000))
    rand = bytes(rnd.getrandbits(8) for _ in range(70000))
    runs = b"a" * 200000 + b"b" * 5 + bytes(range(256)) * 40
    mixed = text[:30000] + rand[:20000] + runs[:50000] + text[30000:]
    cases = {}
    for name, data in {"text": text, "rand": rand, "runs": runs, "mixed": mixed, "empty": b"", "tiny": b"x"}.items():
        for level in (1, 3, 19):
            cases[f"zstd_{name}_{level}"] = (zstd.compress(data, level=level), data)
        cases[f"zlib_{name}"] = (zlib.compress(data, 9), data)
        cases[f"raw_{name}"] = (deflate_raw(data), data)
        cases[f"stored_{name}"] = (zlib.compress(data, 0), data)
    multi = zstd.compress(text[:1000]) + zstd.compress(text[1000:5000], level=19)
    cases["zstd_two_frames"] = (multi, text[:5000])
    lines = ["return {"]
    for name, (comp, data) in cases.items():
        lines.append(f'  {name} = {{ c = "{base64.b64encode(comp).decode()}", d = "{base64.b64encode(data).decode()}", '
                     f'n = {len(data)}, sha = "{hashlib.sha256(data).hexdigest()}" }},')
    lines.append("}")
    (out / "codec_cases.luau").write_text("\n".join(lines) + "\n")


def bombs(out):
    """Small inputs that decompress to 8 MiB, and broken containers, for the size caps."""
    zeros = bytes(8 * 1048576)
    z = io.BytesIO()
    with zipfile.ZipFile(z, "w") as zf:
        zf.writestr("canvas.fig", zeros, compress_type=zipfile.ZIP_DEFLATED)
    zbomb = z.getvalue()
    z = io.BytesIO()
    with zipfile.ZipFile(z, "w") as zf:
        zf.writestr("canvas.fig", zeros[:300 * 1024], compress_type=zipfile.ZIP_STORED)
    stored = z.getvalue()
    # the stored entry cut short, its directory moved up to match
    tail = stored[-(22 + 46 + 10):]
    cut = stored[:4096] + tail[:-22] + tail[-22:-6] + struct.pack("<I", 4096) + tail[-2:]
    schema = deflate_raw(FIGMA.binary())
    data = zstd.compress(zeros, level=3)
    kbomb = b"fig-kiwi" + struct.pack("<I", 48) + struct.pack("<I", len(schema)) + schema + \
        struct.pack("<I", len(data)) + data
    # a schema chunk claiming 2^31 definitions in four bytes
    hschema = deflate_raw(varuint(1 << 31) + b"x")
    body = zstd.compress(b"\0")
    huge = b"fig-kiwi" + struct.pack("<I", 48) + struct.pack("<I", len(hschema)) + hschema + \
        struct.pack("<I", len(body)) + body
    cases = {
        "zlib": zlib.compress(zeros, 9), "raw": deflate_raw(zeros), "zstd": zstd.compress(zeros, level=19),
        "zip": zbomb, "zip_stored": stored, "kiwi": kbomb, "zip_cut": zbomb[:len(zbomb) // 2] + zbomb[-22:],
        "zip_local_bad": b"XXXX" + zbomb[4:], "zip_stored_cut": cut,
        "huge_schema": huge,
    }
    lines = ["return {"]
    for name, data in cases.items():
        lines.append(f'  {name} = "{base64.b64encode(data).decode()}",')
    lines.append("}")
    (out / "bombs.luau").write_text("\n".join(lines) + "\n")


def main():
    out = Path(sys.argv[1])
    out.mkdir(parents=True, exist_ok=True)
    photo = png(4, 4, (200, 30, 30))
    h = hashlib.sha1(photo).digest()
    msg = scene(list(h), filler=400)
    canvas = archive(msg, "zstd")
    (out / "canvas.fig").write_bytes(canvas)
    write_luau(out, "raw_fig", canvas)
    # Figma's current export: a ZIP holding canvas.fig, meta.json, a thumbnail and images
    z = io.BytesIO()
    with zipfile.ZipFile(z, "w") as zf:
        zf.writestr("canvas.fig", canvas, compress_type=zipfile.ZIP_DEFLATED)
        zf.writestr("meta.json", json.dumps({"client_meta": {"background_color": {"r": 0.96, "g": 0.96, "b": 0.96,
                                                                                    "a": 1}},
                                             "file_name": "Parity fixture", "developer_related_links": []}))
        zf.writestr("thumbnail.png", png(2, 2, (0, 0, 0)))
        zf.writestr("images/" + h.hex(), photo, compress_type=zipfile.ZIP_STORED)
    (out / "multi.fig").write_bytes(z.getvalue())
    write_luau(out, "zip_fig", z.getvalue())
    # the same export with its picture broken (seven bytes that aren't an image)
    z = io.BytesIO()
    with zipfile.ZipFile(z, "w") as zf:
        zf.writestr("canvas.fig", canvas, compress_type=zipfile.ZIP_DEFLATED)
        zf.writestr("images/" + h.hex(), b"pata\x00\x01\x02", compress_type=zipfile.ZIP_STORED)
    write_luau(out, "badimg_fig", z.getvalue())
    # an older export: raw archive, DEFLATE data chunk
    old = archive(scene(list(h)), "deflate", version=20)
    write_luau(out, "old_fig", old)
    # clipboard: the selection (Hero frame and its instance's component) as a fig-kiwi buffer
    sel = scene(list(h))
    keep = {(0, 0), (0, 1), (0, 2), (1, 2), (1, 3), (1, 4), (1, 5), (2, 10), (2, 12)}
    sel["nodeChanges"] = [n for n in sel["nodeChanges"] if (n["guid"]["sessionID"], n["guid"]["localID"]) in keep]
    for n in sel["nodeChanges"]:
        if n["guid"] == guid(0, 2):
            n["visible"] = False  # Figma keeps referenced components on a hidden canvas
    buf = archive(sel, "zstd")
    meta = base64.b64encode(json.dumps({"fileKey": "fixture", "pasteID": 1, "dataType": "scene"}).encode()).decode()
    html = ('<meta charset="utf-8"><div><span data-metadata="<!--(figmeta)' + meta + '(/figmeta)-->"></span>'
            '<span data-buffer="<!--(figma)' + base64.b64encode(buf).decode() + '(/figma)-->"></span></div>'
            '<span style="white-space:pre-wrap;">Hero</span>')
    (out / "clipboard.html").write_text(html)
    (out / "clipboard_luau.luau").write_text("return [==[" + html + "]==]\n")
    # the same file's Button component copied on its own (a visible page), file key in the kiwi message
    comp = scene(list(h))
    keep = {(0, 0), (0, 2), (2, 10), (2, 12)}
    comp["nodeChanges"] = [n for n in comp["nodeChanges"] if (n["guid"]["sessionID"], n["guid"]["localID"]) in keep]
    comp["pasteFileKey"] = "fixture"
    html2 = ('<meta charset="utf-8"><div><span data-buffer="<!--(figma)'
             + base64.b64encode(archive(comp, "zstd")).decode() + '(/figma)-->"></span></div>')
    (out / "clip_component.luau").write_text("return [==[" + html2 + "]==]\n")
    # components with keys, the same file changed, and without keys
    write_luau(out, "keyed_fig", archive(library()))
    write_luau(out, "keyed_changed_fig", archive(library(changed=True)))
    write_luau(out, "unkeyed_fig", archive(library(keyed=False)))
    # the same layers under another component key (the file republished, or another library)
    write_luau(out, "rekeyed_fig", archive(library(chip_key="ck-chip-2")))
    # the instance's selection again: from another file (same layer ids), with file keys that
    # disagree (figmeta vs the kiwi message), and with no file key at all
    def clip(meta_key, paste_key):
        m = dict(sel)
        if paste_key:
            m["pasteFileKey"] = paste_key
        head = ""
        if meta_key:
            mk = base64.b64encode(json.dumps({"fileKey": meta_key, "pasteID": 2, "dataType": "scene"}).encode()).decode()
            head = '<span data-metadata="<!--(figmeta)' + mk + '(/figmeta)-->"></span>'
        return ('<meta charset="utf-8"><div>' + head + '<span data-buffer="<!--(figma)'
                + base64.b64encode(archive(m, "zstd")).decode() + '(/figma)-->"></span></div>')
    for name, mk, pk in (("clip_other", "other", None), ("clip_conflict", "fixture", "other"), ("clip_nokey", None, None)):
        (out / (name + ".luau")).write_text("return [==[" + clip(mk, pk) + "]==]\n")
    codec_cases(out)
    bombs(out)
    print(out)


if __name__ == "__main__":
    main()
