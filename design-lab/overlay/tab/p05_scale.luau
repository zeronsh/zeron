--!nonstrict
-- Lane 05 (026): the format's Scale tool. K turns it on (the Move tool stays: the
-- board's selection and handles work as before), the Properties show a
-- Scale section with W and H, the factor (typed as 2, 200% or 0.5x, or a
-- preset) and the 3 by 3 anchor; corner and edge handles keep the ratio and
-- send one recursive `scale` edit on release. Done or Esc turns it off.
-- The factor counts from 1 for each selection, as the format's.
local ui = require("./pointer").ui
local Kit = require("./kit")
local Toast = require("./toast")

local M = {}

M.PRESETS = { 0.5, 1, 2, 3, 4 }
M.MIN, M.MAX = 0.01, 100
local GRID = { { "tl", "t", "tr" }, { "l", "c", "r" }, { "bl", "b", "br" } }
local NAMES = { tl = "top left", t = "top", tr = "top right", l = "left", c = "centre", r = "right", bl = "bottom left", b = "bottom", br = "bottom right" }

local st: any = nil
local function state(): any
	if not st then
		st = {
			on = ui.state("p05.scale.on", false),
			factor = ui.state("p05.scale.factor", 1),
			anchor = ui.state("p05.scale.anchor", "c"),
			key = "",
		}
	end
	return st
end
M.state = state

local function key_of(ids: { string }): string
	local c = table.clone(ids)
	table.sort(c)
	return table.concat(c, "\1")
end

-- The factor so far for this selection (1 when the selection changed).
function M.factor(ids: { string }): number
	local s = state()
	if s.key ~= key_of(ids) then
		return 1
	end
	return s.factor:get()
end

local function remember(ids: { string }, f: number)
	local s = state()
	s.key = key_of(ids)
	s.factor:set(f)
end

function M.on(): boolean
	return state().on:peek() == true
end

function M.start()
	local s = state()
	s.key = ""
	s.factor:set(1)
	s.on:set(true)
end

function M.stop()
	local s = state()
	s.on:set(false)
	s.key = ""
	s.factor:set(1)
end

-- "2", "200%", "0.5x", "1/2": the factor, or nil.
function M.parse(text: string): number?
	local t = string.lower((string.gsub(text, "%s", "")))
	local pct = string.match(t, "^([%d%.]+)%%$")
	if pct then
		local n = tonumber(pct)
		return if n then n / 100 else nil
	end
	local a, b = string.match(t, "^([%d%.]+)/([%d%.]+)$")
	if a then
		local x, y = tonumber(a), tonumber(b)
		return if x and y and y ~= 0 then x / y else nil
	end
	local n = tonumber((string.gsub(t, "x$", "")))
	return n
end

-- What lane 05's ops say (engine/p05_arrange.luau); the document's other
-- notes (small or low-contrast text) are not about the edit just made.
local OWN_NOTES = {
	"^Scale replaced ", "^Scaled the layers inside ", "is a Component: ", "^Only the first copied layer ",
	"^Replaced Component ", "was turned or flipped: ",
}

-- The first of an edit's notes that lane 05's ops wrote, or nil.
function M.own_note(res: any): string?
	if type(res) ~= "table" or type(res.warnings) ~= "table" then
		return nil
	end
	for _, w in res.warnings do
		local text = tostring(if type(w) == "table" then w.message else w)
		for _, p in OWN_NOTES do
			if string.find(text, p) then
				return text
			end
		end
	end
	return nil
end

local function say_warnings(res: any, label: string?)
	local text = M.own_note(res)
	if text then
		Toast.show({ title = label or "Scale", body = text, tone = "info" })
	end
end
M.say_warnings = say_warnings

-- Scale `ids` to `target` (the factor counted from this selection's start).
function M.scale_to(source: any, ids: { string }, target: number)
	if #ids == 0 or type(target) ~= "number" or target ~= target then
		return
	end
	target = math.clamp(target, M.MIN, M.MAX)
	local now = M.factor(ids)
	if math.abs(target - now) < 1e-4 then
		return
	end
	local rel = target / now
	source.edit({ { op = "scale", ids = ids, factor = rel, anchor = state().anchor:peek() } }, "Scale", {
		done = function(ok: boolean, res: any)
			if ok then
				remember(ids, target)
				say_warnings(res)
			else
				Toast.show({ title = "Scale failed", body = tostring(res), tone = "danger" })
			end
		end,
	})
end

-- After a handle drag sent its own scale edit by `k`.
function M.dragged(ids: { string }, k: number)
	remember(ids, math.clamp(M.factor(ids) * k, M.MIN, M.MAX))
end

-- The selection's box on the board (topmost layers), from the Canvas index.
local function box_of(api: any, ids: { string }): { number }?
	local ix = api and api.index
	local i = ix and ix:get()
	if not i then
		return nil
	end
	local x0, y0, x1, y1 = math.huge, math.huge, -math.huge, -math.huge
	for _, id in ids do
		local n = i.by[id]
		if n then
			local b = n.bounds
			x0, y0 = math.min(x0, b[1]), math.min(y0, b[2])
			x1, y1 = math.max(x1, b[1] + b[3]), math.max(y1, b[2] + b[4])
		end
	end
	if x0 == math.huge then
		return nil
	end
	return { x0, y0, x1 - x0, y1 - y0 }
end
M.box_of = box_of

local function anchor_grid(L: any): any
	local s = state()
	local rows = {}
	for _, row in GRID do
		local r: any = { gap = 2 }
		for _, a in row do
			table.insert(r, ui.button {
				id = `p05-anchor-{a}`,
				label = `Anchor {NAMES[a]}`,
				w = 16, h = 16, p = 0, border = 0, rounded = 4,
				items = "center", justify = "center",
				bg = "#00000000",
				hover = { bg = L.hover },
				on_click = function()
					s.anchor:set(a)
				end,
				ui.div {
					w = function(): number
						return if s.anchor:get() == a then 8 else 4
					end,
					h = function(): number
						return if s.anchor:get() == a then 8 else 4
					end,
					rounded = 4,
					bg = function(): string
						return if s.anchor:get() == a then L.accent else L.faint
					end,
				},
			})
		end
		table.insert(rows, ui.row(r))
	end
	local col: any = { id = "p05-scale-anchor", p = 4, gap = 2, rounded = 6, bg = L.field, shrink = 0 }
	for _, r in rows do
		table.insert(col, r)
	end
	return ui.column(col)
end

local function fmt(f: number): string
	local r = math.floor(f * 100 + 0.5) / 100
	return if r == math.floor(r) then tostring(math.floor(r)) else tostring(r)
end

-- The Scale section under Properties while Scale is on.
function M.section(ctx: any, ids: { string }): any
	local s = state()
	if not s.on:get() or #ids == 0 then
		return nil
	end
	local L, source = ctx.L, ctx.source
	local api = ctx.api()
	local function size(axis: number): number?
		local b = box_of(api, ids)
		return b and b[axis + 2]
	end
	local function set_size(axis: number, v: number)
		local w = size(axis)
		if w and w > 0 and v > 0 then
			M.scale_to(source, ids, M.factor(ids) * v / w)
		end
	end
	local presets = {}
	for _, p in M.PRESETS do
		table.insert(presets, { value = p, label = fmt(p) .. "x", tip = `Scale to {fmt(p)}x` })
	end
	return Kit.section(L, "Scale", {
		Kit.icon_btn(L, { id = "p05-scale-done", icon = "check", label = "Done", on_click = M.stop }),
	}, {
		ui.column {
			id = "p05-scale",
			w_full = true,
			gap = 6,
			Kit.pair(
				Kit.num(L, { id = "p05-scale-w", label = "W", tip = "Width", get = function()
					return size(1)
				end, set = function(v)
					set_size(1, v)
				end, min = 0.01, step = 1 }),
				Kit.num(L, { id = "p05-scale-h", label = "H", tip = "Height", get = function()
					return size(2)
				end, set = function(v)
					set_size(2, v)
				end, min = 0.01, step = 1 })
			),
			ui.row {
				w_full = true,
				gap = 6,
				items = "start",
				ui.column {
					grow = 1,
					min_w = 0,
					gap = 6,
					Kit.field(L, {
						id = "p05-scale-factor",
						icon = "corners",
						tip = "Scale factor",
						unit = "x",
						value = function(): string?
							return fmt(M.factor(ids))
						end,
						commit = function(t: string)
							local f = M.parse(t)
							if f and f > 0 then
								M.scale_to(source, ids, f)
							else
								Toast.show({ title = "Scale", body = "Type a factor such as 2, 50% or 0.5x", tone = "danger" })
							end
						end,
						scrub = function(d: number)
							M.scale_to(source, ids, M.factor(ids) + d * 0.1)
						end,
					}),
					Kit.seg(L, {
						value = function(): any
							return M.factor(ids)
						end,
						options = presets,
						commit = function(v: any)
							M.scale_to(source, ids, v)
						end,
					}),
				},
				anchor_grid(L),
			},
		},
	})
end

return M
