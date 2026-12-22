--!nonstrict
-- Lane 22 export driver, run by tests/p22_export_test.py from a scratch copy
-- of the plugin's engine (it is copied there as ./driver.luau). Builds a
-- two-page document through Resolve, Layout and Scene, then prints the SVG of
-- one frame and PDFs (document scope, selection order, slots) between markers,
-- base64 where binary. Args: <jpeg base64>.
local jpeg_b64 = ...
local Text = require("./engine/text")
local Fonts = require("./engine/vx_fonts")
local VText = require("./engine/vx_text")
local Scene = require("./engine/vx_scene")
local Svg = require("./engine/vx_svg")
local Pdf = require("./engine/vx_pdf")
local Font = require("./engine/vx_font")
local Delivery = require("./engine/vx_delivery")
local Png = require("./engine/vx_png")

-- zgx's measure, emulated with the same Geist outlines (Inter falls back to
-- a crude width so its lines still wrap)
local geist = assert(Fonts.face("Geist", 400, false), "built-in Geist missing")
local function measure(s: string, o: any): (number, number)
	local face = Fonts.face(o.font, o.weight, o.italic)
	local it = { box = { w = o.width or 1e6, h = 0 }, text = { s = s, size = o.size, lh = o.line_height or o.size * 1.3, ls = o.letter_spacing or 0, wrap = o.width, align = "left", font = o.font } }
	local lay = VText.layout(it, face, nil)
	local w = 0
	for _, l in lay.lines do
		w = math.max(w, l.w)
	end
	return w, #lay.lines * (o.line_height or o.size * 1.3)
end
Text.use(measure)
Text.known("Inter", 1.21)
local function measure_w(s: string, o: any): number
	return (measure(s, o))
end

local doc = {
	version = "2.0",
	pages = { { id = "p1", name = "Cover" }, { id = "p2", name = "Second" } },
	children = {
		{
			type = "frame", id = "card", name = "Card", page = "p1", x = 0, y = 0, width = 320, height = 240,
			fill = "#FFFFFF", clip = true, cornerRadius = 16,
			stroke = { fill = "#1F2937", thickness = 2, align = "inside" },
			children = {
				{ type = "rectangle", id = "grad", x = 16, y = 16, width = 120, height = 60, cornerRadius = { 8, 8, 0, 0 },
					fill = { type = "gradient", gradientType = "linear", rotation = 90, colors = { { color = "#FF0000", position = 0 }, { color = "#0000FF80", position = 1 } } } },
				{ type = "ellipse", id = "ring", x = 160, y = 16, width = 60, height = 60, fill = "#10B981", innerRadius = 0.5, sweepAngle = 270,
					effect = { type = "shadow", offset = { x = 0, y = 4 }, blur = 8, color = "#00000055" } },
				{ type = "path", id = "tri", x = 240, y = 16, width = 60, height = 60, geometry = "M0 10 L10 10 L5 0 Z", viewBox = { 0, 0, 10, 10 }, fill = "#F59E0B",
					stroke = { fill = "#000000", thickness = 2, align = "outside" } },
				{ type = "text", id = "title", x = 16, y = 96, width = 288, content = "Hello Geist, AV To wrapped text across the card", fontFamily = "Geist", fontSize = 20, fontWeight = 400, fill = "#111827", textAlign = "center" },
				{ type = "text", id = "inter", x = 16, y = 170, content = "Inter text", fontFamily = "Inter", fontSize = 16, fill = "#374151" },
				{ type = "rectangle", id = "photo", x = 200, y = 160, width = 100, height = 60, fill = { type = "image", url = "photo.jpg", mode = "cover" }, opacity = 0.8 },
				{ type = "rectangle", id = "turned", x = 140, y = 200, width = 40, height = 20, rotation = 30, fill = "#6366F1" },
			},
		},
		{
			type = "frame", id = "card2", name = "Card", page = "p2", x = 400, y = 0, width = 200, height = 120, fill = "#FEF3C7",
			children = {
				{ type = "text", id = "t2", x = 10, y = 10, content = "Seite zwei: Grüße €5", fontFamily = "Geist", fontSize = 18, fill = "#000000" },
				{ type = "rectangle", id = "live", x = 10, y = 50, width = 80, height = 40, fill = { type = "image", url = "lab:shader/aurora" } },
			},
		},
		{ type = "frame", id = "lib~x", name = "Library", page = "p2", x = 0, y = 400, width = 50, height = 50, linked = { lid = "x", rev = 1 }, enabled = false },
		{ type = "frame", id = "hidden", name = "Hidden", page = "p1", x = 0, y = 600, width = 50, height = 50, enabled = false },
	},
}
local images = { ["photo.jpg"] = "img:photo" }
local function image(src: string)
	if src == "img:photo" then
		return "image/jpeg", jpeg_b64, 4, 3
	end
	return nil
end

local function emit(tag: string, body: string)
	print(`<<<{tag}`)
	print(body)
	print(`>>>{tag}`)
end

-- scope checks
local ok_doc, frames = pcall(Scene.frames, doc, { scope = "document", images = images })
assert(ok_doc, tostring(frames))
local names = {}
for _, f in frames do
	table.insert(names, `{f.id}={f.file}|{f.path}`)
end
emit("names", table.concat(names, "\n"))
local page2 = Scene.frames(doc, { scope = "page", page = "Second", images = images })
emit("page2", tostring(#page2) .. " " .. page2[1].id)
local okbad, bad = pcall(Scene.frames, doc, { scope = "page", page = "Nope" })
emit("badpage", tostring(okbad) .. " " .. tostring(bad))
local sel = Scene.frames(doc, { ids = { "card2", "title" }, images = images })
emit("selection", sel[1].id .. "," .. sel[2].id .. " " .. string.format("%.1f,%.1f %.1fx%.1f", sel[2].x, sel[2].y, sel[2].w, sel[2].h))

-- SVG, outlined and live
local svg, report = Svg.document(frames[1], { fonts = Fonts, measure = measure_w, outline = true, slots = true, image = image })
emit("svg", svg)
emit("svg_warnings", table.concat(report.order, "\n"))
local svg2, report2 = Svg.document(frames[2], { fonts = Fonts, measure = measure_w, outline = true, slots = true, image = image })
emit("svg2", svg2)
emit("svg2_slots", tostring(#report2.slots) .. " " .. (report2.slots[1] and report2.slots[1].id or ""))
local svg_live = Svg.document(frames[1], { fonts = Fonts, measure = measure_w, outline = false, slots = true, image = image })
emit("svg_live", svg_live)

-- PDF of the document, the second page's slot filled with a PNG piece
local function pdf_of(list: { any }, pieces: any, opts: any): string
	local parts = {}
	local w = Pdf.new(function(data: string)
		table.insert(parts, data)
		return nil
	end)
	local reports = {}
	for i, f in list do
		local page = Pdf.page(f, { fonts = Fonts, measure = measure_w, slots = true, image = image })
		table.insert(reports, page.report)
		w:add(page, pieces and pieces[i])
	end
	w:finish(opts)
	local warn = {}
	for _, r in reports do
		for _, x in r.order do
			table.insert(warn, x)
		end
	end
	emit("pdf_warnings_" .. (opts.tag or ""), table.concat(warn, "\n"))
	return table.concat(parts)
end
local png_b64 = select(2, ...)
local planes = assert(Png.planes(Font.unbase64(png_b64)))
emit("png_planes", `{planes.w}x{planes.h} rgb={#planes.rgb} alpha={planes.alpha and #planes.alpha or 0}`)
local pdf = pdf_of(frames, { [2] = { [1] = planes } }, { title = "Lane 22 deck", bookmarks = true, labels = { "i", "ii" }, tag = "doc" })
emit("pdf", Font.base64(pdf))
-- selection order kept (second page first)
local pdf2 = pdf_of({ frames[2], frames[1] }, { [1] = { [1] = planes } }, { title = "Order", tag = "order" })
emit("pdf_order", Font.base64(pdf2))

-- headless delivery without a window: refuses slots unless partial
local held = { did = "d1", doc = doc }
Delivery.bind({ zeron = { measure_text = measure }, held = function(did)
	if did ~= "d1" then
		error("not_found: no Design " .. did, 0)
	end
	return held
end })
local r1 = Delivery.export({ did = "d1", scope = "document", format = "pdf" })
emit("headless_refuse", tostring(r1.error))
local r2 = Delivery.export({ did = "d1", scope = "document", format = "pdf", partial = true })
emit("headless_partial", tostring(r2.partial) .. " " .. tostring(r2.files and #r2.files) .. " " .. tostring(r2.error))
if r2.files then
	emit("headless_pdf", r2.files[1].base64)
end
local r3 = Delivery.export({ did = "d1", ids = { "card" }, format = "svg" })
emit("headless_svg", tostring(r3.error) .. " " .. tostring(r3.files and r3.files[1].name))
local r4 = Delivery.export({ did = "nope", format = "svg" })
emit("headless_missing", tostring(r4.error))

-- ── the window side (tab/vx_export.luau) against the real service core ──
local VX = require("./tab/vx_export")
local function promise(v: any, err: any?): any
	return { await = function()
		if err then
			error(err, 0)
		end
		return v
	end }
end
local files: { [string]: { any } } = {}
local renders: { any } = {}
local zips: { [string]: { any } } = {}
local clip: any = nil
local fake_ui: any = {
	save_file = function(o: any)
		return promise({ path = "out/" .. o.name, name = o.name })
	end,
	write_file = function(file: any, data: any, o: any?)
		local list = files[file.path]
		if not list or not (o and o.append) then
			list = {}
			files[file.path] = list
		end
		table.insert(list, data)
		return promise(nil)
	end,
	render_canvas = function(draw: any, o: any)
		table.insert(renders, o)
		if o.file then
			return promise(nil)
		end
		return promise(png_b64)
	end,
	zip = function(file: any)
		local entries = {}
		zips[file.path] = entries
		return {
			add = function(_, name: string, data: any)
				table.insert(entries, { name = name, data = data })
				return promise(nil)
			end,
			add_canvas = function(_, name: string, draw: any, o: any)
				table.insert(entries, { name = name, opts = o })
				return promise({ bytes = 1, width = 1, height = 1 })
			end,
			close = function()
				return promise(nil)
			end,
		}
	end,
	clipboard = { write = function(c: any)
		clip = c
		return promise(nil)
	end },
}
local routes = {
	vx_export = Delivery.start, vx_piece = Delivery.piece, vx_finish = Delivery.finish,
	vx_part = Delivery.part, vx_cancel = Delivery.cancel,
}
local calls: { string } = {}
-- draw_root, recorded: what each piece draws (ids, fills, effect kinds)
local drawn: { string } = {}
local fake_draw: any = { fx = {}, draw_root = function(c: any, root: any)
	local parts = {}
	for _, it in root.nodes do
		local ks = {}
		for _, e in it.fx or {} do
			table.insert(ks, e.k .. (if e.inner then ":inner" else ""))
		end
		table.insert(parts, `{it.id}[{#(it.fill or {})}|{table.concat(ks, "+")}|{it.text and "t" or ""}]`)
	end
	table.insert(drawn, `{tostring(root.op0)} ` .. table.concat(parts, " "))
end }
VX.use({ ui = fake_ui, draw = fake_draw, service = function()
	return { call = function(_, name: string, args: any)
		table.insert(calls, name)
		local ok, res = pcall(routes[name], args)
		return if ok then promise(res) else promise(nil, res)
	end }
end })
local boxes = {
	card = { 0, 0, 320, 240 }, card2 = { 400, 0, 200, 120 }, live = { 410, 50, 80, 40 }, title = { 16, 96, 288, 52 },
}
local off_page: { [string]: boolean } = {}
local open_roots = {}
for _, f in frames do
	table.insert(open_roots, { nodes = f.items, v = 1 })
end
local ctx = {
	source = { did = "d1", roots = { peek = function()
		return open_roots
	end } },
	selection = function()
		return { "card" }
	end,
	api = function()
		return { render_layer = function(id: string, s: number, o: any)
			local b = boxes[id]
			if not b or off_page[id] then
				return nil, "not found"
			end
			return true, { x = b[1], y = b[2], w = b[3], h = b[4], draw = function() end }
		end }
	end,
}
local function bytes_of(list: { any }): string
	local out = {}
	for _, d in list do
		table.insert(out, if type(d) == "table" then Font.unbase64(d.base64) else d)
	end
	return table.concat(out)
end
local lines = {}
local function line(k: string, v: any)
	table.insert(lines, `{k}={tostring(v)}`)
end

-- vector PDF, document scope: the live shader piece drawn from the canvas
local r = VX.pdf(ctx, { scope = "document", title = "Window deck", labels = { "A", "B" } })
line("pdf_file", r.file.path)
line("pdf_note", r.note)
local piece = renders[#renders]
line("piece_rect", `{piece.x},{piece.y},{piece.width},{piece.height},{piece.scale}`)
emit("win_pdf", Font.base64(bytes_of(files["out/Window deck.pdf"])))
-- a piece off the open page: refused, the job cancelled
off_page.live = true
local ok_off, why_off = pcall(VX.pdf, ctx, { scope = "document", title = "Off" })
line("pdf_off", `{ok_off} {why_off}`)
line("pdf_off_cancel", calls[#calls])
local r_part = VX.pdf(ctx, { scope = "document", title = "Partial", partial = true })
line("pdf_partial", r_part.note)
off_page.live = nil
-- SVG, document scope: one zip, pages as folders, the slot filled
local rs = VX.svg(ctx, { scope = "document" })
local names = {}
for _, e in zips[rs.file.path] do
	table.insert(names, e.name)
end
line("svg_zip", table.concat(names, ","))
local second = zips[rs.file.path][2].data
line("svg_slot_filled", string.find(second, 'data%-vx%-slot="1"[^>]*href="data:image/png;base64,') ~= nil)
-- single SVG file of the selection
local r1 = VX.svg(ctx, { ids = { "card" } })
line("svg_single", r1.file.path .. " " .. tostring(string.sub(bytes_of(files[r1.file.path]), 1, 4)))
-- copy as SVG
local rc = VX.copy_svg(ctx, { ids = { "card" } })
line("clip", tostring(clip.types and string.sub(clip.types["image/svg+xml"], 1, 4)) .. " " .. tostring(string.find(clip.text, "data-text", 1, true) ~= nil))
-- raster: one JPEG straight to its file at 2x, quality preset
renders = {}
local rj = VX.raster(ctx, { ids = { "card" }, format = "JPEG", scale = 2, quality = 60 })
local o = renders[1]
line("jpeg", `{rj.file.path} {o.format} {o.quality} {o.width}x{o.height}@{o.scale} {o.file ~= nil} {rj.note}`)
-- raster: two frames named alike on two pages, one zip
local rz = VX.raster(ctx, { ids = { "card", "card2" }, format = "PNG", scale = 1 })
names = {}
for _, e in zips[rz.file.path] do
	table.insert(names, e.name)
end
line("png_zip", table.concat(names, ",") .. " " .. rz.note)
-- raster: tiles (forced) at 16x: 5120 x 3840 px, 2 x 1 tiles of 4096
local rt = VX.raster(ctx, { ids = { "card" }, format = "WEBP", scale = 16, tiles = true })
names = {}
local tile2
for _, e in zips[rt.file.path] do
	table.insert(names, e.name)
	if e.name == "Card/r1-c2.webp" then
		tile2 = e.opts
	end
end
line("tiles", table.concat(names, ","))
line("tile2", `{tile2.x},{tile2.y},{tile2.width},{tile2.height},{tile2.format}`)
local manifest
for _, e in zips[rt.file.path] do
	if e.name == "Card/manifest.json" then
		manifest = e.data
	end
end
emit("tile_manifest", manifest)
-- plans and words
local p = VX.plan(20000, 12000, 1)
line("plan_big", `{p.tiled} {p.cols}x{p.rows} {p.fits_file}`)
local p2 = VX.plan(3000, 2000, 2)
line("plan_mid", `{p2.tiled} {p2.fits_file} {p2.fits_back} {VX.describe({ p2 })}`)
line("describe_many", VX.describe({ VX.plan(100, 100, 1), VX.plan(20000, 12000, 1) }))
local ok_none, why_none = pcall(VX.raster, { source = { did = "d1" }, selection = function() return {} end, api = ctx.api }, {})
line("none", `{ok_none} {why_none}`)
local ok_bad, why_bad = pcall(VX.pdf, ctx, { scope = "page", page = "Nope" })
line("badpage_win", `{ok_bad} {why_bad}`)
emit("window", table.concat(lines, "\n"))

-- tiles at real output sizes: what each tile asks zgx for (tests/p22_export_test.py
-- emulates zgx's f32 sizing and rasterizes the seams)
local seam_cases = {
	{ id = "seamA", w = 1600, h = 600, scale = 3 },
	{ id = "seamB", w = 4153 / 7, h = 300, scale = 7 },
	{ id = "seamC", w = 700, h = 650, scale = 7 },
	{ id = "seamD", w = 1000 / 3, h = 260, scale = 16 },
}
local seam_out = {}
for _, sc in seam_cases do
	boxes[sc.id] = { 0, 0, sc.w, sc.h }
	local rr = VX.raster(ctx, { ids = { sc.id }, format = "PNG", scale = sc.scale, tiles = true })
	local tiles, man = {}, nil
	for _, e in zips[rr.file.path] do
		if e.opts then
			table.insert(tiles, string.format('{"name":"%s","x":%.17g,"y":%.17g,"width":%.17g,"height":%.17g,"scale":%.17g,"zgx_w":%d,"zgx_h":%d}',
				e.name, e.opts.x, e.opts.y, e.opts.width, e.opts.height, e.opts.scale,
				VX.zgx_pixels(e.opts.width, e.opts.scale), VX.zgx_pixels(e.opts.height, e.opts.scale)))
		elseif string.find(e.name, "manifest.json", 1, true) then
			man = e.data
		end
	end
	table.insert(seam_out, string.format('{"id":"%s","w":%.17g,"h":%.17g,"scale":%.17g,"tiles":[%s],"manifest":%s}',
		sc.id, sc.w, sc.h, sc.scale, table.concat(tiles, ","), man))
end
emit("seams", "[" .. table.concat(seam_out, ",") .. "]")

-- ── effects: inner shadow, layer blur, background blur, soft drop shadow ──
local fxdoc = {
	version = "2.0",
	pages = { { id = "f1", name = "Effects" } },
	children = {
		{
			type = "frame", id = "fx", name = "Glass", page = "f1", x = 0, y = 0, width = 300, height = 200, fill = "#FFFFFF",
			children = {
				{ type = "rectangle", id = "behind", x = 20, y = 20, width = 260, height = 60,
					fill = { type = "gradient", gradientType = "linear", rotation = 90, colors = { { color = "#FF0000", position = 0 }, { color = "#0000FF", position = 1 } } } },
				{ type = "rectangle", id = "glass", x = 40, y = 40, width = 120, height = 80, cornerRadius = 12, fill = "#FFFFFF66",
					effect = { type = "background_blur", radius = 10 } },
				{ type = "rectangle", id = "inset", x = 180, y = 100, width = 100, height = 60, fill = "#10B981",
					effect = { type = "shadow", shadowType = "inner", offset = { x = 0, y = 4 }, blur = 6, color = "#00000088" } },
				{ type = "rectangle", id = "soft", x = 20, y = 140, width = 60, height = 40, fill = "#F59E0B",
					effect = { type = "shadow", offset = { x = 0, y = 4 }, blur = 8, color = "#00000055" } },
				{ type = "frame", id = "blurry", x = 100, y = 140, width = 60, height = 50, fill = "#6366F1",
					effect = { type = "blur", radius = 4 },
					children = { { type = "rectangle", id = "bchild", x = 10, y = 10, width = 20, height = 20, fill = "#000000" } } },
				{ type = "text", id = "label", x = 180, y = 170, content = "Kept as text", fontFamily = "Geist", fontSize = 12, fill = "#111827" },
			},
		},
	},
}
local fxframes = Scene.frames(fxdoc, { scope = "document" })
local fxf = fxframes[1]
local fxl = {}
local function fxline(k: string, v: any)
	table.insert(fxl, `{k}={tostring(v)}`)
end
-- the window's PDF page: pieces by mode, each the effect alone
local fxpage = Pdf.page(fxf, { fonts = Fonts, measure = measure_w, slots = true, effect_pieces = true, image = image })
local sl = {}
for _, s in fxpage.report.slots do
	table.insert(sl, `{s.id}:{s.mode}:{s.why}:{s.pad}`)
end
fxline("pdf_slots", table.concat(sl, ","))
fxline("pdf_warn", table.concat(fxpage.report.order, " | "))
-- every slot filled with an opaque magenta piece
local mw, mh = 8, 8
local magenta = { w = mw, h = mh, rgb = Png.rle(function(i: number): number
	return if (i - 1) % 3 == 1 then 0 else 255
end, mw * mh * 3) }
local fxpieces = {}
for _, s in fxpage.report.slots do
	fxpieces[s.slot] = magenta
end
local fxparts = {}
local fxw = Pdf.new(function(d: string)
	table.insert(fxparts, d)
	return nil
end)
fxw:add(fxpage, fxpieces)
fxw:finish({ title = "Effects" })
emit("fx_pdf", Font.base64(table.concat(fxparts)))
-- the default (headless) page: shadows stay contours, the rest are pieces
local hpage = Pdf.page(fxf, { fonts = Fonts, measure = measure_w, slots = true, image = image })
sl = {}
for _, s in hpage.report.slots do
	table.insert(sl, `{s.id}:{s.mode}`)
end
fxline("headless_slots", table.concat(sl, ","))
-- no slots at all: said, never silent
local npage = Pdf.page(fxf, { fonts = Fonts, measure = measure_w, slots = false, image = image })
fxline("noslot_warn", table.concat(npage.report.order, " | "))
-- SVG: layer blur and inner shadow as filters, the background blur a clipped piece
local fxsvg, fxrep = Svg.document(fxf, { fonts = Fonts, measure = measure_w, outline = true, slots = true, image = image })
emit("fx_svg", fxsvg)
sl = {}
for _, s in fxrep.slots do
	table.insert(sl, `{s.id}:{s.mode}`)
end
fxline("svg_slots", table.concat(sl, ","))
-- headless delivery of the effects document
local fxheld = { did = "fx", doc = fxdoc }
Delivery.bind({ zeron = { measure_text = measure }, held = function(did)
	if did == "fx" then
		return fxheld
	elseif did == "d1" then
		return held
	end
	error("not_found: no Design " .. did, 0)
end })
local hr = Delivery.export({ did = "fx", format = "pdf" })
fxline("headless_err", hr.error)
local hp = Delivery.export({ did = "fx", format = "pdf", partial = true })
fxline("headless_partial", `{hp.partial} {table.concat(hp.warnings or {}, " | ")}`)
-- window pieces by mode, against the open page's root
local fx_ctx = {
	source = { did = "fx", roots = { peek = function()
		return { { nodes = fxf.items, op0 = 1, v = 1 } }
	end } },
	selection = function()
		return { "fx" }
	end,
	api = function()
		return { render_layer = function(id: string)
			if id == "blurry" or id == "fx" then
				return true, { x = 0, y = 0, w = 60, h = 50, draw = function()
					table.insert(drawn, "layer " .. id)
				end }
			end
			return nil, "not found"
		end }
	end,
}
drawn = {}
for _, s in fxpage.report.slots do
	local d, why = VX.piece_drawing(fx_ctx, s)
	if d then
		d({}, s.w, s.h)
	else
		table.insert(drawn, `{s.id} refused {why}`)
	end
end
fxline("pieces", table.concat(drawn, " ; "))
-- the full window flow: every piece drawn, the PDF written
renders = {}
local wr = VX.pdf(fx_ctx, { scope = "document", title = "Fx window" })
fxline("win_note", wr.note)
local rects = {}
for _, o in renders do
	table.insert(rects, `{o.x},{o.y},{o.width},{o.height}`)
end
fxline("win_rects", table.concat(rects, " "))
fxline("win_file", wr.file.path)
emit("fx_win_pdf", Font.base64(bytes_of(files[wr.file.path])))
-- a canvas without lane 10's compositor: those pieces refused, never drawn plain
VX.use({ ui = fake_ui, draw = { draw_root = fake_draw.draw_root }, service = function()
	return { call = function(_, name: string, args: any)
		local ok, res = pcall(routes[name], args)
		return if ok then promise(res) else promise(nil, res)
	end }
end })
drawn = {}
local ok_nofx, why_nofx = pcall(VX.pdf, fx_ctx, { scope = "document", title = "Fx bare" })
fxline("nofx", `{ok_nofx} {why_nofx}`)
renders = {}
local okp, rp = pcall(VX.pdf, fx_ctx, { scope = "document", title = "Fx bare", partial = true })
fxline("nofx_partial", `{okp} {okp and rp.note or rp}`)
fxline("nofx_rendered", #renders)
emit("fx", table.concat(fxl, "\n"))

-- the service: injected, else the window SDK bound by require("../zeron")
-- (a stand-in zeron.luau in the scratch root, as zgx resolves it; there is
-- no `zeron` global), else a plain error
local svc = {}
local Sdk = require("./zeron_state")
VX.use({ ui = fake_ui })
Sdk.sdk = nil
local ok_ng, why_ng = pcall(VX.pdf, ctx, { scope = "document" })
table.insert(svc, `no_sdk={ok_ng} {why_ng}`)
local seen = nil
Sdk.sdk = { service = function()
	return { call = function(_, name: string, args: any)
		seen = name
		local ok, res = pcall(routes[name], args)
		return if ok then promise(res) else promise(nil, res)
	end }
end }
local ok_g, r_g = pcall(VX.frames, ctx, { scope = "document" })
table.insert(svc, `sdk={ok_g} {seen} {ok_g and #r_g or r_g} {table.concat(Sdk.ids, ",")}`)
Sdk.sdk = { service = function()
	return nil
end }
local ok_nil, why_nil = pcall(VX.frames, ctx, { scope = "document" })
table.insert(svc, `sdk_nil={ok_nil} {why_nil}`)
-- (no zeron.luau at all: the require fails, the same plain error)
Sdk.missing = true
local ok_m, why_m = pcall(VX.frames, ctx, { scope = "document" })
table.insert(svc, `no_module={ok_m} {why_m}`)
Sdk.missing = false
emit("service", table.concat(svc, "\n"))

-- ── strokes (lane 12's 080): dash, cap, join, per-side, odd and empty dashes ──
local stdoc = {
	version = "2.0",
	children = {
		{
			type = "frame", id = "st", name = "Strokes", x = 0, y = 0, width = 300, height = 200, fill = "#FFFFFF", layout = "none",
			children = {
				{ type = "rectangle", id = "dashed", x = 20, y = 20, width = 120, height = 60, fill = "#00000000",
					stroke = { fill = "#1D4ED8", thickness = 4, align = "center", dashPattern = { 12, 6 }, cap = "round", join = "bevel" } },
				{ type = "path", id = "dots", x = 160, y = 20, width = 120, height = 60, geometry = "M0 30 L60 0 L120 30", viewBox = { 0, 0, 120, 30 },
					stroke = { fill = "#DC2626", thickness = 6, align = "center", dashPattern = { 0, 12 }, cap = "round", join = "round" } },
				{ type = "rectangle", id = "odd", x = 20, y = 110, width = 120, height = 60, fill = "#00000000",
					stroke = { fill = "#059669", thickness = 3, align = "center", dashPattern = { 9, 4, 2 }, cap = "square" } },
				{ type = "rectangle", id = "sides", x = 160, y = 110, width = 120, height = 60, fill = "#00000000",
					stroke = { fill = "#7C3AED", thickness = { top = 4, right = 0, bottom = 2, left = 0 }, dashPattern = { 8, 4 }, cap = "round" } },
				{ type = "rectangle", id = "nogap", x = 20, y = 185, width = 260, height = 10, fill = "#00000000",
					stroke = { fill = "#000000", thickness = 1, align = "center", dashPattern = { 5, 0 } } },
			},
		},
	},
}
local stf = Scene.frames(stdoc, { scope = "document" })[1]
local stsvg = Svg.document(stf, { fonts = Fonts, measure = measure_w, outline = true, slots = true, image = image })
emit("st_svg", stsvg)
local stpage = Pdf.page(stf, { fonts = Fonts, measure = measure_w, slots = true, image = image })
local stparts = {}
local stw = Pdf.new(function(d: string)
	table.insert(stparts, d)
	return nil
end)
stw:add(stpage, {})
stw:finish({ title = "Strokes" })
emit("st_pdf", Font.base64(table.concat(stparts)))
emit("st_pdf_content", stpage.content)
local dash_cases = {}
for _, d in { { 5, 0 }, { 0, 0 }, { 0, 6 }, { 9, 4, 2 }, { -1, 4 }, {} } do
	local got = require("./engine/vx_list").dash(d)
	table.insert(dash_cases, if got then table.concat(got, " ") else "nil")
end
emit("st_dash", table.concat(dash_cases, ","))

-- ── crops (lane 12's image_crop.geometry): cover, mirror, quarter turn, Fit ──
local quad_b64 = select(3, ...)
local function qimage(src: string)
	if src == "img:quad" then
		return "image/png", quad_b64, 8, 8
	end
	return image(src)
end
local function crect(id: string, x: number, y: number, w: number, h: number, paint: any): any
	return { id = id, t = "rect", n = 0, box = { x = x, y = y, w = w, h = h }, shape = { k = "rect" }, fill = { paint }, op = 1 }
end
local function qp(crop: any, mode: string?): any
	return { k = "image", src = "img:quad", mode = mode or "cover", crop = crop, iw = 8, ih = 8 }
end
local CR = {
	id = "CR", name = "Crops", x = 0, y = 0, w = 400, h = 200,
	items = {
		{ id = "CR", t = "frame", n = 5, box = { x = 0, y = 0, w = 400, h = 200 }, shape = { k = "rect" }, fill = { { k = "solid", color = "#FFFFFFFF" } }, op = 1 },
		-- the top-left quarter, cover: all red
		crect("cq", 10, 10, 80, 80, qp({ x = 0, y = 0, w = 0.5, h = 0.5 })),
		-- mirrored left to right: green (top right of the picture) at top left
		crect("cm", 110, 10, 80, 80, qp({ x = 0, y = 0, w = 1, h = 1, m = { -1, 0, 0, 1, 1, 0 } })),
		-- a quarter turn clockwise: red (top left) at top right
		crect("ct", 210, 10, 80, 80, qp({ x = 0, y = 0, w = 1, h = 1, m = { 0, 1, -1, 0, 1, 0 } })),
		-- Fit, the top half in a tall box: a 60x30 band in the middle, white above and below
		crect("cf", 300, 10, 60, 80, qp({ x = 0, y = 0, w = 1, h = 0.5 }, "contain")),
		-- an even-odd ring (both squares wound alike): the picture stays out of the hole
		(function()
			local r = crect("ring", 10, 110, 80, 80, qp({ x = 0, y = 0, w = 0.5, h = 0.5 }))
			r.t = "path"
			r.shape = { k = "path", d = "M0 0 L80 0 L80 80 L0 80 Z M20 20 L60 20 L60 60 L20 60 Z", rule = "evenodd" }
			return r
		end)(),
	},
}
local crsvg, crrep = Svg.document(CR, { fonts = Fonts, measure = measure_w, outline = true, image = qimage })
emit("crop_svg", crsvg)
local crpage = Pdf.page(CR, { fonts = Fonts, measure = measure_w, image = qimage })
local crparts = {}
local crw = Pdf.new(function(d: string)
	table.insert(crparts, d)
	return nil
end)
crw:add(crpage, {})
crw:finish({ title = "Crops" })
emit("crop_pdf", Font.base64(table.concat(crparts)))
emit("crop_warn", table.concat(crrep.order, " | ") .. " || " .. table.concat(crpage.report.order, " | "))

-- ── lane 15's synthetic outputs (`<id>~fx`, no document node) as M.scene
-- places them: right after the source's subtree, parents' counts grown ──
local function fxsrc(id: string, x: number, n: number, still: boolean, stale: boolean?): ({ any })
	local src = crect(id, x, 10, 60, 60, { k = "solid", color = "#123456FF" })
	src.t, src.n = "frame", n
	src.fx = { { k = "shader", live = "custom/k1\n\n{}", src = if still then "img:quad" else nil } }
	src.fxl = "filter/i" .. id .. "/custom/k1\n\n{}"
	src.fxs = if still then true else nil
	local out = crect(id .. "~fx", x, 10, 60, 60, { k = "image", src = if still then "img:quad" else "missing:", mode = "stretch", live = src.fxl })
	out.t, out.fxo, out.fxs, out.labStale = "frame", id, src.fxs, if stale or not still then true else nil
	return { src, out }
end
local function synth_frame(): any
	local items: { any } = {}
	-- a root that is itself a source (its output follows the root, outside it)
	local rs = fxsrc("FX", 0, 8, true)
	rs[1].box = { x = 0, y = 0, w = 300, h = 80 }
	rs[1].fill = { { k = "solid", color = "#FFFFFFFF" } }
	table.insert(items, rs[1])
	-- valid still, then a sibling
	local a = fxsrc("va", 10, 1, true)
	table.insert(items, a[1])
	table.insert(items, crect("va_in", 20, 20, 10, 10, { k = "solid", color = "#FF00FFFF" }))
	table.insert(items, a[2])
	table.insert(items, crect("sib1", 75, 10, 10, 60, { k = "solid", color = "#00AA00FF" }))
	-- stale still, then a sibling
	local b = fxsrc("st", 100, 0, true, true)
	table.insert(items, b[1])
	table.insert(items, b[2])
	-- no still: the window's piece (source and output), never the plain layer
	local c = fxsrc("ab", 180, 0, false)
	table.insert(items, c[1])
	table.insert(items, c[2])
	table.insert(items, rs[2])
	return items
end
local sitems = synth_frame()
local fxo_lines = {}
local function fl(k: string, v: any)
	table.insert(fxo_lines, `{k}={tostring(v)}`)
end
-- cuts: a layer's own output comes along; an inner one is inside already
local function ids_of(list: any): string
	local o = {}
	for _, it in list or {} do
		table.insert(o, it.id)
	end
	return table.concat(o, ",")
end
fl("cut_root", ids_of(Scene.cut(sitems, "FX")))
fl("cut_va", ids_of(Scene.cut(sitems, "va")))
fl("cut_ab", ids_of(Scene.cut(sitems, "ab")))
fl("cut_sib", ids_of(Scene.cut(sitems, "sib1")))
-- the root source with its still: the whole frame is that still
local SR = { id = "FX", name = "Root", x = 0, y = 0, w = 300, h = 80, items = Scene.cut(sitems, "FX") }
local srsvg, srrep = Svg.document(SR, { fonts = Fonts, measure = measure_w, outline = true, slots = true, image = qimage })
fl("root_still", `{select(2, string.gsub(srsvg, "data:image/png;base64,", ""))} {#srrep.slots} {string.find(srsvg, "#00aa00", 1, true) ~= nil}`)
-- the same frame with a plain root: each effect inside on its own
local plain = Scene.cut(sitems, "FX") :: any
plain[1] = table.clone(plain[1])
plain[1].fx, plain[1].fxl, plain[1].fxs = nil, nil, nil
table.remove(plain)
local SF = { id = "FX", name = "Synth", x = 0, y = 0, w = 300, h = 80, items = plain }
local sfsvg, sfrep = Svg.document(SF, { fonts = Fonts, measure = measure_w, outline = true, slots = true, image = qimage })
emit("fxo_svg", sfsvg)
local sl2 = {}
for _, s in sfrep.slots do
	table.insert(sl2, `{s.id}:{s.why}:{table.concat(s.ids or {}, "+")}`)
end
fl("svg_slots", table.concat(sl2, ","))
fl("svg_images", select(2, string.gsub(sfsvg, "data:image/png;base64,", "")))
fl("missing_src", string.find(sfsvg, "missing:", 1, true) ~= nil)
fl("inner_vector", string.find(sfsvg, "#ff00ff", 1, true) ~= nil)
fl("sibling", string.find(sfsvg, "#00aa00", 1, true) ~= nil)
fl("warns", table.concat(sfrep.order, " | "))
local sfpage = Pdf.page(SF, { fonts = Fonts, measure = measure_w, slots = true, image = qimage })
fl("pdf_slots", #sfpage.report.slots)
fl("pdf_images", #sfpage.images)
-- headless: the stillless effect is listed for the window, its outputs never
local hsf = Delivery.svg_files({ SF }, { slots = true })
local hsl = {}
for _, s in hsf[1].slots do
	table.insert(hsl, `{s.id}:{table.concat(s.ids or {}, "+")}`)
end
fl("headless_slots", table.concat(hsl, ","))
-- the window: a selected source's picture draws its output over it; a
-- missing output refuses instead of drawing the source alone
local wdrawn = {}
local have_out = true
local sctx2 = {
	source = { did = "fx", roots = { peek = function()
		return { { nodes = sitems } }
	end } },
	api = function()
		return { render_layer = function(id: string)
			if id == "~" or (string.find(id, "~fx", 1, true) and not have_out) then
				return nil, "not found"
			end
			return true, { x = 0, y = 0, w = 60, h = 60, draw = function()
				table.insert(wdrawn, id)
			end }
		end }
	end,
}
local d1 = VX.drawing(sctx2, "ab")
if d1 then
	d1.draw({}, 60, 60)
end
fl("drawing", table.concat(wdrawn, "+"))
have_out = false
local d2, why2 = VX.drawing(sctx2, "ab")
fl("drawing_no_out", `{d2 ~= nil} {why2}`)
local pd, pwhy = VX.piece_drawing(sctx2, { id = "ab", ids = { "ab", "ab~fx" }, mode = "full" })
fl("piece_no_out", `{pd ~= nil} {pwhy}`)
local d3 = VX.drawing(sctx2, "sib1")
fl("drawing_plain", d3 ~= nil)
emit("fxo", table.concat(fxo_lines, "\n"))

-- ── restricted document fonts (lane 09's TypeFonts.bundle, a stand-in in the
-- scratch engine): bundled faces register, skipped ones are named, and a
-- face whose own fsType denies embedding is refused even when handed over ──
local TF = require("./engine/type_fonts")
TF.on = true
-- (the Canvas draws document families in their own faces: lane 09 makes them known to Text)
for _, fam in { "Ok Sans", "Preview Sans", "Locked Sans", "Forged Sans", "NoSub Sans" } do
	Text.families[string.lower(fam)] = fam
end
local function tnode(id: string, y: number, family: string): any
	return { type = "text", id = id, x = 10, y = y, content = "Hello fonts", fontFamily = family, fontSize = 16, fill = "#000000" }
end
local rfdoc = {
	version = "2.0",
	children = {
		{ type = "frame", id = "rf", name = "Fonts", x = 0, y = 0, width = 300, height = 200, layout = "none", fill = "#FFFFFF",
			children = {
				tnode("ok", 10, "Ok Sans"), tnode("pv", 40, "Preview Sans"), tnode("lk", 70, "Locked Sans"),
				tnode("fg", 100, "Forged Sans"), tnode("ns", 130, "NoSub Sans"),
			} },
	},
}
Delivery.bind({ zeron = { measure_text = measure }, held = function(did)
	return { did = did, doc = rfdoc }
end })
local rf_svg = Delivery.export({ did = "rf", format = "svg" })
local rf_pdf = Delivery.export({ did = "rf", format = "pdf" })
local rfl = {}
table.insert(rfl, `svg_err={rf_svg.error}`)
table.insert(rfl, `pdf_err={rf_pdf.error}`)
table.insert(rfl, `svg_warn={table.concat(rf_svg.warnings or {}, " | ")}`)
table.insert(rfl, `pdf_warn={table.concat(rf_pdf.warnings or {}, " | ")}`)
local RS = Fonts.for_document("rf", rfdoc)
table.insert(rfl, `withheld={RS.withheld("Locked Sans")} / {RS.withheld("Forged Sans")} / {RS.withheld("NoSub Sans")} / {RS.withheld("Ok Sans")}`)
table.insert(rfl, `faces={RS.face("Ok Sans", 400, false) ~= nil} {RS.face("Preview Sans", 400, false) ~= nil} {RS.face("Forged Sans", 400, false) ~= nil} {RS.face("NoSub Sans", 400, false) ~= nil}`)
-- (the module's own set is untouched by exports)
table.insert(rfl, `module_set={Fonts.face("Ok Sans", 400, false) ~= nil} {Fonts.withheld("Locked Sans")}`)
emit("rf", table.concat(rfl, "\n"))
emit("rf_svg", rf_svg.files[1].text)
emit("rf_pdf", rf_pdf.files[1].base64)
-- another document after it: nothing of the first one's faces carries over
TF.on = false
rfdoc = { version = "2.0", children = { { type = "frame", id = "rf2", name = "Next", x = 0, y = 0, width = 100, height = 40, layout = "none",
	children = { tnode("ok2", 5, "Ok Sans") } } } }
local rf2 = Delivery.export({ did = "rf2", format = "pdf" })
local RS2 = Fonts.for_document("rf2", rfdoc)
emit("rf_next", `{RS2.face("Ok Sans", 400, false) ~= nil} {RS2.withheld("Locked Sans")} {table.concat(rf2.warnings or {}, " | ")}`)

-- two documents with the same family, exported at once: B (whose face is
-- restricted) waits inside its font bundle while A registers and embeds its
-- own face of that name; B must not pick A's face up
Text.families["shared sans"] = "Shared Sans"
local okface: any = nil
for _, f in TF.FILES do
	if f.family == "Ok Sans" then
		okface = f
	end
end
local shared = { family = "Shared Sans", weight = 400, italic = false, base64 = okface.base64, key = "kshared", path = "fonts/Shared.ttf" }
local function sdoc(id: string): any
	return { version = "2.0", children = { { type = "frame", id = id, name = id, x = 0, y = 0, width = 200, height = 40, layout = "none",
		children = { tnode(id .. "t", 5, "Shared Sans") } } } }
end
local sdocs = { sA = sdoc("sA"), sB = sdoc("sB") }
Delivery.bind({ zeron = { measure_text = measure }, held = function(did)
	return { did = did, doc = sdocs[did] }
end })
TF.by_did = {
	sA = { files = { shared }, skipped = {} },
	sB = { pause = true, files = {}, skipped = { { family = "Shared Sans", weight = 400, why = "Restricted licence embedding" } } },
}
local resB: any = nil
local co = coroutine.create(function()
	resB = Delivery.export({ did = "sB", format = "pdf" })
end)
local okA1 = coroutine.resume(co)
local paused = coroutine.status(co)
local resA = Delivery.export({ did = "sA", format = "pdf" })
local okA2 = coroutine.resume(co)
emit("interleave", table.concat({
	`paused={okA1} {paused} {okA2} {coroutine.status(co)}`,
	`a_err={resA and resA.error} {resB and resB.error}`,
	`a_warn={table.concat(resA and resA.warnings or {}, " | ")}`,
	`b_warn={table.concat(resB.warnings or {}, " | ")}`,
}, "\n"))
emit("interleave_a", resA.files[1].base64)
emit("interleave_b", resB.files[1].base64)
TF.by_did = {}
