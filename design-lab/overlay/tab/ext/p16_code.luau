--!nonstrict
-- Lane 16 window side: script nodes in Properties, the palette and the
-- context menu. Every change is one `edit` call (one undo step) with the
-- `code` op (engine/code_ops.luau).
local ui = require("../pointer").ui

local STARTER_JS = [[/**
 * @schema 2.11
 * @input rows: number(min=1, max=40) = 6
 * @input columns: number(min=1, max=40) = 8
 * @input gap: number(min=0, max=40) = 6
 * @input color: color = #3B82F6
 * @input shape: enum("rectangle", "ellipse") = "rectangle"
 */
const { rows, columns, gap, color, shape } = pencil.input;
const w = (pencil.width - gap * (columns - 1)) / columns;
const h = (pencil.height - gap * (rows - 1)) / rows;
const nodes = [];
for (let r = 0; r < rows; r++) {
  for (let c = 0; c < columns; c++) {
    nodes.push({
      type: shape,
      name: `Cell ${r + 1}.${c + 1}`,
      x: c * (w + gap),
      y: r * (h + gap),
      width: w,
      height: h,
      fill: color,
      opacity: 0.35 + 0.65 * Math.random(),
    });
  }
}
return nodes;
]]

local STARTER_LUAU = [==[--[[
@schema 2.11
@input rings: number(min=1, max=40) = 8
@input stroke: number(min=0.5, max=12) = 2
@input color: color = #F97316
]]
local w, h = pencil.width, pencil.height
local input = pencil.input
local nodes = {}
local cx, cy = w / 2, h / 2
local step = math.min(w, h) / 2 / input.rings
for i = 1, input.rings do
	local r = i * step
	table.insert(nodes, {
		type = "ellipse", name = "Ring " .. i,
		x = cx - r, y = cy - r, width = 2 * r, height = 2 * r,
		stroke = { thickness = input.stroke, fill = input.color, align = "center" },
	})
end
return nodes
]==]

local M = { id = "16-code" }

local function short_time(at)
	if type(at) ~= "number" then return "" end
	return os.date("%b %d %H:%M", at)
end

local function fmt(v)
	if type(v) == "number" then
		if v == math.floor(v) and math.abs(v) < 1e15 then return string.format("%d", v) end
		return (string.gsub(string.format("%.4f", v), "%.?0+$", ""))
	end
	if v == nil then return "" end
	return tostring(v)
end

-- The selected script node (or converted frame) info, fetched as Properties does.
-- What the panel keeps of a reply, in plain values only. UI state refuses
-- userdata, and a reply can carry some: a JSON null (null metadata, an unset
-- fill, an unset input) arrives as userdata. Frozen replies are copied too.
local function plain(v, depth)
	local t = type(v)
	if t == "string" or t == "number" or t == "boolean" then return v end
	if t ~= "table" or depth > 8 then return nil end
	local out, n = {}, 0
	for k, x in v do
		n += 1
		if n > 2000 then break end
		local kt = type(k)
		if kt == "string" or kt == "number" then
			local px = plain(x, depth + 1)
			if px ~= nil then out[k] = px end
		end
	end
	return out
end
M._plain = function(v) return plain(v, 0) end

local function summary(node, id)
	if type(node) ~= "table" then return nil end
	return {
		id = id,
		type = if type(node.type) == "string" then node.type else nil,
		name = if type(node.name) == "string" then node.name else nil,
		code = if type(node.code) == "table" then plain(node.code, 0) else nil,
		codeFrom = if type(node.codeFrom) == "table" then plain(node.codeFrom, 0) else nil,
	}
end

local function one(ctx, ids, done)
	if #ids ~= 1 then
		done(nil)
		return
	end
	local id = ids[1]
	ctx.source.node(id, function(info)
		if not info or type(info.node) ~= "table" then
			done(nil)
			return
		end
		done(summary(info.node, id))
	end)
end

local function run(ctx, id, action, extra, label)
	local op = { op = "code", action = action, id = id }
	for k, v in (extra or {}) do op[k] = v end
	ctx.edit({ op }, label)
end

-- A small menu (props.luau's dropdown look).
local function dropdown(ctx, o)
	local L, Kit, Look = ctx.L, ctx.Kit, ctx.Look
	local open = ui.use_state(false)
	local anchor = {
		id = o.id, label = o.label, w_full = true, h = 28, pl = 8, pr = 8, gap = 6, rounded = 8, border = 0,
		bg = L.field, hover = { bg = L.field_active }, focus = { outline = 0 }, items = "center", on_click = ui.toggle(open),
	}
	table.insert(anchor, ui.text { o.value, text_size = 12, color = L.fg, font = Look.UI, grow = 1, truncate = true, min_w = 0 })
	table.insert(anchor, ui.div { shrink = 0, color = L.faint, Kit.icon("chevDown", 13) })
	local mp = { open = open, label = o.label, anchor = ui.button(anchor) }
	for _, it in o.items do
		table.insert(mp, Kit.menu_item(L, { label = it.label, checked = it.checked, on_click = it.on_click }))
	end
	for k, v in Kit.pop_style(L) do mp[k] = v end
	mp.w = o.menu_w or 200
	return ui.menu(mp)
end

-- The menu to bind a parameter to a variable of its kind.
local KINDS = { number = { number = true }, color = { color = true }, string = { string = true }, boolean = { boolean = true }, enum = { string = true }, ref = { string = true } }

local function bind_menu(ctx, p, value, tokens, commit)
	local L, Kit = ctx.L, ctx.Kit
	local open = ui.use_state(false)
	local bound = type(value) == "string" and string.sub(value, 1, 1) == "$"
	local mp = {
		open = open, label = "Bind " .. p.name .. " to a variable",
		anchor = Kit.icon_btn(L, { icon = "link", label = (if bound then "Bound to " .. value else "Bind " .. p.name .. " to a variable"), on = bound, on_click = ui.toggle(open) }),
	}
	local names = {}
	for _, row in (tokens or {}) do
		if type(row) == "table" and type(row.name) == "string" and (KINDS[p.type] or {})[row.type] then
			table.insert(names, row.name)
		end
	end
	if bound then
		table.insert(mp, Kit.menu_item(L, { label = "Unbind", on_click = function() commit(nil) end }))
	end
	for i, name in names do
		if i > 40 then break end
		table.insert(mp, Kit.menu_item(L, { label = name, checked = value == "$" .. name, on_click = function() commit("$" .. name) end }))
	end
	if #names == 0 then
		table.insert(mp, Kit.menu_item(L, { label = "No matching variables", disabled = true, on_click = function() end }))
	end
	for k, v in Kit.pop_style(L) do mp[k] = v end
	mp.w = 220
	return ui.menu(mp)
end

local function param_row(ctx, node, p, tokens)
	local L, Kit = ctx.L, ctx.Kit
	local c = node.code
	local inputs = c.inputs or {}
	local raw = inputs[p.name]
	local value = if raw == nil then p.default else raw
	local bound = type(raw) == "string" and string.sub(raw, 1, 1) == "$"
	local function commit(v)
		if v == nil then
			run(ctx, node.id, "inputs", { unset = { p.name } }, "Change " .. p.name)
		else
			run(ctx, node.id, "inputs", { inputs = { [p.name] = v } }, "Change " .. p.name)
		end
	end
	local label = ui.div { w = 76, shrink = 0, min_w = 0, Kit.text(L, p.name, { color = L.muted, truncate = true }) }
	local control
	if bound then
		control = Kit.field(L, { id = "code-in-" .. p.name, value = function() return raw end, commit = function(t)
			if t == "" then commit(nil) else commit(t) end
		end, mono = true, fg = L.accent })
	elseif p.type == "number" then
		control = Kit.num(L, { id = "code-in-" .. p.name, tip = p.name, get = function() return tonumber(value) end, set = function(n) commit(n) end, min = p.min, max = p.max, step = p.step })
	elseif p.type == "boolean" then
		control = ui.div {
			id = "code-in-" .. p.name, w_full = true,
			Kit.seg(L, { value = function() return value == true end, options = { { value = false, label = "Off" }, { value = true, label = "On" } }, commit = function(on) commit(on) end }),
		}
	elseif p.type == "enum" then
		local items = {}
		for _, opt in p.options or {} do
			table.insert(items, { label = opt, checked = opt == value, on_click = function() commit(opt) end })
		end
		control = ui.component(function()
			return dropdown(ctx, { id = "code-in-" .. p.name, label = p.name, value = function() return tostring(value) end, items = items, menu_w = 180 })
		end)({})
	elseif p.type == "color" then
		control = Kit.field(L, {
			id = "code-in-" .. p.name, tip = p.name, value = function() return tostring(value) end, mono = true,
			leading = ui.div { pl = 6, pr = 2, Kit.swatch(L, function() return if type(value) == "string" then value else "#000000" end) },
			commit = function(t)
				t = string.gsub(t, "%s", "")
				if not string.match(t, "^#") then t = "#" .. t end
				if string.match(t, "^#%x%x%x$") or string.match(t, "^#%x%x%x%x%x%x$") or string.match(t, "^#%x%x%x%x%x%x%x%x$") then
					commit(string.upper(t))
				else
					ctx.toast("Not a colour", "Use #RGB, #RRGGBB or #RRGGBBAA.", "danger")
				end
			end,
		})
	else
		control = Kit.field(L, { id = "code-in-" .. p.name, tip = p.name, value = function() return fmt(value) end, mono = p.type == "ref", commit = function(t) commit(t) end, placeholder = if p.type == "ref" then "Layer id" else nil })
	end
	local row = { w_full = true, h = 28, gap = 6, items = "center", label, ui.div { grow = 1, min_w = 0, control } }
	if p.type ~= "ref" then
		table.insert(row, ui.component(function()
			return bind_menu(ctx, p, raw, tokens, commit)
		end)({}))
	end
	return ui.row(row)
end

local function editor(ctx, node, close)
	local L, Kit, Look = ctx.L, ctx.Kit, ctx.Look
	local c = node.code
	local text = ui.use_state(c.source or "")
	local big = c.source == nil
	return ui.column {
		id = "code-source", w_full = true, gap = 6,
		ui.textarea {
			id = "code-source-text", label = "Script source", w_full = true, h = 220,
			value = function() return text:get() end,
			on_change = function(t) text:set(t) end,
			on_key = function(k)
				if k.key == "Enter" and k.cmd then
					run(ctx, node.id, "write", { text = text:peek() }, "Edit script")
					return true
				elseif k.key == "Escape" then
					close()
					return true
				end
				return nil
			end,
			wrap = false, px = 8, py = 6, rounded = 8, border = 0, bg = L.field,
			focus = { outline = 1, outline_color = L.accent, bg = L.field_active },
			text_size = 11, font = Look.FIELD, color = L.val,
		},
		if big then Kit.text(L, "This file is over 64 KiB. Edit it with an agent (EditAsset).", { size = 12, color = L.muted }) else ui.div { h = 0 },
		ui.row {
			w_full = true, gap = 6,
			Kit.button(L, { id = "code-source-save", label = "Save and run", icon = "play", kind = "primary", grow = 1, disabled = big, on_click = function()
				run(ctx, node.id, "write", { text = text:peek() }, "Edit script")
			end }),
			Kit.button(L, { id = "code-source-close", label = "Close", grow = 1, on_click = close }),
		},
	}
end

local function script_section(ctx, node)
	local L, Kit = ctx.L, ctx.Kit
	local c = node.code
	local editing = ui.use_state(false)
	local tokens = ui.use_state(nil)
	ui.effect(function()
		if ctx.source.tokens then
			ctx.source.tokens(function(t) tokens:set(if type(t) == "table" and type(t.rows) == "table" then plain(t.rows, 0) else {}) end)
		end
	end)
	local body = {}
	table.insert(body, Kit.field(L, {
		id = "code-file", tip = "Script file", icon = "code", mono = true, value = function() return c.uri or "" end,
		commit = function(t)
			if t ~= c.uri then run(ctx, node.id, "file", { uri = t }, "Script file") end
		end,
	}))
	if c.held then
		-- a program nobody approved (an import, a paste, a file changed
		-- outside the editor) runs only when the person asks, and only the
		-- exact text shown here (its digest goes with the request)
		table.insert(body, ui.row {
			id = "code-held", w_full = true, h = 28, gap = 6, items = "center",
			ui.div { shrink = 0, color = L.muted, Kit.icon("alert", 14) },
			Kit.text(L, "Not run yet", { size = 12, color = L.muted, grow = 1, truncate = true }),
		})
		table.insert(body, ui.row {
			w_full = true, gap = 6,
			Kit.button(L, { id = "code-review", label = "Review", icon = "braces", grow = 1, on_click = function()
				editing:set(true)
			end }),
			Kit.button(L, { id = "code-run", label = "Run", icon = "play", kind = "primary", grow = 1, on_click = function()
				run(ctx, node.id, "rerun", { digest = c.review }, "Run script")
			end }),
		})
	elseif type(c.error) == "table" then
		table.insert(body, ui.row {
			id = "code-error", w_full = true, gap = 6, items = "start",
			ui.div { pt = 1, color = L.danger, Kit.icon("alert", 14) },
			ui.column {
				grow = 1, min_w = 0, gap = 2,
				Kit.text(L, c.error.title or "Script error", { weight = 600, color = L.danger, truncate = true }),
				if c.error.description then ui.text { string.sub(c.error.description, 1, 300), text_size = 12, color = L.muted, wrap = true, font = ctx.Look.UI, w_full = true } else ui.div { h = 0 },
			},
		})
	elseif type(c.ran) == "table" then
		local parts = { `{c.ran.nodes or 0} layers`, `{c.ran.ms or 0} ms` }
		if c.stale then table.insert(parts, "pending") end
		table.insert(body, ui.row {
			id = "code-status", w_full = true, gap = 6, items = "center",
			Kit.text(L, table.concat(parts, "   "), { size = 12, color = L.muted, grow = 1, truncate = true }),
		})
	end
	for _, p in (c.params or {}) do
		table.insert(body, param_row(ctx, node, p, tokens:get()))
	end
	if editing:get() then
		table.insert(body, ui.component(function()
			return editor(ctx, node, function() editing:set(false) end)
		end)({}))
	end
	local history = c.history or {}
	local actions = {
		Kit.icon_btn(L, { id = "code-rerun", icon = "refresh", label = "Run again", on_click = function()
			run(ctx, node.id, "rerun", if c.held then { digest = c.review } else nil, "Run script")
		end }),
		Kit.icon_btn(L, { id = "code-edit", icon = "braces", label = "Edit source", on = function() return editing:get() end, on_click = function()
			editing:set(not editing:peek())
		end }),
	}
	if #history > 0 then
		table.insert(actions, ui.component(function()
			local open = ui.use_state(false)
			local mp = { open = open, label = "Earlier inputs", anchor = Kit.icon_btn(L, { id = "code-history", icon = "history", label = "Earlier inputs", on_click = ui.toggle(open) }) }
			for i, h in history do
				local keys = {}
				for k, v in (h.inputs or {}) do table.insert(keys, k .. " " .. fmt(v)) end
				table.sort(keys)
				local summary = table.concat(keys, ", ")
				if summary == "" then summary = "Defaults" end
				table.insert(mp, Kit.menu_item(L, { label = string.sub(summary, 1, 60), shortcut = short_time(h.at), on_click = function()
					run(ctx, node.id, "history", { index = i }, "Restore inputs")
				end }))
			end
			for k, v in Kit.pop_style(L) do mp[k] = v end
			mp.w = 280
			return ui.menu(mp)
		end)({}))
	end
	table.insert(body, ui.row {
		w_full = true, gap = 6,
		Kit.button(L, { id = "code-detach", label = "Convert to layers", icon = "layers", grow = 1, on_click = function()
			run(ctx, node.id, "detach", nil, "Convert to layers")
		end }),
		Kit.icon_btn(L, { id = "code-copy", icon = "copy", label = "Editable copy beside it", on_click = function()
			run(ctx, node.id, "copy", nil, "Editable copy")
		end }),
	})
	return ui.column { id = "code-panel", w_full = true, Kit.section(L, "Script", actions, body) }
end

local function converted_section(ctx, node)
	local L, Kit = ctx.L, ctx.Kit
	local from = node.codeFrom
	return ui.column {
		id = "code-converted", w_full = true,
		Kit.section(L, "Generated layers", nil, {
			Kit.field(L, { tip = "Script file", icon = "code", mono = true, read_only = true, value = function() return from.uri or "" end, commit = function() end }),
			Kit.button(L, { id = "code-restore", label = "Make live again", icon = "refresh", on_click = function()
				run(ctx, node.id, "restore", nil, "Make script live")
			end }),
		}),
	}
end

function M.inspector(ctx, ids)
	if #ids ~= 1 then return nil end
	return ui.component(function()
		local node = ui.use_state(nil)
		local asked = 0
		ui.effect(function()
			local _ = ctx.source.roots and ctx.source.roots:get()
			asked += 1
			local mine = asked
			one(ctx, ids, function(n)
				if mine == asked then node:set(n) end
			end)
		end)
		local n = node:get()
		if not n then return ui.div { h = 0 } end
		if type(n.code) == "table" then return script_section(ctx, n) end
		if type(n.codeFrom) == "table" then return converted_section(ctx, n) end
		return ui.div { h = 0 }
	end)({})
end

local function insert(ctx, lang)
	local ids = ctx.selection()
	local function go(info)
		local op = {
			op = "code", action = "create",
			uri = if lang == "luau" then "scripts/rings.luau" else "scripts/grid.js",
			source = if lang == "luau" then STARTER_LUAU else STARTER_JS,
			width = 480, height = 320, x = 0, y = 0,
		}
		if info and info.type == "frame" and type(info.code) ~= "table" then
			op.parent = info.id
			op.x, op.y = 24, 24
		end
		ctx.edit({ op }, "Insert script")
	end
	if #ids == 1 then
		ctx.source.node(ids[1], function(info)
			local n = info and info.node
			if type(n) == "table" then
				n = table.clone(n)
				n.id = ids[1]
			end
			go(n)
		end)
	else
		go(nil)
	end
end

-- The selected script node, synchronously from the last fetch (palette rows
-- are built per open).
local last = { id = nil, kind = nil }
local function remember(ctx)
	local ids = ctx.selection()
	if #ids ~= 1 then
		last.id, last.kind = nil, nil
		return
	end
	-- (asked again each time: the same layer may have been converted since)
	local want = ids[1]
	if last.id ~= want then last.id, last.kind = want, nil end
	ctx.source.node(want, function(info)
		if last.id ~= want then return end
		local n = info and info.node
		last.kind = if n and type(n.code) == "table" then "script" elseif n and type(n.codeFrom) == "table" then "converted" else "other"
	end)
end

function M.actions(ctx, add)
	remember(ctx)
	add({ section = "Insert", label = "Insert script node (JavaScript)", icon = "code", run = function() insert(ctx, "js") end })
	add({ section = "Insert", label = "Insert script node (Luau)", icon = "code", run = function() insert(ctx, "luau") end })
	local function need(kind)
		return function()
			if last.kind ~= kind then return if kind == "script" then "Select a script node" else "Select converted script layers" end
			return nil
		end
	end
	add({ section = "Edit", label = "Run script again", icon = "refresh", why = need("script"), run = function()
		run(ctx, last.id, "rerun", nil, "Run script")
	end })
	add({ section = "Edit", label = "Convert script to layers", icon = "layers", why = need("script"), run = function()
		run(ctx, last.id, "detach", nil, "Convert to layers")
	end })
	add({ section = "Edit", label = "Editable copy of script layers", icon = "copy", why = need("script"), run = function()
		run(ctx, last.id, "copy", nil, "Editable copy")
	end })
	add({ section = "Edit", label = "Make script layers live again", icon = "refresh", why = need("converted"), run = function()
		run(ctx, last.id, "restore", nil, "Make script live")
	end })
end

function M.context_menu(ctx, ids, add, sep)
	remember(ctx)
	if #ids ~= 1 or last.id ~= ids[1] then return end
	if last.kind == "script" then
		sep()
		add("Run script again", nil, function() run(ctx, ids[1], "rerun", nil, "Run script") end)
		add("Convert to layers", nil, function() run(ctx, ids[1], "detach", nil, "Convert to layers") end)
		add("Editable copy", nil, function() run(ctx, ids[1], "copy", nil, "Editable copy") end)
	elseif last.kind == "converted" then
		sep()
		add("Make script live again", nil, function() run(ctx, ids[1], "restore", nil, "Make script live") end)
	end
end

M.STARTER_JS = STARTER_JS
M.STARTER_LUAU = STARTER_LUAU
return M
