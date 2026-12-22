"""Per-preset shader posters for pack.py.

render.cjs --all writes DIR/presets/<gallery-id>-<n>.png (400x225, n = 1-based named preset,
"Default settings" excluded) plus DIR/presets/index.json. prepare() finds the shader paints in an
example document that were made from one of those presets, tags each with a transient
``labPreview`` string such as "preset/aurora-1", and returns the poster modules to ship with it.
"""
import base64
import copy
import hashlib
import io
import json
import math
import weakref
from pathlib import Path

from PIL import Image

BUDGET = 17 * 1024 * 1024  # extra base64 characters per pack run, across every prepare() call
JPEG_QUALITY = 78
PNG_QUANTIZE_OVER = 40_000  # truecolor PNGs above this many bytes are palette-quantized if smaller

_index_cache = {}  # renders dir -> (mtime, parsed index)
_encode_cache = {}  # (png path, mtime, size) -> base64 text or None
_runs = weakref.WeakKeyDictionary()  # blob function -> {"spent": int, "keys": {digest: key}}


def _load_index(renders):
    path = Path(renders) / "presets" / "index.json"
    try:
        mtime = path.stat().st_mtime_ns
    except OSError:
        return None
    hit = _index_cache.get(path)
    if hit and hit[0] == mtime:
        return hit[1]
    try:
        data = json.loads(path.read_text())
        shaders = data["shaders"]
        if not isinstance(shaders, dict):
            raise ValueError
    except (OSError, ValueError, KeyError, TypeError):
        data = None
    _index_cache[path] = (mtime, data)
    return data


def _norm(v):
    """Comparable form of a uniform value: lowercase #rrggbbaa colors, rounded numbers."""
    if isinstance(v, bool):
        return v
    if isinstance(v, (int, float)):
        return round(float(v), 5) if math.isfinite(v) else None
    if isinstance(v, str):
        s = v.strip().lower()
        if s.startswith("#") and len(s) in (4, 5, 7, 9):
            h = s[1:]
            if len(h) in (3, 4):
                h = "".join(c * 2 for c in h)
            if len(h) == 6:
                h += "ff"
            return "#" + h
        return s
    if isinstance(v, (list, tuple)):
        return tuple(_norm(x) for x in v)
    if isinstance(v, dict):
        return tuple(sorted((k, _norm(x)) for k, x in v.items()))
    return v


def _same_uniforms(a, b):
    if not isinstance(a, dict) or not isinstance(b, dict):
        return False
    return a.keys() == b.keys() and all(_norm(a[k]) == _norm(b[k]) for k in a)


def _gallery_ids(index, key):
    """Map a paint url (and its tail) to a gallery id with rendered presets."""
    by_tail = {}
    own = "soft-shape-original" if key == "soft-shape" else key
    for gid, entry in index["shaders"].items():
        for p in entry.get("paths") or []:
            if isinstance(p, str):
                by_tail.setdefault(p, []).append(gid)
    def resolve(url):
        if not isinstance(url, str) or not url.endswith(".glsl"):
            return None
        hits = [g for p, gids in by_tail.items() if p == url or p.endswith("/" + url) for g in gids]
        if not hits:
            return None
        if own in hits:
            return own
        stem = url.rsplit("/", 1)[-1][:-5]
        return stem if stem in hits else sorted(hits)[0]
    return resolve


def _shader_paints(node, out):
    if isinstance(node, dict):
        if node.get("type") == "shader" and "url" in node:
            out.append(node)
        for v in node.values():
            _shader_paints(v, out)
    elif isinstance(node, list):
        for v in node:
            _shader_paints(v, out)
    return out


def _choose(presets, uniforms, name, position):
    """Index of the preset a paint came from, or None. Uniforms and scene name both count."""
    by_u = [p["index"] for p in presets if _same_uniforms(p.get("values"), uniforms)]
    by_n = [p["index"] for p in presets if isinstance(name, str) and p.get("name") == name]
    for pool in ([i for i in by_u if i in by_n], by_u, by_n):
        if pool:
            return position if position in pool else pool[0]
    return None


def _encode(path):
    """Base64 poster: JPEG for opaque images, PNG (quantized when large) for transparent ones."""
    try:
        st = path.stat()
    except OSError:
        return None
    ck = (str(path), st.st_mtime_ns, st.st_size)
    if ck in _encode_cache:
        return _encode_cache[ck]
    out = None
    try:
        with Image.open(path) as im:
            im.load()
            if im.mode == "P":
                im = im.convert("RGBA")
            if "A" in im.getbands() and im.getchannel("A").getextrema()[0] < 255:
                im = im.convert("RGBA")
                buf = io.BytesIO()
                im.save(buf, "PNG", optimize=True)
                data = buf.getvalue()
                if len(data) > PNG_QUANTIZE_OVER:
                    q = io.BytesIO()
                    im.quantize(256, method=Image.Quantize.FASTOCTREE).save(q, "PNG", optimize=True)
                    if len(q.getvalue()) < len(data):
                        data = q.getvalue()
            else:
                buf = io.BytesIO()
                im.convert("RGB").save(buf, "JPEG", quality=JPEG_QUALITY, optimize=True)
                data = buf.getvalue()
        out = base64.b64encode(data).decode()
    except (OSError, ValueError, SyntaxError):
        out = None
    _encode_cache[ck] = out
    return out


def spent(blob):
    """Extra base64 characters prepare() has added so far through this blob function."""
    run = _runs.get(blob)
    return run["spent"] if run else 0


def prepare(doc, key, renders, blob):
    """Tag preset-made shader paints in ``doc`` and return (doc, {"preset/<id>-<n>": module key}).

    doc: decoded examples list (e.g. aurora[KEY].json). key: shader id without "shader/".
    renders: Path of the render.cjs --all output. blob: base64 text -> module key.
    The input is not modified; a tagged copy is returned. Missing or invalid posters, an absent
    presets/index.json, or an exhausted budget leave paints untagged.
    """
    index = _load_index(renders) if renders else None
    if not index or not isinstance(doc, list):
        return doc, {}
    doc = copy.deepcopy(doc)
    resolve = _gallery_ids(index, key)
    folder = Path(renders) / "presets"
    run = _runs.setdefault(blob, {"spent": 0, "keys": {}})
    mapping = {}
    for position, entry in enumerate(doc, 1):
        if not isinstance(entry, dict):
            continue
        for paint in _shader_paints(entry, []):
            gid = resolve(paint.get("url"))
            if not gid:
                continue
            presets = [p for p in index["shaders"][gid].get("presets") or []
                       if isinstance(p, dict) and isinstance(p.get("index"), int) and p["index"] >= 1]
            n = _choose(presets, paint.get("uniforms") or {}, entry.get("name"), position)
            if n is None:
                continue
            label = f"preset/{gid}-{n}"
            if label not in mapping:
                file = next((p.get("file") for p in presets if p["index"] == n), None)
                if not isinstance(file, str) or "/" in file or "\\" in file or file.startswith("."):
                    continue
                data = _encode(folder / file)
                if not data:
                    continue
                digest = hashlib.sha256(data.encode()).hexdigest()
                if digest not in run["keys"]:
                    if run["spent"] + len(data) > BUDGET:
                        continue
                    run["keys"][digest] = blob(data)
                    run["spent"] += len(data)
                mapping[label] = run["keys"][digest]
            paint["labPreview"] = label
    return doc, mapping
