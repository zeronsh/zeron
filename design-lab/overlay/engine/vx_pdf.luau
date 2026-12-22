--!nonstrict
-- Multi-page vector PDF (lane 22, audit 147): one page a frame, in the order
-- given. Paths, fills, strokes, linear and radial shadings (alpha through a
-- soft mask), images (JPEG as is, raster pieces with an SMask), real text:
-- embedded TrueType (CIDFontType2, Identity-H, ToUnicode: selectable and
-- searchable) for faces we hold, else a standard font scaled to the widths
-- zgx measured. Bookmarks name each page by its frame; page labels keep a
-- deck's numbers. Written in parts: nothing whole held. Pure.
--
--   local pdf = VxPdf.new(write)     -- write(string, first) -> promise?
--   local page = VxPdf.page(frame, opts)   -- describe one page (no I/O)
--   pdf:add(page, pieces)            -- pieces[slot] = { w, h, rgb, alpha? } | { jpeg = b64, w, h }
--   pdf:finish({ title, bookmarks = true, labels = { "1", ... } })

local Geom = require("./vx_geom")
local List = require("./vx_list")
local Std14 = require("./vx_std14")
local Png = require("./vx_png")

local M = {}
M.__index = M
local num = Geom.num

-- Unicode to Windows-1252 (WinAnsiEncoding), nil when it has none.
local WIN = {
	[0x20AC] = 0x80, [0x201A] = 0x82, [0x0192] = 0x83, [0x201E] = 0x84, [0x2026] = 0x85, [0x2020] = 0x86, [0x2021] = 0x87,
	[0x02C6] = 0x88, [0x2030] = 0x89, [0x0160] = 0x8A, [0x2039] = 0x8B, [0x0152] = 0x8C, [0x017D] = 0x8E, [0x2018] = 0x91,
	[0x2019] = 0x92, [0x201C] = 0x93, [0x201D] = 0x94, [0x2022] = 0x95, [0x2013] = 0x96, [0x2014] = 0x97, [0x02DC] = 0x98,
	[0x2122] = 0x99, [0x0161] = 0x9A, [0x203A] = 0x9B, [0x0153] = 0x9C, [0x017E] = 0x9E, [0x0178] = 0x9F,
}
function M.win(cp: number): number?
	if (cp >= 0x20 and cp <= 0x7E) or (cp >= 0xA0 and cp <= 0xFF) then
		return cp
	end
	if cp == 9 then
		return 0x20
	end
	return WIN[cp]
end
function M.standard_ok(s: string): boolean
	for _, cp in Geom.codepoints(s) do
		if cp ~= 10 and cp ~= 13 and not M.win(cp) then
			return false
		end
	end
	return true
end

-- A PDF text string: literal for ASCII, UTF-16BE hex otherwise.
function M.text_string(s: string): string
	local ascii = true
	for i = 1, #s do
		local b = string.byte(s, i)
		if b < 32 or b > 126 then
			ascii = false
			break
		end
	end
	if ascii then
		return "(" .. string.gsub(s, "[\\()]", "\\%0") .. ")"
	end
	local out = { "<FEFF" }
	for _, cp in Geom.codepoints(s) do
		if cp >= 0x10000 then
			local v = cp - 0x10000
			table.insert(out, string.format("%04X%04X", 0xD800 + bit32.rshift(v, 10), 0xDC00 + bit32.band(v, 0x3FF)))
		else
			table.insert(out, string.format("%04X", cp))
		end
	end
	table.insert(out, ">")
	return table.concat(out)
end

local function std_name(t: any): string
	local f = string.lower(t.font or "")
	local bold = (t.weight or 400) >= 600
	local italic = t.italic == true
	if string.find(f, "mono") or string.find(f, "code") or string.find(f, "courier") then
		return "Courier" .. (if bold and italic then "-BoldOblique" elseif bold then "-Bold" elseif italic then "-Oblique" else "")
	end
	local serif = (string.find(f, "serif") and not string.find(f, "sans")) or string.find(f, "times") or string.find(f, "georgia")
		or string.find(f, "garamond") or string.find(f, "newsreader") or string.find(f, "playfair") or string.find(f, "merriweather")
		or string.find(f, "lora") or string.find(f, "roman") or string.find(f, "c059")
	if serif then
		return "Times-" .. (if bold and italic then "BoldItalic" elseif bold then "Bold" elseif italic then "Italic" else "Roman")
	end
	return "Helvetica" .. (if bold and italic then "-BoldOblique" elseif bold then "-Bold" elseif italic then "-Oblique" else "")
end
M.std_name = std_name

local function std_width(name: string, code: number): number
	if string.sub(name, 1, 7) == "Courier" then
		return 600
	end
	local tab = Std14[if string.find(name, "Times") then (if string.find(name, "Bold") then "Times-Bold" else "Times-Roman")
		else (if string.find(name, "Bold") then "Helvetica-Bold" else "Helvetica")]
	return (tab and tab[code - 31]) or 500
end

-- Function (Type 2 pieces stitched by Type 3) over stops, one channel set.
local function stops_function(stops: { any }, gray: boolean): string
	local list = table.clone(stops)
	table.sort(list, function(a, b)
		return a.pos < b.pos
	end)
	if list[1].pos > 0 then
		table.insert(list, 1, { pos = 0, r = list[1].r, g = list[1].g, b = list[1].b, a = list[1].a })
	end
	if list[#list].pos < 1 then
		local l = list[#list]
		table.insert(list, { pos = 1, r = l.r, g = l.g, b = l.b, a = l.a })
	end
	local function c(s: any): string
		if gray then
			return num(s.a)
		end
		return `{num(s.r)} {num(s.g)} {num(s.b)}`
	end
	local pieces, bounds, encode = {}, {}, {}
	local last = 0
	for i = 1, #list - 1 do
		table.insert(pieces, `<< /FunctionType 2 /Domain [0 1] /C0 [{c(list[i])}] /C1 [{c(list[i + 1])}] /N 1 >>`)
		table.insert(encode, "0 1")
		if i < #list - 1 then
			local b = math.max(list[i + 1].pos, last + 0.00001)
			b = math.min(b, 1 - 0.00001 * (#list - 1 - i))
			last = b
			table.insert(bounds, num(b))
		end
	end
	if #pieces == 1 then
		return pieces[1]
	end
	return `<< /FunctionType 3 /Domain [0 1] /Functions [{table.concat(pieces, " ")}] /Bounds [{table.concat(bounds, " ")}] /Encode [{table.concat(encode, " ")}] >>`
end

-- A mesh paint as a Type 7 (tensor-product patch) shading: its dictionary
-- (stream keys) and binary data, in colour or, `gray`, its alpha. Points
-- are 32-bit over the patches' bounds; the order is the PDF's p00 p01 p02
-- p03 p13 p23 p33 p32 p31 p30 p20 p10 p11 p12 p22 p21, colours c00 c03 c33
-- c30 (here pij = net[i][j]).
local ORDER = { { 0, 0 }, { 0, 1 }, { 0, 2 }, { 0, 3 }, { 1, 3 }, { 2, 3 }, { 3, 3 }, { 3, 2 }, { 3, 1 }, { 3, 0 }, { 2, 0 }, { 1, 0 }, { 1, 1 }, { 1, 2 }, { 2, 2 }, { 2, 1 } }
local CORNER = { 1, 2, 4, 3 } -- c00 c03 c33 c30 from (u0v0, u1v0, u0v1, u1v1)
function M.mesh_shading(patches: { any }, gray: boolean): (string, string)
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	for _, pa in patches do
		for _, q in pa.pts do
			x0, y0, x1, y1 = math.min(x0, q[1]), math.min(y0, q[2]), math.max(x1, q[1]), math.max(y1, q[2])
		end
	end
	if x1 - x0 < 1e-6 then
		x1 = x0 + 1
	end
	if y1 - y0 < 1e-6 then
		y1 = y0 + 1
	end
	local MAXU = 4294967295
	local function q32(v: number, lo: number, hi: number): string
		return string.pack(">I4", math.clamp(math.floor((v - lo) / (hi - lo) * MAXU + 0.5), 0, MAXU))
	end
	local function b8(v: number): string
		return string.char(math.clamp(math.floor(v * 255 + 0.5), 0, 255))
	end
	local data = {}
	for _, pa in patches do
		table.insert(data, "\0")
		for _, ij in ORDER do
			local q = pa.pts[ij[1] * 4 + ij[2] + 1]
			table.insert(data, q32(q[1], x0, x1) .. q32(q[2], y0, y1))
		end
		for _, ci in CORNER do
			local c = pa.cols[ci]
			if gray then
				table.insert(data, b8(c[4]))
			else
				table.insert(data, b8(c[1]) .. b8(c[2]) .. b8(c[3]))
			end
		end
	end
	local cs = if gray then "/DeviceGray" else "/DeviceRGB"
	local dec = if gray then "0 1" else "0 1 0 1 0 1"
	return `/ShadingType 7 /ColorSpace {cs} /BitsPerCoordinate 32 /BitsPerComponent 8 /BitsPerFlag 8 /Decode [{num(x0)} {num(x1)} {num(y0)} {num(y1)} {dec}]`, table.concat(data)
end

local function shading_dict(p: any, gray: boolean): string
	local cs = if gray then "/DeviceGray" else "/DeviceRGB"
	local fn = stops_function(p.stops, gray)
	if p.k == "linear" then
		return `<< /ShadingType 2 /ColorSpace {cs} /Coords [{num(p.x1)} {num(p.y1)} {num(p.x2)} {num(p.y2)}] /Function {fn} /Extend [true true] >>`
	end
	return `<< /ShadingType 3 /ColorSpace {cs} /Coords [0 0 0 0 0 1] /Function {fn} /Extend [true true] >>`
end

-- One page described (content stream and what it uses), from a frame.
-- opts: { fonts, measure, slots = bool, image = fn(src) -> mime, b64, w, h, mesh = List.mesh_budget }
function M.page(frame: any, opts: any): any
	opts = opts or {}
	local ops, report = List.build(frame, {
		target = "pdf", fonts = opts.fonts, measure = opts.measure, outline = false, slots = opts.slots == true,
		effect_pieces = opts.effect_pieces == true,
		standard_ok = M.standard_ok,
		fallback_name = std_name,
		image_ok = function(src: string): boolean
			if not opts.image then
				return false
			end
			local mime = opts.image(src)
			return mime == "image/jpeg" or mime == "image/png"
		end,
	})
	local W, H = math.max(frame.w or 1, 0.01), math.max(frame.h or 1, 0.01)
	local out = { `1 0 0 -1 0 {num(H)} cm` }
	local mesh_budget = nil -- (the export's, opts.mesh, shared by its pages)
	local page: any = { w = W, h = H, x = frame.x or 0, y = frame.y or 0, id = frame.id, name = frame.name, page = frame.page, page_name = frame.page_name,
		gstates = {}, shadings = {}, masks = {}, patterns = {}, fonts = {}, std = {}, images = {}, slots = report.slots, report = report, glyphs = {} }
	local gs_by: { [string]: string } = {}
	local function gs(ca: number?, CA: number?, bm: string?): string?
		ca = if ca and ca < 0.999 then ca else nil
		CA = if CA and CA < 0.999 then CA else nil
		if not ca and not CA and not bm then
			return nil
		end
		local key = `{ca or 1}|{CA or 1}|{bm or ""}`
		local name = gs_by[key]
		if not name then
			name = `GS{#page.gstates + 1}`
			gs_by[key] = name
			table.insert(page.gstates, { name = name, ca = ca, CA = CA, bm = bm })
		end
		return name
	end
	local function set_gs(name: string?)
		if name then
			table.insert(out, `/{name} gs`)
		end
	end
	local function path(cmds: { any })
		table.insert(out, Geom.pdf_path(cmds))
	end
	local function shading(p: any): string
		local name = `Sh{#page.shadings + 1}`
		table.insert(page.shadings, { name = name, dict = shading_dict(p, false) })
		return name
	end
	-- A gradient's alpha as a soft mask (a gs name), or nil when its stops
	-- share one alpha. (A soft mask is drawn in the user space where `gs`
	-- runs: the frame's, already flipped.)
	local function alpha_mask(p: any, bm: string?): string?
		local same = true
		for _, s in p.stops do
			if math.abs(s.a - p.stops[1].a) > 0.001 then
				same = false
			end
		end
		if same then
			return nil
		end
		local mname = `M{#page.masks + 1}`
		local mshade = `<< /ShadingType {if p.k == "linear" then 2 else 3} /ColorSpace /DeviceGray /Coords {if p.k == "linear" then `[{num(p.x1)} {num(p.y1)} {num(p.x2)} {num(p.y2)}]` else "[0 0 0 0 0 1]"} /Function {stops_function(p.stops, true)} /Extend [true true] >>`
		local cm = if p.k == "radial" then `{num(p.m.a)} {num(p.m.b)} {num(p.m.c)} {num(p.m.d)} {num(p.m.e)} {num(p.m.f)} cm ` else ""
		table.insert(page.masks, { name = mname, shading = mshade, draw = `{cm}/S0 sh`, bm = bm })
		return mname
	end
	-- A shading fill (with its alpha as a soft mask when the stops vary).
	local function shade(p: any, cmds: { any }, rule: string?)
		table.insert(out, "q")
		path(cmds)
		table.insert(out, if rule == "evenodd" then "W* n" else "W n")
		local bm = if p.blend then List.BLEND_PDF[p.blend] else nil
		local mask = alpha_mask(p, bm)
		if mask then
			table.insert(out, `/{mask} gs`)
		else
			set_gs(gs(p.stops[1].a, nil, bm))
		end
		if p.k == "radial" then
			table.insert(out, `{num(p.m.a)} {num(p.m.b)} {num(p.m.c)} {num(p.m.d)} {num(p.m.e)} {num(p.m.f)} cm`)
		end
		table.insert(out, `/{shading(p)} sh`)
		table.insert(out, "Q")
	end
	-- A gradient as a stroke colour: a shading pattern, whose matrix maps to
	-- the page's default space (the flip, then the radial's ellipse).
	local function stroke_pattern(p: any): string
		local name = `P{#page.patterns + 1}`
		local mx = `1 0 0 -1 0 {num(H)}`
		if p.k == "radial" then
			local m = p.m
			mx = `{num(m.a)} {num(-m.b)} {num(m.c)} {num(-m.d)} {num(m.e)} {num(H - m.f)}`
		end
		table.insert(page.patterns, { name = name, shading = shading(p), matrix = mx })
		return name
	end
	-- A mesh fill: its patches as a Type 7 shading inside the shape, alpha
	-- through a soft mask of the same patches when the corners differ.
	local function mesh_fill(p: any, cmds: { any }, rule: string?)
		local patches = List.mesh_patches(p)
		if #patches == 0 then
			return
		end
		local a1 = patches[1].cols[1][4]
		local same = true
		for _, pa in patches do
			for _, c in pa.cols do
				if math.abs(c[4] - a1) > 0.002 then
					same = false
				end
			end
		end
		table.insert(out, "q")
		path(cmds)
		table.insert(out, if rule == "evenodd" then "W* n" else "W n")
		local bm = if p.blend then List.BLEND_PDF[p.blend] else nil
		if same then
			set_gs(gs(a1, nil, bm))
		else
			local mname = `M{#page.masks + 1}`
			mesh_budget = mesh_budget or opts.mesh or List.mesh_budget(opts)
			local alpha, why = List.mesh_alpha(p, mesh_budget)
			if alpha then
				-- (the alpha as a grey image over the layer's box, under its map)
				local m = Geom.mul(p.m, { a = p.w, b = 0, c = 0, d = -p.h, e = 0, f = p.h })
				local rl = Png.rle(function(i: number): number
					return string.byte(alpha.bytes, i)
				end, alpha.w * alpha.h)
				table.insert(page.masks, { name = mname, image = { w = alpha.w, h = alpha.h, data = rl },
					draw = `{num(m.a)} {num(m.b)} {num(m.c)} {num(m.d)} {num(m.e)} {num(m.f)} cm /I0 Do`, bm = bm })
			else
				-- (no mask raster: the native Type 7 mask, which some viewers draw opaque)
				List.warn(report, "A translucent mesh gradient keeps its native PDF shading: some viewers draw it opaque")
				List.warn(report, `A translucent mesh gradient has no image mask: {why}`)
				local dict, data = M.mesh_shading(patches, true)
				table.insert(page.masks, { name = mname, shading = dict, data = data, draw = "/S0 sh", bm = bm })
			end
			table.insert(out, `/{mname} gs`)
		end
		local name = `Sh{#page.shadings + 1}`
		local dict, data = M.mesh_shading(patches, false)
		if same and a1 >= 0.999 and not bm then
			table.insert(page.shadings, { name = name, dict = dict, data = data })
			table.insert(out, `/{name} sh`)
		else
			-- (translucent: the patches in a transparency group, so viewers
			-- composite them through the alpha; poppler paints a bare Type 7
			-- `sh` opaque, ignoring both constant alpha and soft masks)
			table.insert(page.shadings, { name = name, dict = dict, data = data, group = `G{name}` })
			table.insert(out, `/G{name} Do`)
		end
		table.insert(out, "Q")
	end
	local function solid_fill(p: any, cmds: { any }, rule: string?)
		table.insert(out, "q")
		set_gs(gs(p.a, nil, if p.blend then List.BLEND_PDF[p.blend] else nil))
		table.insert(out, `{num(p.r)} {num(p.g)} {num(p.b)} rg`)
		path(cmds)
		table.insert(out, if rule == "evenodd" then "f*" else "f")
		table.insert(out, "Q")
	end
	local function fill(p: any, cmds: { any }, rule: string?)
		if #cmds == 0 then
			return
		end
		if p.k == "solid" then
			solid_fill(p, cmds, rule)
		elseif p.k == "mesh" then
			mesh_fill(p, cmds, rule)
		else
			shade(p, cmds, rule)
		end
	end
	local function first_color(p: any): any
		if p.k == "solid" then
			return p
		end
		local s = p.stops[1]
		return { k = "solid", r = s.r, g = s.g, b = s.b, a = s.a }
	end
	local CAP = { butt = 0, round = 1, square = 2 }
	local JOIN = { miter = 0, round = 1, bevel = 2 }
	local depth = 0
	for _, op in ops do
		local k = op.k
		if k == "push" then
			table.insert(out, "q")
			depth += 1
			if op.clip then
				path(op.clip)
				table.insert(out, if op.rule == "evenodd" then "W* n" else "W n")
			end
		elseif k == "pop" then
			if depth > 0 then
				table.insert(out, "Q")
				depth -= 1
			end
		elseif k == "fill" then
			fill(op.paint, op.cmds, op.rule)
		elseif k == "stroke" then
			local p = op.paint
			table.insert(out, "q")
			if op.clip then
				if op.clip.outside then
					table.insert(out, "-100000 -100000 200000 200000 re")
					path(op.clip.cmds)
					table.insert(out, "W* n")
				else
					path(op.clip.cmds)
					table.insert(out, if op.clip.rule == "evenodd" then "W* n" else "W n")
				end
			end
			local colour
			if p.k == "linear" or p.k == "radial" then
				local mask = alpha_mask(p, nil)
				if mask then
					table.insert(out, `/{mask} gs`)
				else
					set_gs(gs(nil, p.stops[1].a, nil))
				end
				colour = `/Pattern CS /{stroke_pattern(p)} SCN`
			else
				p = first_color(p)
				set_gs(gs(nil, p.a, nil))
				colour = `{num(p.r)} {num(p.g)} {num(p.b)} RG`
			end
			table.insert(out, `{colour} {num(op.width)} w {CAP[op.cap or "butt"] or 0} J {JOIN[op.join or "miter"] or 0} j`)
			if op.dash then
				local d = {}
				for _, v in op.dash do
					table.insert(d, num(tonumber(v) or 0))
				end
				table.insert(out, `[{table.concat(d, " ")}] 0 d`)
			end
			path(op.cmds)
			table.insert(out, "S")
			table.insert(out, "Q")
		elseif k == "shadow" then
			if op.inner then
				List.warn(report, "An inner shadow is left out (no pixels in this export)")
			else
				local p = op.paint
				for _, layer in op.layers or {} do
					solid_fill({ r = p.r, g = p.g, b = p.b, a = p.a * layer.a }, layer.cmds, op.rule)
				end
				if op.blur > 0 then
					List.warn(report, "Shadows are drawn as soft vector contours in PDF")
				end
			end
		elseif k == "image" then
			local mime, b64, pw, ph
			if opts.image then
				mime, b64, pw, ph = opts.image(op.src)
			end
			-- (a PNG: its pixels and alpha planes, decoded here)
			local planes = nil
			if mime == "image/png" and b64 then
				local okp, got = pcall(function(): any
					return Png.planes(require("./vx_font").unbase64(b64))
				end)
				planes = if okp and type(got) == "table" then got else nil
				if planes then
					pw, ph = planes.w, planes.h
				end
			end
			local g = if ((mime == "image/jpeg" and b64) or planes) and pw and ph then List.crop_place(op, pw, ph) else nil
			if not ((mime == "image/jpeg" and b64) or planes) or not pw or not ph then
				List.warn(report, "A picture that isn't stored here is left out")
			elseif g == false then
				List.warn(report, List.CROP_WARN)
			else
				local name = `Im{#page.images + 1}`
				table.insert(page.images, { name = name, jpeg = if planes then nil else b64, planes = planes, w = pw, h = ph })
				-- placed as the Canvas does: cover, contain or stretched over the box
				local bw, bh = op.w, op.h
				local dw, dh = bw, bh
				if op.mode ~= "stretch" then
					local s = if op.mode == "contain" then math.min(bw / pw, bh / ph) else math.max(bw / pw, bh / ph)
					dw, dh = pw * s, ph * s
				end
				local place = Geom.mul(op.m, { a = dw, b = 0, c = 0, d = -dh, e = (bw - dw) / 2, f = (bh - dh) / 2 + dh })
				-- (a crop, lane 12: picture pixels through the crop's matrix, the unit image flipped)
				if g then
					place = Geom.mul(g.m, { a = pw, b = 0, c = 0, d = -ph, e = 0, f = ph })
				end
				table.insert(out, "q")
				if op.clip then
					path(op.clip)
					table.insert(out, if op.rule == "evenodd" then "W* n" else "W n")
				end
				if g and g.clip then
					path(g.clip)
					table.insert(out, "W n")
				end
				set_gs(gs(op.a, nil, nil))
				table.insert(out, `{num(place.a)} {num(place.b)} {num(place.c)} {num(place.d)} {num(place.e)} {num(place.f)} cm /{name} Do`)
				table.insert(out, "Q")
			end
		elseif k == "slot" then
			local name = `Sl{op.slot}`
			table.insert(page.images, { name = name, slot = op.slot })
			table.insert(out, "q")
			if op.clip then
				path(op.clip)
				table.insert(out, if op.rule == "evenodd" then "W* n" else "W n")
			end
			set_gs(gs(op.a, nil, nil))
			table.insert(out, `{num(op.w)} 0 0 {num(-op.h)} {num(op.x)} {num(op.y + op.h)} cm /{name} Do`)
			table.insert(out, "Q")
		elseif k == "text" then
			local t = op.it.text
			local p = op.paint
			table.insert(out, "q")
			if p.k == "linear" or p.k == "radial" then
				-- (a shading pattern as the text's colour, alpha as for fills)
				local mask = alpha_mask(p, nil)
				if mask then
					table.insert(out, `/{mask} gs`)
				else
					set_gs(gs(p.stops[1].a, nil, nil))
				end
				table.insert(out, `/Pattern cs /{stroke_pattern(p)} scn`)
			else
				p = first_color(p)
				set_gs(gs(p.a, nil, nil))
				table.insert(out, `{num(p.r)} {num(p.g)} {num(p.b)} rg`)
			end
			local size = t.size or 14
			if op.face then
				local face = op.face
				local fname = page.fonts[face]
				if not fname then
					fname = `F{#page.glyphs + 1}`
					page.fonts[face] = fname
					table.insert(page.glyphs, { name = fname, face = face, used = {} })
				end
				local used
				for _, g in page.glyphs do
					if g.face == face then
						used = g.used
					end
				end
				table.insert(out, `BT /{fname} {num(size)} Tf`)
				local k1000 = 1000 / face.upm
				for _, line in op.lay.lines do
					if line.glyphs and #line.glyphs > 0 then
						local tm = Geom.mul(op.m, { a = 1, b = 0, c = 0, d = -1, e = line.x, f = line.base })
						local parts = { "[" }
						local run = {}
						for gi, gl in line.glyphs do
							used[gl.g] = gl.cp
							table.insert(run, string.format("%04X", gl.g))
							local natural = face:advance(gl.g) * k1000
							local wanted = gl.adv / size * 1000
							local adj = natural - wanted
							if math.abs(adj) > 0.01 and gi < #line.glyphs then
								table.insert(parts, "<" .. table.concat(run) .. ">")
								table.insert(parts, num(adj))
								table.clear(run)
							end
						end
						if #run > 0 then
							table.insert(parts, "<" .. table.concat(run) .. ">")
						end
						table.insert(parts, "] TJ")
						table.insert(out, `{num(tm.a)} {num(tm.b)} {num(tm.c)} {num(tm.d)} {num(tm.e)} {num(tm.f)} Tm`)
						table.insert(out, table.concat(parts, " "))
					end
				end
				table.insert(out, "ET")
			else
				local sname = std_name(t)
				local fname = page.std[sname]
				if not fname then
					local n = 0
					for _ in page.std do
						n += 1
					end
					fname = `T{n + 1}`
					page.std[sname] = fname
				end
				table.insert(out, `BT /{fname} {num(size)} Tf`)
				local ls = t.ls or 0
				if ls ~= 0 then
					table.insert(out, `{num(ls)} Tc`)
				end
				for _, line in op.lay.lines do
					local bytes = {}
					local natural = 0
					local last = #line.cps
					while last > 0 and (line.cps[last] == 32 or line.cps[last] == 9) do
						last -= 1
					end
					for ci = 1, last do
						local code = M.win(line.cps[ci]) or 63
						table.insert(bytes, code)
						natural += std_width(sname, code) * size / 1000 + ls
					end
					if #bytes > 0 then
						local tz = 100
						if line.w > 0 and natural > 0 and opts.measure then
							tz = math.clamp(100 * line.w / natural, 40, 250)
						end
						local tm = Geom.mul(op.m, { a = 1, b = 0, c = 0, d = -1, e = line.x, f = line.base })
						local s = {}
						for _, b in bytes do
							if b == 40 or b == 41 or b == 92 then
								table.insert(s, "\\" .. string.char(b))
							elseif b < 32 or b > 126 then
								table.insert(s, string.format("\\%03o", b))
							else
								table.insert(s, string.char(b))
							end
						end
						table.insert(out, `{num(tm.a)} {num(tm.b)} {num(tm.c)} {num(tm.d)} {num(tm.e)} {num(tm.f)} Tm {num(tz)} Tz ({table.concat(s)}) Tj`)
					end
				end
				table.insert(out, "ET")
			end
			for _, d in op.deco do
				local cmds = Geom.map({ { "M", d[1], d[2] - d[4] / 2 }, { "L", d[1] + d[3], d[2] - d[4] / 2 }, { "L", d[1] + d[3], d[2] + d[4] / 2 }, { "L", d[1], d[2] + d[4] / 2 }, { "Z" } }, op.m)
				path(cmds)
				table.insert(out, "f")
			end
			table.insert(out, "Q")
		end
	end
	while depth > 0 do
		table.insert(out, "Q")
		depth -= 1
	end
	page.content = table.concat(out, "\n")
	return page
end

-- The writer ------------------------------------------------------------------

function M.new(write: (any, boolean) -> any): any
	local self = setmetatable({
		write = write, at = 0, offsets = {}, pages = {}, next_id = 3, first = true,
		faces = {}, face_list = {}, std = {}, page_info = {},
	}, M)
	self:put("%PDF-1.7\n%\226\227\207\211\n")
	return self
end

function M.put(self: any, data: string)
	local p = self.write(data, self.first)
	self.first = false
	if p ~= nil and (type(p) == "table" or type(p) == "userdata") then
		p:await()
	end
	self.at += #data
end

function M.alloc(self: any): number
	local id = self.next_id
	self.next_id += 1
	return id
end

function M.object(self: any, id: number, body: string)
	self.offsets[id] = self.at
	self:put(`{id} 0 obj\n{body}\nendobj\n`)
end

function M.stream(self: any, id: number, dict: string, data: string)
	self.offsets[id] = self.at
	self:put(`{id} 0 obj\n<< {dict} /Length {#data} >>\nstream\n`)
	self:put(data)
	self:put("\nendstream\nendobj\n")
end

local function unbase64(b64: string): string
	return require("./vx_font").unbase64(b64)
end

-- A face's objects, made once a document; the glyphs it shows grow per page.
local function face_entry(self: any, face: any): any
	local e = self.faces[face]
	if not e then
		e = { id = self:alloc(), face = face, used = {} }
		self.faces[face] = e
		table.insert(self.face_list, e)
	end
	return e
end

-- `pieces[slot]`: { w, h, rgb, alpha? } (RunLength planes) or { jpeg = b64, w, h }.
function M.add(self: any, page: any, pieces: { [number]: any }?)
	local res_fonts = {}
	for _, g in page.glyphs do
		local e = face_entry(self, g.face)
		for gid, cp in g.used do
			e.used[gid] = cp
		end
		table.insert(res_fonts, `/{g.name} {e.id} 0 R`)
	end
	for sname, fname in page.std do
		local id = self.std[sname]
		if not id then
			id = self:alloc()
			self.std[sname] = id
			self:object(id, `<< /Type /Font /Subtype /Type1 /BaseFont /{sname} /Encoding /WinAnsiEncoding >>`)
		end
		table.insert(res_fonts, `/{fname} {id} 0 R`)
	end
	local gstates = {}
	for _, g in page.gstates do
		local parts = { "/Type /ExtGState" }
		if g.ca then
			table.insert(parts, `/ca {num(g.ca)}`)
		end
		if g.CA then
			table.insert(parts, `/CA {num(g.CA)}`)
		end
		if g.bm then
			table.insert(parts, `/BM /{g.bm}`)
		end
		table.insert(gstates, `/{g.name} << {table.concat(parts, " ")} >>`)
	end
	for _, mk in page.masks do
		-- a luminosity mask: the alpha ramp drawn in grey
		local form = self:alloc()
		local sh = self:alloc()
		local res
		if mk.image then
			self:stream(sh, `/Type /XObject /Subtype /Image /Width {mk.image.w} /Height {mk.image.h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Interpolate true /Filter /RunLengthDecode`, mk.image.data)
			res = `/XObject << /I0 {sh} 0 R >>`
		elseif mk.data then
			self:stream(sh, mk.shading, mk.data)
			res = `/Shading << /S0 {sh} 0 R >>`
		else
			self:object(sh, mk.shading)
			res = `/Shading << /S0 {sh} 0 R >>`
		end
		self:stream(form, `/Type /XObject /Subtype /Form /BBox [0 0 {num(page.w)} {num(page.h)}] /Group << /S /Transparency /CS /DeviceGray >> /Resources << {res} >>`, mk.draw)
		local bm = if mk.bm then ` /BM /{mk.bm}` else ""
		table.insert(gstates, `/{mk.name} << /Type /ExtGState /SMask << /S /Luminosity /G {form} 0 R >>{bm} >>`)
	end
	local shadings = {}
	local shading_ids: { [string]: number } = {}
	for _, s in page.shadings do
		local id = self:alloc()
		shading_ids[s.name] = id
		if s.data then
			self:stream(id, s.dict, s.data)
		else
			self:object(id, s.dict)
		end
		table.insert(shadings, `/{s.name} {id} 0 R`)
	end
	local xobjects = {}
	for _, s in page.shadings do
		if s.group then
			local id = self:alloc()
			self:stream(id, `/Type /XObject /Subtype /Form /BBox [0 0 {num(page.w)} {num(page.h)}] /Group << /S /Transparency /CS /DeviceRGB >> /Resources << /Shading << /S0 {shading_ids[s.name]} 0 R >> >>`, "/S0 sh")
			table.insert(xobjects, `/{s.group} {id} 0 R`)
		end
	end
	for _, im in page.images do
		if im.planes then
			local pc = im.planes
			local id = self:alloc()
			local smask = ""
			if pc.alpha then
				local aid = self:alloc()
				self:stream(aid, `/Type /XObject /Subtype /Image /Width {pc.w} /Height {pc.h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /RunLengthDecode`, pc.alpha)
				smask = ` /SMask {aid} 0 R`
			end
			self:stream(id, `/Type /XObject /Subtype /Image /Width {pc.w} /Height {pc.h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /RunLengthDecode{smask}`, pc.rgb)
			table.insert(xobjects, `/{im.name} {id} 0 R`)
		elseif im.jpeg then
			local id = self:alloc()
			self:stream(id, `/Type /XObject /Subtype /Image /Width {im.w} /Height {im.h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode`, unbase64(im.jpeg))
			table.insert(xobjects, `/{im.name} {id} 0 R`)
		elseif im.slot then
			local pc = pieces and pieces[im.slot]
			if pc then
				local id = self:alloc()
				if pc.jpeg then
					self:stream(id, `/Type /XObject /Subtype /Image /Width {pc.w} /Height {pc.h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /DCTDecode`, unbase64(pc.jpeg))
				else
					local smask = ""
					if pc.alpha then
						local aid = self:alloc()
						self:stream(aid, `/Type /XObject /Subtype /Image /Width {pc.w} /Height {pc.h} /ColorSpace /DeviceGray /BitsPerComponent 8 /Filter /RunLengthDecode`, pc.alpha)
						smask = ` /SMask {aid} 0 R`
					end
					self:stream(id, `/Type /XObject /Subtype /Image /Width {pc.w} /Height {pc.h} /ColorSpace /DeviceRGB /BitsPerComponent 8 /Filter /RunLengthDecode{smask}`, pc.rgb)
				end
				table.insert(xobjects, `/{im.name} {id} 0 R`)
			else
				-- (the caller allowed a partial export: an empty form keeps the name valid)
				local id = self:alloc()
				self:stream(id, "/Type /XObject /Subtype /Form /BBox [0 0 1 1]", "")
				table.insert(xobjects, `/{im.name} {id} 0 R`)
			end
		end
	end
	local content = self:alloc()
	self:stream(content, "", page.content)
	local res = {}
	if #res_fonts > 0 then
		table.insert(res, `/Font << {table.concat(res_fonts, " ")} >>`)
	end
	if #gstates > 0 then
		table.insert(res, `/ExtGState << {table.concat(gstates, " ")} >>`)
	end
	if #(page.patterns or {}) > 0 then
		local pats = {}
		for _, pt in page.patterns do
			local id = self:alloc()
			self:object(id, `<< /Type /Pattern /PatternType 2 /Shading {shading_ids[pt.shading]} 0 R /Matrix [{pt.matrix}] >>`)
			table.insert(pats, `/{pt.name} {id} 0 R`)
		end
		table.insert(res, `/Pattern << {table.concat(pats, " ")} >>`)
	end
	if #shadings > 0 then
		table.insert(res, `/Shading << {table.concat(shadings, " ")} >>`)
	end
	if #xobjects > 0 then
		table.insert(res, `/XObject << {table.concat(xobjects, " ")} >>`)
	end
	local pid = self:alloc()
	self:object(pid, `<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {num(page.w)} {num(page.h)}] /Resources << {table.concat(res, " ")} >> /Contents {content} 0 R >>`)
	table.insert(self.pages, pid)
	table.insert(self.page_info, { id = pid, name = page.name, h = page.h })
end

local function tag_of(key: string): string
	local h = 0
	for i = 1, #key do
		h = (h * 31 + string.byte(key, i)) % 308915776
	end
	local s = {}
	for _ = 1, 6 do
		table.insert(s, string.char(65 + h % 26))
		h //= 26
	end
	return table.concat(s)
end

local function write_face(self: any, e: any)
	local f = e.face
	local base = string.gsub((f.family or "Font") .. "-" .. (f.weight or 400), "[^%w%-]", "")
	local name = tag_of(f.key or base) .. "+" .. base
	local k = 1000 / f.upm
	local gids = {}
	for g in e.used do
		table.insert(gids, g)
	end
	table.sort(gids)
	local widths = {}
	for _, g in gids do
		table.insert(widths, `{g} [{num(f:advance(g) * k)}]`)
	end
	local cmap = {
		"/CIDInit /ProcSet findresource begin 12 dict begin begincmap",
		"/CIDSystemInfo << /Registry (Adobe) /Ordering (UCS) /Supplement 0 >> def",
		"/CMapName /Adobe-Identity-UCS def /CMapType 2 def",
		"1 begincodespacerange <0000> <FFFF> endcodespacerange",
	}
	local i = 1
	while i <= #gids do
		local chunk = {}
		for j = i, math.min(i + 99, #gids) do
			local g = gids[j]
			local cp = e.used[g]
			local u
			if cp >= 0x10000 then
				local v = cp - 0x10000
				u = string.format("%04X%04X", 0xD800 + bit32.rshift(v, 10), 0xDC00 + bit32.band(v, 0x3FF))
			else
				u = string.format("%04X", cp)
			end
			table.insert(chunk, string.format("<%04X> <%s>", g, u))
		end
		table.insert(cmap, `{#chunk} beginbfchar`)
		table.insert(cmap, table.concat(chunk, "\n"))
		table.insert(cmap, "endbfchar")
		i += 100
	end
	table.insert(cmap, "endcmap CMapName currentdict /CMap defineresource pop end end")
	local file, desc, cid, tounicode = self:alloc(), self:alloc(), self:alloc(), self:alloc()
	self:stream(file, `/Length1 {#f.bytes}`, f.bytes)
	local flags = 32 + (if (f.italic_angle or 0) ~= 0 then 64 else 0)
	local bb = f.bbox
	self:object(desc, `<< /Type /FontDescriptor /FontName /{name} /Flags {flags} /FontBBox [{num(bb[1] * k)} {num(bb[2] * k)} {num(bb[3] * k)} {num(bb[4] * k)}] /ItalicAngle {num(f.italic_angle or 0)} /Ascent {num(f.ascent * k)} /Descent {num(-f.descent * k)} /CapHeight {num(f.cap * k)} /StemV 80 /FontFile2 {file} 0 R >>`)
	self:object(cid, `<< /Type /Font /Subtype /CIDFontType2 /BaseFont /{name} /CIDSystemInfo << /Registry (Adobe) /Ordering (Identity) /Supplement 0 >> /FontDescriptor {desc} 0 R /CIDToGIDMap /Identity /DW 1000 /W [{table.concat(widths, " ")}] >>`)
	self:stream(tounicode, "", table.concat(cmap, "\n"))
	self:object(e.id, `<< /Type /Font /Subtype /Type0 /BaseFont /{name} /Encoding /Identity-H /DescendantFonts [{cid} 0 R] /ToUnicode {tounicode} 0 R >>`)
end

function M.finish(self: any, opts: any?)
	opts = opts or {}
	for _, e in self.face_list do
		write_face(self, e)
	end
	local catalog_extra = {}
	if opts.bookmarks ~= false and #self.page_info > 0 then
		local root = self:alloc()
		local ids = {}
		for _ in self.page_info do
			table.insert(ids, self:alloc())
		end
		for i, info in self.page_info do
			local parts = { `/Title {M.text_string(info.name or ("Page " .. i))}`, `/Parent {root} 0 R`, `/Dest [{info.id} 0 R /XYZ 0 {num(info.h)} 0]` }
			if i > 1 then
				table.insert(parts, `/Prev {ids[i - 1]} 0 R`)
			end
			if i < #ids then
				table.insert(parts, `/Next {ids[i + 1]} 0 R`)
			end
			self:object(ids[i], `<< {table.concat(parts, " ")} >>`)
		end
		self:object(root, `<< /Type /Outlines /First {ids[1]} 0 R /Last {ids[#ids]} 0 R /Count {#ids} >>`)
		table.insert(catalog_extra, `/Outlines {root} 0 R /PageMode /UseOutlines`)
	end
	if type(opts.labels) == "table" and #opts.labels > 0 then
		local nums = {}
		for i, l in opts.labels do
			if i <= #self.pages then
				table.insert(nums, `{i - 1} << /P {M.text_string(tostring(l))} >>`)
			end
		end
		table.insert(catalog_extra, `/PageLabels << /Nums [{table.concat(nums, " ")}] >>`)
	end
	local info = self:alloc()
	local date = if opts.date then `/CreationDate (D:{opts.date})` else ""
	self:object(info, `<< /Title {M.text_string(opts.title or "Export")} /Producer (Zeron Design Lab) /Creator (Zeron Design Lab) {date} >>`)
	local kids = {}
	for _, p in self.pages do
		table.insert(kids, `{p} 0 R`)
	end
	self:object(1, `<< /Type /Catalog /Pages 2 0 R {table.concat(catalog_extra, " ")} >>`)
	self:object(2, `<< /Type /Pages /Kids [{table.concat(kids, " ")}] /Count {#self.pages} >>`)
	local xref = self.at
	local rows = { `xref\n0 {self.next_id}\n0000000000 65535 f \n` }
	for id = 1, self.next_id - 1 do
		local at = self.offsets[id]
		table.insert(rows, if at then string.format("%010d 00000 n \n", at) else "0000000000 65535 f \n")
	end
	table.insert(rows, `trailer\n<< /Size {self.next_id} /Root 1 0 R /Info {info} 0 R >>\nstartxref\n{xref}\n%%EOF\n`)
	self:put(table.concat(rows))
end

return M
