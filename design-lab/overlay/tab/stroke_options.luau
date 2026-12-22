--!nonstrict
-- Stroke settings in the Properties panel's Stroke section (the format's stroke
-- options): a width per side, join, cap, dash and gap, and a custom dash
-- array. Opened from the section's settings button; it stays open across
-- edits and selections. Every change is one edit (one undo step) on the
-- layer's stored `stroke` (`thickness`, `join`, `cap`, `dashPattern`),
-- which the file format converter writes as `strokeWidth`, `strokeLinejoin`,
-- `strokeLinecap` and `strokeDash`.

local ui = require("./pointer").ui
local Dash = require("../engine/stroke_dash")

type Node = any

local M = {}

-- Open or closed, for the whole window (the panel is rebuilt on every edit).
local expanded = ui.state("design.p12.stroke_settings", false)
M.expanded = expanded

-- The four widths of a stored thickness (nil: 1).
function M.widths(t: any): { number }
	if type(t) == "number" then
		return { t, t, t, t }
	elseif type(t) == "table" then
		return { tonumber(t.top) or 0, tonumber(t.right) or 0, tonumber(t.bottom) or 0, tonumber(t.left) or 0 }
	end
	return { 1, 1, 1, 1 }
end

-- A stored thickness for four widths: a number when they agree.
function M.thickness(w: { number }): any
	if w[1] == w[2] and w[2] == w[3] and w[3] == w[4] then
		return w[1]
	end
	return { top = w[1], right = w[2], bottom = w[3], left = w[4] }
end

-- The dash preset a pattern reads as.
function M.preset(dash: any, cap: any): string
	local d = Dash.normalize(dash)
	if not d then
		return "solid"
	end
	if #d == 2 and d[1] == 0 and cap == "round" then
		return "dot"
	end
	if #d == 2 then
		return "dash"
	end
	return "custom"
end

-- Stroke `o` changed by `what` (pure, for tests and the panel):
--   { sides = "all" | "custom" }, { side = 1..4, width = n }, { join = "miter"|"round"|"bevel" },
--   { cap = "butt"|"round"|"square" }, { preset = "solid"|"dash"|"dot"|"custom" },
--   { dash = n } / { gap = n }, { pattern = text }
-- Returns the new stroke, or nil and why.
function M.change(o: any, what: any): (any?, string?)
	local s = table.clone(o or {})
	local w = M.widths(s.thickness)
	if what.sides == "all" then
		s.thickness = math.max(w[1], w[2], w[3], w[4])
	elseif what.sides == "custom" then
		s.thickness = { top = w[1], right = w[2], bottom = w[3], left = w[4] }
	elseif what.side then
		w[what.side] = math.max(0, tonumber(what.width) or 0)
		if w[1] == 0 and w[2] == 0 and w[3] == 0 and w[4] == 0 then
			return nil, "At least one side needs a width"
		end
		s.thickness = { top = w[1], right = w[2], bottom = w[3], left = w[4] }
	elseif what.join then
		s.join = if what.join == "miter" then nil else what.join
	elseif what.cap then
		s.cap = if what.cap == "butt" then nil else what.cap
	elseif what.preset then
		local weight = math.max(1, w[1], w[2], w[3], w[4])
		if what.preset == "solid" then
			s.dashPattern = nil
		elseif what.preset == "dash" then
			s.dashPattern = { 4 * weight, 4 * weight }
			if s.cap == "round" then
				s.cap = nil
			end
		elseif what.preset == "dot" then
			s.dashPattern = { 0, 2 * weight }
			s.cap = "round"
		else
			local d = Dash.normalize(s.dashPattern) or { 4 * weight, 2 * weight }
			if #d == 2 then
				d = { d[1], d[2], math.max(1, d[1] / 4), d[2] }
			end
			s.dashPattern = d
		end
	elseif what.dash ~= nil or what.gap ~= nil then
		local d = Dash.normalize(s.dashPattern) or { 4, 4 }
		d = { d[1], d[2] }
		if what.dash ~= nil then
			d[1] = math.max(0, tonumber(what.dash) or 0)
		end
		if what.gap ~= nil then
			d[2] = math.max(0, tonumber(what.gap) or 0)
		end
		if d[2] <= 0 then
			return nil, "A dash pattern needs a gap above 0"
		end
		s.dashPattern = d
	elseif what.pattern ~= nil then
		local p = Dash.parse(what.pattern)
		if p == false then
			return nil, "Type dash and gap lengths as numbers, like 4 2 1 2"
		end
		s.dashPattern = p
	else
		return nil, "Nothing to change"
	end
	return s, nil
end

-- The settings button for the section's head and the rows under it.
-- ctx = { L, Kit, Look, sel = { { id, node } }, update(fn, label), toast? }
function M.build(ctx: any): (Node?, { Node })
	local L, Kit = ctx.L, ctx.Kit
	local first = ctx.sel[1]
	local st = first and first.node.stroke
	if type(st) ~= "table" or st.fill == nil then
		return nil, {}
	end
	local function apply(what: any, label: string)
		local why: string? = nil
		ctx.update(function(s: any): { [string]: any }
			if type(s.node.stroke) ~= "table" then
				return {}
			end
			local n, err = M.change(s.node.stroke, what)
			if not n then
				why = err
				return {}
			end
			return { stroke = n }
		end, label)
		if why and ctx.toast then
			ctx.toast(why)
		end
	end
	local head = ui.button {
		id = "stroke-settings",
		label = "Stroke settings",
		tooltip = "Stroke settings",
		w = 20,
		h = 20,
		my = -2,
		p = 0,
		shrink = 0,
		rounded = 6,
		border = 0,
		items = "center",
		justify = "center",
		bg = function(): string
			return if expanded:get() then L.tab_on else "#00000000"
		end,
		hover = { bg = L.hover },
		color = L.faint,
		on_click = function()
			expanded:set(not expanded:peek())
		end,
		Kit.icon("sliders", 14),
	}
	local function label(s: string): Node
		return ui.div { w = 44, shrink = 0, Kit.text(L, s, { color = L.muted }) }
	end
	local function line(name: string, control: Node): Node
		return ui.row { w_full = true, gap = 6, items = "center", min_h = 28, label(name), ui.div { grow = 1, min_w = 0, control } }
	end
	local function body(): Node
		local w = M.widths(st.thickness)
		local custom = type(st.thickness) == "table"
		local preset = M.preset(st.dashPattern, st.cap)
		local rows: any = { id = "stroke-settings-panel", w_full = true, gap = 6, pt = 2 }
		table.insert(rows, line("Sides", Kit.seg(L, {
			value = function(): any
				return if custom then "custom" else "all"
			end,
			options = { { value = "all", label = "All", tip = "Same width on every side" }, { value = "custom", label = "Each", tip = "A width per side" } },
			commit = function(v: any)
				apply({ sides = v }, "Stroke sides")
			end,
		})))
		if custom then
			local names = { "Top", "Right", "Bottom", "Left" }
			local cells = {}
			for i = 1, 4 do
				cells[i] = Kit.num(L, {
					id = `stroke-side-{string.lower(names[i])}`,
					label = string.sub(names[i], 1, 1),
					tip = `{names[i]} width`,
					min = 0,
					get = function(): number?
						return w[i]
					end,
					set = function(n: number)
						apply({ side = i, width = n }, "Stroke width")
					end,
				})
			end
			table.insert(rows, Kit.pair(cells[1], cells[2]))
			table.insert(rows, Kit.pair(cells[3], cells[4]))
		end
		table.insert(rows, line("Join", Kit.seg(L, {
			value = function(): any
				return st.join or "miter"
			end,
			options = { { value = "miter", label = "Miter" }, { value = "round", label = "Round" }, { value = "bevel", label = "Bevel" } },
			commit = function(v: any)
				apply({ join = v }, "Stroke join")
			end,
		})))
		table.insert(rows, line("Cap", Kit.seg(L, {
			value = function(): any
				return st.cap or "butt"
			end,
			options = { { value = "butt", label = "None", tip = "Butt cap" }, { value = "round", label = "Round", tip = "Round cap" }, { value = "square", label = "Square", tip = "Square cap" } },
			commit = function(v: any)
				apply({ cap = v }, "Stroke cap")
			end,
		})))
		table.insert(rows, line("Dash", Kit.seg(L, {
			value = function(): any
				return preset
			end,
			options = {
				{ value = "solid", label = "Solid" },
				{ value = "dash", label = "Dash" },
				{ value = "dot", label = "Dot" },
				{ value = "custom", label = "Custom", tip = "Custom dash array" },
			},
			commit = function(v: any)
				apply({ preset = v }, "Stroke dashes")
			end,
		})))
		local d = Dash.normalize(st.dashPattern)
		if d and preset ~= "custom" then
			table.insert(rows, Kit.pair(
				Kit.num(L, { id = "stroke-dash", label = "D", tip = "Dash length", min = 0, get = function(): number?
					return d[1]
				end, set = function(n: number)
					apply({ dash = n }, "Dash length")
				end }),
				Kit.num(L, { id = "stroke-gap", label = "G", tip = "Gap length", min = 0, get = function(): number?
					return d[2]
				end, set = function(n: number)
					apply({ gap = n }, "Dash gap")
				end })
			))
		elseif preset == "custom" then
			table.insert(rows, Kit.field(L, {
				id = "stroke-dash-array",
				icon = "minus",
				tip = "Dash array: dash and gap lengths",
				placeholder = "4 2 1 2",
				value = function(): string?
					return Dash.format(st.dashPattern)
				end,
				commit = function(t: string)
					apply({ pattern = t }, "Dash array")
				end,
			}))
		end
		return ui.column(rows)
	end
	local rows = {
		ui.presence(function(): string
			return if expanded:get() then "open" else "closed"
		end, function(which: string): Node
			if which ~= "open" then
				return ui.div { h = 0 }
			end
			return body()
		end, { w_full = true }),
	}
	return head, rows
end

return M
