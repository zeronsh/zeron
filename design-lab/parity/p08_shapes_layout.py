"""Lane 08 Shapes and layout: polygons, ellipse arcs, icons, SVG paste,
"Include stroke in layout" and "Remove flex layout" (audit 041-044, 052, 055-060).

Overlay modules (copied before ``apply``):
  tab/shape_geom_p08.luau      rounded polygons (the format's $tt) and arc handle maths
  tab/canvas_p08.luau          polygon and icon tools, SVG paste, arc handles
  tab/shape_props_p08.luau     Arc, Polygon and Icon sections, include-stroke check
  tab/icon_browser_p08.luau    icon search, family, weight and swap
  engine/icon_catalog_p08.luau offline icon families and search
  engine/icon_sets_p08.luau    generated Lucide subset (gen_p08_icons.py)
  tab/ext/p08_shapes.luau      palette actions and context menu rows

This module wires them in with small anchored insertions, and adds the
`unlayout` op to engine/ops.luau (Remove flex layout, one undo step). Every replacement
keeps its anchor text whole so later lanes still find it. When the plugin has
them it also hooks the editor shell's extension keys (lane 01: Ctrl+V on a
focused Canvas) and lane 22's SVG/PDF outlines (rounded polygons).
Tests: tests/p08_patch_test.py (shapes, layout, unlayout, export) and
tests/p08_combo_test.py (the Canvas, paste and export with lanes 04, 12, 15,
21 and 22).
"""
import parity_lib

MARK = "-- (design-lab p08)"

# engine/layout.luau ------------------------------------------------------------

LAYOUT_HELPERS = '''
-- (design-lab p08) Include stroke in layout (the format's layoutIncludeStroke, Figma's
-- "strokes included in layout"). In a flex frame that sets it, the part of
-- the frame's own stroke inside its box adds to its padding, and the part of
-- each child's stroke outside the child's box takes room in the flow (gaps,
-- hug sizes, fill shares and alignment). Boxes stay the shapes' own.
local function p08_includes(node: any): boolean
	return node.layoutIncludeStroke == true and node.type == "frame" and (node.layout == "horizontal" or node.layout == "vertical")
end
local function p08_n(v: any): number
	return if type(v) == "number" and v == v then math.max(v, 0) else 0
end
-- The stroke's part outside (`outer`) or inside the box: { left, right, top, bottom }.
local function p08_part(node: any, outer: boolean): { number }
	local s = node.stroke
	if type(s) ~= "table" then
		return { 0, 0, 0, 0 }
	end
	local f = s.fill
	if f == nil or f == false or (type(f) == "table" and next(f) == nil) then
		return { 0, 0, 0, 0 }
	end
	local t = s.thickness
	local top, right, bottom, left
	if t == nil then
		top, right, bottom, left = 1, 1, 1, 1
	elseif type(t) == "number" then
		local x = p08_n(t)
		top, right, bottom, left = x, x, x, x
	elseif type(t) == "table" then
		top, right, bottom, left = p08_n(t.top), p08_n(t.right), p08_n(t.bottom), p08_n(t.left)
	else
		return { 0, 0, 0, 0 }
	end
	local a = s.align
	local k
	if a == "center" then
		k = 0.5
	elseif a == "outside" then
		k = if outer then 1 else 0
	else
		k = if outer then 0 else 1
	end
	return { left * k, right * k, top * k, bottom * k }
end
-- A child's outside stroke as its parent's flow counts it.
local function p08_outer(parent: any, child: any): { number }
	if p08_includes(parent) then
		return p08_part(child, true)
	end
	return { 0, 0, 0, 0 }
end
local function p08_axis(o: { number }, axis: number): number
	return if axis == 1 then o[1] + o[2] else o[3] + o[4]
end
local padding_plain = padding
local function padding(node: any): { { number } }
	local p = padding_plain(node)
	if p08_includes(node) then
		local i = p08_part(node, false)
		p[1][1] += i[1]
		p[1][2] += i[2]
		p[2][1] += i[3]
		p[2][2] += i[4]
	end
	return p
end
'''

LAYOUT = [
    # helpers and the padding wrapper, right after padding()
    ("\treturn { { n(l), n(r) }, { n(t), n(b) } }\nend\n",
     "\treturn { { n(l), n(r) }, { n(t), n(b) } }\nend\n" + LAYOUT_HELPERS),
    # hug sizes: a child's outside stroke counts on both axes
    ("\t\t\tif main == nil then\n\t\t\t\te += if axis == 1 then num(c.x) else num(c.y)\n\t\t\tend\n",
     "\t\t\tif main ~= nil then\n\t\t\t\te += p08_axis(p08_outer(node, c), axis) " + MARK + "\n\t\t\tend\n"
     "\t\t\tif main == nil then\n\t\t\t\te += if axis == 1 then num(c.x) else num(c.y)\n\t\t\tend\n"),
    # widths handed to children (fill shares, wrapping): less their outside stroke
    ("\treturn out\nend\n\nlocal function intersection",
     "\tif main ~= nil and width ~= nil and p08_includes(node) then " + MARK + "\n"
     "\t\tlocal fills, extra = 0, 0\n"
     "\t\tfor _, c in children do\n"
     "\t\t\tif sizing(c)[1] == FILL then\n\t\t\t\tfills += 1\n"
     "\t\t\telseif main == 1 then\n\t\t\t\textra += p08_axis(p08_outer(node, c), 1)\n\t\t\tend\n"
     "\t\tend\n"
     "\t\tfor i, c in children do\n"
     "\t\t\tlocal own = p08_axis(p08_outer(node, c), 1)\n"
     "\t\t\tif main == 1 and sizing(c)[1] == FILL then\n"
     "\t\t\t\tout[i] = math.max((out[i] or 0) - extra / math.max(fills, 1) - own, 0)\n"
     "\t\t\telseif main == 2 then\n"
     "\t\t\t\tout[i] = math.max((out[i] or 0) - own, 0)\n"
     "\t\t\tend\n"
     "\t\tend\n"
     "\tend\n"
     "\treturn out\nend\n\nlocal function intersection"),
    # the flow: outside strokes per child
    ("\tlocal gaps = g * (n - 1)\n",
     "\tlocal gaps = g * (n - 1)\n"
     "\tlocal p08o = table.create(n) " + MARK + "\n"
     "\tlocal p08_main_total = 0\n"
     "\tfor i, c in children do\n"
     "\t\tp08o[i] = p08_outer(node, c)\n"
     "\t\tp08_main_total += p08_axis(p08o[i], main)\n"
     "\tend\n"),
    ("\t\t\tlocal taken = gaps\n\t\t\tfor i = 1, n do\n\t\t\t\ttaken += sizes[i][main]\n\t\t\tend\n",
     "\t\t\tlocal taken = gaps\n\t\t\tfor i = 1, n do\n\t\t\t\ttaken += sizes[i][main]\n\t\t\tend\n"
     "\t\t\tfor p08i, p08c0 in children do " + MARK + " fixed children's outside strokes\n"
     "\t\t\t\tif sizing(p08c0)[main] ~= FILL then\n"
     "\t\t\t\t\ttaken += p08_axis(p08o[p08i], main)\n"
     "\t\t\t\tend\n"
     "\t\t\tend\n"),
    ("\t\t\tfor _, i in fills do\n\t\t\t\tsizes[i][main] = share\n\t\t\tend\n",
     "\t\t\tfor _, i in fills do\n\t\t\t\tsizes[i][main] = share\n\t\t\tend\n"
     "\t\t\tfor _, i in fills do " + MARK + "\n"
     "\t\t\t\tsizes[i][main] = math.max(sizes[i][main] - p08_axis(p08o[i], main), 0)\n"
     "\t\t\tend\n"),
    ("\tlocal used = gaps\n\tfor i = 1, n do\n\t\tused += sizes[i][main]\n\tend\n",
     "\tfor i, c in children do " + MARK + "\n"
     "\t\tif sizing(c)[cross] == FILL then\n"
     "\t\t\tsizes[i][cross] = math.max(sizes[i][cross] - p08_axis(p08o[i], cross), 0)\n"
     "\t\tend\n"
     "\tend\n"
     "\tlocal used = gaps\n\tfor i = 1, n do\n\t\tused += sizes[i][main]\n\tend\n"
     "\tused += p08_main_total " + MARK + "\n"),
    ("\t\tlocal free = inner[cross] - cs[cross]\n\t\tlocal pos = { origin[1], origin[2] }\n\t\tpos[main] += at\n",
     "\t\tlocal free = inner[cross] - cs[cross]\n\t\tlocal pos = { origin[1], origin[2] }\n\t\tpos[main] += at\n"
     "\t\tlocal p08c = p08o[i] " + MARK + "\n"
     "\t\tlocal p08_mb = if main == 1 then p08c[1] else p08c[3]\n"
     "\t\tlocal p08_cb = if cross == 1 then p08c[1] else p08c[3]\n"
     "\t\tfree -= p08_axis(p08c, cross)\n"
     "\t\tpos[main] += p08_mb\n"
     "\t\tpos[cross] += p08_cb\n"),
    ("\t\tat += cs[main] + between\n",
     "\t\tat += cs[main] + between\n"
     "\t\tat += p08_axis(p08c, main) " + MARK + "\n"),
]

# engine/scene.luau: a polygon's corner radius -----------------------------------

SCENE = [
    ("\t\treturn { k = \"polygon\", sides = U.clamp(math.floor(U.num(node.polygonCount, 3)), 3, 64) }",
     "\t\tlocal p08_r = node.cornerRadius " + MARK + " (the reference editor reads cornerRadius[0])\n"
     "\t\tif type(p08_r) == \"table\" then\n\t\t\tp08_r = p08_r[1]\n\t\tend\n"
     "\t\tif type(p08_r) == \"number\" and p08_r > 0 and p08_r == p08_r then\n"
     "\t\t\treturn { k = \"polygon\", sides = U.clamp(math.floor(U.num(node.polygonCount, 3)), 3, 64), pr = p08_r }\n"
     "\t\tend\n"
     "\t\treturn { k = \"polygon\", sides = U.clamp(math.floor(U.num(node.polygonCount, 3)), 3, 64) }"),
]

# tab/draw.luau: rounded polygons, icon weight -----------------------------------

DRAW = [
    ("\t\treturn polygon_cmds(w, h, sh.sides or 3, out)",
     "\t\tif (sh.pr or 0) > 0 then " + MARK + "\n"
     "\t\t\treturn require(\"./shape_geom_p08\").polygon(w, h, sh.sides or 3, sh.pr, out)\n"
     "\t\tend\n"
     "\t\treturn polygon_cmds(w, h, sh.sides or 3, out)"),
    ("\tlocal scale = math.sqrt(math.abs(f.a * f.d - f.b * f.c))\n",
     "\tlocal scale = math.sqrt(math.abs(f.a * f.d - f.b * f.c))\n"
     "\tif type(ic.weight) == \"number\" and ic.weight == ic.weight then " + MARK + " a file weight thins or thickens strokes\n"
     "\t\tscale *= math.clamp(ic.weight, 100, 900) / 400\n"
     "\tend\n"),
]

# engine/icons.luau: offline families first ---------------------------------------

ICONS = [
    ('local svg = local_icons[string.match(name, "[^:]+$") or name]',
     'local svg = require("./icon_catalog_p08").svg(name) ' + MARK + '\n'
     '            svg = svg or local_icons[string.match(name, "[^:]+$") or name]'),
]
# tab/props.luau --------------------------------------------------------------------

PROPS_SECTIONS = '''	-- (design-lab p08) Arc, Polygon and Icon sections for this selection.
	do
		local P08 = require("./shape_props_p08")
		for _, node in P08.sections({ sel = sel, all = all, shared = shared, value_num = value_num, update = update, sec = sec, act = act, check = check, Kit = Kit, L = L }) do
			add(node)
		end
	end

'''

PROPS = [
    ("\t-- Appearance ---", PROPS_SECTIONS + "\t-- Appearance ---"),
    ("\t\t-- Dimensions: a row an axis, Fixed | Hug | Fill then its size; for",
     "\t\tif frames and not lay_mixed and lay ~= \"none\" then " + MARK + "\n"
     "\t\t\ttable.insert(body, require(\"./shape_props_p08\").include_stroke({ shared = shared, update = update, check = check } :: any))\n"
     "\t\tend\n"
     "\t\t-- Dimensions: a row an axis, Fixed | Hug | Fill then its size; for"),
    ('Kit.field(L, { icon = "radius", tip = "Corner radius", read_only = true, value = function(): string?\n',
     'Kit.field(L, { icon = "radius", tip = "Corner radius", read_only = true, value = function(): string?\n'
     '\t\t\t\t\t\t\tif #sel > 0 and sel[1].node.type == "polygon" then ' + MARK + '\n'
     '\t\t\t\t\t\t\t\treturn require("./shape_props_p08").greyed_radius(sel)\n'
     '\t\t\t\t\t\t\tend\n'),
    # "Remove flex layout": one unlayout op, children stay where they are.
    ('update({ layout = if flex then "none" else "vertical" }, "Layout")',
     'if flex and require("./shape_props_p08").remove_flex(source, sel) then ' + MARK + '\n'
     '\t\t\t\t\t\treturn\n\t\t\t\t\tend\n'
     '\t\t\t\t\tupdate({ layout = if flex then "none" else "vertical" }, "Layout")'),
]

# engine/ops.luau: the unlayout op ------------------------------------------------

OPS_UNLAYOUT = '''-- (design-lab p08) Remove flex layout, as the format's remove-layout: each frame
-- keeps its size, fixed, and its children stay where the layout put them
-- (fill children keep their size too); its flex-only props are dropped.
-- Works on the drawn tree, so an Instance (or a frame inside one) gets
-- overrides: its children's places merge into the overrides already there.
-- One op, one undo step.
local P08_FLEX_ONLY = { padding = 0, gap = 0, justifyContent = "start", alignItems = "start", layoutIncludeStroke = false }
function RUN.unlayout(draft, op)
	local ids = if type(op.ids) == "table" then U.list(op.ids) else { op.id }
	local drawn = {}
	local function walk(n)
		if type(n.id) == "string" then
			drawn[n.id] = n
		end
		for _, c in (n.children or {}) do
			walk(c)
		end
	end
	for _, r in draft:laid_out(nil) do
		walk(r)
	end
	local done = 0
	for _, id in ids do
		local n = if type(id) == "string" then drawn[id] else nil
		local l = n and n.layout
		local fb = n and n.__box
		if n and fb and (n.type == "frame" or n.type == "instance") and (l == "horizontal" or l == "vertical") then
			-- a frame of the document itself: its flex props go; an Instance
			-- or a layer inside one: inert values (unset would fall back to
			-- the Component's)
			local f = if string.find(id, "/", 1, true) then nil else draft:find(id)
			local own = f ~= nil and f.node.type == "frame"
			local fp: any = { layout = "none", width = fb.w, height = fb.h }
			for k, inert in P08_FLEX_ONLY do
				if n[k] ~= nil and n[k] ~= inert then
					fp[k] = if own then U.NULL else inert
				end
			end
			draft:update(id, fp)
			for _, c in (n.children or {}) do
				local b = c.__box
				if b and c.absolute ~= true and type(c.id) == "string" then
					local p: any = { x = b.x - fb.x, y = b.y - fb.y }
					if c.width == "fill_container" then
						p.width = b.w
					end
					if c.height == "fill_container" then
						p.height = b.h
					end
					draft:update(c.id, p)
				end
			end
			done += 1
		end
	end
	if done == 0 then
		draft:fail("unlayout: no frame with flex layout among the ids")
	end
end

'''

OPS = [
    ("function RUN.unwrap(draft, op, made)", OPS_UNLAYOUT + "function RUN.unwrap(draft, op, made)"),
]

# tab/canvas.luau -------------------------------------------------------------------

CANVAS = [
    # the mounted editor (the Shell's ext_ctx): Ctrl+V goes to its extensions
    ("on_preview: (() -> ())? }): Node\n", "editor: any?, on_preview: (() -> ())? }): Node\n"),
    ('local Spacing = require("./spacing") -- (N7) gap/padding handles',
     'local Spacing = require("./spacing") -- (N7) gap/padding handles\n'
     'local CanvasP08 = require("./canvas_p08") ' + MARK + ' polygon and icon tools, SVG paste, arc handles'),
    ("\tlocal function make_node(t: string, w: number, h: number): any\n",
     "\tlocal function make_node(t: string, w: number, h: number): any\n"
     "\t\tlocal p08 = CanvasP08.make(t, w, h) " + MARK + "\n"
     "\t\tif p08 then\n\t\t\treturn p08\n\t\tend\n"),
    ("\t\tlocal x, y, w, h = d.px, d.py, 100, 100\n",
     "\t\tlocal x, y, w, h = d.px, d.py, 100, 100\n"
     "\t\tdo " + MARK + " a click with the icon tool: 24 x 24 about it\n"
     "\t\t\tlocal ix0, iy0, iw0, ih0 = CanvasP08.icon_rect(t, d.moved == true, d.px, d.py)\n"
     "\t\t\tif ix0 and iy0 and iw0 and ih0 then\n\t\t\t\tx, y, w, h = ix0, iy0, iw0, ih0\n\t\t\tend\n"
     "\t\tend\n"),
    # (01 integration) after the interactions paste, so lane 05's page-aware
    # paste line below may differ; lane 08's calls route by the Canvas's own editor
    ("\t\t\t\tpaste_interactions()\n\t\t\t\treturn true\n\t\t\tend\n",
     "\t\t\t\tpaste_interactions()\n\t\t\t\treturn true\n\t\t\tend\n"
     "\t\t\tif CanvasP08.ext_paste(source, k, nil, props.editor) or CanvasP08.paste_svg({ source = source, editor = props.editor, selection = s, index = i, view = view:peek(), size = size:peek(), select = select, toast = Toast.show }) then " + MARK + "\n"
     "\t\t\t\treturn true\n\t\t\tend\n"),
    ("\t\t-- (N7) A spacing handle of the selected auto layout frame.",
     "\t\tdo " + MARK + " an ellipse's arc handle\n"
     "\t\t\tif not space and not editing:peek() and not proto_on() then\n"
     "\t\t\t\tlocal part, an = CanvasP08.arc_hit(ix:peek(), sel(), v, e.local_x, e.local_y)\n"
     "\t\t\t\tif part and an then\n"
     "\t\t\t\t\td.kind = \"arc_p08\"\n"
     "\t\t\t\t\tCanvasP08.arc_begin(d, an, part)\n"
     "\t\t\t\t\tcursor:set(\"grabbing\")\n"
     "\t\t\t\t\treturn\n"
     "\t\t\t\tend\n"
     "\t\t\tend\n"
     "\t\tend\n"
     "\t\t-- (N7) A spacing handle of the selected auto layout frame."),
    ("\t\telseif d.kind == \"spacing\" then\n\t\t\tSP.drag_to(d, cx, cy, mods)\n",
     "\t\telseif d.kind == \"spacing\" then\n\t\t\tSP.drag_to(d, cx, cy, mods)\n"
     "\t\telseif d.kind == \"arc_p08\" then " + MARK + "\n\t\t\tCanvasP08.arc_drag(d, cx, cy, mods, source)\n"),
    ("\t\telseif d.kind == \"spacing\" then\n\t\t\tSP.finish(d, sh0)\n",
     "\t\telseif d.kind == \"spacing\" then\n\t\t\tSP.finish(d, sh0)\n"
     "\t\telseif d.kind == \"arc_p08\" then " + MARK + "\n\t\t\tCanvasP08.arc_finish(d, source)\n"),
    ("\t\t\tif d.kind == \"marquee\" then\n\t\t\t\tselect(d.start)\n\t\t\tend\n",
     "\t\t\tCanvasP08.arc_cancel() " + MARK + "\n"
     "\t\t\tif d.kind == \"marquee\" then\n\t\t\t\tselect(d.start)\n\t\t\tend\n"),
    ("\t\t\t-- (N7) the spacing zone under the pointer, a handle's cursor\n",
     "\t\t\tdo " + MARK + " an arc handle under the pointer\n"
     "\t\t\t\tlocal ap = if t == \"move\" and not space and not z and not proto_on() then CanvasP08.arc_hit(ix:peek(), sel(), v, e.local_x, e.local_y) else nil\n"
     "\t\t\t\tCanvasP08.arc_hover(ap)\n"
     "\t\t\t\tif ap then\n\t\t\t\t\tcursor:set(\"pointer\")\n\t\t\t\tend\n"
     "\t\t\tend\n"
     "\t\t\t-- (N7) the spacing zone under the pointer, a handle's cursor\n"),
    ("\t\t-- Guides, and Alt's measurements.\n",
     "\t\tCanvasP08.arc_draw(c, i, s, v, L, sh ~= nil or (ed ~= nil and ed ~= false) or proto_on()) " + MARK + "\n"
     "\t\t-- Guides, and Alt's measurements.\n"),
]

# tab/ia_clip.luau: a Lab copy makes the system clipboard's SVG older ------------------

IA_CLIP = [
    ("function M.layers_copied()\n",
     "function M.layers_copied()\n"
     "\tpcall(function() " + MARK + "\n\t\trequire(\"./canvas_p08\").note_lab_copy()\n\tend)\n"),
]

# engine/export.luau: HTML / inline SVG output -----------------------------------------

EXPORT_PATH_ANCHOR = ("local function svg_path_of(item: any): (string?, string?)\n\tlocal sh = item.shape\n"
                      "\tlocal w, h = item.box.w, item.box.h\n\tif not sh then\n\t\treturn nil\n\tend\n")
EXPORT = [
    (EXPORT_PATH_ANCHOR,
     MARK + " A flex frame that includes strokes in its layout: CSS flex can't count\n"
     "-- strokes, so its children are written where the layout put them.\n"
     "local function p08_pins(item: any): boolean\n"
     "\tlocal n = item.__node\n"
     "\treturn item.lay ~= nil and type(n) == \"table\" and n.layoutIncludeStroke == true\n"
     "end\n\n"
     + EXPORT_PATH_ANCHOR +
     "\tif sh.k == \"polygon\" then " + MARK + " the format's outline (inscribed, rounded corners), as the board draws it\n"
     "\t\treturn require(\"../tab/shape_geom_p08\").svg_d(w, h, sh.sides or 3, sh.pr), \"0 0 \" .. num(w) .. \" \" .. num(h)\n"
     "\tend\n"),
    ("\t\t\tlocal el = element(item, written_by[item.id], parent_kind, parent_box)\n",
     "\t\t\tif p08_pins(item) then " + MARK + "\n"
     "\t\t\t\titem.lay = nil\n\t\t\t\titem.box.p08 = true\n\t\t\tend\n"
     "\t\t\tlocal el = element(item, written_by[item.id], parent_kind, parent_box)\n"),
    ('\t\telseif s == "fill" and (parent_kind == "free" or item.abs) and parent_box and parent_box.w then\n',
     '\t\telseif s == "fill" and parent_box and parent_box.p08 and not item.abs then ' + MARK + ' the size the layout gave it\n'
     '\t\t\tset(prop, px(laid))\n'
     '\t\telseif s == "fill" and (parent_kind == "free" or item.abs) and parent_box and parent_box.w then\n'),
]

# tab/shell.luau (with lane 01's extension hub): Ctrl+V on a focused Canvas -----------
# reaches the extensions' keys too (lanes 12 and 21), once, before the board's paste.

# Lane 22's vector SVG/PDF writer (engine/vx_geom.luau), when the plugin has
# it: a rounded polygon as the reference editor and the board draw it (its own is sharp).
VX = [
    ("\telseif sh.k == \"polygon\" then\n\t\treturn polygon(w, h, sh.sides or 3, g), true\n",
     "\telseif sh.k == \"polygon\" and (sh.pr or 0) > 0 then " + MARK + " rounded corners as the reference editor draws them\n"
     "\t\treturn require(\"../tab/shape_geom_p08\").polygon(w, h, sh.sides or 3, sh.pr, g), true\n"
     "\telseif sh.k == \"polygon\" then\n\t\treturn polygon(w, h, sh.sides or 3, g), true\n"),
]

SHELL = [
    # Ctrl+V on a focused Canvas reaches this editor's extensions: two tabs on
    # one Design share the source, so the Canvas is given its editor
    ("\tlocal copy_as_open = ui.use_state(false)\n",
     "\tlocal p08_release = require(\"./canvas_p08\").set_ext_ctx(source, ext_ctx) " + MARK + " this editor's Ctrl+V\n"
     "\tui.on_cleanup(function() " + MARK + " and its pending SVG import go with it\n"
     "\t\tp08_release()\n"
     "\tend)\n"
     "\tlocal copy_as_open = ui.use_state(false)\n"),
    ("\t\tCanvas {\n\t\t\tsource = source,\n",
     "\t\tCanvas {\n\t\t\tsource = source,\n"
     "\t\t\teditor = ext_ctx, " + MARK + "\n"),
    ("\t\t\tif Ext.key(ext_ctx, k) then\n",
     "\t\t\tpcall(function() " + MARK + " the extensions have seen this key\n\t\t\t\tk.p08_ext = true\n\t\t\tend)\n"
     "\t\t\tif Ext.key(ext_ctx, k) then\n"),
]


def apply(root, patch):
    if parity_lib.has(root, "tab/canvas.luau", "local CanvasP08 = require"):
        return  # already applied to this copy
    for need in ("tab/shape_geom_p08.luau", "tab/canvas_p08.luau", "tab/shape_props_p08.luau",
                 "tab/icon_browser_p08.luau", "engine/icon_catalog_p08.luau", "engine/icon_sets_p08.luau",
                 "tab/ext/p08_shapes.luau"):
        if not (root / need).is_file():
            raise FileNotFoundError(f"{need} missing: the overlay was not copied")
    patch(root, "engine/layout", LAYOUT)
    patch(root, "engine/scene", SCENE)
    patch(root, "tab/draw", DRAW)
    patch(root, "engine/icons", ICONS)
    patch(root, "tab/props", PROPS)
    patch(root, "tab/canvas", CANVAS)
    patch(root, "tab/ia_clip", IA_CLIP)
    patch(root, "engine/ops", OPS)
    patch(root, "engine/export", EXPORT)
    if parity_lib.has(root, "engine/vx_geom.luau", VX[0][0]):
        patch(root, "engine/vx_geom", VX)
    if parity_lib.has(root, "tab/shell.luau", "local ext_ctx = {") and parity_lib.has(root, "tab/shell.luau", "if Ext.key(ext_ctx, k) then"):
        patch(root, "tab/shell", SHELL)
    # SVG paste reads the system clipboard (ui.clipboard.read needs the grant).
    parity_lib.add_permission(root, "clipboard")
