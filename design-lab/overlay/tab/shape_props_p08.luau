--!strict
-- (design-lab p08) Shape sections of Properties, built with props.luau's own
-- helpers so they look and edit like the rest (one `update` per change, one
-- undo step, mixed selections shown as Mixed):
--   Arc      ellipses: start and sweep angles, inner radius (a ring or donut)
--   Polygon  polygons: sides (3-64) and corner radius
--   Icon     icons: the icon browser (search, family, weight, swap)
-- Plus the "Include stroke in layout" check of Flex layout.
-- tab/props.luau calls `sections(h)` before Appearance and `include_stroke(h)`
-- after the padding rows (parity/p08_shapes_layout.py).
local Geom = require("./shape_geom_p08")
-- (the icon browser, a window component, loads when an icon is selected)

local M = {}

export type Helpers = {
	sel: { any },
	all: (pred: (s: any) -> boolean) -> boolean,
	shared: (fn: (s: any) -> any) -> (any, boolean),
	value_num: (o: any) -> Node,
	update: (make: any, label: string, live: boolean?, done: any?) -> (),
	sec: (title: string, actions: { Node }?, body: { Node }?, o: any?) -> Node,
	act: (icon: string, label: string, fn: () -> (), color: string?, id: string?) -> Node,
	check: (label: string, get: () -> boolean, set: (on: boolean) -> ()) -> Node,
	Kit: any,
	L: any,
}

local function of_type(h: Helpers, t: string): boolean
	return #h.sel > 0 and h.all(function(s: any): boolean
		return s.node.type == t
	end)
end

local function num(v: any): number?
	return if Geom.finite(v) then v else nil
end

local function round(v: number, places: number): number
	local k = 10 ^ places
	return math.floor(v * k + 0.5) / k
end

function M.arc_section(h: Helpers): Node
	local Kit = h.Kit
	local start = h.value_num({
		icon = "angle",
		tip = "Start angle",
		key = "startAngle",
		unit = "°",
		get = function(s: any): any
			return num(s.node.startAngle) or 0
		end,
		set = function(_s: any, v: number): any
			local a = round(Geom.wrap360(v), 2)
			return if a == 0 then "__null" else a
		end,
	})
	local sweep = h.value_num({
		icon = "rotate",
		tip = "Sweep angle",
		key = "sweepAngle",
		unit = "°",
		min = -360,
		max = 360,
		get = function(s: any): any
			return num(s.node.sweepAngle) or 360
		end,
		set = function(_s: any, v: number): any
			local a = round(math.clamp(v, -360, 360), 2)
			return if math.abs(a) >= 360 then "__null" else a
		end,
	})
	local inner = h.value_num({
		icon = "ellipse",
		tip = "Inner radius",
		key = "innerRadius",
		unit = "%",
		min = 0,
		max = 99,
		get = function(s: any): any
			return round((num(s.node.innerRadius) or 0) * 100, 2)
		end,
		set = function(_s: any, v: number): any
			local r = math.clamp(v, 0, 99) / 100
			return if r <= 0 then "__null" else round(r, 4)
		end,
	})
	local shaped = not h.all(function(s: any): boolean
		return s.node.startAngle == nil and s.node.sweepAngle == nil and s.node.innerRadius == nil
	end)
	local acts: { Node } = {}
	if shaped then
		table.insert(acts, h.act("refresh", "Reset arc", function()
			h.update({ startAngle = "__null", sweepAngle = "__null", innerRadius = "__null" }, "Reset arc")
		end, nil, "p08-arc-reset"))
	end
	return h.sec("Arc", acts, { Kit.pair(start, sweep), Kit.pair(inner, nil) }, { id = "p08-arc" })
end

function M.polygon_section(h: Helpers): Node
	local Kit = h.Kit
	local sides = h.value_num({
		icon = "polygon",
		tip = "Sides",
		key = "polygonCount",
		min = Geom.MIN_SIDES,
		max = Geom.MAX_SIDES,
		get = function(s: any): any
			return Geom.clamp_sides(s.node.polygonCount)
		end,
		set = function(_s: any, v: number): any
			return Geom.clamp_sides(v)
		end,
	})
	local radius = h.value_num({
		icon = "radius",
		tip = "Corner radius",
		key = "cornerRadius",
		min = 0,
		bind = true,
		get = function(s: any): any
			local r = s.node.cornerRadius
			if type(r) == "string" then
				return r
			end
			return Geom.polygon_radius(r)
		end,
		set = function(_s: any, v: number): any
			return if v <= 0 then "__null" else v
		end,
	})
	return h.sec("Polygon", nil, { Kit.pair(sides, radius) }, { id = "p08-polygon" })
end

function M.icon_section(h: Helpers): Node
	local cur, mixed = h.shared(function(s: any): any
		return s.node.icon
	end)
	local weight, wmixed = h.shared(function(s: any): any
		return s.node.weight
	end)
	return h.sec("Icon", nil, {
		require("./icon_browser_p08").Browser({
			L = h.L,
			current = if mixed or type(cur) ~= "string" then nil else cur,
			weight = if wmixed or type(weight) ~= "number" then nil else weight,
			pick = function(full: string)
				local _, name = string.match(full, "^([%w%-]+):([%w%-]+)$")
				h.update(function(s: any): { [string]: any }
					local p: { [string]: any } = { icon = full }
					-- (a name that was the old icon's follows the new one)
					local old = if type(s.node.icon) == "string" then string.match(s.node.icon, "[^:]+$") else nil
					if name and (s.node.name == nil or s.node.name == old) then
						p.name = name
					end
					return p
				end, "Replace icon")
			end,
			set_weight = function(w: number?)
				h.update({ weight = if w == nil then "__null" else w }, "Icon weight")
			end,
		}),
	}, { id = "p08-icon" })
end

-- The sections for this selection, before Appearance.
function M.sections(h: Helpers): { Node }
	local out = {}
	if of_type(h, "ellipse") then
		table.insert(out, M.arc_section(h))
	elseif of_type(h, "polygon") then
		table.insert(out, M.polygon_section(h))
	elseif of_type(h, "icon") then
		table.insert(out, M.icon_section(h))
	end
	return out
end

-- Flex layout's "Include stroke in layout" (the format's layoutIncludeStroke):
-- the frame's stroke counts as padding, and its children's outside strokes
-- as part of their size (engine/layout.luau).
function M.include_stroke(h: Helpers): Node
	return h.check("Include stroke in layout", function(): boolean
		local v = h.shared(function(s: any): any
			return s.node.layoutIncludeStroke == true
		end)
		return v == true
	end, function(on: boolean)
		h.update({ layoutIncludeStroke = if on then true else "__null" }, "Include stroke in layout")
	end)
end

-- The ops for "Remove flex layout" on `ids`: one unlayout op, or nil when
-- none of `nodes` (id -> node) is a frame with flex layout.
function M.unlayout_ops(ids: { string }, nodes: { [string]: any }): { any }?
	local keep = {}
	for _, id in ids do
		local n = nodes[id]
		if n and (n.type == "frame" or n.type == "instance") and (n.layout == "horizontal" or n.layout == "vertical") then
			table.insert(keep, id)
		end
	end
	if #keep == 0 then
		return nil
	end
	return { { op = "unlayout", ids = keep } }
end

-- Properties' "Remove flex layout": true when it sent the op.
function M.remove_flex(source: any, sel: { any }): boolean
	local ids, nodes = {}, {}
	for _, s in sel do
		table.insert(ids, s.id)
		nodes[s.id] = s.node
	end
	local ops = M.unlayout_ops(ids, nodes)
	if not ops then
		return false
	end
	source.edit(ops, "Remove flex layout")
	return true
end

-- What Appearance's greyed radius field shows for polygons (their radius
-- lives in the Polygon section).
function M.greyed_radius(sel: { any }): string
	local first: number? = nil
	for _, s in sel do
		if s.node.type ~= "polygon" then
			return "0"
		end
		local r = Geom.polygon_radius(s.node.cornerRadius)
		if first == nil then
			first = r
		elseif first ~= r then
			return "Mixed"
		end
	end
	local r = first or 0
	return if r == math.floor(r) then tostring(math.floor(r)) else tostring(round(r, 2))
end

return M
