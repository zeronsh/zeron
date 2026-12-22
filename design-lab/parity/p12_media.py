"""Lane 12: image fills and strokes, media clipboard (audit 076, 077, 079, 080, 141, 142).

Surgical hooks into the assembled plugin; the logic lives in overlay modules:
  engine/image_crop.luau      nondestructive crop math (the file format image fill `transform`)
  engine/stroke_dash.luau     dash array rules (odd counts, solid detection, parsing)
  engine/ext/p12_media.luau   service calls p12_media, p12_copy, p12_svg
  tab/image_paint.luau        cropped and shape-clipped image fills on the board and in PNG/PDF export
  tab/stroke_paint.luau       per-side stroke widths with alignment and dashes
  tab/stroke_options.luau     Stroke settings rows in Properties
  tab/image_crop_editor.luau  the Image section (crop editor) and the picker's local preview
  tab/media_clipboard.luau    paste, drop, insert, Copy as PNG / JSON
  tab/ext/p12_media.luau      palette, context menu, keys, inspector registration
Every anchor keeps its original text (or replaces only a call) so later lanes
still match, and each step is skipped when already applied.
"""
import parity_lib

MARK = "-- (lane 12)"


def _once(root, rel, needle):
    return parity_lib.has(root, rel, needle)


# The scene's image paint: its crop and stored pixel size; the stroke's dash
# array normalized as the canvas and CSS draw it.
SCENE = [
    ('return { k = "image", src = src, mode = mode, op = op, gif = if gif then true else nil, live = live }',
     MARK + ''' crop (DesignFile `transform`) and the stored picture's pixel size, for draw and export
		local crop = require("./image_crop").from_transform(v.transform)
		local iw, ih = nil, nil
		local size = if images then images["\\0size\\0" .. url] else nil
		if type(size) == "string" then
			local sw, sh = string.match(size, "^(%d+)x(%d+)$")
			iw, ih = tonumber(sw), tonumber(sh)
		end
		return { k = "image", src = src, mode = mode, op = op, gif = if gif then true else nil, live = live, crop = crop, iw = iw, ih = ih }'''),
    ("dash = v.dashPattern\n", "dash = require(\"./stroke_dash\").normalize(v.dashPattern) " + MARK + "\n"),
]

IMAGES = [
    ('M.GIF = "\\0gif\\0"', 'M.GIF = "\\0gif\\0"\n' + MARK + ' `map[M.SIZE .. url]` = "WxH": the stored picture\'s pixels (crop CSS).\nM.SIZE = "\\0size\\0"'),
    ("SELECT l.url AS url, l.key AS key, i.mime AS mime FROM image_links",
     "SELECT l.url AS url, l.key AS key, i.mime AS mime, i.w AS w, i.h AS h FROM image_links"),
    ('out[r.url] = "img:" .. r.key',
     'out[r.url] = "img:" .. r.key\n\t\tif tonumber(r.w) and tonumber(r.h) and r.w > 0 and r.h > 0 then out[M.SIZE .. r.url] = string.format("%dx%d", r.w, r.h) end ' + MARK),
]

DRAW = [
    ('local Motion = require("./motion")',
     'local Motion = require("./motion")\nlocal ImagePaint = require("./image_paint") ' + MARK + '\nlocal StrokePaint = require("./stroke_paint")'),
    ("local ok, err = pcall(c.image, c, bitmap, x, y, w, h, { fit = fit :: any, radius = radius, opacity = op * (p.op or 1) })",
     "local ok, err = pcall(ImagePaint.draw, c, bitmap, x, y, w, h, { fit = fit :: any, radius = radius, opacity = op * (p.op or 1) }, p, it, m, shape_path)"),
    ("pcall(c.image, c, src, x, y, w, h, { fit = fit :: any, radius = radius, opacity = op * (p.op or 1) })",
     "pcall(ImagePaint.draw, c, src, x, y, w, h, { fit = fit :: any, radius = radius, opacity = op * (p.op or 1) }, p, it, m, shape_path)"),
    (("\t-- Sides of their own widths", "\nend\n\nlocal function draw_text"),
     "\t" + MARK + " Sides of their own widths: one ring placed by `align`, or dashed sides.\n"
     "\tStrokePaint.sides(c, it, m, s, paint, apply)"),
]

EXPORT = [
    ("\t\t\ttable.insert(layers, `url({quote(url)}) center / {size} no-repeat`)",
     "\t\t\tif require(\"./image_crop\").is_turned(p) then\n\t\t\t\tcontinue -- (drawn as a layer inside the element)\n\t\t\tend\n"
     "\t\t\tlocal cropped = if p.crop then require(\"./image_crop\").css(p.crop, p.mode, box and box.w, box and box.h, p.iw, p.ih) else nil " + MARK + "\n"
     "\t\t\tif cropped then\n\t\t\t\ttable.insert(layers, `url({quote(url)}) {cropped} no-repeat`)\n\t\t\telse\n"
     "\t\t\ttable.insert(layers, `url({quote(url)}) center / {size} no-repeat`)\n\t\t\tend"),
    ('\t\tlocal sh = item.shape\n\t\tif sh and sh.k == "ellipse" then\n\t\t\tset("border-radius", "50%")',
     "\t\t-- (lane 12) a cropped Fit picture shows only its crop's box: the content box, padded in\n"
     "\t\tlocal fit_pad, fit_clips = require(\"./image_crop\").fit_clip(item.fill, item.box)\n"
     "\t\tif fit_pad and not item.lay then\n"
     "\t\t\tset(\"padding\", fit_pad)\n\t\t\tset(\"box-sizing\", \"border-box\")\n\t\t\tset(\"background-clip\", fit_clips)\n\t\tend\n"
     "\t\t-- (lane 12) turned crops: picture layers inside the element, which is their containing block\n"
     "\t\tp12_pre = require(\"./image_crop\").html_layers(item.fill, item.box, quote, escape)\n"
     "\t\tif p12_pre then\n\t\t\tlocal placed = false\n\t\t\tfor _, x in d do\n\t\t\t\tplaced = placed or x[1] == \"position\"\n\t\t\tend\n"
     "\t\t\tif not placed then\n\t\t\t\tset(\"position\", \"relative\")\n\t\t\tend\n\t\tend\n"
     '\t\tlocal sh = item.shape\n\t\tif sh and sh.k == "ellipse" then\n\t\t\tset("border-radius", "50%")'),
    ("\treturn { { \"background\", table.concat(layers, \", \") } }",
     "\tif #layers == 0 then\n\t\treturn nil -- (only turned pictures: drawn as layers)\n\tend\n\treturn { { \"background\", table.concat(layers, \", \") } }"),
    ('\tlocal tag, inner, svg_attrs = "div", nil, nil', '\tlocal tag, inner, svg_attrs = "div", nil, nil\n\tlocal p12_pre: string? = nil ' + MARK),
    ("\treturn { tag = tag, d = d, inner = inner, svg = svg_attrs }", "\treturn { tag = tag, d = d, inner = inner, svg = svg_attrs, pre = p12_pre }"),
    ("\t\t\t\ttable.insert(body, `{indent}<{el.tag}{attrs}></{el.tag}>`)", "\t\t\t\ttable.insert(body, `{indent}<{el.tag}{attrs}>{el.pre or \"\"}</{el.tag}>`)"),
    ("\t\t\ttable.insert(body, `{indent}<{el.tag}{attrs}>`)", "\t\t\ttable.insert(body, `{indent}<{el.tag}{attrs}>{el.pre or \"\"}`)"),
    # the stored pictures' pixel sizes reach the scene, so crops export at their aspect (urls stay as
    # written); exports that don't pass sizes (agent, handoff, share) find them from the doc's open
    # Design, once per export (`screens` is the export's own table). No anchor at the function's head:
    # other lanes insert lines there.
    ("local its = Scene.items(rt, { icons = opts.icons, screens = screens, vsets = vsets",
     "local its = Scene.items(rt, { images = require(\"./image_crop\").export_sizes(doc, opts, screens), icons = opts.icons, screens = screens, vsets = vsets"),
    ("entry.items or Scene.items(root, { icons = opts.icons, screens = screens, vsets = vsets",
     "entry.items or Scene.items(root, { images = require(\"./image_crop\").export_sizes(doc, opts, screens), icons = opts.icons, screens = screens, vsets = vsets"),
    # a path's stroke keeps its dash array, cap and join in the SVG
    ("stroke = ` stroke=\"{sc}\" stroke-width=\"{num(item.stroke.w[1])}\"`",
     "stroke = ` stroke=\"{sc}\" stroke-width=\"{num(item.stroke.w[1])}\"` .. require(\"./stroke_dash\").svg_attrs(item.stroke)"),
    ("set(\"outline\", `{px(width)} dashed {c}`)",
     "set(\"outline\", `{px(width)} {if st.dash[1] == 0 then \"dotted\" else \"dashed\"} {c}`)"),
    ("set(\"border-\" .. side, `{px(t[i])} solid {c}`)",
     "set(\"border-\" .. side, `{px(t[i])} {if not st.dash then \"solid\" elseif st.dash[1] == 0 then \"dotted\" else \"dashed\"} {c}`)"),
]

PROPS = [
    ('add(sec("Stroke", { add_paint("Stroke", get, put, "#000000") }, rows))',
     MARK + ''' Stroke settings: per-side widths, join, cap, dash array.
		local so_head, so_rows = nil, {}
		if not mixed then
			so_head, so_rows = require("./stroke_options").build({ L = L, Kit = Kit, sel = sel, update = update, toast = function(t: string)
				require("./toast").show({ title = t, tone = "danger" :: any })
			end })
		end
		for _, r in so_rows do
			table.insert(rows, r)
		end
		local stroke_acts = {}
		if so_head then
			table.insert(stroke_acts, so_head)
		end
		table.insert(stroke_acts, add_paint("Stroke", get, put, "#000000"))
		add(sec("Stroke", stroke_acts, rows))'''),
    ("return Picker.Picker {\n",
     "return Picker.Picker {\n\t\t\t\t\t\tmedia_preview = function(url: string, paint: any): any " + MARK + "\n"
     "\t\t\t\t\t\t\treturn require(\"./image_crop_editor\").thumb(source, url, paint)\n\t\t\t\t\t\tend,\n"),
]

# The open Design holding a doc, for HTML exports handed only the doc (image_crop.doc_links).
DESIGNS = [
    ("function M.exists(did: string): boolean",
     MARK + " the open Design's id for a doc it holds, or nil\nfunction M.did_of(doc: any): string?\n\tfor did, d in live do\n\t\tif d.doc == doc then\n\t\t\treturn did\n\t\tend\n\tend\n\treturn nil\nend\n\nfunction M.exists(did: string): boolean"),
]

SERVICE = [
    ("\t\tlayerNames = args.layerNames == true,\n\t\ticons = Agent.icons,\n\t})",
     "\t\tlayerNames = args.layerNames == true,\n\t\ticons = Agent.icons,\n\t\tsizes = Images.links(d.did), " + MARK + " picture sizes for crop CSS\n\t})"),
]

# Every copy (Ctrl+C/X, palette, context menu) also puts the layers on the system clipboard,
# first, so a cut's layers are read before they go.
SOURCE = [
    ("\tfunction source.copy(ids: { string }, cut: boolean?, done: ((ok: boolean) -> ())?)\n",
     "\tfunction source.copy(ids: { string }, cut: boolean?, done: ((ok: boolean) -> ())?)\n"
     "\t\tpcall(require(\"./media_clipboard\").on_copy, { source = source }, ids) " + MARK + "\n"),
]

PICKER = [
    ('if url == "" or string.sub(url, 1, 4) ~= "http" then',
     'if url ~= "" and string.sub(url, 1, 4) ~= "http" and (props :: any).media_preview then ' + MARK + '\n'
     '\t\t\t\t\t\treturn (props :: any).media_preview(url, image:get())\n\t\t\t\t\tend\n'
     '\t\t\t\t\tif url == "" or string.sub(url, 1, 4) ~= "http" then'),
]

CANVAS = [
    ('\t\ton_key = function(k: any): boolean?\n\t\t\tif k.key == "Alt" then',
     "\t\t" + MARK + " files dragged in from outside: pictures land under the point, documents go to lane 03\n"
     "\t\ton_file_drop = require(\"./media_clipboard\").drop_handler(props.source, function(): any\n"
     "\t\t\treturn ix:peek()\n\t\tend, view, sel, to_canvas),\n"
     '\t\ton_key = function(k: any): boolean?\n\t\t\tif k.key == "Alt" then'),
]

# The editor's hooks for the media clipboard (tab/p12_host.luau): its library paste and its closing.
# The Shell sits above lane 14's code and the media clipboard, so no module requires its own requirer.
SHELL = [
    ("\tlocal copy_as_open = ui.use_state(false)\n",
     "\tui.on_cleanup(require(\"./p12_host\").attach(ext_ctx)) " + MARK + " this editor's board paste; late answers stop when it closes\n"
     "\tlocal copy_as_open = ui.use_state(false)\n"),
]


def apply(root, patch):
    for need in ("engine/image_crop.luau", "tab/image_paint.luau", "tab/ext/p12_media.luau", "engine/ext/p12_media.luau",
                 "tab/p12_host.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the lane 12 overlay was not copied")
    parity_lib.add_permission(root, "clipboard")
    steps = [
        ("engine/scene", SCENE), ("engine/images", IMAGES), ("tab/draw", DRAW),
        ("engine/export", EXPORT), ("engine/designs", DESIGNS), ("service", SERVICE), ("tab/service_source", SOURCE), ("tab/props", PROPS), ("tab/picker", PICKER), ("tab/canvas", CANVAS),
        ("tab/shell", SHELL),
    ]
    for rel, edits in steps:
        if _once(root, rel + ".luau", MARK):
            continue  # already applied to this copy
        patch(root, rel, edits)
