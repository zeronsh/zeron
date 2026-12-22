--!nonstrict
-- Lane 22 mesh export driver (lane 11's k = "mesh" paints), run by
-- tests/p22_export_test.py from the scratch copy with lane 11's
-- tab/mesh_paint.luau and engine/mesh_scene.luau beside the engine.
-- Prints an SVG and a PDF of a turned, curved mesh next to a linear
-- gradient, a translucent mesh and a mesh stroke, between markers.
local Text = require("./engine/text")
local Fonts = require("./engine/vx_fonts")
local VText = require("./engine/vx_text")
local Scene = require("./engine/vx_scene")
local Svg = require("./engine/vx_svg")
local Pdf = require("./engine/vx_pdf")
local Font = require("./engine/vx_font")
local MeshScene = require("./engine/mesh_scene")

local function measure(s: string, o: any): (number, number)
	local face = Fonts.face(o.font, o.weight, o.italic)
	local it = { box = { w = o.width or 1e6, h = 0 }, text = { s = s, size = o.size, lh = o.line_height or o.size * 1.3, ls = 0, wrap = o.width, align = "left", font = o.font } }
	local lay = VText.layout(it, face, nil)
	local w = 0
	for _, l in lay.lines do
		w = math.max(w, l.w)
	end
	return w, #lay.lines * (o.line_height or o.size * 1.3)
end
Text.use(measure)
local function measure_w(s: string, o: any): number
	return (measure(s, o))
end

local function emit(tag: string, body: string)
	print(`<<<{tag}`)
	print(body)
	print(`>>>{tag}`)
end

local doc = {
	version = "2.0",
	pages = { { id = "p1", name = "Mesh" } },
	children = {
		{
			type = "frame", id = "M", name = "Mesh", page = "p1", x = 0, y = 0, width = 240, height = 220, fill = "#FFFFFF",
			children = {
				{ type = "rectangle", id = "mesh", x = 40, y = 30, width = 160, height = 100, rotation = 20, cornerRadius = 12, fill = "#000000" },
				{ type = "rectangle", id = "lin", x = 30, y = 170, width = 180, height = 30,
					fill = { type = "gradient", gradientType = "linear", rotation = 90, colors = { { color = "#FF0000", position = 0 }, { color = "#0000FF", position = 1 } } } },
			},
		},
		{
			type = "frame", id = "A", name = "Alpha", page = "p1", x = 300, y = 0, width = 120, height = 220, fill = "#FFFFFF",
			children = {
				{ type = "rectangle", id = "amesh", x = 10, y = 10, width = 100, height = 60, fill = "#000000" },
				{ type = "rectangle", id = "smesh", x = 10, y = 80, width = 100, height = 30, fill = "#EEEEEE",
					stroke = { fill = "#000000", thickness = 4, align = "inside" } },
				-- a vertical gradient fading out (its alpha as a soft mask)
				{ type = "rectangle", id = "vgrad", x = 10, y = 120, width = 100, height = 60,
					fill = { type = "gradient", gradientType = "linear", rotation = 0, colors = { { color = "#FF0000FF", position = 0 }, { color = "#0000FF20", position = 1 } } } },
				{ type = "text", id = "gtext", x = 10, y = 188, content = "Gradient", fontFamily = "Geist", fontSize = 20, fontWeight = 700,
					fill = { type = "gradient", gradientType = "linear", rotation = 90, colors = { { color = "#00AA00", position = 0 }, { color = "#AA00AA", position = 1 } } } },
			},
		},
	},
}

-- a 3 x 3 mesh, its middle point moved and its handles turned (curved patches)
local mesh_v = {
	type = "mesh_gradient", columns = 3, rows = 3,
	colors = { "#FF3B30", "#FFCC00", "#34C759", "#AF52DE", "#FFFFFF", "#007AFF", "#000000", "#FF9500", "#5AC8FA" },
	points = {
		{ 0, 0 }, { 0.5, 0 }, { 1, 0 },
		{ 0, 0.5 }, { position = { 0.62, 0.38 }, leftHandle = { -0.2, 0.08 }, rightHandle = { 0.2, -0.08 }, topHandle = { 0.05, -0.15 }, bottomHandle = { -0.05, 0.15 } }, { 1, 0.5 },
		{ 0, 1 }, { 0.5, 1 }, { 1, 1 },
	},
}
local alpha_v = {
	type = "mesh_gradient", columns = 2, rows = 2,
	colors = { "#FF000080", "#00FF00FF", "#0000FFFF", "#FFFF0020" },
	points = {},
}

local frames = Scene.frames(doc, { scope = "document" })
local function item(f: any, id: string): any
	for _, it in f.items do
		if it.id == id then
			return it
		end
	end
	error("no item " .. id)
end
item(frames[1], "mesh").fill = { assert(MeshScene.paint(mesh_v)) }
item(frames[2], "amesh").fill = { assert(MeshScene.paint(alpha_v)) }
item(frames[2], "smesh").stroke.fill = { assert(MeshScene.paint(mesh_v)) }
emit("mesh_xf", (function()
	local it = item(frames[1], "mesh")
	return if it.xf then string.format("%.3f %.3f %.3f %.3f", it.xf.a, it.xf.b, it.xf.c, it.xf.d) else "none"
end)())

local svg, report = Svg.document(frames[1], { fonts = Fonts, measure = measure_w, outline = true, slots = true })
emit("mesh_svg", svg)
emit("mesh_svg_warnings", table.concat(report.order, "\n"))
local svg_a = Svg.document(frames[2], { fonts = Fonts, measure = measure_w, outline = true, slots = true })
emit("mesh_svg_a", svg_a)

local parts = {}
local w = Pdf.new(function(data: string)
	table.insert(parts, data)
	return nil
end)
local warns = {}
for _, f in frames do
	local page = Pdf.page(f, { fonts = Fonts, measure = measure_w, slots = true })
	for _, x in page.report.order do
		table.insert(warns, x)
	end
	emit("slots_" .. f.id, tostring(#page.report.slots))
	w:add(page, nil)
end
w:finish({ title = "Mesh" })
emit("mesh_pdf", Font.base64(table.concat(parts)))
emit("mesh_pdf_warnings", table.concat(warns, "\n"))

-- the window waits for lane 11's bitmaps before drawing pixels
local VX = require("./tab/vx_export")
local calls = 0
local slept = 0
local fake_md = { bitmap = function(p: any, bw: number, bh: number)
	calls += 1
	return if calls >= 3 then { bitmap = true } else nil
end }
local function promise(v: any): any
	return { await = function()
		return v
	end }
end
VX.use({ mesh_draw = fake_md, ui = { sleep = function(ms: number)
	slept += ms
	return promise(nil)
end } })
local roots = { { nodes = { item(frames[1], "mesh") } } }
local ctx = { source = { did = "d", roots = { peek = function()
	-- the frame's items as the Canvas holds them (the frame first)
	local nodes = { { id = "M", n = #frames[1].items, box = { w = 240, h = 220 }, fill = {} } }
	for _, it in frames[1].items do
		table.insert(nodes, it)
	end
	return { { nodes = nodes } }
end } } }
local _ = roots
local found = VX.meshes(ctx, { "M" })
VX.meshes_ready(ctx, { "M" })
local lines = { `found={#found} {found[1] and found[1].name}`, `ready_after={calls} slept={slept}` }
fake_md.bitmap = function()
	return nil
end
local ok, why = pcall(VX.meshes_ready, ctx, { "M" }, 200)
table.insert(lines, `cold={ok} {why}`)
VX.use({ mesh_draw = { bitmap = fake_md.bitmap, ready = function()
	return promise(true)
end }, ui = {} })
table.insert(lines, `ready_api={pcall(VX.meshes_ready, ctx, { "M" })}`)
emit("mesh_window", table.concat(lines, "\n"))

-- ── lane 15 shaders (reports/shader15.md): stills, effects, no plain stand-in ──
local Delivery = require("./engine/vx_delivery")
local jpeg = "/9j/4AAQSkZJRgABAQAAAQABAAD/2wBDAAgGBgcGBQgHBwcJCQgKDBQNDAsLDBkSEw8UHRofHh0aHBwgJC4nICIsIxwcKDcpLDAxNDQ0Hyc5PTgyPC4zNDL/wAALCAABAAEBAREA/8QAFAABAAAAAAAAAAAAAAAAAAAACf/EABQQAQAAAAAAAAAAAAAAAAAAAAD/2gAIAQEAAD8AKp//2Q=="
local function rect(id: string, x: number, y: number, w: number, h: number, fill: any, extra: any?): any
	local it: any = { id = id, t = "rect", n = 0, box = { x = x, y = y, w = w, h = h }, shape = { k = "rect" }, fill = fill, op = 1 }
	for k, v in extra or {} do
		it[k] = v
	end
	return it
end
local S = {
	id = "S", name = "Shaders", x = 0, y = 0, w = 300, h = 120,
	items = {
		rect("S", 0, 0, 300, 120, { { k = "solid", color = "#FFFFFFFF" } }, { n = 5, t = "frame" }),
		rect("cust", 10, 10, 80, 40, { { k = "image", src = "img:still", mode = "stretch", live = "custom/abc\n\n{}" } }),
		rect("filt", 100, 10, 80, 40, { { k = "image", src = "img:still", mode = "stretch", live = "filter/in1/custom/abc\n\n{}" } }),
		rect("src", 190, 10, 100, 100, { { k = "solid", color = "#123456FF" } }, { n = 1, t = "frame", fx = { { k = "shader", live = "filter/src/custom/k" } }, fxl = "filter/src/custom/k\n\n{}" }),
		rect("inner", 200, 20, 40, 40, { { k = "solid", color = "#FF00FFFF" } }),
		rect("src~fx", 190, 10, 100, 100, { { k = "image", live = "filter/src/custom/k\n\n{}" } }, { t = "frame", fxo = "src" }),
	},
}
local function image_of(src: string)
	if src == "img:still" then
		return "image/jpeg", jpeg, 1, 1
	end
	return nil
end
local s_svg, s_rep = Svg.document(S, { fonts = Fonts, measure = measure_w, outline = true, slots = true, image = image_of })
local slots = {}
for _, sl in s_rep.slots do
	table.insert(slots, `{sl.id}:{sl.why}:{table.concat(sl.ids or {}, "+")}:{tostring(sl.fxl ~= nil)}`)
end
local s_page = Pdf.page(S, { fonts = Fonts, measure = measure_w, slots = true, image = image_of })
local pslots = {}
for _, sl in s_page.report.slots do
	table.insert(pslots, sl.id)
end
local sl_lines = {
	`svg_slots={table.concat(slots, ",")}`,
	`pdf_slots={table.concat(pslots, ",")}`,
	`still_in_svg={string.find(s_svg, "data:image/jpeg;base64,", 1, true) ~= nil}`,
	`inner_vector={string.find(s_svg, "#ff00ff", 1, true) ~= nil}`,
	`warn_still={table.find(s_rep.order, "A shader fill is exported as its stored still") ~= nil}`,
}
-- the window: an effect piece is its source and output drawn together, live
local drawn: { string } = {}
local depth = 0
local frames_live: { [string]: any } = {}
local fake_motion = {
	board = function(fn: any, ...)
		depth += 1
		fn(...)
		depth -= 1
	end,
	frame = function(id: string)
		return if depth > 0 then frames_live[id] else nil
	end,
}
local renders = 0
VX.use({ mesh_draw = false, motion = fake_motion, ui = {
	sleep = function()
		return promise(nil)
	end,
	render_canvas = function(draw: any, o: any)
		renders += 1
		draw({}, o.width, o.height)
		return promise("iVBORw0KGgo=")
	end,
} })
local sctx = { source = { did = "d" }, api = function()
	return { render_layer = function(id: string)
		return true, { x = 0, y = 0, w = 10, h = 10, draw = function()
			table.insert(drawn, `{id}@{depth}`)
		end }
	end }
end }
local eff = s_rep.slots[#s_rep.slots]
local png, why = VX.draw_piece(sctx, { id = eff.id, ids = eff.ids, fxl = eff.fxl, x = 0, y = 0, w = 10, h = 10 })
table.insert(sl_lines, `cold_piece={png} {why}`)
frames_live[eff.fxl] = { bitmap = true }
png, why = VX.draw_piece(sctx, { id = eff.id, ids = eff.ids, fxl = eff.fxl, x = 0, y = 0, w = 10, h = 10 })
table.insert(sl_lines, `warm_piece={png ~= nil} {table.concat(drawn, ",")}`)
-- headless: the effect needs the window, refused unless partial
Delivery.bind({ zeron = {}, held = function()
	return { did = "d", doc = {} }
end })
local hp = Delivery.svg_files({ S }, { slots = true })
table.insert(sl_lines, `headless_slots={#hp[1].slots} {hp[1].slots[1] and hp[1].slots[1].id} {hp[1].slots[2] and table.concat(hp[1].slots[2].ids, "+")}`)
emit("shader", table.concat(sl_lines, "\n"))

-- ── lane 15 stills (1639de74f): an effect's stored still (`fxs`), turned and
-- stacked, out of date; a project paint with board inputs and its still ──
local png4 = "iVBORw0KGgoAAAANSUhEUgAAAAQAAAAECAYAAACp8Z5+AAAAIElEQVR4nGNgYPjf8J+B4T8MM/5nYPjPgASYGNAAhgAAGgAJfes1xWUAAAAASUVORK5CYII="
local function image2(src: string)
	if src == "img:still2" then
		return "image/png", png4, 4, 4
	end
	return image_of(src)
end
local ST = {
	id = "T", name = "Stills", x = 0, y = 0, w = 300, h = 160,
	items = {
		rect("T", 0, 0, 300, 160, { { k = "solid", color = "#FFFFFFFF" } }, { n = 4, t = "frame" }),
		rect("filt2", 10, 10, 80, 40, { { k = "image", src = "img:still2", mode = "stretch", live = "filter/in2/custom/abc\n\n{}", labInputs = { layer = true } } }),
		-- (a 30° turn: the source keeps its map; the output is the turned picture over its box)
		rect("src2", 150, 40, 100, 60, { { k = "solid", color = "#123456FF" } }, { n = 1, t = "frame",
			xf = { a = 0.866, b = 0.5, c = -0.5, d = 0.866, e = 150, f = 40 },
			fx = { { k = "shader", live = "custom/k1\n\n{}", src = "img:still2" }, { k = "shader", live = "custom/k2\n\n{}" } },
			fxl = "filter/t2/custom/k1+k2\n\n{}|{}", fxs = true }),
		rect("inner2", 160, 50, 20, 20, { { k = "solid", color = "#FF00FFFF" } }),
		rect("src2~fx", 120, 40, 117, 102, { { k = "image", src = "img:still2", mode = "stretch", live = "filter/t2/custom/k1+k2\n\n{}|{}" } },
			{ t = "frame", fxo = "src2", fxs = true, labStale = true }),
	},
}
local t_svg, t_rep = Svg.document(ST, { fonts = Fonts, measure = measure_w, outline = true, slots = true, image = image2 })
local t_page = Pdf.page(ST, { fonts = Fonts, measure = measure_w, slots = true, image = image2 })
local t_parts = {}
local tw = Pdf.new(function(d: string)
	table.insert(t_parts, d)
	return nil
end)
tw:add(t_page, {})
tw:finish({ title = "Stills" })
local st_lines = {
	`svg_slots={#t_rep.slots}`,
	`pdf_slots={#t_page.report.slots}`,
	`png_in_svg={select(2, string.gsub(t_svg, "data:image/png;base64,", ""))}`,
	`inner_vector={string.find(t_svg, "#ff00ff", 1, true) ~= nil}`,
	`warn_effect={table.find(t_rep.order, "A shader effect is exported as its stored still") ~= nil}`,
	`warn_stale={table.find(t_rep.order, "A shader still is out of date: update it in the shader's settings") ~= nil}`,
	`warn_fill={table.find(t_rep.order, "A shader fill is exported as its stored still") ~= nil}`,
	`out_matrix={string.find(t_svg, 'transform="matrix(1 0 0 1 120 40)" width="117" height="102" preserveAspectRatio="none"', 1, true) ~= nil}`,
}
emit("stills", table.concat(st_lines, "\n"))
emit("stills_svg", t_svg)
emit("stills_pdf", Font.base64(table.concat(t_parts)))
-- headless: nothing left for the window
local hs = Delivery.svg_files({ ST }, { slots = true })
emit("stills_headless", tostring(#hs[1].slots))

-- ── cold vs warm: lane 11's real mesh_draw through VX.live ──
local ok_md, MD = pcall(function()
	return require("./tab/mesh_draw")
end)
if ok_md and type(MD) == "table" and type(MD.fill) == "function" then
	-- (zgx's path and gradient, recorded: a triangle's fill is its path and paint)
	local function path_rec(): any
		local pts = {}
		local P = {}
		function P:move(x: number, y: number)
			table.insert(pts, string.format("M%.2f,%.2f", x, y))
			return self
		end
		function P:line(x: number, y: number)
			table.insert(pts, string.format("L%.2f,%.2f", x, y))
			return self
		end
		function P:close()
			return self
		end
		P.key = function()
			return table.concat(pts)
		end
		return P
	end
	local bitmaps = 0
	local mui = {
		path = path_rec,
		linear = function(x0: number, y0: number, x1: number, y1: number, cols: { string })
			return string.format("lin(%.2f,%.2f,%.2f,%.2f,%s)", x0, y0, x1, y1, table.concat(cols, ","))
		end,
		render_canvas = function(draw: any, o: any)
			bitmaps += 1
			return { after = function(_, ok: any)
				ok("iVBORw0KGgo=")
			end }
		end,
		decode_image = function()
			return { after = function(_, ok: any)
				ok({ bitmap = bitmaps })
			end }
		end,
	}
	MD.use_ui(mui)
	local depth = 0
	local board_motion = {
		board = function(fn: any, ...)
			depth += 1
			local ok, err = pcall(fn, ...)
			depth -= 1
			if not ok then
				error(err, 0)
			end
		end,
		frame = function()
			return nil
		end,
	}
	-- (draw.luau: Motion.on_board, true inside Motion.board, as an export capture is)
	MD.on_board = function(): boolean
		return depth > 0
	end
	local function canvas(): any
		local c = { ops = {} }
		function c:fill(path: any, paint: any)
			table.insert(self.ops, (if type(path) == "table" and path.key then path.key() else "?") .. "|" .. tostring(paint))
		end
		function c:clip()
			table.insert(self.ops, "clip")
		end
		function c:restore()
			table.insert(self.ops, "restore")
		end
		function c:image()
			table.insert(self.ops, "image")
		end
		return c
	end
	local mit = item(frames[1], "mesh")
	local mp = mit.fill[1]
	local mm = { a = mit.xf and mit.xf.a or 1, b = mit.xf and mit.xf.b or 0, c = mit.xf and mit.xf.c or 0, d = mit.xf and mit.xf.d or 1, e = mit.xf and mit.xf.e or mit.box.x, f = mit.xf and mit.xf.f or mit.box.y }
	local function shape_path()
		return nil
	end
	local function bounds(it: any)
		return it.box.x, it.box.y, it.box.w, it.box.h
	end
	local function paint(c: any)
		MD.fill(c, mit, mm, 1, mp, shape_path, bounds, nil)
	end
	local function summary(c: any): string
		local images, fills = 0, 0
		for _, o in c.ops do
			if o == "image" then
				images += 1
			elseif o ~= "clip" and o ~= "restore" then
				fills += 1
			end
		end
		return `{fills} fills {images} images`
	end
	VX.use({ mesh_draw = MD, motion = board_motion, ui = mui })
	MD.forget()
	-- cold: nothing made yet, the export capture draws the triangles
	local cold = canvas()
	VX.live(paint)(cold)
	local cw = { `cold={summary(cold)} bitmaps={bitmaps} kept={MD.kept()}` }
	-- the board draws it: a bitmap made (synchronously here), then placed
	local b1 = canvas()
	board_motion.board(paint, b1)
	local b2 = canvas()
	board_motion.board(paint, b2)
	table.insert(cw, `board_first={summary(b1)}`)
	table.insert(cw, `board_warm={summary(b2)} bitmaps={bitmaps} kept={MD.kept() > 0}`)
	-- warm: the export capture still draws the same triangles, never the bitmap
	local warm = canvas()
	VX.live(paint)(warm)
	table.insert(cw, `warm={summary(warm)}`)
	table.insert(cw, `same={table.concat(cold.ops, "\n") == table.concat(warm.ops, "\n")}`)
	-- (without MeshDraw.final, inside Motion.board, the board's bitmap would be placed)
	VX.use({ mesh_draw = { ready = MD.ready, bitmap = MD.bitmap }, motion = board_motion, ui = mui })
	local bare = canvas()
	VX.live(paint)(bare)
	table.insert(cw, `without_final={summary(bare)}`)
	-- ready settles at once for a usable mesh
	VX.use({ mesh_draw = MD, motion = board_motion, ui = mui })
	table.insert(cw, `ready={pcall(VX.meshes_ready, ctx, { "M" })}`)
	emit("mesh_cold_warm", table.concat(cw, "\n"))
end

-- ── a build without lane 11's mesh_html and without `buffer` (no mesh raster
-- here at all): SVG hands the mesh to the window as a piece, headless
-- refuses unless partial; PDF with no mask raster left (the export's mesh
-- budget spent) keeps its native Type 7 shading, said; a raster that fails
-- at write time counts as missing. Two exports in a row draw the same.
-- (The real no-buffer service: tests/p22_mesh_nobuf_driver.luau.) ──
local List = require("./engine/vx_list")
local nb = {}
local function nl(k: string, v: any)
	table.insert(nb, `{k}={tostring(v)}`)
end
local first_svg = Svg.document(frames[2], { fonts = Fonts, measure = measure_w, outline = true, slots = true })
local again_svg = Svg.document(frames[2], { fonts = Fonts, measure = measure_w, outline = true, slots = true })
nl("repeat_same", first_svg == again_svg)
local real_has = List.has_buffer
local real_mh = List.MeshHtml
List.has_buffer = function()
	return false
end
List.MeshHtml = nil
local spent = List.mesh_budget()
spent.spent = spent.pixels
local nsvg, nrep = Svg.document(frames[2], { fonts = Fonts, measure = measure_w, outline = true, slots = true })
local nsl = {}
for _, s in nrep.slots do
	table.insert(nsl, `{s.id}:{s.why}`)
end
nl("nobuf_svg_slots", table.concat(nsl, ","))
nl("nobuf_svg_images", select(2, string.gsub(nsvg, "data%-vx%-mesh", "")))
local npage = Pdf.page(frames[2], { fonts = Fonts, measure = measure_w, slots = true, mesh = spent })
nl("nobuf_pdf_shadings", #npage.shadings)
nl("nobuf_pdf_slots", #npage.report.slots)
nl("nobuf_pdf_warn", table.concat(npage.report.order, " | "))
local np = {}
local nw = Pdf.new(function(d: string)
	table.insert(np, d)
	return nil
end)
nw:add(npage, {})
nw:finish({ title = "No buffer" })
emit("nobuf_pdf", Font.base64(table.concat(np)))
-- headless SVG of the same frame
Delivery.bind({ zeron = {}, held = function()
	return { did = "d", doc = doc }
end })
local hfiles = Delivery.svg_files({ frames[2] }, { slots = true })
nl("nobuf_headless_slots", #hfiles[1].slots)
List.has_buffer = real_has
List.MeshHtml = real_mh
-- a raster that fails while writing: counted, refused unless partial
local real_png = List.mesh_png
List.mesh_png = function()
	return nil
end
local dfiles, dwarn = Delivery.svg_files({ frames[2] }, { slots = true })
nl("dropped", table.concat(dfiles[1].dropped or {}, ","))
nl("dropped_warn", table.find(dwarn, "A mesh gradient couldn't be drawn and is left out") ~= nil)
List.mesh_png = real_png
emit("nobuf", table.concat(nb, "\n"))

-- ── references with `buffer`, for the no-buffer run (p22_mesh_nobuf_driver) ──
local Docs = require("./mesh_docs")
local MeshPaint = require("./tab/mesh_paint")
local refdocs = { mx = Docs.mx(), mx0 = Docs.mx(false) }
Delivery.bind({ zeron = {}, held = function(did)
	return if refdocs[did] then { did = did, doc = refdocs[did] } else nil
end })
local rl = {}
local mp = MeshScene.paint(Docs.translucent())
table.insert(rl, `meshpaint_png_ok={pcall(MeshPaint.png_base64, mp.mesh, mp.colors, 8, 8)}`)
local al = List.mesh_alpha({ mesh = mp.mesh, colors = mp.colors, w = 100, h = 60 })
local rbuf = MeshPaint.raster(mp.mesh, mp.colors, al.w, al.h)
local same_alpha = true
for i = 0, al.w * al.h - 1 do
	if buffer.readu8(rbuf, i * 4 + 3) ~= string.byte(al.bytes, i + 1) then
		same_alpha = false
		break
	end
end
table.insert(rl, `alpha_matches_raster={same_alpha}`)
emit("ref_alpha", Font.base64(al.bytes))
local r_pdf = Delivery.export({ did = "mx", format = "pdf" })
emit("ref_pdf", r_pdf.files and r_pdf.files[1].base64 or tostring(r_pdf.error))
-- the SVG through tab/mesh_paint's buffer raster, as before lane 11's mesh_html
List.MeshHtml = nil
local r_svg = Delivery.export({ did = "mx", format = "svg" })
emit("ref_svg", r_svg.files and r_svg.files[1].text or tostring(r_svg.error))
List.MeshHtml = real_mh
local r_blank = Delivery.export({ did = "mx0", format = "svg" })
emit("ref_blank_svg", r_blank.files and r_blank.files[1].text or tostring(r_blank.error))
emit("ref", table.concat(rl, "\n"))
