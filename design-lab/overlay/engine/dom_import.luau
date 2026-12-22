--!nonstrict
-- A web capture (zeron-dom-capture/1, from dom_bridge/bridge.js) as editable
-- Design Lab layers.
--
--   local layer, sources, warnings, stats = DomImport.convert(capture, opts)
--
-- `layer` is one Frame holding the page, element or viewport, ready for
-- draft:insert. `sources` lists, in the same pre-order Insert numbers new
-- layers, where each layer came from ({ ref, selector, tag, component, kind })
-- so the service can keep layer -> element references after the ids exist.
--
-- opts:
--   mode       "fixed" (default: every layer at its measured place) or
--              "responsive" (flex rows and columns become auto layout when
--              the measured positions agree with it, wide children fill)
--   name       the root Frame's name
--   asset(id)  -> url?   a captured picture (capture.assets[id].data) as a
--                         local media: url, nil when it couldn't be stored
--   svg(markup, w, h) -> frame?  SVG markup as layers (svg.fromSvg)
--   family(list) -> string?      the first family of a CSS stack text can use
--   max_layers  default 6000
local M = {}
M.FORMAT = "zeron-dom-capture/1"
M.MAX_LAYERS = 6000

local function finite(v: any): boolean
	return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end
local function r2(v: number): number
	return math.floor(v * 100 + 0.5) / 100
end
local function num(v: any, d: number): number
	return if finite(v) then v else d
end
local function hexok(s: any): string?
	if type(s) == "string" and (string.match(s, "^#%x%x%x%x%x%x$") or string.match(s, "^#%x%x%x%x%x%x%x%x$")) then
		return s
	end
	return nil
end
local function clip(s: string, n: number): string
	if #s <= n then
		return s
	end
	local cut = utf8.offset(s, n) or n
	return string.sub(s, 1, cut - 1) .. "…"
end

-- CSS stack "\"Inter\", Arial, sans-serif" -> { "Inter", "Arial", "sans-serif" }
function M.families(stack: any): { string }
	local out = {}
	if type(stack) ~= "string" then
		return out
	end
	for part in string.gmatch(stack, "[^,]+") do
		local f = string.gsub(part, "^%s*[\"']?", "")
		f = string.gsub(f, "[\"']?%s*$", "")
		if f ~= "" then
			table.insert(out, f)
		end
	end
	return out
end

local GENERIC = {
	["sans-serif"] = "Geist", ["system-ui"] = "Geist", ["ui-sans-serif"] = "Geist", ["-apple-system"] = "Geist",
	BlinkMacSystemFont = "Geist", serif = "Instrument Serif", ["ui-serif"] = "Instrument Serif",
	monospace = "Geist Mono", ["ui-monospace"] = "Geist Mono",
}
M.GENERIC = GENERIC

local FIT = { cover = "cover", contain = "contain", fill = "stretch", stretch = "stretch", ["scale-down"] = "contain", none = "cover" }
local ALIGN = { left = "left", center = "center", right = "right", justify = "justify", start = "left", ["end"] = "right", ["-webkit-center"] = "center" }

-- Paints: background colour at the bottom, CSS's first layer on top.
local function fills(style: any, asset: any, warn: any): any
	local list = {}
	local bg = hexok(style.background)
	if bg then
		table.insert(list, bg)
	end
	local layers = if type(style.layers) == "table" then style.layers else {}
	for i = #layers, 1, -1 do
		local l = layers[i]
		if type(l) ~= "table" then
			continue
		end
		if l.type == "gradient" and type(l.colors) == "table" and #l.colors > 0 then
			local colors = {}
			for _, c in l.colors do
				if hexok(c.color) then
					table.insert(colors, { color = c.color, position = math.clamp(num(c.position, 0), 0, 1) })
				end
			end
			if #colors == 1 then
				table.insert(colors, { color = colors[1].color, position = 1 })
			end
			if #colors >= 2 then
				local g: any = { type = "gradient", gradientType = if l.gradientType == "radial" or l.gradientType == "angular" then l.gradientType else "linear", colors = colors }
				-- CSS angles turn clockwise from "to top"; Design's rotation
				-- turns counter-clockwise from an upward gradient.
				local a = num(l.angle, if g.gradientType == "linear" then 180 else 0)
				local rot = -a
				rot = rot % 360
				if rot > 180 then
					rot -= 360
				end
				if rot ~= 0 then
					g.rotation = r2(rot)
				end
				if g.gradientType ~= "linear" and type(l.center) == "table" then
					g.center = { x = num(l.center.x, 0.5), y = num(l.center.y, 0.5) }
				end
				table.insert(list, g)
			end
		elseif l.type == "image" then
			local url = if type(l.asset) == "string" and asset then asset(l.asset) else nil
			if url then
				table.insert(list, { type = "image", url = url, mode = FIT[l.fit] or "cover" })
			else
				warn("background picture")
			end
		end
	end
	if #list == 0 then
		return nil
	elseif #list == 1 then
		return list[1]
	end
	return list
end

local function stroke_of(style: any, warn: any): any
	local b = style.border
	if type(b) == "table" and type(b.width) == "table" then
		local w = b.width
		local t, r, bt, l = num(w[1], 0), num(w[2], 0), num(w[3], 0), num(w[4], 0)
		if t + r + bt + l > 0 then
			local col, kind, mixed = nil, nil, false
			for i = 1, 4 do
				if num(w[i], 0) > 0 then
					local c = hexok(b.color and b.color[i])
					if col and c and c ~= col then
						mixed = true
					end
					col = col or c
					kind = kind or (b.style and b.style[i])
				end
			end
			if not col then
				return nil
			end
			if mixed then
				warn("mixed border colours")
			end
			local s: any = { fill = col, align = "inside" }
			if t == r and r == bt and bt == l then
				s.thickness = t
			else
				s.thickness = { top = t, right = r, bottom = bt, left = l }
			end
			local unit = math.max(t, r, bt, l)
			if kind == "dashed" then
				s.dashPattern = { r2(unit * 3), r2(unit * 2) }
			elseif kind == "dotted" then
				s.dashPattern = { unit, unit }
				s.cap = "round"
			end
			return s
		end
	end
	local o = style.outline
	if type(o) == "table" and finite(o.width) and o.width > 0 and hexok(o.color) then
		return { fill = o.color, thickness = o.width, align = "outside" }
	end
	return nil
end

local function radius_of(style: any): any
	local r = style.radius
	if type(r) ~= "table" then
		return nil
	end
	local a, b, c, d = num(r[1], 0), num(r[2], 0), num(r[3], 0), num(r[4], 0)
	if a + b + c + d <= 0 then
		return nil
	end
	if a == b and b == c and c == d then
		return a
	end
	return { a, b, c, d }
end

local function effects_of(style: any): any
	local out = {}
	for _, s in (if type(style.shadow) == "table" then style.shadow else {}) do
		if type(s) == "table" and hexok(s.color) then
			table.insert(out, {
				type = "shadow", shadowType = if s.inset then "inner" else "outer",
				offset = { x = num(s.x, 0), y = num(s.y, 0) }, blur = math.max(0, num(s.blur, 0)), spread = num(s.spread, 0), color = s.color,
			})
		end
	end
	if finite(style.blur) and style.blur > 0 then
		table.insert(out, { type = "blur", radius = style.blur })
	end
	if finite(style.backdropBlur) and style.backdropBlur > 0 then
		table.insert(out, { type = "background_blur", radius = style.backdropBlur })
	end
	return if #out > 0 then out else nil
end

local function painted(n: any): boolean
	local s = n.style
	if type(s) ~= "table" then
		return false
	end
	return hexok(s.background) ~= nil or (type(s.layers) == "table" and #s.layers > 0) or s.border ~= nil
		or (type(s.shadow) == "table" and #s.shadow > 0) or s.outline ~= nil or s.clip == true
		or (finite(s.opacity) and s.opacity < 1) or finite(s.blur) or finite(s.backdropBlur)
end

local function rect_of(n: any): (number, number, number, number)
	local r = if type(n.rect) == "table" then n.rect else {}
	return num(r.x, 0), num(r.y, 0), math.max(0, num(r.width, 0)), math.max(0, num(r.height, 0))
end

local function name_of(n: any): string
	if type(n.component) == "string" and n.component ~= "" then
		return clip(n.component, 60)
	end
	local s = if type(n.tag) == "string" then n.tag else "div"
	if type(n.htmlId) == "string" and n.htmlId ~= "" then
		s ..= "#" .. n.htmlId
	elseif type(n.classes) == "table" and type(n.classes[1]) == "string" then
		s ..= "." .. n.classes[1]
	end
	return clip(s, 60)
end

-- x, y of a layer turned about its centre (Design keeps the turned top-left
-- corner, engine/edit.luau turn_about_centre).
local function turned_corner(cx: number, cy: number, w: number, h: number, deg: number): (number, number)
	local a = math.rad(-deg)
	local px, py = w / 2, h / 2
	local tx, ty = math.cos(a) * px - math.sin(a) * py, math.sin(a) * px + math.cos(a) * py
	return cx - tx, cy - ty
end
M.turned_corner = turned_corner

function M.convert(cap: any, opts: any?): (any?, { any }, { string }, any)
	local o = if type(opts) == "table" then opts else {}
	local warnings: { string } = {}
	local sources: { any } = {}
	local stats = { layers = 0, text = 0, images = 0, vectors = 0, placeholders = 0, auto_layout = 0, flattened = 0 }
	if type(cap) ~= "table" or cap.format ~= M.FORMAT or type(cap.root) ~= "table" then
		return nil, sources, { "Expected a web capture (zeron-dom-capture/1)" }, stats
	end
	local mode = if o.mode == "responsive" then "responsive" else "fixed"
	local max_layers = math.max(10, math.floor(num(o.max_layers, M.MAX_LAYERS)))
	local missing: { [string]: number } = {}
	local function warn_missing(what: string)
		missing[what] = (missing[what] or 0) + 1
	end
	local cut = false
	local family_cache: { [string]: string } = {}
	local function family(stack: any): string
		local key = tostring(stack)
		local hit = family_cache[key]
		if hit then
			return hit
		end
		local list = M.families(stack)
		local pick = nil
		if o.family then
			local ok, f = pcall(o.family, list)
			pick = if ok and type(f) == "string" and f ~= "" then f else nil
		end
		if not pick then
			for _, f in list do
				if GENERIC[f] then
					pick = GENERIC[f]
					break
				elseif not o.family then
					pick = f
					break
				end
			end
		end
		pick = pick or "Geist"
		family_cache[key] = pick
		return pick
	end

	local convert

	local function base(n: any, ox: number, oy: number, kind: string): any
		local x, y, w, h = rect_of(n)
		local layer: any = { type = kind, name = name_of(n), x = r2(x - ox), y = r2(y - oy), width = r2(w), height = r2(h) }
		if finite(n.rotation) and n.rotation ~= 0 and type(n.box) == "table" then
			local bw, bh = num(n.box.width, w), num(n.box.height, h)
			local rot = -n.rotation
			local cx, cy = x + w / 2 - ox, y + h / 2 - oy
			local lx, ly = turned_corner(cx, cy, bw, bh, rot)
			layer.x, layer.y, layer.width, layer.height, layer.rotation = r2(lx), r2(ly), r2(bw), r2(bh), r2(rot)
		end
		local s = if type(n.style) == "table" then n.style else nil
		if s and finite(s.opacity) and s.opacity < 1 then
			layer.opacity = math.max(0, s.opacity)
		end
		return layer
	end

	local text_seq: { [any]: number } = {}
	local function note(layer: any, n: any, parent: any?)
		stats.layers += 1
		local selector = if type(n.selector) == "string" and n.selector ~= "" then n.selector else nil
		local text_index = nil
		if n.kind == "text" and parent and type(parent.selector) == "string" and parent.selector ~= "" then
			-- a text run is found again through its element and its place in it
			selector = parent.selector
			text_seq[parent] = (text_seq[parent] or 0) + 1
			text_index = text_seq[parent]
		end
		table.insert(sources, {
			text = text_index,
			ref = if type(n.ref) == "string" then n.ref else nil,
			selector = selector,
			tag = if type(n.tag) == "string" then n.tag else nil,
			component = if type(n.component) == "string" then n.component else nil,
			kind = layer.type,
		})
	end

	-- A vector's own layers are not elements: they hold no source.
	local function inner_layers(t: any)
		for _, c in (if type(t.children) == "table" then t.children else {}) do
			stats.layers += 1
			table.insert(sources, false)
			inner_layers(c)
		end
	end

	local function text_layer(n: any, ox: number, oy: number): any?
		local t = n.text
		if type(t) ~= "table" or type(t.content) ~= "string" or t.content == "" then
			return nil
		end
		local f = if type(t.font) == "table" then t.font else {}
		local layer = base(n, ox, oy, "text")
		layer.name = clip((string.gsub(t.content, "%s+", " ")), 40)
		layer.content = t.content
		layer.fill = hexok(f.color) or "#000000"
		layer.fontFamily = family(f.family)
		local size = math.max(1, num(f.size, 14))
		layer.fontSize = size
		layer.fontWeight = math.clamp(math.floor(num(f.weight, 400) / 100 + 0.5) * 100, 100, 900)
		if finite(f.lineHeight) and f.lineHeight > 0 then
			layer.lineHeight = math.floor(f.lineHeight / size * 1000 + 0.5) / 1000
		end
		if finite(f.letterSpacing) and f.letterSpacing ~= 0 then
			layer.letterSpacing = f.letterSpacing
		end
		if f.underline then
			layer.underline = true
		end
		if f.strike then
			layer.strikethrough = true
		end
		local lines = math.max(1, math.floor(num(t.lines, 1)))
		if lines > 1 and not t.nowrap then
			-- Wraps where the page wrapped: a fixed width, height from the text.
			layer.textGrowth = "fixed_width"
			layer.width = r2(layer.width + 1)
			layer.height = nil
			layer.textAlign = ALIGN[f.align] or "left"
		else
			-- One line: its own width, so another font never wraps it.
			layer.textGrowth = "auto"
			layer.width = nil
			layer.height = nil
		end
		stats.text += 1
		return layer
	end

	local function placeholder(n: any, ox: number, oy: number, label: string): any
		local layer = base(n, ox, oy, "rectangle")
		layer.name = label
		layer.fill = "#E5E7EB"
		layer.stroke = { fill = "#9CA3AF", thickness = 1, align = "inside", dashPattern = { 4, 3 } }
		stats.placeholders += 1
		return layer
	end

	local function image_layer(n: any, ox: number, oy: number): any
		local img = if type(n.image) == "table" then n.image else {}
		local url = if type(img.asset) == "string" and o.asset then o.asset(img.asset) else nil
		local svg_asset = type(img.asset) == "string" and type(cap.assets) == "table" and type(cap.assets[img.asset]) == "table" and cap.assets[img.asset].svg
		if not url and type(svg_asset) == "string" and o.svg then
			local x, y, w, h = rect_of(n)
			local ok, frame = pcall(o.svg, svg_asset, w, h)
			if ok and type(frame) == "table" then
				frame.x, frame.y, frame.name = r2(x - ox), r2(y - oy), name_of(n)
				stats.vectors += 1
				return frame
			end
		end
		if not url then
			warn_missing("picture")
			return placeholder(n, ox, oy, if type(img.alt) == "string" and img.alt ~= "" then clip(img.alt, 40) else "Image")
		end
		local layer = base(n, ox, oy, "rectangle")
		layer.fill = { type = "image", url = url, mode = FIT[img.fit] or "stretch" }
		local s = if type(n.style) == "table" then n.style else {}
		layer.cornerRadius = radius_of(s)
		layer.stroke = stroke_of(s, function() end)
		layer.effect = effects_of(s)
		stats.images += 1
		return layer
	end

	-- Auto layout for a flex row or column, only when the children's measured
	-- places agree with it (equal gaps, one cross alignment).
	local function try_layout(n: any, layer: any, kids: { any }, kid_nodes: { any }): boolean
		local s = n.style
		local lay = s and s.layout
		if type(lay) ~= "table" or lay.display ~= "flex" or (lay.wrap and lay.wrap ~= "nowrap") then
			return false
		end
		local dir = lay.direction
		if dir ~= "row" and dir ~= "column" then
			return false
		end
		if #kids < 1 or #kids ~= #kid_nodes then
			return false
		end
		local flow, flow_nodes = {}, {}
		for i, k in kids do
			local pos = kid_nodes[i].style and kid_nodes[i].style.position
			if pos == "absolute" or pos == "fixed" then
				k.absolute = true
			elseif k.rotation then
				k.absolute = true
			else
				table.insert(flow, k)
				table.insert(flow_nodes, kid_nodes[i])
			end
		end
		if #flow == 0 then
			return false
		end
		local row = dir == "row"
		local W, H = layer.width, layer.height
		local function box(k: any, kn: any): (number, number, number, number)
			local w = k.width
			local h = k.height
			if k.type == "text" or not finite(w) or not finite(h) then
				local _, _, rw, rh = rect_of(kn)
				w, h = rw, rh
			end
			return k.x, k.y, w, h
		end
		local gaps = {}
		local prev_end = nil
		local first_start, last_end = nil, nil
		local cross: { { number } } = {}
		for i, k in flow do
			local x, y, w, h = box(k, flow_nodes[i])
			local start, len = if row then x else y, if row then w else h
			if prev_end then
				table.insert(gaps, start - prev_end)
			end
			first_start = first_start or start
			prev_end = start + len
			last_end = prev_end
			local cs, cl = if row then y else x, if row then h else w
			table.insert(cross, { cs, cs + cl / 2, cs + cl })
		end
		local gap = gaps[1] or 0
		for _, g in gaps do
			if math.abs(g - gap) > 1 or g < -0.5 then
				return false
			end
		end
		local cross_size = if row then H else W
		local align = nil
		for idx, which in { "start", "center", "end" } do
			local v = cross[1][idx]
			local same = true
			for _, c in cross do
				if math.abs(c[idx] - v) > 1 then
					same = false
					break
				end
			end
			if same then
				align = which
				break
			end
		end
		if not align then
			return false
		end
		local pad = if type(lay.padding) == "table" then lay.padding else { 0, 0, 0, 0 }
		local pt, pr, pb, pl = num(pad[1], 0), num(pad[2], 0), num(pad[3], 0), num(pad[4], 0)
		-- the cross padding that puts the children where they were
		if align == "start" then
			if row then pt = math.max(0, cross[1][1]) else pl = math.max(0, cross[1][1]) end
		elseif align == "end" then
			if row then pb = math.max(0, cross_size - cross[1][3]) else pr = math.max(0, cross_size - cross[1][3]) end
		end
		local main_size = if row then W else H
		local justify = "start"
		local lead = first_start or 0
		local trail = main_size - (last_end or 0)
		if lay.justify == "space-between" and #flow > 1 then
			justify = "space_between"
			if row then pl, pr = math.max(0, lead), math.max(0, trail) else pt, pb = math.max(0, lead), math.max(0, trail) end
			gap = 0
		elseif lay.justify == "center" and math.abs(lead - trail) <= 1 then
			justify = "center"
		elseif (lay.justify == "flex-end" or lay.justify == "end") then
			justify = "end"
			if row then pr = math.max(0, trail) else pb = math.max(0, trail) end
		else
			if row then pl = math.max(0, lead) else pt = math.max(0, lead) end
		end
		layer.layout = if row then "horizontal" else "vertical"
		if gap > 0.25 then
			layer.gap = r2(gap)
		end
		if pt + pr + pb + pl > 0 then
			layer.padding = { r2(pt), r2(pr), r2(pb), r2(pl) }
		end
		layer.alignItems = align
		if justify ~= "start" then
			layer.justifyContent = justify
		end
		-- Children that spanned the cross axis fill it, so they follow a resize.
		local inner_cross = cross_size - (if row then pt + pb else pl + pr)
		for i, k in flow do
			local _, _, w, h = box(k, flow_nodes[i])
			local c = if row then h else w
			if k.type == "frame" and math.abs(c - inner_cross) <= 1 and inner_cross > 0 then
				if row then k.height = "fill_container" else k.width = "fill_container" end
			end
		end
		stats.auto_layout += 1
		return true
	end

	convert = function(n: any, ox: number, oy: number, out: { any }, depth: number, parent: any?)
		if type(n) ~= "table" or depth > 44 then
			return
		end
		if stats.layers >= max_layers then
			cut = true
			return
		end
		local kind = n.kind
		if kind == "text" then
			local l = text_layer(n, ox, oy)
			if l then
				note(l, n, parent)
				table.insert(out, l)
			end
			return
		elseif kind == "image" then
			local l = image_layer(n, ox, oy)
			note(l, n)
			inner_layers(l)
			table.insert(out, l)
			return
		elseif kind == "svg" then
			local x, y, w, h = rect_of(n)
			local frame = nil
			if type(n.svg) == "string" and o.svg then
				local ok, f = pcall(o.svg, n.svg, w, h)
				frame = if ok and type(f) == "table" then f else nil
			end
			local l
			if frame then
				frame.x, frame.y, frame.name = r2(x - ox), r2(y - oy), name_of(n)
				frame.width, frame.height = r2(w), r2(h)
				stats.vectors += 1
				l = frame
			else
				warn_missing("vector")
				l = placeholder(n, ox, oy, "Vector")
			end
			note(l, n)
			inner_layers(l)
			table.insert(out, l)
			return
		elseif kind == "raster" then
			local img = if type(n.image) == "table" then n.image else nil
			local l
			if img and type(img.asset) == "string" and o.asset then
				l = image_layer(n, ox, oy)
			else
				warn_missing(if n.tag == "iframe" then "embedded page" else (n.tag or "element"))
				l = placeholder(n, ox, oy, if n.tag == "iframe" then "Embedded page" elseif n.tag == "video" then "Video" else name_of(n))
			end
			note(l, n)
			table.insert(out, l)
			return
		end
		-- a box
		local children = if type(n.children) == "table" then n.children else {}
		local s = if type(n.style) == "table" then n.style else {}
		local parent_flex = parent and type(parent.style) == "table" and type(parent.style.layout) == "table" and parent.style.layout.display == "flex"
		local keep = depth == 0 or painted(n) or (finite(n.rotation) and n.rotation ~= 0)
			or (mode == "responsive" and type(s.layout) == "table" and s.layout.display == "flex" and #children > 1)
			or (mode == "responsive" and parent_flex and #children > 0)
		if not keep then
			-- A wrapper with nothing to draw: its children take its place.
			stats.flattened += 1
			for _, c in children do
				convert(c, ox, oy, out, depth + 1, n)
			end
			return
		end
		local layer = base(n, ox, oy, "frame")
		layer.fill = fills(s, o.asset, function()
			warn_missing("background picture")
		end)
		layer.stroke = stroke_of(s, function(what)
			warn_missing(what)
		end)
		layer.cornerRadius = radius_of(s)
		layer.effect = effects_of(s)
		if s.clip == true then
			layer.clip = true
		end
		note(layer, n)
		local x, y = rect_of(n)
		local kids, kid_nodes = {}, {}
		for _, c in children do
			local mark = #kids
			convert(c, x, y, kids, depth + 1, n)
			for _ = mark + 1, #kids do
				table.insert(kid_nodes, c)
			end
		end
		if #kids > 0 then
			-- Rotated parents measure children in page space: undo the turn.
			if layer.rotation then
				for _, k in kids do
					k.x = r2(k.x - (layer.x - (x - ox)))
					k.y = r2(k.y - (layer.y - (y - oy)))
				end
			end
			if mode == "responsive" then
				-- only direct, unflattened children decide a layout
				local direct = true
				for i, k in kids do
					if kid_nodes[i] == nil then
						direct = false
					end
				end
				if direct and #kids == #children then
					try_layout(n, layer, kids, kid_nodes)
				end
			end
			layer.children = kids
		end
		table.insert(out, layer)
	end

	local root = cap.root
	local rx, ry, rw, rh = rect_of(root)
	local out = {}
	convert(root, rx, ry, out, 0)
	local top = out[1]
	if not top then
		return nil, sources, { "The capture has nothing Design Lab can draw" }, stats
	end
	top.x, top.y = 0, 0
	top.width, top.height = r2(rw), r2(rh)
	top.rotation = nil
	top.clip = true
	if top.fill == nil and cap.scope ~= "element" then
		top.fill = "#FFFFFF"
	end
	local title = if type(o.name) == "string" and o.name ~= "" then o.name
		elseif type(cap.title) == "string" and cap.title ~= "" then cap.title
		else nil
	if title then
		top.name = clip(title, 80)
	elseif cap.scope ~= "element" then
		local host = type(cap.url) == "string" and string.match(cap.url, "^%a+://([^/]+)")
		top.name = if host then host else "Web page"
	end
	if cut then
		table.insert(warnings, `Only the first {max_layers} layers were imported`)
	end
	if cap.truncated then
		table.insert(warnings, "The capture stopped at its element limit; capture a smaller part for the rest")
	end
	local order = {}
	for what in missing do
		table.insert(order, what)
	end
	table.sort(order)
	for _, what in order do
		local n = missing[what]
		if what == "mixed border colours" then
			table.insert(warnings, `{n} borders had different colours per side; each uses its first colour`)
		else
			table.insert(warnings, `{n} {what}{if n == 1 then "" else "s"} couldn't be captured and became placeholders`)
		end
	end
	for _, w in (if type(cap.warnings) == "table" then cap.warnings else {}) do
		if type(w) == "string" and #warnings < 24 then
			table.insert(warnings, clip(w, 200))
		end
	end
	return top, sources, warnings, stats
end

-- The capture's own facts kept beside the layers (no assets, no tree).
function M.meta(cap: any): any
	local vp = if type(cap.viewport) == "table" then cap.viewport else {}
	return {
		url = if type(cap.url) == "string" then clip(cap.url, 2048) else nil,
		title = if type(cap.title) == "string" then clip(cap.title, 200) else nil,
		scope = if type(cap.scope) == "string" then cap.scope else nil,
		at = if type(cap.capturedAt) == "string" then string.sub(cap.capturedAt, 1, 40) else nil,
		viewport = { width = num(vp.width, 0), height = num(vp.height, 0), dpr = num(vp.dpr, 1), scrollX = num(vp.scrollX, 0), scrollY = num(vp.scrollY, 0) },
		origin = if type(cap.origin) == "table" then { x = num(cap.origin.x, 0), y = num(cap.origin.y, 0) } else { x = 0, y = 0 },
	}
end

return M
