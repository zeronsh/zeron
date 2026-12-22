--!nonstrict
-- Lane 16's window side (tab/ext/p16_code.luau) with the plugin's real Kit
-- over a recording `ui`: the Script section for live, failing, held and
-- converted nodes, every control's edit op, variable binding, the source
-- editor, palette actions and context-menu rows.
-- tests/code_nodes_patch_test.py writes tests/code_tab_sources.luau (the
-- patched plugin's tab files) and runs this.

local SRC = require("./code_tab_sources")

-- ── a recording ui ───────────────────────────────────────────────────────
local function node_of(kind)
	return function(p)
		p = p or {}
		p.kind = kind
		return p
	end
end
local ui = setmetatable({
	component = function(fn)
		return function(props) return fn(props) end
	end,
	use_state = function(v)
		local function guard(x, depth)
			depth = depth or 0
			if type(x) == "userdata" then error("ui state refuses userdata", 3) end
			if type(x) == "table" and depth < 12 and not x.kind then
				for _, y in x do guard(y, depth + 1) end
			end
			return x
		end
		local s = { v = guard(v) }
		function s:get() return self.v end
		function s:peek() return self.v end
		function s:set(x) self.v = guard(x) end
		return s
	end,
	effect = function(fn) fn() end,
	toggle = function(s)
		return function() s:set(not s:peek()) end
	end,
}, { __index = function(t, k)
	local f = node_of(k)
	rawset(t, k, f)
	return f
end })

local loaded = {}
local function load(name)
	if loaded[name] then return loaded[name] end
	local f = assert(loadstring(SRC[name], "=" .. name))
	setfenv(f, setmetatable({
		require = function(path)
			if path == "./pointer" or path == "../pointer" then return { ui = ui } end
			local base = string.match(path, "([%w_]+)$")
			return load(base)
		end,
	}, { __index = getfenv() }))
	loaded[name] = f()
	return loaded[name]
end
local Kit = load("kit")
local Look = load("look")
local Ext = load("p16_code")

-- ── a fake editor ────────────────────────────────────────────────────────
local L = setmetatable({}, { __index = function(_, k) return "#" .. k end })
local nodes = {}
local edits, toasts = {}, {}
local selection = { "s1" }
local function state(v)
	local s = { v = v }
	function s:get() return self.v end
	function s:peek() return self.v end
	function s:set(x) self.v = x end
	return s
end
local source = {
	roots = state(1),
	selection = state(selection),
	node = function(id, done)
		local n = nodes[id]
		done(if n then { node = table.clone(n) } else nil)
	end,
	tokens = function(done)
		done({ rows = { { name = "cols", type = "number" }, { name = "brand", type = "color" }, { name = "title", type = "string" } } })
	end,
}
local ctx = {
	source = source, L = L, Kit = Kit, Look = Look,
	edit = function(ops, label) table.insert(edits, { ops = ops, label = label }) end,
	selection = function() return selection end,
	toast = function(title, body, tone) table.insert(toasts, { title = title, body = body, tone = tone }) end,
}

local function find(tree, id)
	if type(tree) ~= "table" then return nil end
	if tree.id == id then return tree end
	for k, v in tree do
		if type(v) == "table" and k ~= "anchor" then
			local r = find(v, id)
			if r then return r end
		end
	end
	if type(tree.anchor) == "table" then return find(tree.anchor, id) end
	return nil
end
local function find_where(tree, pred, out)
	out = out or {}
	if type(tree) ~= "table" then return out end
	if pred(tree) then table.insert(out, tree) end
	for _, v in tree do
		if type(v) == "table" then find_where(v, pred, out) end
	end
	return out
end
local function input_in(tree, id)
	local box = assert(find(tree, id), "no " .. id)
	return find_where(box, function(t) return t.kind == "input" end)[1] or (box.kind == "input" and box)
end
local function item(tree, pred)
	return find_where(tree, function(t) return t.kind == "menu_item" and type(t.label) == "string" and pred(t.label) end)
end
local function last_op()
	local e = edits[#edits]
	return e and e.ops[1], e and e.label
end

local passed, failed = 0, 0
local function test(name, f)
	table.clear(edits)
	table.clear(toasts)
	local okc, e = xpcall(f, function(err) return tostring(err) .. "\n" .. debug.traceback() end)
	if okc then
		passed += 1
		print("ok   " .. name)
	else
		failed += 1
		print("FAIL " .. name .. "\n     " .. string.gsub(e, "\n", "\n     "))
	end
end

local PARAMS = {
	{ name = "count", type = "number", default = 3, min = 1, max = 12 },
	{ name = "color", type = "color", default = "#FF0000" },
	{ name = "round", type = "boolean", default = false },
	{ name = "shape", type = "enum", default = "rectangle", options = { "rectangle", "ellipse" } },
	{ name = "label", type = "string", default = "Hi" },
}

local function live(extra)
	local c = { uri = "scripts/grid.js", lang = "js", inputs = { count = 4 }, params = PARAMS, ran = { w = 300, h = 100, ms = 3, nodes = 4 }, source = "/** @schema 2.11 */ return []" }
	for k, v in (extra or {}) do c[k] = v end
	nodes.s1 = { type = "frame", name = "Grid", code = c }
end

test("live node: section, status and typed controls", function()
	live()
	local tree = Ext.inspector(ctx, { "s1" })
	assert(find(tree, "code-panel"), "panel")
	assert(find(tree, "code-status"), "status row")
	for _, p in PARAMS do assert(find(tree, "code-in-" .. p.name), "control for " .. p.name) end
	assert(find(tree, "code-rerun") and find(tree, "code-edit") and find(tree, "code-detach") and find(tree, "code-copy"), "actions")
	assert(Ext.inspector(ctx, { "s1", "s2" }) == nil, "one node only")
end)

test("number: commit through Kit.num, clamped", function()
	live()
	local tree = Ext.inspector(ctx, { "s1" })
	local inp = input_in(tree, "code-in-count")
	assert(inp.value() == "4", "shows the input")
	inp.on_commit("40")
	local op, label = last_op()
	assert(op.op == "code" and op.action == "inputs" and op.id == "s1" and op.inputs.count == 12, "clamped to max")
	assert(label == "Change count")
end)

test("color: hex accepted, junk refused with a danger toast", function()
	live()
	local tree = Ext.inspector(ctx, { "s1" })
	local inp = input_in(tree, "code-in-color")
	inp.on_commit("00ff00")
	assert(last_op().inputs.color == "#00FF00", "normalized")
	local n = #edits
	inp.on_commit("green")
	assert(#edits == n, "no edit")
	assert(toasts[1] and toasts[1].tone == "danger", "toast")
end)

test("boolean and enum: buttons and a menu", function()
	live()
	local tree = Ext.inspector(ctx, { "s1" })
	local on = find_where(find(tree, "code-in-round"), function(t) return t.kind == "button" and t.label == "On" end)[1]
	on.on_click()
	assert(last_op().inputs.round == true)
	local items = item(tree, function(l) return l == "ellipse" end)
	assert(#items == 1, "enum option")
	items[1].on_click()
	assert(last_op().inputs.shape == "ellipse")
end)

test("binding: variables of the parameter's kind; bound shows the name; unbind", function()
	live()
	local tree = Ext.inspector(ctx, { "s1" })
	local cols = item(tree, function(l) return l == "cols" end)
	assert(#cols == 1, "number variable offered once (count)")
	assert(#item(tree, function(l) return l == "brand" end) == 1, "colour variable for color")
	assert(#item(tree, function(l) return l == "title" end) == 2, "string variable for the string and the enum")
	cols[1].on_click()
	assert(last_op().inputs.count == "$cols", "bound")
	live({ inputs = { count = "$cols" } })
	tree = Ext.inspector(ctx, { "s1" })
	assert(input_in(tree, "code-in-count").value() == "$cols", "bound value shown")
	local unbind = item(tree, function(l) return l == "Unbind" end)[1]
	unbind.on_click()
	local op = last_op()
	assert(op.unset[1] == "count" and op.inputs == nil, "unset")
end)

test("actions: run again, convert, copy, history", function()
	live({ history = { { inputs = { count = 2 }, at = 0 } } })
	local tree = Ext.inspector(ctx, { "s1" })
	find(tree, "code-rerun").on_click()
	assert(last_op().action == "rerun")
	find(tree, "code-detach").on_click()
	assert(last_op().action == "detach")
	find(tree, "code-copy").on_click()
	assert(last_op().action == "copy")
	local h = item(tree, function(l) return string.find(l, "count 2", 1, true) ~= nil end)[1]
	assert(h, "history entry")
	h.on_click()
	local op = last_op()
	assert(op.action == "history" and op.index == 1)
end)

test("file: a new path is sent as the file action", function()
	live()
	local tree = Ext.inspector(ctx, { "s1" })
	local inp = input_in(tree, "code-file")
	inp.on_commit("scripts/other.js")
	local op = last_op()
	assert(op.action == "file" and op.uri == "scripts/other.js")
	local n = #edits
	inp.on_commit("scripts/grid.js")
	assert(#edits == n, "same path is no edit")
end)

test("source editor: opens, saves with the text, closes on Escape", function()
	live()
	-- the editor's open state lives in the component; render with it on
	local real = ui.use_state
	ui.use_state = function(v)
		if v == false then return real(true) end
		return real(v)
	end
	local tree = Ext.inspector(ctx, { "s1" })
	ui.use_state = real
	local ta = find(tree, "code-source-text")
	assert(ta and ta.kind == "textarea", "editor shown")
	assert(ta.value() == "/** @schema 2.11 */ return []")
	ta.on_change("/** @schema 2.11 */ return [{type:'rectangle'}]")
	find(tree, "code-source-save").on_click()
	local op = last_op()
	assert(op.action == "write" and op.id == "s1" and string.find(op.text, "rectangle", 1, true), "write op")
	assert(ta.on_key({ key = "Enter", cmd = true }) == true, "Cmd+Enter saves")
	assert(ta.on_key({ key = "Escape" }) == true, "Escape closes")
end)

test("error: shown on the panel", function()
	live({ error = { title = "Script compile error", description = "SyntaxError: Unexpected token" } })
	local tree = Ext.inspector(ctx, { "s1" })
	assert(find(tree, "code-error"), "error row")
	assert(not find(tree, "code-status"))
end)

test("held import: a Run button, not run by opening", function()
	live({ held = true, ran = nil, review = "d1" })
	local tree = Ext.inspector(ctx, { "s1" })
	assert(find(tree, "code-held"), "held notice")
	assert(find(tree, "code-review"), "a way to read it first")
	assert(#edits == 0, "nothing sent by rendering")
	find(tree, "code-run").on_click()
	assert(last_op().action == "rerun")
	assert(last_op().digest == "d1", "Run names the text that was shown")
end)

test("null replies: deep-frozen nodes with JSON nulls never reach UI state", function()
	local NULL = newproxy(false)
	local function freeze(t)
		for _, v in t do if type(v) == "table" then freeze(v) end end
		return table.freeze(t)
	end
	local saved = table.clone(nodes)
	local params = table.clone(PARAMS)
	params[2] = { name = "color", type = "color", default = NULL, min = NULL }
	nodes.n1 = freeze({ type = "frame", name = "Nulls", metadata = NULL, fill = NULL,
		code = { uri = "scripts/grid.js", lang = "js", inputs = { count = NULL, color = "#00FF00" }, params = params,
			ran = { w = 300, h = 100, ms = 3, nodes = 4 }, source = NULL, error = NULL, review = NULL, history = { { at = 1, inputs = { count = NULL } } } } })
	nodes.n2 = freeze({ type = "frame", name = "Conv", metadata = NULL, codeFrom = { uri = "scripts/grid.js", inputs = { count = NULL } } })
	nodes.n3 = freeze({ type = "rectangle", name = "Plain", metadata = NULL, fill = NULL })
	nodes.n4 = freeze({ type = "frame", name = "Held", metadata = NULL,
		code = { uri = "scripts/imp.js", lang = "js", held = true, review = "d9", source = "x", params = NULL, inputs = NULL } })
	local old_tokens = source.tokens
	source.tokens = function(done)
		done(freeze({ rows = { { name = "cols", type = "number", value = NULL }, { name = NULL, type = "color" } } }))
	end
	for round, id in { "n1", "n3", "n2", "n4", "n1", "n2", "n1", "n4" } do
		local tree = Ext.inspector(ctx, { id })
		if id == "n1" then
			assert(find(tree, "code-panel"), "script panel " .. round)
			local open = find(tree, "code-edit") or find(tree, "code-source")
			if open and open.on_click then pcall(open.on_click) end
			local bind = find(tree, "code-bind-count")
			if bind and bind.on_click then bind.on_click() end
		elseif id == "n4" then
			assert(find(tree, "code-held"), "held " .. round)
			find(tree, "code-run").on_click()
			assert(last_op().digest == "d9")
		elseif id == "n2" then
			assert(find(tree, "code-converted"), "converted " .. round)
		end
	end
	local p = Ext._plain({ a = NULL, b = { NULL, 2 }, c = "x" })
	assert(p.a == nil and p.b[2] == 2 and p.c == "x" and not table.isfrozen(p), "plain copy")
	source.tokens = old_tokens
	table.clear(nodes)
	for k, v in saved do nodes[k] = v end
end)

test("converted frame: make live again", function()
	nodes.s1 = { type = "frame", name = "Grid", codeFrom = { uri = "scripts/grid.js" } }
	local tree = Ext.inspector(ctx, { "s1" })
	assert(find(tree, "code-converted"))
	find(tree, "code-restore").on_click()
	assert(last_op().action == "restore")
	nodes.s1 = { type = "frame", name = "Plain" }
	tree = Ext.inspector(ctx, { "s1" })
	assert(not find(tree, "code-panel") and not find(tree, "code-converted"), "nothing for other layers")
end)

test("palette: insert (inside a selected frame), and selection-aware rows", function()
	nodes.f1 = { type = "frame", name = "Card" }
	selection = { "f1" }
	local acts = {}
	Ext.actions(ctx, function(a) table.insert(acts, a) end)
	local by = {}
	for _, a in acts do by[a.label] = a end
	assert(by["Insert script node (JavaScript)"] and by["Insert script node (Luau)"], "insert rows")
	by["Insert script node (JavaScript)"].run()
	local op = last_op()
	assert(op.action == "create" and op.parent == "f1" and op.uri == "scripts/grid.js" and string.find(op.source, "@schema", 1, true))
	by["Insert script node (Luau)"].run()
	assert(string.match(last_op().uri, "%.luau$"))
	assert(by["Run script again"].why() ~= nil, "needs a script node")
	-- a script node selected
	live()
	selection = { "s1" }
	acts = {}
	Ext.actions(ctx, function(a) table.insert(acts, a) end)
	for _, a in acts do by[a.label] = a end
	assert(by["Run script again"].why() == nil, "enabled")
	by["Convert script to layers"].run()
	assert(last_op().action == "detach" and last_op().id == "s1")
	assert(by["Make script layers live again"].why() ~= nil)
	for _, a in acts do
		assert(a.section == "Insert" or a.section == "Edit", "known section")
		assert(a.keys == nil, "claims no keys")
	end
end)

test("context menu: rows for script nodes and converted frames", function()
	live()
	selection = { "s1" }
	local rows, seps = {}, 0
	Ext.context_menu(ctx, { "s1" }, function(label, _k, fn) table.insert(rows, { label = label, fn = fn }) end, function() seps += 1 end)
	assert(#rows == 3 and seps == 1, "three rows")
	rows[2].fn()
	assert(last_op().action == "detach")
	rows = {}
	Ext.context_menu(ctx, { "s1", "x" }, function(label) table.insert(rows, label) end, function() end)
	assert(#rows == 0, "not for several")
end)

test("starters: both templates parse as their language's header", function()
	assert(string.find(Ext.STARTER_JS, "@schema 2.11", 1, true))
	assert(string.find(Ext.STARTER_LUAU, "@input rings", 1, true))
	assert(loadstring(Ext.STARTER_LUAU), "Luau starter compiles")
end)

print(string.format("\n%d passed, %d failed", passed, failed))
if failed > 0 then error("code_tab_test failed", 0) end
