--!nonstrict
-- A Design beside the running site: imported layers matched to a fresh
-- capture by their source selector, with what differs.
--
--   local report = DomCompare.compare(root_layer, sources_by_id, capture, opts)
--
-- root_layer: the imported Frame (stored node, ids present).
-- sources_by_id: { [layer id] = { selector, tag, component, ... } } (kv dom:<did>).
-- capture: zeron-dom-capture/1 of the live page (same page, any scope).
-- opts: { tolerance = px (default 1), color_tolerance = 0..765 (default 24), limit = 200 }
--
-- Returns { matched, changed = { { id, name, selector, diffs = { { prop, design, live } } } },
--   missing = { { id, name, selector } } (element gone), unmatched (live elements the
--   Design has no layer for, count), summary (text) }.
local Import = require("./dom_import")
local M = {}

local function finite(v: any): boolean
	return type(v) == "number" and v == v and v ~= math.huge and v ~= -math.huge
end
local function r2(v: number): number
	return math.floor(v * 100 + 0.5) / 100
end

local function rgba(h: any): (number?, number?, number?, number?)
	if type(h) ~= "string" then
		return nil
	end
	local r, g, b, a = string.match(h, "^#(%x%x)(%x%x)(%x%x)(%x?%x?)$")
	if not r then
		return nil
	end
	return tonumber(r, 16), tonumber(g, 16), tonumber(b, 16), if a ~= "" then tonumber(a, 16) else 255
end
local function color_far(a: any, b: any, tol: number): boolean
	local r1, g1, b1, a1 = rgba(a)
	local r2_, g2, b2, a2 = rgba(b)
	if not r1 or not r2_ then
		return a ~= b
	end
	return math.abs(r1 - r2_) + math.abs(g1 - g2) + math.abs(b1 - b2) + math.abs(a1 - a2) > tol
end

-- First solid colour of a fill (a string or a list), nil for none.
local function solid(fill: any): string?
	if type(fill) == "string" then
		return fill
	elseif type(fill) == "table" then
		if fill.type ~= nil then
			return if fill.type == "color" then fill.color else nil
		end
		for _, p in fill do
			if type(p) == "string" then
				return p
			elseif type(p) == "table" and p.type == "color" then
				return p.color
			end
		end
	end
	return nil
end

local function first_radius(r: any): number
	if type(r) == "number" then
		return r
	elseif type(r) == "table" then
		return tonumber(r[1] or r.topLeft) or 0
	end
	return 0
end

local function index_capture(cap: any): ({ [string]: any }, number, number, number)
	local by = {}
	local n = 0
	local ox = if type(cap.origin) == "table" and finite(cap.origin.x) then cap.origin.x else 0
	local oy = if type(cap.origin) == "table" and finite(cap.origin.y) then cap.origin.y else 0
	local function walk(node: any, depth: number)
		if type(node) ~= "table" or depth > 60 then
			return
		end
		if type(node.selector) == "string" and node.selector ~= "" and by[node.selector] == nil then
			by[node.selector] = node
			n += 1
		end
		-- the text runs a box shows directly, for text layers found through it
		for _, c in (if type(node.children) == "table" then node.children else {}) do
			if type(c) == "table" and c.kind == "text" then
				node.__texts = node.__texts or {}
				table.insert(node.__texts, c)
			end
			walk(c, depth + 1)
		end
	end
	walk(cap.root, 0)
	return by, n, ox, oy
end

function M.compare(root: any, sources: any, cap: any, opts: any?): any
	local o = if type(opts) == "table" then opts else {}
	local tol = if finite(o.tolerance) then o.tolerance else 1
	local ctol = if finite(o.color_tolerance) then o.color_tolerance else 24
	local limit = if finite(o.limit) then o.limit else 200
	if type(cap) ~= "table" or cap.format ~= Import.FORMAT or type(cap.root) ~= "table" then
		return { error = "Expected a web capture (zeron-dom-capture/1)" }
	end
	if type(root) ~= "table" then
		return { error = "No imported layers to compare" }
	end
	sources = if type(sources) == "table" then sources else {}
	local by, total, cox, coy = index_capture(cap)
	-- the layer tree's page offset: the root's own source element
	local root_src = sources[root.id]
	local root_live = root_src and root_src.selector and by[root_src.selector]
	local base_x = if root_live and type(root_live.rect) == "table" then root_live.rect.x else cox
	local base_y = if root_live and type(root_live.rect) == "table" then root_live.rect.y else coy

	local report = { matched = 0, changed = {}, missing = {}, unmatched = 0 }
	local used: { [string]: boolean } = {}
	local function diff(list: { any }, prop: string, design: any, live: any)
		table.insert(list, { prop = prop, design = design, live = live })
	end
	local function visit(n: any, ax: number, ay: number, in_layout: boolean)
		if type(n) ~= "table" then
			return
		end
		local x = ax + (if type(n.x) == "number" then n.x else 0)
		local y = ay + (if type(n.y) == "number" then n.y else 0)
		local src = sources[n.id]
		if type(src) == "table" and type(src.selector) == "string" then
			local live = by[src.selector]
			if not live then
				if #report.missing < limit then
					table.insert(report.missing, { id = n.id, name = n.name, selector = src.selector })
				end
			else
				used[src.selector] = true
				report.matched += 1
				local d = {}
				local r = if type(live.rect) == "table" then live.rect else {}
				local lx, ly = (r.x or 0) - base_x, (r.y or 0) - base_y
				if n.type == "text" then
					local t = live.__texts and live.__texts[if type(src.text) == "number" then src.text else 1]
					if t and type(t.text) == "table" then
						local tr = t.rect or r
						lx, ly = (tr.x or 0) - base_x, (tr.y or 0) - base_y
						local f = if type(t.text.font) == "table" then t.text.font else {}
						if type(n.content) == "string" and t.text.content ~= n.content then
							diff(d, "content", n.content, t.text.content)
						end
						if finite(f.size) and finite(n.fontSize) and math.abs(f.size - n.fontSize) > 0.5 then
							diff(d, "fontSize", n.fontSize, f.size)
						end
						if finite(f.weight) and finite(n.fontWeight) and math.abs(f.weight - n.fontWeight) >= 100 then
							diff(d, "fontWeight", n.fontWeight, f.weight)
						end
						if f.color and solid(n.fill) and color_far(solid(n.fill), f.color, ctol) then
							diff(d, "fill", solid(n.fill), f.color)
						end
					end
				else
					local s = if type(live.style) == "table" then live.style else {}
					if finite(n.width) and finite(r.width) and math.abs(n.width - r.width) > tol and not n.rotation then
						diff(d, "width", n.width, r2(r.width))
					end
					if finite(n.height) and finite(r.height) and math.abs(n.height - r.height) > tol and not n.rotation then
						diff(d, "height", n.height, r2(r.height))
					end
					local design_bg = solid(n.fill)
					local live_bg = s.background
					if (design_bg or live_bg) and n.type ~= "rectangle" then
						if design_bg == nil or live_bg == nil or color_far(design_bg, live_bg, ctol) then
							if not (design_bg == nil and type(s.layers) == "table" and #s.layers > 0) then
								diff(d, "fill", design_bg, live_bg)
							end
						end
					end
					local live_r = if type(s.radius) == "table" then s.radius[1] or 0 else 0
					if math.abs(first_radius(n.cornerRadius) - live_r) > tol then
						diff(d, "cornerRadius", first_radius(n.cornerRadius), live_r)
					end
				end
				-- positions only where the Design places by x, y
				if not in_layout and not n.rotation and n.type ~= "text" then
					if math.abs(x - lx) > tol or math.abs(y - ly) > tol then
						diff(d, "position", { x = r2(x), y = r2(y) }, { x = r2(lx), y = r2(ly) })
					end
				elseif not in_layout and n.type == "text" and n.textGrowth ~= "fixed_width" then
					if math.abs(x - lx) > tol * 2 or math.abs(y - ly) > tol * 2 then
						diff(d, "position", { x = r2(x), y = r2(y) }, { x = r2(lx), y = r2(ly) })
					end
				end
				if #d > 0 and #report.changed < limit then
					table.insert(report.changed, { id = n.id, name = n.name, selector = src.selector, diffs = d })
				end
			end
		end
		local lays = type(n.layout) == "string" and n.layout ~= "none"
		for _, c in (if type(n.children) == "table" then n.children else {}) do
			visit(c, x, y, lays and c.absolute ~= true)
		end
	end
	-- the root sits at 0,0 of the page part it captured
	visit(root, -(root.x or 0), -(root.y or 0), false)
	for sel in by do
		if not used[sel] then
			report.unmatched += 1
		end
	end
	report.total = total
	local parts = { `{report.matched} layers matched` }
	if #report.changed > 0 then
		table.insert(parts, `{#report.changed} differ`)
	end
	if #report.missing > 0 then
		table.insert(parts, `{#report.missing} gone from the page`)
	end
	report.summary = table.concat(parts, ", ")
	report.ok = #report.changed == 0 and #report.missing == 0
	return report
end

return M
