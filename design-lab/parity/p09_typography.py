"""Lane 09 Typography (audit 061-069): text styles, alignment, links, variable axes,
custom fonts per document, missing fonts, font bundling.

New overlay modules (already in the assembled plugin when this runs):
    engine/type_sfnt.luau        SFNT, collection and WOFF reading, fvar, renaming, base64
    engine/type_fonts.luau       the document's fonts, store, usage, missing, replace, bundling
    engine/ext/p09_typography.luau  service calls and the design_fonts agent tool
    tab/type_panel.luau          Inspector: font picker, alignment, styles, link, axes, missing font
    tab/type_fonts_dialog.luau   Custom fonts dialog
    tab/type_draw.luau           canvas underline, strikethrough and justification
    tab/ext/p09_typography.luau  palette rows, keys, the dialog mount

This module patches the shared files surgically (each replacement keeps its anchor) and writes
engine/type_font_meta.luau: variation axes, named instances and licences of the bundled faces
and of installed variable families, read from the font files at build time.
"""
import json
import os
from pathlib import Path
import struct
import subprocess

import parity_lib

MARK = "-- (lane 09 typography)"

# ── props.luau: the Typography section ────────────────────────────────────────

PROPS_CTX = '''		-- (lane 09 typography) the picker, alignment, styles, link, axes (tab/type_panel.luau)
		local TypePanel = require("./type_panel")
		local type_ctx = {
			L = L, Kit = Kit, Look = Look, sel = sel, prop = prop, resolve = resolve, update = update,
			seg = seg, dropdown = dropdown, sub = sub, lead_icon = lead_icon, source = source, n = n,
			toast = function(title: string, body: string?, tone: string?)
				require("./toast").show({ title = title, body = body, tone = tone :: any })
			end,
		}
		local body: { Node } = {'''

PROPS_FAMILY_START = '''			Kit.field(L, {
				id = "font-family",'''
PROPS_FAMILY_END = '''			ui.row {
				w_full = true,
				gap = 6,
				ui.div {
					grow = 1,
					min_w = 0,
					dropdown({
						id = "font-weight",'''

PROPS_ALIGN_START = '''			seg({
				id = "text-align",'''
PROPS_ALIGN_END = '''		add(sec("Typography", nil, body))'''
PROPS_ALIGN_NEW = '''		}
		for _, row in TypePanel.rows(type_ctx) do
			table.insert(body, row)
		end
'''

# ── draw.luau: decorations and justification ───────────────────────────────────

DRAW_REQUIRE = ('local Speed = require("./speed")',
                'local Speed = require("./speed")\nlocal TypeDraw = require("./type_draw") ' + MARK)
DRAW_TEXT = ('\tc:text(t.s, x, y, Speed.text_opts(t, color, za, transform))\nend\n\nlocal function draw_icon',
             '\tif TypeDraw.wanted(t) and TypeDraw.text(c, t, box, m, color, ly, Speed.text_opts) then\n'
             '\t\treturn\n\tend\n'
             '\tc:text(t.s, x, y, Speed.text_opts(t, color, za, transform))\nend\n\nlocal function draw_icon')

# ── scene.luau: what text items carry ─────────────────────────────────────────

SCENE = ('under = node.underline == true or nil, strike = node.strikethrough == true or nil,',
         'under = node.underline == true or nil, strike = node.strikethrough == true or nil,\n'
         '\t\t\t\thref = if type(node.href) == "string" then node.href else nil, ' + MARK + '\n'
         '\t\t\t\tfv = if type(node.fontVariations) == "table" and next(node.fontVariations) ~= nil then node.fontVariations else nil,\n'
         '\t\t\t\tslant = if type(node.fontVariations) == "table" and type(node.fontVariations.slnt) == "number" and node.fontVariations.slnt ~= 0 then math.clamp(node.fontVariations.slnt, -60, 60) else nil,')

# ── edit.luau: the text properties Zeron knows ─────────────────────────────────

EDIT = ('textGrowth = true, underline = true, strikethrough = true, stroke = false, effect = false },',
        'textGrowth = true, underline = true, strikethrough = true, stroke = false, effect = false, '
        'fontStyle = true, href = true, fontVariations = true },')

# ── export.luau: HTML ─────────────────────────────────────────────────────────

EXPORT_DECOR = ('''		if tx.under then
			set("text-decoration", "underline")
		elseif tx.strike then
			set("text-decoration", "line-through")
		end''', '''		if tx.under and tx.strike then ''' + MARK + '''
			set("text-decoration", "underline line-through")
		elseif tx.under then
			set("text-decoration", "underline")
		elseif tx.strike then
			set("text-decoration", "line-through")
		end
		if tx.italic then
			set("font-style", "italic")
		end
		if type(tx.fv) == "table" then
			local axes = {}
			for tag, v in tx.fv do
				if type(tag) == "string" and #tag == 4 and string.match(tag, "^[%w]+$") and type(v) == "number" then
					table.insert(axes, `"{tag}" {v}`)
				end
			end
			table.sort(axes)
			if #axes > 0 then
				set("font-variation-settings", table.concat(axes, ", "))
			end
		end''')

EXPORT_FAMILY = ('''		set("font-family", tokened(w, "fontFamily", quote(tx.font)))''',
                 '''		-- (lane 09 typography) a Design's custom face draws under a family of
		-- its own; the page names the Design's family, as its @font-face does
		local css_family = tx.font
		if string.sub(tostring(tx.font), 1, 3) == "zlf" and item.__node and type(item.__node.fontFamily) == "string" then
			local okf, scoped = pcall(function()
				return require("./type_fonts").is_scoped(tx.font)
			end)
			if okf and scoped then
				-- (cleaned as its @font-face name is: a .the format's family can't
				-- close the style element or the declaration)
				css_family = (string.gsub(item.__node.fontFamily, "[%c\\"\\\\<>;{}]", ""))
			end
		end
		set("font-family", tokened(w, "fontFamily", quote(css_family)))''')

EXPORT_VALIGN = ('''		set("white-space", if tx.wrap then "pre-wrap" else "pre")''',
                 '''		set("white-space", if tx.wrap then "pre-wrap" else "pre")
		if tx.valign == "middle" or tx.valign == "bottom" then ''' + MARK + '''
			-- vertical alignment in the text's own box (its height is set when fixed)
			set("display", "flex")
			set("flex-direction", "column")
			set("justify-content", if tx.valign == "middle" then "center" else "flex-end")
		end''')

EXPORT_LINK = ('''	local ia = ia_attr(item)
	if not e then
		return nil, "", ia
	end''', '''	local ia = ia_attr(item)
	if not e then
		-- A text's own link (the format's href) ''' + MARK + '''
		local href = item.text and item.text.href
		if type(href) == "string" and #href <= 2048 and not string.find(href, "[%s<>\\"]")
			and (string.find(href, "^https?://") or string.find(href, "^mailto:") or string.find(href, "^tel:") or string.find(href, "^#")) then
			if nested or is_svg then
				return nil, ` data-url="{escape(href)}" role="link" tabindex="0"`, ia
			end
			return "a", ` href="{escape(href)}"` .. (if string.sub(href, 1, 1) == "#" then "" else ' target="_blank" rel="noopener"'), ia
		end
		return nil, "", ia
	end''')

EXPORT_LINK_GATE = ('''			if proto and item.ia then
				link_tag, link, ia_data = link_attrs(item, in_link == true, el.tag == "svg")''', '''			if (proto and item.ia) or (item.text and item.text.href and (proto or in_link ~= true)) then ''' + MARK + '''
				link_tag, link, ia_data = link_attrs(item, in_link == true, el.tag == "svg")''')

EXPORT_FACES = ('''	table.insert(head, [=[<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; font-src data:; script-src 'unsafe-inline'; media-src data: blob:; base-uri 'none'; form-action 'none'">]=])''',
                '''	table.insert(head, [=[<meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data: blob:; style-src 'unsafe-inline'; font-src data:; script-src 'unsafe-inline'; media-src data: blob:; base-uri 'none'; form-action 'none'">]=])
	do -- the document's custom fonts, embedded where their licence allows ''' + MARK + '''
		local okf, faces = pcall(function()
			-- (only the faces this page's text draws; preview-and-print fonts
			-- only where the caller says the page is opened read-only)
			local used = {}
			for _, fw in families do
				used[fw[1]] = true
			end
			return require("./type_fonts").font_face_css(opts.did, doc, { used = used, use = if opts.font_use == "view" then "view" else nil })
		end)
		if okf and type(faces) == "string" and faces ~= "" then
			table.insert(head, "  <style>\\n" .. (string.gsub(faces, "<", "")) .. "\\n  </style>")
		end
	end''')

# ── design_file.luau: doc.fonts both ways ──────────────────────────────────────────────

DESIGN_FILE_FROM = ('\tdesign[M.STASH] = stash\n\treturn design, W.list()',
            '\t' + MARK + ' a design file\'s custom fonts become the Design\'s own\n'
            '\tif not is_list(doc) and type(doc.fonts) == "table" and next(doc.fonts) ~= nil then\n'
            '\t\t-- (version 2.0.2 writes them flat; the Lab groups them by family, as the reference editor\'s editor does)\n'
            '\t\tlocal okf, grouped, skipped = pcall(function()\n'
            '\t\t\treturn require("./type_fonts").from_design_file_fonts(doc.fonts)\n'
            '\t\tend)\n'
            '\t\tif okf then\n'
            '\t\t\tdesign.fonts = grouped\n'
            '\t\t\tif type(skipped) == "table" and #skipped > 0 then\n'
            '\t\t\t\tW.add("fonts", "Some custom fonts were skipped: " .. table.concat(skipped, "; ", 1, math.min(#skipped, 5)))\n'
            '\t\t\tend\n'
            '\t\telse\n'
            '\t\t\tdesign.fonts = nil -- (never the file\'s unchecked list)\n'
            '\t\t\tW.add("fonts", "Custom fonts could not be read")\n'
            '\t\tend\n'
            '\t\tif stash.extra then\n'
            '\t\t\tstash.extra.fonts = nil\n'
            '\t\t\tif next(stash.extra) == nil then\n\t\t\t\tstash.extra = nil\n\t\t\tend\n'
            '\t\tend\n'
            '\tend\n'
            '\t-- a style the document opted out of bundling (kept under "zeron")\n'
            '\tif design.typeFontOptOut ~= nil then\n'
            '\t\tlocal list = design.typeFontOptOut\n'
            '\t\tdesign.typeFontOptOut = nil\n'
            '\t\tlocal oka, warns = pcall(function()\n'
            '\t\t\treturn require("./type_fonts").apply_optout(design.fonts, list)\n'
            '\t\tend)\n'
            '\t\tif oka and type(warns) == "table" then\n'
            '\t\t\tfor _, w in warns do\n'
            '\t\t\t\tW.add("font-optout:" .. w, w)\n'
            '\t\t\tend\n'
            '\t\telse\n'
            '\t\t\t-- (fail closed: some may be marked and some not, so none travels)\n'
            '\t\t\tlocal okw = pcall(function()\n'
            '\t\t\t\trequire("./type_fonts").withhold_all(design.fonts)\n'
            '\t\t\tend)\n'
            '\t\t\tif not okw then\n'
            '\t\t\t\tdesign.fonts = nil\n'
            '\t\t\tend\n'
            '\t\t\tW.add("font-optout", "Font opt-outs could not be applied: no custom font is bundled with this document")\n'
            '\t\tend\n'
            '\tend\n'
            '\tdesign[M.STASH] = stash\n\treturn design, W.list()')
DESIGN_FILE_TO = ('\t-- Vu\'s own document data\n\tlocal vu = nil',
          '\t' + MARK + ' doc.fonts as version 2.0.2 writes it (TypeFonts.design_file_fonts), and the document\'s opt-outs\n'
          '\tlocal type_optout = nil\n'
          '\tif type(design.fonts) == "table" then\n'
          '\t\tlocal okf, tf = pcall(function()\n\t\t\treturn require("./type_fonts")\n\t\tend)\n'
          '\t\tif okf and type(tf) == "table" then\n'
          '\t\t\tlocal design_file_fonts\n'
          '\t\t\tdesign_file_fonts, type_optout = tf.design_file_fonts(design.fonts)\n'
          '\t\t\tif design_file_fonts then\n'
          '\t\t\t\tout.fonts = if tf.FLAT_FONTS then tf.design_file_listed_fonts(design_file_fonts) else design_file_fonts\n'
          '\t\t\tend\n'
          '\t\tend\n'
          '\tend\n'
          '\t-- Vu\'s own document data\n\tlocal vu = nil')
DESIGN_FILE_ZERON = ('\tif vu and opts.vuMeta ~= false then\n\t\tout.zeron = vu',
             '\tif type_optout and opts.vuMeta ~= false then ' + MARK + '\n'
             '\t\tvu = vu or {}\n'
             '\t\tvu.typeFontOptOut = type_optout\n'
             '\tend\n'
             '\tif vu and opts.vuMeta ~= false then\n\t\tout.zeron = vu')
DESIGN_FILE_VUONLY = ('lintIgnore = true, props = true }',
              'lintIgnore = true, props = true, fontVariations = true }') # (lane 09: version 2.0.2's text has no such key; Lab data goes in metadata.vu)
DESIGN_FILE_VU = ('\t\tif not VU_DOC_KEYS[k] and type(k) == "string" then',
          '\t\tif not VU_DOC_KEYS[k] and k ~= "fonts" and type(k) == "string" then')

# ── design_project.luau and project_files.luau: font files in a project ──────────

PROJECT_EXPORT = ('\tlocal count = 0\n\tfor _ in missing do',
                  '\tdo ' + MARK + ' fonts/ beside the design file, files in a project archive\n'
                  '\t\tlocal okf, changed = pcall(function()\n'
                  '\t\t\treturn require("./type_fonts").export_design_file(d, data, archive, files, seen, warnings)\n'
                  '\t\tend)\n'
                  '\t\tif okf and changed then\n\t\t\trewritten = true\n\t\telseif not okf then\n'
                  '\t\t\ttable.insert(warnings, "Custom fonts were not exported: " .. tostring(changed))\n\t\tend\n'
                  '\tend\n'
                  '\tlocal count = 0\n\tfor _ in missing do')
PROJECT_IMPORT = ('\t\tlocal links = bind(d)\n',
                  '\t\tlocal links = bind(d)\n'
                  '\t\tpcall(function() ' + MARK + '\n'
                  '\t\t\trequire("./type_fonts").link_assets(d, args.assets)\n'
                  '\t\tend)\n')
ARCHIVE = ('\t\tif item.key then\n\t\t\tservice:call("image_get", { key = item.key })',
           '\t\tif item.font and type(item.base64) == "string" then ' + MARK + '\n'
           '\t\t\twrite({ base64 = item.base64 })\n'
           '\t\telseif item.font then\n'
           '\t\t\tservice:call("font_get", { key = item.font }):after(function(f)\n'
           '\t\t\t\twrite({ base64 = f.base64 })\n'
           '\t\t\tend, fail)\n'
           '\t\telseif item.key then\n\t\t\tservice:call("image_get", { key = item.key })')

GUIDE_TOOL = ("design_fonts",
              "Fonts of a Design. action list (default, with did): its custom fonts (doc.fonts), each style's status, and "
              "missing families with the layers using them. action families (optional did, query): every family text can "
              "use now, with source, weights, variable axes and licence. action replace (did, from, to): one undo step. "
              "Text layers take fontStyle \"italic\", underline, strikethrough, href, textAlign incl. justify, "
              "textAlignVertical, and fontVariations {tag: value} for variable axes.",
              {"action": "string", "did": "string", "query": "string", "from": "string", "to": "string"}, [])


# ── build-time font metadata ──────────────────────────────────────────────────

def _tables(data, base=0):
    if len(data) < base + 12:
        return {}
    n = struct.unpack(">H", data[base + 4:base + 6])[0]
    out = {}
    for i in range(n):
        r = base + 12 + 16 * i
        if r + 16 > len(data):
            break
        tag, _, off, length = struct.unpack(">4sIII", data[r:r + 16])
        out[tag.decode("latin-1")] = (off, length)
    return out


def _names(data, t):
    if "name" not in t:
        return {}
    off, length = t["name"]
    name = data[off:off + length]
    if len(name) < 6:
        return {}
    count, strings = struct.unpack(">HH", name[2:6])
    best = {}
    for i in range(count):
        rec = name[6 + 12 * i:18 + 12 * i]
        if len(rec) < 12:
            break
        plat, enc, lang, nid, ln, so = struct.unpack(">6H", rec)
        raw = name[strings + so:strings + so + ln]
        if plat == 3 and enc in (0, 1, 10):
            rank, text = (0 if lang == 0x409 else 3), raw.decode("utf-16-be", "replace")
        elif plat == 1 and enc == 0:
            rank, text = (1 if lang == 0 else 4), raw.decode("mac_roman", "replace")
        elif plat == 0:
            rank, text = 2, raw.decode("utf-16-be", "replace")
        else:
            continue
        text = text.strip()
        if text and (nid not in best or rank < best[nid][0]):
            best[nid] = (rank, text)
    return {k: v for k, (_, v) in best.items()}


def font_meta(path):
    """{family, axes, instances, license, license_url} of a TTF/OTF, or None."""
    try:
        data = Path(path).read_bytes()
    except OSError:
        return None
    if data[:4] not in (b"\x00\x01\x00\x00", b"OTTO", b"true"):
        return None
    t = _tables(data)
    names = _names(data, t)
    family = names.get(16) or names.get(1)
    if not family:
        return None
    axes, instances = [], []
    if "fvar" in t:
        off, length = t["fvar"]
        fv = data[off:off + length]
        if len(fv) >= 16:
            axes_off, _, count, size, icount, isize = struct.unpack(">HHHHHH", fv[4:16])
            all_axes = []
            for i in range(count):
                r = axes_off + i * size
                if r + 20 > len(fv):
                    break
                tag = fv[r:r + 4].decode("latin-1")
                lo, df, hi = (v / 65536 for v in struct.unpack(">iii", fv[r + 4:r + 16]))
                flags, nid = struct.unpack(">HH", fv[r + 16:r + 20])
                all_axes.append(tag)
                if not flags & 1:
                    axes.append({"tag": tag, "start": round(lo, 3), "end": round(hi, 3), "default": round(df, 3),
                                 "name": names.get(nid)})
            base = axes_off + count * size
            if isize >= 4 + 4 * count:
                for i in range(min(icount, 64)):
                    r = base + i * isize
                    if r + 4 + 4 * count > len(fv):
                        break
                    nid = struct.unpack(">H", fv[r:r + 2])[0]
                    coords = {tag: round(struct.unpack(">i", fv[r + 4 + 4 * k:r + 8 + 4 * k])[0] / 65536, 3)
                              for k, tag in enumerate(all_axes)}
                    if names.get(nid):
                        instances.append({"name": names[nid], "coords": coords})
    return {"family": family, "axes": axes, "instances": instances,
            "license": (names.get(13) or "")[:300] or None, "license_url": names.get(14)}


def _lua(v, depth=0):
    if v is None:
        return "nil"
    if isinstance(v, bool):
        return "true" if v else "false"
    if isinstance(v, (int, float)):
        return repr(round(v, 3)) if isinstance(v, float) else str(v)
    if isinstance(v, str):
        return json.dumps(v, ensure_ascii=False)
    if isinstance(v, list):
        return "{ " + ", ".join(_lua(x, depth + 1) for x in v) + " }"
    if isinstance(v, dict):
        parts = []
        for k, x in v.items():
            if x is None:
                continue
            key = k if k.isidentifier() and k not in ("end",) else "[" + json.dumps(k) + "]"
            parts.append(f"{key} = {_lua(x, depth + 1)}")
        return "{ " + ", ".join(parts) + " }"
    raise TypeError(type(v))


def installed_variable_files():
    """Variable font files fontconfig names (system folders only, as font_patch names them)."""
    if os.environ.get("DESIGN_LAB_FONTS_INSTALLED", "1").strip().lower() in ("0", "no", "false", "off"):
        return []
    try:
        r = subprocess.run(["fc-list", ":variable=true", "--format", "%{file}\n"], capture_output=True, text=True,
                           timeout=60)
        files = sorted({line for line in r.stdout.splitlines() if line.strip()}) if r.returncode == 0 else []
    except (OSError, subprocess.SubprocessError):
        files = []
    return [f for f in files if f.startswith(("/usr/share/fonts", "/usr/local/share/fonts"))]


def meta_source(root, extra_files=None):
    """engine/type_font_meta.luau: { families = { [lower] = { axes, instances, license, license_url } } }."""
    fams = {}
    files = sorted((root / "fonts").rglob("*.ttf")) + sorted((root / "fonts").rglob("*.otf"))
    files += [Path(f) for f in (extra_files if extra_files is not None else installed_variable_files())]
    # upright faces first: a family's axes and named styles come from its roman file
    files.sort(key=lambda f: "italic" in f.name.lower())
    for f in files:
        m = font_meta(f)
        if not m:
            continue
        low = m["family"].lower()
        e = fams.setdefault(low, {})
        if m["axes"] and "axes" not in e:
            e["axes"] = m["axes"]
            if m["instances"]:
                e["instances"] = m["instances"][:24]
        if m["license"] and "license" not in e:
            e["license"] = m["license"]
        if m["license_url"] and "license_url" not in e:
            e["license_url"] = m["license_url"]
    lines = ["--!nonstrict", "-- Generated by design-lab/parity/p09_typography.py: variation axes, named styles and",
             "-- licences of the bundled faces and installed variable families, read at build time.",
             "return {", "\tfamilies = {"]
    for low in sorted(fams):
        if fams[low]:
            lines.append(f"\t\t[{json.dumps(low, ensure_ascii=False)}] = {_lua(fams[low])},")
    lines += ["\t},", "}", ""]
    return "\n".join(lines)


def apply(root, patch):
    root = Path(root)
    if parity_lib.has(root, "tab/props.luau", "local TypePanel = require(\"./type_panel\")"):
        return  # already applied to this copy
    for need in ("engine/type_sfnt.luau", "engine/type_fonts.luau", "tab/type_panel.luau",
                 "tab/type_fonts_dialog.luau", "tab/type_draw.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "tab/props", [
        ("\t\tlocal body: { Node } = {\n\t\t\tcontent_row,", PROPS_CTX + "\n\t\t\tcontent_row,"),
        ((PROPS_FAMILY_START, PROPS_FAMILY_END), "\t\t\tTypePanel.family(type_ctx),\n"),
        ((PROPS_ALIGN_START, PROPS_ALIGN_END), PROPS_ALIGN_NEW),
    ])
    patch(root, "tab/draw", [DRAW_REQUIRE, DRAW_TEXT])
    patch(root, "engine/scene", [SCENE])
    patch(root, "engine/edit", [EDIT])
    patch(root, "engine/export", [EXPORT_DECOR, EXPORT_FAMILY, EXPORT_VALIGN, EXPORT_LINK, EXPORT_LINK_GATE, EXPORT_FACES])
    patch(root, "engine/design_file", [DESIGN_FILE_FROM, DESIGN_FILE_TO, DESIGN_FILE_VU, DESIGN_FILE_ZERON, DESIGN_FILE_VUONLY])
    patch(root, "engine/design_project", [PROJECT_EXPORT, PROJECT_IMPORT])
    patch(root, "tab/project_files", [ARCHIVE])
    parity_lib.add_file(root, "engine/type_font_meta.luau", meta_source(root))
    parity_lib.add_tool(root, *GUIDE_TOOL)
