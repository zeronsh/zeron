--!nonstrict
-- Lane 06, editor controls (reports/06.md): palette rows, keys, context menu
-- rows and inspector sections for Hide UI (038), the eyedropper (039),
-- sticky notes (053) and layer metadata (054). The logic is in
-- tab/p06_controls.luau; the shell's islands and the canvas's note tool are
-- wired by parity/p06_editor_controls.py.
local ui = require("../pointer").ui
local C = require("../p06_controls")
local Learn = require("../p06_learn")

local zeron_mod: any = nil
local function zeron(): any
	if zeron_mod == nil then
		local ok, z = pcall(function()
			return require("../../zeron")("design-lab")
		end)
		zeron_mod = if ok then z else false
	end
	return zeron_mod or nil
end

local M = { id = "06-editor-controls" }

-- ── helpers ──────────────────────────────────────────────────────────────

local function toast(ctx: any, title: string, body: string?, tone: string?)
	if ctx.toast then
		ctx.toast(title, body, tone)
	end
end

-- The selected layers' stored nodes ({ id, node }), in selection order.
-- The service sends a layer without its children: a note's words are in its
-- text layer, found in the layer tree and read here.
local function note_children(ctx: any, node: any, done: () -> ())
	local tree = ctx.source.tree
	local list = if tree then tree:peek() else nil
	if node.note ~= true or type(node.children) == "table" or type(list) ~= "table" then
		done()
		return
	end
	local kids: { string } = {}
	for _, t in list do
		if type(t) == "table" and t.p == node.id and t.t == "text" then
			table.insert(kids, t.id)
		end
	end
	if #kids == 0 then
		done()
		return
	end
	local got: { any } = {}
	local left = #kids
	for i, kid in kids do
		ctx.source.node(kid, function(info: any?)
			if info and type(info.node) == "table" then
				got[i] = info.node
			end
			left -= 1
			if left == 0 then
				local children = {}
				for j = 1, #kids do
					if got[j] then
						table.insert(children, got[j])
					end
				end
				node.children = children
				done()
			end
		end)
	end
end

local function nodes_of(ctx: any, ids: { string }, done: (items: { any }) -> ())
	local source = ctx.source
	if #ids == 0 or not source or not source.node then
		done({})
		return
	end
	local got, left = {}, #ids
	local function one_done()
		left -= 1
		if left == 0 then
			local out = {}
			for i = 1, #ids do
				if got[i] then
					table.insert(out, got[i])
				end
			end
			done(out)
		end
	end
	for k, id in ids do
		source.node(id, function(info: any?)
			if info and type(info.node) == "table" then
				-- (replies are read-only: the note's words go on a copy)
				local node = table.clone(info.node)
				got[k] = { id = id, node = node }
				note_children(ctx, node, one_done)
			else
				one_done()
			end
		end)
	end
end

local function copy_text(ctx: any, text: string, what: string)
	local ok = pcall(function()
		(ui :: any).clipboard.write(text)
	end)
	if ok then
		toast(ctx, `Copied {what}`, nil, "success")
	else
		toast(ctx, `Couldn't copy {what}`, "Allow clipboard access for Design Lab in Settings, Plugins.", "danger")
	end
end

-- ── Hide UI ──────────────────────────────────────────────────────────────

local function toggle_ui(ctx: any)
	C.toggle_focus(ctx.source)
	local api = ctx.api()
	if api and api.focus then
		api.focus()
	end
end

-- ── eyedropper ───────────────────────────────────────────────────────────

local function eyedropper(ctx: any)
	local api = ctx.api()
	if not api or not api.eyedrop then
		toast(ctx, "Eyedropper unavailable", "Open the canvas, then try again.", "danger")
		return
	end
	local picked: { string } = ctx.selection()
	local ids = table.clone(picked)
	api.eyedrop(function(raw: string)
		local hex = C.hex(raw)
		if not hex then
			toast(ctx, "No color there", "Click a filled layer.", "danger")
			return
		end
		if #ids == 0 then
			copy_text(ctx, hex, hex)
			return
		end
		nodes_of(ctx, ids, function(items: { any })
			local ops = C.eyedrop_ops(items, hex)
			if ops then
				ctx.edit(ops, "Eyedropper")
			else
				copy_text(ctx, hex, hex)
			end
		end)
	end)
end

-- ── sticky notes ─────────────────────────────────────────────────────────

-- A note becomes a draft in the chat's message box (zeron.compose): the
-- person reads it and sends it, nothing is sent from here. One press drafts
-- once: a repeat of the same words within DRAFT_GAP is ignored (Enter in the
-- palette and a click, or a key held down, never open two drafts).
local DRAFT_GAP = 1.5
local last_draft: { text: string, at: number }? = nil

local function clock(): number
	local ok, t = pcall(function(): number
		return (ui :: any).now() / 1000
	end)
	return if ok and type(t) == "number" then t else os.clock()
end

local function send_note(ctx: any, node: any): boolean
	local prompt = C.note_prompt(node, nil)
	if not prompt then
		toast(ctx, "This note is empty", "Write in the note first.", "danger")
		return false
	end
	local now = clock()
	if last_draft and last_draft.text == prompt and now - last_draft.at < DRAFT_GAP then
		return false
	end
	local z = zeron()
	if not z or not z.compose then
		toast(ctx, "Couldn't reach the message box", nil, "danger")
		return false
	end
	last_draft = { text = prompt, at = now }
	local ok, err = pcall(z.compose, prompt)
	if ok then
		toast(ctx, "Note is in the message box", "Review it, then send it yourself.", "success")
	else
		last_draft = nil
		toast(ctx, "Couldn't draft the message", tostring(err), "danger")
	end
	return ok
end

-- The parent of a text layer, from the layer tree (nil for anything else).
local function text_parent(ctx: any, id: string): string?
	local tree = ctx.source and ctx.source.tree
	local list = if tree then tree:peek() else nil
	if type(list) ~= "table" then
		return nil
	end
	for _, t in list do
		if type(t) == "table" and t.id == id then
			return if t.t == "text" and type(t.p) == "string" and t.p ~= "" then t.p else nil
		end
	end
	return nil
end

-- Whether the layer tree marks this layer a sticky note (`note`, from the
-- service's tree rows). nil when the tree doesn't say (an older service).
local function tree_note(ctx: any, id: string): boolean?
	local tree = ctx.source and ctx.source.tree
	local list = if tree then tree:peek() else nil
	if type(list) ~= "table" then
		return nil
	end
	local marked = false
	for _, t in list do
		if type(t) == "table" then
			if t.note ~= nil then
				marked = true
			end
			if t.id == id then
				return t.note == true
			end
		end
	end
	return if marked then false else nil
end

-- The note a single selected layer stands for: itself, or the note whose
-- text it is. nil when the tree says it is neither.
local function note_target(ctx: any, id: string): string?
	if tree_note(ctx, id) ~= false then
		return id
	end
	local parent = text_parent(ctx, id)
	if parent and tree_note(ctx, parent) ~= false then
		return parent
	end
	return nil
end

local function with_one_note(ctx: any, fn: (item: any) -> ())
	local ids = ctx.selection()
	local target = if #ids == 1 then note_target(ctx, ids[1]) else nil
	if not target then
		toast(ctx, "Select one sticky note", nil, "danger")
		return
	end
	nodes_of(ctx, { target }, function(items)
		local it = items[1]
		if it and C.is_note(it.node) then
			fn(it)
		else
			toast(ctx, "Select one sticky note", nil, "danger")
		end
	end)
end

local function set_note_color(ctx: any, id: string, color: string)
	local hex = C.hex(color)
	if hex then
		ctx.edit({ { op = "update", id = id, props = { fill = hex } } }, "Note color")
	end
end

-- ── metadata ─────────────────────────────────────────────────────────────

local function remove_meta(ctx: any, id: string, md: any)
	local keep = C.meta_without(md)
	ctx.edit({ { op = "set", id = id, prop = "metadata", value = keep } }, "Remove metadata")
end

-- ── palette, keys, menu ──────────────────────────────────────────────────

local function one_selected(ctx: any): () -> string?
	return function(): string?
		local n = #ctx.selection()
		return if n == 1 then nil elseif n == 0 then "Nothing selected" else "Select one layer"
	end
end

local function one_note(ctx: any): () -> string?
	return function(): string?
		local ids = ctx.selection()
		if #ids ~= 1 then
			return if #ids == 0 then "Nothing selected" else "Select one note"
		end
		return if note_target(ctx, ids[1]) == nil then "Not a sticky note" else nil
	end
end

function M.actions(ctx: any, add: (a: any) -> ())
	-- a number field's refused expression says why (tab/p06_calc)
	-- (only the toast, never `ctx`: this stays when the editor closes)
	local say = ctx.toast
	require("../p06_calc").on_refused = function(text: string, why: string)
		if say then
			say("Not a number", `{text}: {why}`, "danger")
		end
	end
	local focused = C.focus(ctx.source):peek()
	-- (the palette keeps its rows while it lives: one label for both ways)
	local _ = focused
	add({ section = "View", label = "Hide or show UI", icon = "eyeOff", keys = { "Ctrl", "\\" }, run = function()
		toggle_ui(ctx)
	end })
	add({ section = "Paint", label = "Eyedropper", icon = "pipette", keys = { "I" }, run = function()
		eyedropper(ctx)
	end })
	add({ section = "Tools", label = "Sticky note", icon = "sticky", keys = { "N" }, run = function()
		ctx.tool:set("note")
	end })
	add({ section = "Agent", label = "Draft message from note", icon = "message", why = one_note(ctx), run = function()
		with_one_note(ctx, function(it)
			send_note(ctx, it.node)
		end)
	end })
	add({ section = "Edit", label = "Copy source link", icon = "link", why = one_selected(ctx), run = function()
		nodes_of(ctx, ctx.selection(), function(items)
			local link = items[1] and C.meta_link(items[1].node.metadata)
			if link then
				copy_text(ctx, link, "source link")
			else
				toast(ctx, "No source link on this layer", nil, "danger")
			end
		end)
	end })
	-- (017) this editor's Learn sheet: lessons on a private sample
	-- (tab/p06_learn_view; the shell attaches it to this ext_ctx)
	add({ section = "Help", label = "Learn Design Lab", icon = "sparkles", run = function()
		local sheet = Learn.sheet(ctx)
		if sheet then
			sheet.open()
		end
	end })
	add({ section = "Edit", label = "Remove metadata", icon = "x", why = one_selected(ctx), run = function()
		nodes_of(ctx, ctx.selection(), function(items)
			local it = items[1]
			if it and C.has_meta(it.node.metadata) then
				remove_meta(ctx, it.id, it.node.metadata)
			else
				toast(ctx, "This layer has no metadata", nil, "danger")
			end
		end)
	end })
end

function M.key(ctx: any, k: any): boolean
	if k.editing then
		return false
	end
	local key = k.key
	-- Escape closes the Learn sheet first (focus on the canvas or a panel;
	-- inside the sheet its own keys run before these)
	local sheet = Learn.sheet(ctx)
	if key == "Escape" and not k.cmd and not k.alt and sheet and sheet.is_open() then
		sheet.close()
		return true
	end
	if k.cmd and not k.alt and (key == "\\" or key == "Backslash" or key == "IntlBackslash") then
		toggle_ui(ctx)
		return true
	end
	-- Escape shows a hidden UI once nothing is selected, unless Play is on
	-- (Play's Escape closes it). The canvas hands this one over (lane 06's
	-- canvas patch), so it is the same from the canvas or a panel.
	if key == "Escape" and not k.cmd and not k.alt and C.focus(ctx.source):peek() and #ctx.selection() == 0 then
		local api = ctx.api and ctx.api()
		if api and api.p06_playing and api.p06_playing() then
			return false
		end
		toggle_ui(ctx)
		return true
	end
	if k.cmd or k.alt or k.ctrl or k.shift then
		return false
	end
	if key == "i" or key == "I" then
		eyedropper(ctx)
		return true
	elseif key == "n" or key == "N" then
		ctx.tool:set("note")
		return true
	end
	return false
end

function M.context_menu(ctx: any, ids: { string }, add: any, sep: any)
	if #ids == 0 then
		add("Add sticky note", "N", function()
			ctx.tool:set("note")
		end)
		add(if C.focus(ctx.source):peek() then "Show UI" else "Hide UI", "Ctrl \\", function()
			toggle_ui(ctx)
		end)
		return
	end
	add("Eyedropper", "I", function()
		eyedropper(ctx)
	end)
	if #ids == 1 and note_target(ctx, ids[1]) ~= nil then
		add("Draft message from note", nil, function()
			with_one_note(ctx, function(it)
				send_note(ctx, it.node)
			end)
		end)
	end
end

-- ── inspector ────────────────────────────────────────────────────────────

local function swatches(ctx: any, id: string, current: string): Node
	local L = ctx.L
	local row: any = { id = "note-colors", w_full = true, gap = 4, flex_wrap = true }
	for _, c in C.NOTE_COLORS do
		local on = current == c.color
		table.insert(row, ui.button {
			id = `note-color-{string.lower(c.name)}`,
			label = if on then `{c.name}, current` else c.name,
			role = "radio",
			tooltip = c.name,
			w = 24,
			h = 24,
			p = 0,
			rounded = 6,
			border = if on then 2 else 1,
			border_color = if on then L.accent else L.line,
			bg = c.color,
			on_click = function()
				set_note_color(ctx, id, c.color)
			end,
		})
	end
	return ui.row(row)
end

local function note_section(ctx: any, it: any): Node
	local Kit, L = ctx.Kit, ctx.L
	local node = it.node
	local color = C.note_color(node)
	local empty = C.note_prompt(node, nil) == nil
	return Kit.section(L, "Note", nil, {
		ui.column {
			id = "note-section",
			w_full = true,
			gap = 8,
			swatches(ctx, it.id, color),
			Kit.field(L, {
				id = "note-color-hex",
				label = "#",
				tip = "Note color",
				value = function(): string?
					return string.sub(color, 2)
				end,
				commit = function(t: string)
					local hex = C.hex(t)
					if hex then
						set_note_color(ctx, it.id, hex)
					elseif t ~= "" then
						toast(ctx, "Not a color", "Use a hex value like FEE484.", "danger")
					end
				end,
				leading = Kit.swatch(L, function(): string
					return color
				end),
			}),
			ui.div {
				id = "note-draft-wrap",
				w_full = true,
				tooltip = "Puts the note in the chat's message box. You send it.",
				Kit.button(L, {
					id = "note-draft-message",
					label = "Draft message",
					icon = "message",
					grow = 1,
					disabled = empty,
					on_click = function()
						send_note(ctx, node)
					end,
				}),
			},
		},
	})
end

local function meta_section(ctx: any, it: any): Node
	local Kit, L = ctx.Kit, ctx.L
	local md = it.node.metadata
	local rows = C.meta_rows(md)
	local link = C.meta_link(md)
	local body: { Node } = {}
	for i, r in rows do
		table.insert(body, ui.row {
			id = `meta-row-{i}`,
			w_full = true,
			h = 22,
			gap = 8,
			items = "center",
			ui.div { w = 64, shrink = 0, Kit.text(L, r.label, { size = 12, color = L.pre, truncate = true }) },
			ui.div {
				grow = 1,
				min_w = 0,
				tooltip = r.full or r.value,
				Kit.text(L, r.value, { size = 12, color = if r.url then L.accent else L.val, truncate = true }),
			},
		})
	end
	local actions: { Node } = {}
	if link then
		table.insert(actions, Kit.icon_btn(L, { id = "meta-copy-link", icon = "copy", label = "Copy source link", on_click = function()
			copy_text(ctx, link, "source link")
		end }))
	end
	table.insert(actions, Kit.icon_btn(L, { id = "meta-remove", icon = "x", label = "Remove metadata", on_click = function()
		remove_meta(ctx, it.id, md)
	end }))
	return Kit.section(L, "Metadata", actions, { ui.column { id = "meta-section", w_full = true, gap = 2, table.unpack(body) } })
end

local inspector_asked = 0


-- (lane 01's top slot: before Props, Design tab only)
function M.inspector_top(ctx: any, ids: { string }): Node?
	if #ids ~= 1 or not ctx.source or not ctx.source.node then
		return nil
	end
	-- (The host can keep this component across selections, so it reads the
	-- selection itself rather than the ids it was made with, and drops replies
	-- that arrive after the selection moved on.)
	return ui.component(function(): Node
		local item = ui.use_state(nil :: any)
		ui.effect(function()
			local _ = if ctx.source.roots then ctx.source.roots:get() else nil
			local _t = if ctx.source.tree then ctx.source.tree:get() else nil
			local sel = if ctx.source.selection then ctx.source.selection:get() else ids
			local cur: string? = if type(sel) == "table" and #sel == 1 then sel[1] else nil
			inspector_asked += 1
			local mine = inspector_asked
			if not cur then
				if item:peek() ~= nil then
					item:set(nil)
				end
				return
			end
			local function show(it: any?)
				if mine ~= inspector_asked then
					return
				end
				if it then
					item:set(it)
				elseif item:peek() ~= nil then
					item:set(nil)
				end
			end
			nodes_of(ctx, { cur }, function(items)
				local it = items[1]
				if it and (C.is_note(it.node) or C.has_meta(it.node.metadata)) then
					show(it)
					return
				end
				-- a note's own text selected (the note tool leaves it so): the
				-- note's section, for the note
				local parent = text_parent(ctx, cur)
				if not parent or note_target(ctx, parent) == nil then
					show(nil)
					return
				end
				nodes_of(ctx, { parent }, function(up)
					local p = up[1]
					show(if p and C.is_note(p.node) then p else nil)
				end)
			end)
		end)
		return ui.presence(function(): string
			local it = item:get()
			if not it then
				return "none"
			end
			-- (a key that changes with what the sections show)
			local n = it.node
			local md = n.metadata
			local parts = { C.note_color(n), tostring(C.is_note(n)), tostring(C.note_prompt(n, nil) ~= nil) }
			for _, r in C.meta_rows(md) do
				table.insert(parts, r.label .. "=" .. r.value)
			end
			return table.concat(parts, "\1")
		end, function(which: string): Node
			if which == "none" then
				return ui.div { h = 0 }
			end
			local it = item:peek()
			local col: any = { id = "p06-inspector", w_full = true }
			if C.is_note(it.node) then
				table.insert(col, note_section(ctx, it))
			end
			if C.has_meta(it.node.metadata) then
				table.insert(col, meta_section(ctx, it))
			end
			return ui.column(col)
		end, { w_full = true })
	end)({})
end

-- (tests)
M._nodes_of = nodes_of
M._tree_note = tree_note
M._reset_draft = function()
	last_draft = nil
end

return M
