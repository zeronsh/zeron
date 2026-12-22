--!strict
-- Lane 11 (Gradients): copy and paste of paints and effects, and the keys
-- of the board's gradient and mesh handles.
--
--   Palette (Paint): Copy / Paste fills, stroke, effects, and paints and
--   effects together (Ctrl Alt C, Ctrl Alt V).
--   Right-click on a selection: Copy paints and effects, Paste paints and
--   effects (the latter once something is copied).
--   Delete or Backspace with a gradient stop picked on the board removes
--   it; Escape clears picked mesh points.
local Clip = require("../paint_clipboard")
local Handles = require("../paint_handles")

local KINDS = {
	{ kind = "fill", one = "fills", title = "Fills" },
	{ kind = "stroke", one = "stroke", title = "Stroke" },
	{ kind = "effect", one = "effects", title = "Effects" },
}

-- The layer as the panel shows it: an Instance with its Component's values
-- where it doesn't set its own.
local function node_of(info: any): any?
	if type(info) ~= "table" or type(info.node) ~= "table" then
		return nil
	end
	local n = table.clone(info.node)
	if n.type == "instance" and type(info.resolved) == "table" then
		for _, k in { "fill", "stroke", "effect" } do
			if n[k] == nil then
				n[k] = info.resolved[k]
			end
		end
	end
	return n
end

-- The Design's variables (or none, if they don't come in time).
local function with_tokens(ctx: any, go: (tokens: { [string]: any }) -> ())
	local src = ctx.source
	if not src or type(src.tokens) ~= "function" then
		go({})
		return
	end
	local done = false
	local function once(t: any)
		if done then
			return
		end
		done = true
		go(if type(t) == "table" and type(t.tokens) == "table" then t.tokens else {})
	end
	local ok = pcall(src.tokens, once)
	if not ok then
		once(nil)
		return
	end
	Clip.after(1500, function()
		once(nil)
	end)
end

-- The selected layers' nodes, in selection order.
local function with_nodes(ctx: any, ids: { string }, go: (nodes: { any }) -> ())
	local src = ctx.source
	if not src or type(src.node) ~= "function" or #ids == 0 then
		go({})
		return
	end
	local got: { any } = {}
	local left = #ids
	for i, id in ids do
		src.node(id, function(info: any?)
			local n = node_of(info)
			if n then
				n.id = id
				got[i] = n
			end
			left -= 1
			if left == 0 then
				local out = {}
				for k = 1, #ids do
					if got[k] then
						table.insert(out, got[k])
					end
				end
				go(out)
			end
		end)
	end
end

local M = { id = "11-gradients" }

function M.copy(ctx: any, kind: Clip.Kind, ids: { string }?)
	local sel = ids or ctx.selection()
	if #sel == 0 then
		ctx.toast("Select a layer to copy from")
		return
	end
	with_nodes(ctx, { sel[1] }, function(nodes: { any })
		if #nodes == 0 then
			ctx.toast("Couldn't read the layer")
			return
		end
		with_tokens(ctx, function(tokens)
			local c = Clip.capture(kind, nodes[1], tokens, ctx.source and ctx.source.did)
			if not c then
				ctx.toast(`No {Clip.LABEL[kind]} to copy`)
				return
			end
			Clip.set(c)
			ctx.toast(`Copied {Clip.describe(c)}`)
		end)
	end)
end

function M.paste(ctx: any, kind: Clip.Kind, ids: { string }?)
	local held = Clip.held()
	if not Clip.has(held, kind) then
		ctx.toast(`No {Clip.LABEL[kind]} copied`)
		return
	end
	local c = Clip.only(held :: any, kind)
	local sel = ids or ctx.selection()
	if #sel == 0 then
		ctx.toast("Select layers to paste onto")
		return
	end
	with_nodes(ctx, sel, function(nodes: { any })
		with_tokens(ctx, function(tokens)
			local ops = {}
			local replaced = 0
			for _, n in nodes do
				local props, r = Clip.paste_props(c, n, tokens)
				if props then
					table.insert(ops, { op = "update", id = n.id, props = props })
					replaced = math.max(replaced, r)
				end
			end
			if #ops == 0 then
				ctx.toast(`Nothing to paste {Clip.LABEL[kind]} onto`)
				return
			end
			ctx.edit(ops, `Paste {Clip.LABEL[kind]}`)
			if replaced > 0 then
				ctx.toast(`Pasted {Clip.describe(c)}`, if replaced == 1 then "1 variable this Design lacks became its value" else `{replaced} variables this Design lacks became their values`)
			end
		end)
	end)
end

function M.actions(ctx: any, add: (a: any) -> ())
	local function none(): string?
		return if #ctx.selection() == 0 then "Nothing selected" else nil
	end
	for _, k in KINDS do
		add({
			section = "Paint",
			label = `Copy {k.one}`,
			icon = "copy",
			why = none,
			run = function()
				M.copy(ctx, k.kind)
			end,
		})
		add({
			section = "Paint",
			label = `Paste {k.one}`,
			icon = "copy",
			why = function(): string?
				if not Clip.has(Clip.watch(), k.kind) then
					return `No {k.one} copied`
				end
				return none()
			end,
			run = function()
				M.paste(ctx, k.kind)
			end,
		})
	end
	add({
		section = "Paint",
		label = "Copy paints and effects",
		icon = "copy",
		keys = { "Ctrl", "Alt", "C" },
		why = none,
		run = function()
			M.copy(ctx, "all")
		end,
	})
	add({
		section = "Paint",
		label = "Paste paints and effects",
		icon = "copy",
		keys = { "Ctrl", "Alt", "V" },
		why = function(): string?
			if not Clip.has(Clip.watch(), "all") then
				return "Nothing copied"
			end
			return none()
		end,
		run = function()
			M.paste(ctx, "all")
		end,
	})
end

function M.context_menu(ctx: any, ids: { string }, add: any, sep: any)
	if #ids == 0 then
		return
	end
	sep()
	add("Copy paints and effects", "Ctrl Alt C", function()
		M.copy(ctx, "all", ids)
	end)
	add("Paste paints and effects", "Ctrl Alt V", function()
		M.paste(ctx, "all", ids)
	end, { disabled = not Clip.has(Clip.held(), "all") })
end

function M.key(ctx: any, k: any): boolean
	if type(k) ~= "table" or k.editing then
		return false
	end
	local key = k.key
	if k.cmd and k.alt and not k.shift and (key == "c" or key == "C") then
		M.copy(ctx, "all")
		return true
	end
	if k.cmd and k.alt and not k.shift and (key == "v" or key == "V") then
		M.paste(ctx, "all")
		return true
	end
	if not k.cmd and not k.alt then
		return Handles.key(k)
	end
	return false
end

-- (tests)
M._node_of = node_of

return M
