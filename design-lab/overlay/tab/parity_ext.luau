--!strict
-- Editor extension points for the Pen parity lanes (contract: reports/CONTRACT-01.md).
--
-- A lane ships tab/ext/pNN_<name>.luau (design-lab/overlay/tab/ext/) that
-- returns a table with any of:
--   id: string                                  "05-selection"
--   actions(ctx, add)                           Command palette rows
--   context_menu(ctx, ids, add, sep)            right-click rows on a selection or the empty canvas
--   key(ctx, k): boolean?                       editor keys before the canvas (true = handled)
--   inspector(ctx, ids): Node?                  a section under Properties for this selection
-- The build writes tab/parity_ext_index.luau listing every module in order.
-- Each call runs protected: a failing extension is reported once and skipped,
-- the editor keeps working.
local ui = require("./pointer").ui
local Kit = require("./kit")
local Look = require("./look")

local M = {}

local SECTIONS = {
	Edit = true, Select = true, Arrange = true, Insert = true, Text = true, Paint = true,
	Components = true, Pages = true, View = true, Prototype = true, Export = true,
	Agent = true, Review = true, ["Design Lab"] = true, Tools = true, Help = true,
}
M.SECTIONS = SECTIONS

local loaded: { any }? = nil
local reported: { [string]: boolean } = {}
M.errors = {} :: { string }

local function report(id: string, what: string, err: any)
	local key = id .. "/" .. what
	if reported[key] then
		return
	end
	reported[key] = true
	local msg = `Design Lab extension {id} ({what}): {tostring(err)}`
	table.insert(M.errors, msg)
	print(msg)
end

function M.list(): { any }
	if loaded then
		return loaded
	end
	local out = {}
	local ok, index = pcall(function() return require("./parity_ext_index") end)
	if ok and type(index) == "table" then
		for i, ext in index do
			if type(ext) == "table" then
				ext.id = if type(ext.id) == "string" then ext.id else `ext{i}`
				table.insert(out, ext)
			end
		end
	elseif not ok then
		report("index", "load", index)
	end
	loaded = out
	return out
end

-- Tests replace the registry.
function M._set(list: { any }?)
	loaded = list
	reported = {}
	M.errors = {}
end

local function call(ext: any, what: string, ...): (boolean, any)
	local fn = ext[what]
	if type(fn) ~= "function" then
		return false, nil
	end
	local ok, res = pcall(fn, ...)
	if not ok then
		report(ext.id, what, res)
		return false, nil
	end
	return true, res
end

-- Palette rows: { section, label, run, icon?, keys?, why? }.
function M.actions(ctx: any, acts: { any })
	for _, ext in M.list() do
		call(ext, "actions", ctx, function(a: any)
			assert(type(a) == "table" and type(a.label) == "string" and type(a.run) == "function", "an action needs label and run")
			local section = if type(a.section) == "string" and SECTIONS[a.section] then a.section else "Design Lab"
			local run = a.run
			table.insert(acts, {
				section = section,
				label = a.label,
				icon = a.icon or "palette",
				keys = a.keys,
				why = a.why,
				run = function()
					local ok, err = pcall(run)
					if not ok then
						report(ext.id, a.label, err)
						if ctx.toast then
							ctx.toast(`{a.label} failed`)
						end
					end
				end,
			})
		end)
	end
end

-- Context menu rows appended after the built-in groups, behind one separator.
function M.context_menu(ctx: any, ids: { string }, items: { Node })
	local rows: { Node } = {}
	local function add(label: string, shortcut: string?, fn: () -> (), o: { disabled: boolean?, danger: boolean?, checked: boolean? }?)
		table.insert(rows, Kit.menu_item(ctx.L, {
			label = label, shortcut = shortcut, disabled = o and o.disabled, danger = o and o.danger, checked = o and o.checked,
			on_click = function()
				local ok, err = pcall(fn)
				if not ok and ctx.toast then
					ctx.toast(`{label} failed: {tostring(err)}`)
				end
			end,
		}))
	end
	local function sep()
		if #rows > 0 then
			table.insert(rows, Kit.menu_sep(ctx.L))
		end
	end
	for _, ext in M.list() do
		call(ext, "context_menu", ctx, ids, add, sep)
	end
	if #rows > 0 then
		table.insert(items, Kit.menu_sep(ctx.L))
		for _, r in rows do
			table.insert(items, r)
		end
	end
end

function M.key(ctx: any, k: any): boolean?
	for _, ext in M.list() do
		local ok, handled = call(ext, "key", ctx, k)
		if ok and handled then
			return true
		end
	end
	return nil
end

-- The shortcuts sheet: the built-in groups plus one "Extensions" group with
-- every extension action that has keys and every row an extension lists in
-- `shortcuts = { {section, label, keys} }` (for keys handled in `key`).
-- Combos already in the sheet are reported once as clashes.
local function combo(keys: { string }): string
	local parts = table.clone(keys)
	for i, k in parts do
		parts[i] = string.lower(k)
	end
	table.sort(parts)
	return table.concat(parts, "+")
end

-- Two labels name the same command when they share a word of four letters or
-- more (a toggle's "Hide pixel grid" and the sheet's "Pixel grid").
local function same_command(a: string, b: string): boolean
	local words = {}
	for w in string.gmatch(string.lower(a), "%a+") do
		if #w >= 4 then
			words[w] = true
		end
	end
	for w in string.gmatch(string.lower(b), "%a+") do
		if #w >= 4 and words[w] then
			return true
		end
	end
	return false
end

function M.shortcuts(ctx: any, groups: { any }): { any }
	local taken: { [string]: string } = {}
	for _, g in groups do
		for _, sec in g.sections or {} do
			for _, r in sec.rows or {} do
				if r.keys and #r.keys > 0 then
					taken[combo(r.keys)] = r.label
				end
			end
		end
	end
	local rows: { [string]: { any } } = {}
	local order: { string } = {}
	local function add(section: string, label: string, keys: any, id: string)
		if type(keys) ~= "table" or #keys == 0 or type(label) ~= "string" then
			return
		end
		local c = combo(keys)
		local had = taken[c]
		if had and had ~= label then
			if same_command(had, label) then
				return -- already in the sheet under its own name ("Pixel grid" for "Hide pixel grid")
			end
			report(id, "shortcut", `{label} reuses {table.concat(keys, "+")} of {had}`)
		elseif had then
			return
		end
		taken[c] = label
		if not rows[section] then
			rows[section] = {}
			table.insert(order, section)
		end
		table.insert(rows[section], { label = label, keys = keys })
	end
	for _, ext in M.list() do
		call(ext, "actions", ctx, function(a: any)
			if type(a) == "table" and a.keys then
				add(if SECTIONS[a.section or ""] then a.section else "Design Lab", a.label, a.keys, ext.id)
			end
		end)
		if type(ext.shortcuts) == "table" then
			for _, s in ext.shortcuts do
				add(if SECTIONS[s.section or ""] then s.section else "Design Lab", s.label, s.keys, ext.id)
			end
		end
	end
	if #order == 0 then
		return groups
	end
	local out = table.clone(groups)
	local sections = {}
	for _, name in order do
		table.insert(sections, { title = name, rows = rows[name] })
	end
	table.insert(out, { name = "Extensions", sections = sections })
	return out
end

-- The inspector sections for the current selection, on the Design tab only
-- (the shell places them around Props). `where`: "top" calls each extension's
-- inspector_top (selection-specific controls before Props), "bottom" (the
-- default) its inspector (after Props).
function M.inspector(ctx: any, where: string?): Node
	local slot = if where == "top" then "top" else "bottom"
	local fn = if slot == "top" then "inspector_top" else "inspector"
	local id = if slot == "top" then "parity-inspector-top" else "parity-inspector"
	return ui.component(function(): Node
		local ids = ctx.source.selection:get() or {}
		local nodes: { Node } = {}
		for _, ext in M.list() do
			local ok, node = call(ext, fn, ctx, ids)
			if ok and node then
				table.insert(nodes, node)
			end
		end
		if #nodes == 0 then
			return ui.div { id = id, w_full = true, h = 0 }
		end
		local col: any = { id = id, w_full = true, shrink = 0, font = Look.UI }
		for _, n in nodes do
			table.insert(col, n)
		end
		return ui.column(col)
	end)({})
end

return M
