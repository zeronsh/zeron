#!/usr/bin/env python3
"""Offline fonts for Design Lab: what build.py's Google Fonts stub took away.

``integrate(root, patch)`` runs on the assembled Luau (after build.py's own
integration, before ids are normalised). It

- names the families installed system-wide (fontconfig's directories outside
  the home folder, which both the engine's shaper and the windows read), so
  text in them measures and draws in the real face with no bytes copied;
- copies faces from the private lab cache (``fonts/fetch.py``), the file format
  editor's own font, and common families installed only in the home folder
  (run.py gives the window its own XDG_DATA_HOME, so it can't see those)
  into ``fonts/lab/`` within a size budget;
- writes ``engine/font_catalog.luau`` and patches ``engine/webfonts`` so the
  service loads a copied face with ``zeron.load_font(path)`` the first time
  text needs it, the windows load every copied face with ``ui.load_font``,
  and the agent guide names the local fonts. Nothing reaches the network.

Settings, each a keyword argument or an environment variable:
    cache      DESIGN_LAB_FONT_CACHE      (~/.local/share/zeron-design-lab/fonts)
    assets     DESIGN_LAB_ASSETS          (~/Documents/dev/design-assets)
    budget_mb  DESIGN_LAB_FONT_BUDGET_MB  (10 MiB of copied font files)
    installed  DESIGN_LAB_FONTS_INSTALLED (1; 0 names no installed family)
"""
import saved_names
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys

HERE = Path(__file__).resolve().parent
DEFAULT_CACHE = "~/.local/share/zeron-design-lab/fonts"
DEFAULT_BUDGET_MB = 10
MAX_FILES = 120
FONT_EXT = {".ttf", ".otf", ".ttc", ".otc"}
WEB_EXT = {".woff", ".woff2"}
SYSTEM_DIRS = ("/usr/share/fonts", "/usr/local/share/fonts")
# Faces every window and zeron.measure_text have already (apps/zgx/fonts).
APP_FACES = {
    "geist": ("Geist", {(400, False), (500, False), (600, False), (700, False), (400, True)}),
    "geist mono": ("Geist Mono", {(400, False), (500, False)}),
    "instrument serif": ("Instrument Serif", {(400, False), (400, True)}),
}
# Families copied from the home folder's fonts (others there are left out).
COMMON = {
    "inter", "inter display", "dm sans", "space grotesk", "manrope", "plus jakarta sans", "poppins", "geist",
    "geist mono", "roboto", "open sans", "montserrat", "lato", "outfit", "sora", "work sans", "nunito sans",
    "ibm plex sans", "ibm plex mono", "jetbrains mono", "source serif 4", "playfair display", "fraunces",
    "instrument sans", "lora", "bricolage grotesque", "figtree", "onest", "urbanist", "rubik", "archivo",
}
# Copied first, every weight: the families the person's own documents use, then common UI faces.
PRIORITY = ("geist", "geist mono", "inter", "dm sans", "space grotesk", "manrope", "plus jakarta sans", "poppins")
GUIDE_LIMIT = 48


# --- reading fonts -----------------------------------------------------------

def _tables(f, base):
    f.seek(base)
    head = f.read(12)
    if len(head) < 12:
        return None
    n = struct.unpack(">H", head[4:6])[0]
    raw = f.read(16 * n)
    if len(raw) < 16 * n:
        return None
    out = {}
    for i in range(n):
        tag, _, off, length = struct.unpack(">4sIII", raw[16 * i:16 * i + 16])
        out[tag.decode("latin-1")] = (off, length)
    return out


def _read(f, tables, tag, limit=1 << 20):
    if tag not in tables:
        return b""
    off, length = tables[tag]
    f.seek(off)
    return f.read(min(length, limit))


def _names(data):
    """name table → {name id: str}, English (Windows 0x409, then Mac Roman) preferred."""
    if len(data) < 6:
        return {}
    count, strings = struct.unpack(">HH", data[2:6])
    best = {}
    for i in range(count):
        rec = data[6 + 12 * i:18 + 12 * i]
        if len(rec) < 12:
            break
        plat, enc, lang, nid, length, off = struct.unpack(">6H", rec)
        raw = data[strings + off:strings + off + length]
        if plat == 3 and enc in (0, 1, 10):
            rank, text = (0 if lang == 0x409 else 2), raw.decode("utf-16-be", "replace")
        elif plat == 1 and enc == 0:
            rank, text = (1 if lang == 0 else 3), raw.decode("mac_roman", "replace")
        elif plat == 0:
            rank, text = 2, raw.decode("utf-16-be", "replace")
        else:
            continue
        if nid not in best or rank < best[nid][0]:
            best[nid] = (rank, text.strip())
    return {k: v for k, (_, v) in best.items()}


def natural(head, hhea, os2):
    """The font's own line height over its size, as engine/webfonts.luau `natural` reads it:
    hhea ascent − descent + gap, or the OS/2 typo metrics when fsSelection bit 7 says so."""
    if len(head) < 20 or len(hhea) < 10:
        return None
    upem = struct.unpack(">H", head[18:20])[0]
    if not upem:
        return None
    asc, desc, gap = struct.unpack(">hhh", hhea[4:10])
    if len(os2) >= 74 and struct.unpack(">H", os2[62:64])[0] & 128:
        asc, desc, gap = struct.unpack(">hhh", os2[68:74])
    return round((asc - desc + gap) / upem, 4)


def read_faces(path):
    """The faces in a TTF/OTF/TTC: [{family, weight, italic, lh, variable}] (family as fontdb
    names it: the typographic family, else the family). [] when it isn't a font."""
    out = []
    try:
        with open(path, "rb") as f:
            magic = f.read(12)
            if magic[:4] == b"ttcf":
                n = struct.unpack(">I", magic[8:12])[0]
                bases = list(struct.unpack(f">{min(n, 64)}I", f.read(4 * min(n, 64))))
            elif magic[:4] in (b"\x00\x01\x00\x00", b"OTTO", b"true"):
                bases = [0]
            else:
                return []
            for base in bases:
                t = _tables(f, base)
                if not t or "name" not in t:
                    continue
                names = _names(_read(f, t, "name"))
                family = names.get(16) or names.get(1)
                if not family:
                    continue
                os2, head, hhea = _read(f, t, "OS/2", 128), _read(f, t, "head", 64), _read(f, t, "hhea", 64)
                weight = struct.unpack(">H", os2[4:6])[0] if len(os2) >= 6 else 400
                sub = (names.get(17) or names.get(2) or "").lower()
                italic = bool(len(os2) >= 64 and struct.unpack(">H", os2[62:64])[0] & 1) \
                    or bool(len(head) >= 46 and struct.unpack(">H", head[44:46])[0] & 2) \
                    or "italic" in sub or "oblique" in sub
                if weight < 100 or weight > 1000:
                    weight = 400
                out.append(dict(family=family, weight=weight, italic=italic, lh=natural(head, hhea, os2),
                                variable="fvar" in t, typographic=16 in names))
    except OSError:
        return []
    return out


WEIGHT_WORDS = ("thin", "hairline", "extralight", "extra light", "ultralight", "ultra light", "light", "book",
                "regular", "medium", "semibold", "semi bold", "demibold", "demi bold", "extrabold", "extra bold",
                "ultrabold", "ultra bold", "bold", "black", "heavy")


def base_family(family, meta_family=None):
    """The family a static face belongs to when its name table says only 'Poppins Medium' (no
    typographic family): the cache's meta.json family, else the name less a weight word."""
    if meta_family and family.lower() == meta_family.lower():
        return family  # e.g. Archivo Black is the family name.
    if meta_family and family.lower() != meta_family.lower() and family.lower().startswith(meta_family.lower() + " "):
        return meta_family
    low = family.lower()
    for word in WEIGHT_WORDS:
        if low.endswith(" " + word):
            return family[:-len(word) - 1].rstrip()
    return family


def renamed(data, family, subfamily):
    """`data` (one SFNT font) with name ids 16 and 17 set to `family`/`subfamily` (Windows,
    English), so fontdb and fontconfig file the face under `family`. The new name table goes at
    the end; ttf-parser doesn't check table checksums."""
    n = struct.unpack(">H", data[4:6])[0]
    dir_at = None
    for i in range(n):
        tag, _, off, length = struct.unpack(">4sIII", data[12 + 16 * i:28 + 16 * i])
        if tag == b"name":
            dir_at, name = 12 + 16 * i, data[off:off + length]
    if dir_at is None or len(name) < 6:
        return data
    count, strings = struct.unpack(">HH", name[2:6])
    recs = []
    for i in range(count):
        plat, enc, lang, nid, length, off = struct.unpack(">6H", name[6 + 12 * i:18 + 12 * i])
        if nid not in (16, 17):
            recs.append((plat, enc, lang, nid, name[strings + off:strings + off + length]))
    recs += [(3, 1, 0x409, 16, family.encode("utf-16-be")), (3, 1, 0x409, 17, subfamily.encode("utf-16-be"))]
    recs.sort(key=lambda r: r[:4])
    head, store = b"", b""
    for plat, enc, lang, nid, raw in recs:
        head += struct.pack(">6H", plat, enc, lang, nid, len(raw), len(store))
        store += raw
    table = struct.pack(">HHH", 0, len(recs), 6 + 12 * len(recs)) + head + store
    out = bytearray(data + b"\0" * (-len(data) % 4))
    at = len(out)
    out += table + b"\0" * (-len(table) % 4)
    padded = table + b"\0" * (-len(table) % 4)
    checksum = sum(struct.unpack(f">{len(padded) // 4}I", padded)) & 0xFFFFFFFF
    struct.pack_into(">III", out, dir_at + 4, checksum, at, len(table))
    return bytes(out)


SUBFAMILY = {100: "Thin", 200: "ExtraLight", 300: "Light", 400: "Regular", 500: "Medium", 600: "SemiBold",
             700: "Bold", 800: "ExtraBold", 900: "Black"}


def snapped(w):
    return min(900, max(100, int(w / 100 + 0.5) * 100))


# --- finding fonts -----------------------------------------------------------

def installed_files():
    """Font files fontconfig knows (or the usual folders without fc-list)."""
    try:
        r = subprocess.run(["fc-list", "--format", "%{file}\n"], capture_output=True, text=True, timeout=60)
        if r.returncode == 0 and r.stdout.strip():
            return sorted({Path(line) for line in r.stdout.splitlines() if line.strip()})
    except (OSError, subprocess.SubprocessError):
        pass
    home = Path.home()
    roots = [Path(d) for d in SYSTEM_DIRS] + [home / ".local/share/fonts", home / ".fonts"]
    return sorted({p for r in roots if r.is_dir() for p in r.rglob("*") if p.suffix.lower() in FONT_EXT})


def is_system(path):
    """A file every process sees: under a system font folder, not the home folder."""
    p = str(Path(path).resolve())
    home = str(Path.home().resolve())
    return not p.startswith(home + os.sep) and any(p.startswith(d + os.sep) for d in SYSTEM_DIRS)


def design_file_fonts(assets):
    out = []
    for base in assets:
        d = Path(base) / "out/editor/fonts"
        if d.is_dir():
            out += sorted(p for p in d.iterdir() if p.suffix.lower() in FONT_EXT | WEB_EXT)
    return out


def cache_fonts(cache):
    cache = Path(cache)
    if not cache.is_dir():
        return []
    return sorted(p for p in cache.rglob("*") if p.is_file() and p.suffix.lower() in FONT_EXT | WEB_EXT
                  and not p.name.endswith(".part"))


def unwrap(path, scratch):
    """A WOFF/WOFF2 as an SFNT file in `scratch` (needs fontTools, and brotli for WOFF2); None
    if it can't be converted. A font file is returned as it is."""
    if path.suffix.lower() not in WEB_EXT:
        return path
    try:
        from fontTools.ttLib import TTFont
    except ImportError:
        return None
    try:
        font = TTFont(str(path), recalcTimestamp=False)  # same bytes on every build
        font.flavor = None
        ext = ".otf" if "CFF " in font or "CFF2" in font else ".ttf"
        scratch.mkdir(parents=True, exist_ok=True)
        out = scratch / (path.stem + ext)
        font.save(str(out))
        return out
    except Exception:  # an unreadable or brotli-less WOFF2: skip it
        return None


# --- planning ----------------------------------------------------------------

def _rank(face):
    order = {400: 0, 700: 1, 600: 2, 500: 3}
    return (face["italic"], order.get(face["weight"], 4 + abs(face["weight"] - 400) // 100))


def slug(s):
    return re.sub(r"[^a-z0-9]+", "-", s.lower()).strip("-")


def _family_rank(lower):
    return PRIORITY.index(lower) if lower in PRIORITY else len(PRIORITY)


def plan(cache_files, design_file_files, installed, budget, max_files=MAX_FILES, scratch=None, register=False):
    """Decide what is named natively and what is copied.

    installed: [(path, faces)] from the machine. With `register`, the cache folder is one the
    lab's processes read through fontconfig (`fontconfig()`), so its faces are named, not
    copied (except those whose name table needs the family added: those are copied). Returns
    {native: {lower: {family, lh, faces:set((w, italic))}}, copy: [face], skipped: [face]}
    where each copied face has family, weight, italic, lh, src, size, source."""
    native = {}
    for lower, (family, faces) in APP_FACES.items():
        native[lower] = {"family": family, "lh": 1.3, "faces": set(faces), "app": True}
    home_faces = []
    for path, faces in installed:
        system = is_system(path)
        for face in faces:
            if face["family"].startswith("."):
                continue
            lower = face["family"].lower()
            if system:
                e = native.setdefault(lower, {"family": face["family"], "lh": None, "faces": set()})
                e["faces"].add((snapped(face["weight"]), face["italic"]))
                if face["lh"] and not face["italic"] and (e["lh"] is None or abs(face["weight"] - 400) < e.get("_d", 999)):
                    e["lh"], e["_d"] = face["lh"], abs(face["weight"] - 400)
            else:
                base = face["family"] if face.get("typographic", True) else base_family(face["family"])
                if base.lower() in COMMON:
                    home_faces.append(dict(face, family=base, src=Path(path), source="home",
                                           rename=base != face["family"]))
    candidates = []
    for source, files in (("cache", cache_files), (saved_names.KEY, design_file_files)):
        for p in files:
            real = unwrap(Path(p), scratch) if scratch else (Path(p) if Path(p).suffix.lower() in FONT_EXT else None)
            if real is None:
                continue
            for face in read_faces(real)[:1]:  # one face per file (a collection's first)
                if not face.get("typographic", True) and real.suffix.lower() != ".ttc":
                    meta = Path(p).parent / "meta.json"
                    try:
                        meta_family = json.loads(meta.read_text()).get("family") if meta.is_file() else None
                    except (OSError, ValueError):
                        meta_family = None
                    base = base_family(face["family"], meta_family if isinstance(meta_family, str) else None)
                    if base != face["family"]:
                        face = dict(face, family=base, rename=True)
                if register and source == "cache" and not face.get("rename"):
                    lower = face["family"].lower()
                    e = native.setdefault(lower, {"family": face["family"], "lh": None, "faces": set()})
                    e["faces"].add((snapped(face["weight"]), face["italic"]))
                    if face["lh"] and not face["italic"] and (e["lh"] is None or face["weight"] == 400):
                        e["lh"] = face["lh"]
                    continue
                candidates.append(dict(face, src=real, source=source))
    candidates += home_faces
    order = {"cache": 0, saved_names.KEY: 1, "home": 2}
    candidates.sort(key=lambda f: (_family_rank(f["family"].lower()), order[f["source"]]) + _rank(f))
    seen, copy, skipped, used = set(), [], [], 0
    for face in candidates:
        face["weight"] = snapped(face["weight"])
        key = (face["family"].lower(), face["weight"], face["italic"])
        have = native.get(key[0])
        if key in seen or (have and (key[1], key[2]) in have["faces"]):
            continue
        seen.add(key)
        face["size"] = face["src"].stat().st_size
        if used + face["size"] > budget or len(copy) >= max_files:
            skipped.append(face)
            continue
        used += face["size"]
        copy.append(face)
    for e in native.values():
        e.pop("_d", None)
    return {"native": native, "copy": copy, "skipped": skipped, "bytes": used}


# --- writing -----------------------------------------------------------------

def _lua_str(s):
    return '"' + s.replace("\\", "\\\\").replace('"', '\\"').replace("\n", "\\n") + '"'


def catalog(p):
    """engine/font_catalog.luau: { families = { [lower] = { family, lh, native = {w}, native_italic = {w},
    faces = { { key, w, italic, file, lh } } } } }."""
    fams = {}
    for lower, e in p["native"].items():
        fams[lower] = {"family": e["family"], "lh": e["lh"],
                       "native": sorted(w for w, i in e["faces"] if not i),
                       "native_italic": sorted(w for w, i in e["faces"] if i), "faces": []}
    for face in p["copy"]:
        lower = face["family"].lower()
        e = fams.setdefault(lower, {"family": face["family"], "lh": None, "native": [], "native_italic": [],
                                    "faces": []})
        e["faces"].append(face)
        if e["lh"] is None or (not face["italic"] and face["weight"] == 400):
            e["lh"] = face["lh"] or e["lh"]
    lines = ["--!nonstrict", "-- Generated by design-lab/font_patch.py: fonts on this computer and in the lab's",
             "-- private cache. Faces in `faces` ship in fonts/lab/; `native` weights are installed.",
             "return {", "\tfamilies = {"]
    for lower in sorted(fams):
        e = fams[lower]
        faces = ", ".join(
            "{ key = %s, w = %d, italic = %s, file = %s%s }" % (
                _lua_str(f"{lower}:{f['weight']}{'i' if f['italic'] else ''}"), f["weight"],
                "true" if f["italic"] else "false", _lua_str(f["file"]),
                f", lh = {f['lh']}" if f.get("lh") else "")
            for f in sorted(e["faces"], key=lambda f: (f["italic"], f["weight"])))
        lines.append("\t\t[%s] = { family = %s, lh = %s, native = { %s }, native_italic = { %s }, faces = { %s } }," % (
            _lua_str(lower), _lua_str(e["family"]), e["lh"] if e["lh"] else "nil",
            ", ".join(map(str, e["native"])), ", ".join(map(str, e["native_italic"])), faces))
    lines += ["\t},", "}", ""]
    return "\n".join(lines)


RUNTIME = r'''-- Design Lab: fonts from this computer and the lab's private cache
-- (engine/font_catalog.luau, made by design-lab/font_patch.py). Nothing is
-- fetched: installed families are named, and a copied face (fonts/lab/)
-- loads with `zeron.load_font(path)` the first time text measures in it.
-- The windows load the same files (`fonts` → `web[].file`).
local Catalog = require("./font_catalog")
local fresh_now: { string } = {}
local fresh_seen: { [string]: boolean } = {}

local function entry(family: any): any?
	return if type(family) == "string" then Catalog.families[string.lower(family)] else nil
end

-- The face of `e` nearest `weight` (a heavier one on a tie), or nil when the
-- nearest is installed or built in: then there is nothing to load.
local function nearest(e: any, weight: number, italic: boolean): any?
	local best, bestw, bestd = nil, -1, math.huge
	local function consider(w: number, face: any?)
		local d = math.abs(w - weight)
		if d < bestd or (d == bestd and w > bestw) then
			best, bestw, bestd = face, w, d
		end
	end
	for _, w in (if italic then e.native_italic else e.native) do
		consider(w, nil)
	end
	for _, f in e.faces do
		if f.italic == italic then
			consider(f.w, f)
		end
	end
	if bestd == math.huge then
		return if italic then nearest(e, weight, false) else nil
	end
	return best
end

local function load_face(e: any, f: any): boolean
	if loaded[f.key] then
		return true
	end
	if failed[f.key] then
		return false
	end
	local ok, families = pcall(zeron.load_font, f.file)
	if not ok then
		failed[f.key] = true
		print("font " .. f.file .. ": " .. tostring(families))
		-- (A family with no face it can draw falls back to Geist again.)
		local any = #e.native > 0 or #e.native_italic > 0
		for _, g in e.faces do
			any = any or loaded[g.key] == true
		end
		if not any then
			Text.families[string.lower(e.family)] = nil
		end
		return false
	end
	loaded[f.key] = true
	for _, name in families do
		Text.known(name, e.lh)
	end
	Text.known(e.family, e.lh)
	table.insert(M.loaded_keys, { key = f.key, family = e.family, weight = f.w, file = f.file })
	if not fresh_seen[e.family] then
		fresh_seen[e.family] = true
		table.insert(fresh_now, e.family)
	end
	return true
end

-- Makes the face text in `family` at `weight` needs ready to measure and
-- draw. False when the family isn't local or its face couldn't load.
function M.ensure(family: string, weight: number?, italic: boolean?): boolean
	local e = entry(family)
	if not e or not zeron then
		return false
	end
	local f = nearest(e, weight or 400, italic == true)
	return if f then load_face(e, f) else true
end

-- Every copied face, for the windows to load: { key, family, weight, file }.
function M.bundled(): { any }
	local out = {}
	for _, e in Catalog.families do
		for _, f in e.faces do
			table.insert(out, { key = f.key, family = e.family, weight = f.w, file = f.file })
		end
	end
	table.sort(out, function(a, b)
		return a.key < b.key
	end)
	return out
end

-- The families of the catalog, by name.
function M.local_families(): { string }
	local out = {}
	for _, e in Catalog.families do
		table.insert(out, e.family)
	end
	table.sort(out)
	return out
end

local registered = false
local function register()
	if registered then
		return
	end
	registered = true
	for _, e in Catalog.families do
		Text.known(e.family, e.lh)
	end
	-- Text measures in a copied family only once its face is loaded.
	local style = Text.style
	Text.style = function(node: any): any
		local fam = node.fontFamily
		if type(fam) == "string" and Catalog.families[string.lower(fam)] then
			M.ensure(fam, Text.weight(node.fontWeight), node.fontStyle == "italic")
		end
		return style(node)
	end
end

local init_service = M.init
M.init = function(z: any)
	init_service(z)
	register()
end

-- Loads what text in `wanted` ({ family → { weights } }) needs. Returns the
-- families loaded since the last call, and those not on this computer.
function M.need(wanted: { [string]: { number } }): ({ string }, { string })
	local missing = {}
	for family, weights in wanted or {} do
		if entry(family) then
			for _, w in weights do
				M.ensure(family, w)
			end
		elseif string.sub(family, 1, 1) ~= "$" then -- (a Token the Design lacks: Resolve says so)
			table.insert(missing, family)
		end
	end
	local now = fresh_now
	fresh_now, fresh_seen = {}, {}
	return now, missing
end

'''

STUB = "function M.need() return {}, {} end\n\n"

ASSETS_BEFORE = '''				if type(key) == "string" and not loaded[key] then
					loaded[key] = true
'''
ASSETS_AFTER = '''				if type(key) == "string" and not loaded[key] then
					loaded[key] = true
					-- A face the lab ships (fonts/lab/): loaded from the plugin's files.
					if type(f.file) == "string" then
						local okf, pending = pcall(ui.load_font, f.file)
						if okf and pending then
							pending:after(function()
								Draw.redraw_all()
							end, function()
								loaded[key] = nil
							end)
						else
							loaded[key] = nil
						end
						continue
					end
'''

SERVICE_FONTS_BEFORE = '''	for _, k in Webfonts.loaded_keys do
		table.insert(web, { key = k.key, family = k.family, weight = k.weight })
		table.insert(families, k.family)
	end
'''
SERVICE_FONTS_AFTER = '''	for _, k in Webfonts.loaded_keys do
		table.insert(web, { key = k.key, family = k.family, weight = k.weight, file = k.file })
		table.insert(families, k.family)
	end
	-- Every face the lab ships, so a window draws what the service measures.
	for _, k in Webfonts.bundled() do
		table.insert(web, k)
	end
'''


def guide_sentence(p):
    order = lambda name: (_family_rank(name.lower()), name.lower())
    copied = sorted({f["family"] for f in p["copy"]}, key=order)
    common = sorted({e["family"] for lower, e in p["native"].items() if lower in COMMON and not e.get("app")},
                    key=order)
    names = copied + [n for n in common if n not in copied]
    more = len(names) - GUIDE_LIMIT
    listed = ", ".join(names[:GUIDE_LIMIT]) + (f" and {more} more" if more > 0 else "")
    local = f" Local fonts here include {listed}." if names else ""
    return ("or a family from Design Lab's local fonts." + local +
            " `Fonts()` lists every family text can use now; nothing is downloaded while you work."
            " Another family draws in Geist, with a warning: choose one `Fonts()` lists instead.")


def fontconfig(path, cache=None):
    """Write a fontconfig file that adds the private cache to the system's configuration and
    return its path. Give it to the engine and the window as FONTCONFIG_FILE (both read fonts
    through it), then build with register=True / DESIGN_LAB_FONT_REGISTER=1: the cache's faces
    are then named, not copied, so they cost the package nothing. Nothing is installed for
    other programs."""
    cache = Path(cache or os.environ.get("DESIGN_LAB_FONT_CACHE") or DEFAULT_CACHE).expanduser().resolve()
    path = Path(path).expanduser()
    if path.is_dir() or not path.suffix:
        path = path / "fonts.conf"
    base = os.environ.get("FONTCONFIG_FILE") or "/etc/fonts/fonts.conf"
    esc = lambda s: str(s).replace("&", "&amp;").replace("<", "&lt;").replace(">", "&gt;")
    text = ('<?xml version="1.0"?>\n<!DOCTYPE fontconfig SYSTEM "urn:fontconfig:fonts.dtd">\n'
            "<!-- Design Lab: the system's fonts and the lab's private cache, for the lab only. -->\n"
            f'<fontconfig>\n  <include ignore_missing="yes">{esc(base)}</include>\n'
            f"  <dir>{esc(cache)}</dir>\n</fontconfig>\n")
    path.parent.mkdir(parents=True, exist_ok=True)
    if not path.is_file() or path.read_text() != text:
        path.write_text(text)
    return path


def _env_flag(value, name, default=True):
    if value is not None:
        return bool(value)
    raw = os.environ.get(name)
    return default if raw is None else raw.strip().lower() not in ("0", "no", "false", "off", "")


def integrate(root, patch, cache=None, assets=None, budget_mb=None, installed=None, files=None, quiet=False,
              register=None):
    """Add the offline font source to the assembled plugin at `root`. Returns a summary."""
    root = Path(root)
    cache = Path(cache or os.environ.get("DESIGN_LAB_FONT_CACHE") or DEFAULT_CACHE).expanduser()
    if assets is None:
        env = os.environ.get("DESIGN_LAB_ASSETS")
        assets = [Path(env)] if env else [Path.home() / "Documents/dev/design-assets"]
    elif isinstance(assets, (str, Path)):
        assets = [Path(assets)]
    budget = int(float(budget_mb if budget_mb is not None else
                       os.environ.get("DESIGN_LAB_FONT_BUDGET_MB", DEFAULT_BUDGET_MB)) * 1048576)
    if files is None:
        files = installed_files() if _env_flag(installed, "DESIGN_LAB_FONTS_INSTALLED") else []
    machine = [(f, read_faces(f)) for f in files]
    scratch = root / ".font-scratch"
    try:
        # the format's editor font comes once, from the first folder that has it.
        pens = design_file_fonts(assets)
        seen_names, design_file_unique = set(), []
        for pf in pens:
            if pf.name not in seen_names:
                seen_names.add(pf.name)
                design_file_unique.append(pf)
        register = _env_flag(register, "DESIGN_LAB_FONT_REGISTER", default=False)
        p = plan(cache_fonts(cache), design_file_unique, machine, budget, scratch=scratch, register=register)
        out_dir = root / "fonts/lab"
        if p["copy"]:
            out_dir.mkdir(parents=True, exist_ok=True)
        for face in p["copy"]:
            ext = face["src"].suffix.lower() if face["src"].suffix.lower() in (".ttf", ".otf") else ".ttf"
            name = f"{slug(face['family'])}-{face['weight']}{'i' if face['italic'] else ''}{ext}"
            if face.get("rename"):
                sub = SUBFAMILY[face["weight"]] + (" Italic" if face["italic"] else "")
                if sub == "Regular Italic":
                    sub = "Italic"
                (out_dir / name).write_bytes(renamed(face["src"].read_bytes(), face["family"], sub))
            else:
                shutil.copyfile(face["src"], out_dir / name)
            face["file"] = f"fonts/lab/{name}"
        licences = [pf for pf in (Path(a) / "out/editor/fonts/Inter-OFL.txt" for a in assets) if pf.is_file()]
        if licences and any(f["source"] == saved_names.KEY for f in p["copy"]):
            shutil.copyfile(licences[0], out_dir / "OFL-Inter.txt")
    finally:
        shutil.rmtree(scratch, ignore_errors=True)
    (root / "engine/font_catalog.luau").write_text(catalog(p))
    patch(root, "engine/webfonts", [(STUB, RUNTIME)])
    patch(root, "service", [
        (SERVICE_FONTS_BEFORE, SERVICE_FONTS_AFTER),
        ("isn't a Google Fonts family Design could fetch; its text draws in Geist",
         "isn't installed or in Design Lab's local fonts; its text draws in Geist"),
        ('note = "fetched from Google Fonts during this call: ',
         'note = "loaded from local fonts during this call: ')])
    patch(root, "tab/assets", [(ASSETS_BEFORE, ASSETS_AFTER)])
    patch(root, "engine/guide_text", [(("or any Google Fonts family.", "\n"), guide_sentence(p))])
    summary = {
        "copied": [dict(family=f["family"], weight=f["weight"], italic=f["italic"], file=f["file"],
                        source=f["source"], bytes=f["size"]) for f in p["copy"]],
        "skipped": [dict(family=f["family"], weight=f["weight"], italic=f["italic"], source=f["source"],
                         bytes=f["size"]) for f in p["skipped"]],
        "installed_families": len([e for e in p["native"].values() if not e.get("app")]),
        "bytes": p["bytes"], "budget": budget, "cache": str(cache), "registered_cache": register,
    }
    if not quiet:
        print(f"fonts: {len(p['copy'])} faces copied ({round(p['bytes'] / 1048576, 2)} MiB of "
              f"{round(budget / 1048576, 2)}), {summary['installed_families']} installed families named"
              + (f", {len(p['skipped'])} over budget" if p["skipped"] else ""))
    return summary


def main(argv=None):
    """Show what integrate would copy and name, without writing a plugin."""
    import argparse
    ap = argparse.ArgumentParser(description="List Design Lab's local font plan")
    ap.add_argument("--cache")
    ap.add_argument("--assets", action="append")
    ap.add_argument("--budget-mb", type=float)
    a = ap.parse_args(argv)
    cache = Path(a.cache or os.environ.get("DESIGN_LAB_FONT_CACHE") or DEFAULT_CACHE).expanduser()
    assets = [Path(x) for x in a.assets] if a.assets else [Path.home() / "Documents/dev/design-assets"]
    budget = int((a.budget_mb if a.budget_mb is not None else DEFAULT_BUDGET_MB) * 1048576)
    import tempfile
    with tempfile.TemporaryDirectory() as tmp:
        p = plan(cache_fonts(cache), design_file_fonts(assets), [(f, read_faces(f)) for f in installed_files()],
                 budget, scratch=Path(tmp))
        json.dump({
            "cache": str(cache), "bytes": p["bytes"], "budget": budget,
            "copy": [dict(family=f["family"], weight=f["weight"], italic=f["italic"], source=f["source"],
                          src=str(f["src"]) if f["source"] != saved_names.KEY else f["src"].name, bytes=f["size"])
                     for f in p["copy"]],
            "skipped": [dict(family=f["family"], weight=f["weight"], source=f["source"]) for f in p["skipped"]],
            "installed": sorted(e["family"] for e in p["native"].values() if not e.get("app")),
        }, sys.stdout, indent=1)
    print()
    return 0


if __name__ == "__main__":
    sys.exit(main())
