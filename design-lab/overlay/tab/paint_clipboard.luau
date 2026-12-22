--!strict
-- Lane 11: a typed clipboard for paints and effects (the format's fill, stroke and
-- effect list copy and paste), apart from the layers' clipboard.
--
--   copy:  a layer's fills, stroke (its paints, weight and alignment),
--          effects, or all three; or one paint (the paint picker).
--          Variables they use are noted with the value they had.
--   paste: onto every selected layer; fills and effects are added after
--          the layer's own (the file format inserts at the selection; the panel has
--          none), a stroke replaces the stroke's paints and keeps its weight
--          unless it had none; one paint replaces the paint it's pasted on.
--          A variable the target Design has (same name and kind) stays
--          bound; one it lacks becomes the value it had when copied.
--
-- Held in a window state (`design-lab.paint-clip`), so every Design tab of
-- the window shares it and the palette's rows follow it.
local M = {}

export type Kind = "fill" | "stroke" | "effect" | "all" | "paint"
export type Clip = {
	kind: Kind,
	fill: { any }?, -- paints
	stroke: any?, -- { fill = paints, thickness, align, ... }
	effect: { any }?,
	paint: any?,
	refs: { [string]: any }, -- variable name -> its value when copied (a literal)
	from: string?, -- the Design copied from
}

M.LABEL = { fill = "fills", stroke = "stroke", effect = "effects", all = "paints and effects", paint = "paint" }

local ui_ref: any = nil
local st: any = nil
local function UI(): any
	if ui_ref == nil then
		ui_ref = (require :: any)("./pointer").ui
	end
	return ui_ref
end
function M.use_ui(u: any)
	ui_ref = u
	st = nil
end

-- A timer (none where the window has none).
function M.after(ms: number, f: () -> ())
	pcall(function()
		UI().after(ms, f)
	end)
end

local function state(): any
	if st == nil then
		st = UI().state("design-lab.paint-clip", false)
	end
	return st
end

function M.held(): Clip?
	local v = state():peek()
	return if type(v) == "table" then v else nil
end
-- Reactive: in a palette row's `why`, a panel's function.
function M.watch(): Clip?
	local v = state():get()
	return if type(v) == "table" then v else nil
end

local function list_of(f: any): { any }
	if f == nil or f == "__null" then
		return {}
	end
	if type(f) == "table" and f[1] ~= nil then
		return f
	end
	if type(f) == "table" and next(f) == nil then
		return {}
	end
	return { f }
end
M.list_of = list_of

local function pack(list: { any }): any
	if #list == 0 then
		return "__null"
	end
	if #list == 1 and type(list[1]) == "string" then
		return list[1]
	end
	return list
end
M.pack = pack

local function deep(v: any): any
	if type(v) ~= "table" then
		return v
	end
	local out = {}
	for k, x in v do
		out[k] = deep(x)
	end
	return out
end
M.deep = deep

-- Every "$name" a value uses.
local function refs_in(v: any, out: { [string]: boolean })
	if type(v) == "string" then
		if string.sub(v, 1, 1) == "$" and #v > 1 then
			out[string.sub(v, 2)] = true
		end
	elseif type(v) == "table" then
		for _, x in v do
			refs_in(x, out)
		end
	end
end

-- A variable's value as a literal (themes: the first; references followed).
local function literal(tokens: { [string]: any }, name: string, depth: number?): any
	local d = depth or 0
	local t = tokens[name]
	if type(t) ~= "table" or d > 8 then
		return nil
	end
	local val = t.value
	if type(val) == "table" and val[1] ~= nil then
		val = val[1].value
	end
	if type(val) == "string" and string.sub(val, 1, 1) == "$" then
		return literal(tokens, string.sub(val, 2), d + 1)
	end
	return val
end

local function kind_of(tokens: { [string]: any }, name: string): string?
	local t = tokens[name]
	return if type(t) == "table" and type(t.type) == "string" then t.type else nil
end

-- The clip of `kind` from one layer (`node` as the file has it) in a
-- Design whose variables are `tokens` (source.tokens' `tokens`).
function M.capture(kind: Kind, node: any, tokens: { [string]: any }?, from: string?): Clip?
	if type(node) ~= "table" then
		return nil
	end
	local c: Clip = { kind = kind, refs = {}, from = from }
	local any = false
	if kind == "fill" or kind == "all" then
		local l = list_of(node.fill)
		if #l > 0 or kind == "fill" then
			c.fill = deep(l)
			any = any or #l > 0
		end
	end
	if kind == "stroke" or kind == "all" then
		if type(node.stroke) == "table" and node.stroke.fill ~= nil then
			c.stroke = deep(node.stroke)
			any = true
		end
	end
	if kind == "effect" or kind == "all" then
		local l = list_of(node.effect)
		if #l > 0 or kind == "effect" then
			c.effect = deep(l)
			any = any or #l > 0
		end
	end
	if not any then
		return nil
	end
	local names = {}
	refs_in({ c.fill, c.stroke, c.effect }, names)
	for name in names do
		c.refs[name] = { value = literal(tokens or {}, name), type = kind_of(tokens or {}, name) }
	end
	return c
end

-- One paint (the picker's copy).
function M.capture_paint(paint: any, tokens: { [string]: any }?, from: string?): Clip?
	if paint == nil then
		return nil
	end
	local c: Clip = { kind = "paint", paint = deep(paint), refs = {}, from = from }
	local names = {}
	refs_in(c.paint, names)
	for name in names do
		c.refs[name] = { value = literal(tokens or {}, name), type = kind_of(tokens or {}, name) }
	end
	return c
end

-- A copied value for a Design with `tokens`: variables it has (same kind)
-- stay; others become their copied values. Returns the value and how many
-- variables were replaced.
function M.reconcile(v: any, refs: { [string]: any }, tokens: { [string]: any }?): (any, number)
	local tk = tokens or {}
	local n = 0
	local function walk(x: any): any
		if type(x) == "string" then
			if string.sub(x, 1, 1) == "$" and #x > 1 then
				local name = string.sub(x, 2)
				local was = refs[name]
				local here = tk[name]
				if here ~= nil and (was == nil or was.type == nil or kind_of(tk, name) == nil or kind_of(tk, name) == was.type) then
					return x
				end
				if was ~= nil and was.value ~= nil then
					n += 1
					return walk(was.value)
				end
			end
			return x
		elseif type(x) == "table" then
			local out = {}
			for k, y in x do
				out[k] = walk(y)
			end
			return out
		end
		return x
	end
	return walk(v), n
end

-- The update props for pasting `c` onto `node` (nil: nothing to change).
function M.paste_props(c: Clip, node: any, tokens: { [string]: any }?): ({ [string]: any }?, number)
	if type(node) ~= "table" then
		return nil, 0
	end
	local out: { [string]: any } = {}
	local replaced = 0
	local function fix(v: any): any
		local r, n = M.reconcile(v, c.refs, tokens)
		replaced += n
		return r
	end
	local text = node.type == "text"
	if c.fill and #c.fill > 0 then
		local l = table.clone(list_of(node.fill))
		for _, p in fix(c.fill) do
			table.insert(l, p)
		end
		out.fill = pack(l)
	end
	if c.stroke and not text then
		local s = fix(c.stroke)
		if type(node.stroke) == "table" then
			local keep = table.clone(node.stroke)
			keep.fill = s.fill
			for k, v in s do
				if keep[k] == nil then
					keep[k] = v
				end
			end
			out.stroke = keep
		else
			out.stroke = s
		end
	end
	if c.effect and #c.effect > 0 then
		local l = table.clone(list_of(node.effect))
		for _, e in fix(c.effect) do
			table.insert(l, e)
		end
		out.effect = if #l == 0 then "__null" else l
	end
	if next(out) == nil then
		return nil, replaced
	end
	return out, replaced
end

function M.set(c: Clip?)
	state():set(if c then c else false)
end

-- What the clip holds, for a row's label ("2 fills", "Stroke", ...).
function M.describe(c: Clip?): string
	if not c then
		return "Nothing copied"
	end
	local parts = {}
	if c.paint ~= nil then
		table.insert(parts, "1 paint")
	end
	if c.fill and #c.fill > 0 then
		table.insert(parts, if #c.fill == 1 then "1 fill" else `{#c.fill} fills`)
	end
	if c.stroke then
		table.insert(parts, "stroke")
	end
	if c.effect and #c.effect > 0 then
		table.insert(parts, if #c.effect == 1 then "1 effect" else `{#c.effect} effects`)
	end
	return table.concat(parts, ", ")
end

-- Does the clip have something for `kind`?
function M.has(c: Clip?, kind: Kind): boolean
	if not c then
		return false
	end
	if kind == "fill" then
		return c.fill ~= nil and #c.fill > 0
	elseif kind == "stroke" then
		return c.stroke ~= nil
	elseif kind == "effect" then
		return c.effect ~= nil and #c.effect > 0
	elseif kind == "paint" then
		return c.paint ~= nil or (c.fill ~= nil and #c.fill > 0) or (c.stroke ~= nil and c.stroke.fill ~= nil)
	end
	return M.has(c, "fill") or M.has(c, "stroke") or M.has(c, "effect")
end

-- Only the part of a clip for `kind` (Paste fills from an "all" clip).
function M.only(c: Clip, kind: Kind): Clip
	if kind == "all" then
		return c
	end
	return {
		kind = kind,
		fill = if kind == "fill" then c.fill else nil,
		stroke = if kind == "stroke" then c.stroke else nil,
		effect = if kind == "effect" then c.effect else nil,
		refs = c.refs,
		from = c.from,
	}
end

-- One paint to paste in a picker: the copied paint, or the first fill or
-- the stroke's first paint.
function M.one_paint(c: Clip?, tokens: { [string]: any }?): any?
	if not c then
		return nil
	end
	local p = c.paint
	if p == nil and c.fill and #c.fill > 0 then
		p = c.fill[1]
	end
	if p == nil and c.stroke then
		p = list_of(c.stroke.fill)[1]
	end
	if p == nil then
		return nil
	end
	local r = M.reconcile(p, c.refs, tokens)
	return r
end

return M
