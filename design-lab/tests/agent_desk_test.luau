--!nonstrict
-- tab/agent_desk.luau and tab/ext/p24_agents.luau (lane 24) built with a
-- mocked ui: every pane builds, and the controls send the right service
-- calls (launch, keep, merge, stop, compact, chips, palette rows).
-- Run from design-lab:
--   luau tests/agent_desk_test.luau -a "$(cat overlay/tab/agent_desk.luau)" \
--     "$(cat overlay/tab/agent_presence.luau)" "$(cat overlay/tab/ext/p24_agents.luau)"
local S = require("./review_support")
local Runs = require("../overlay/engine/agent_runs")
local test, eq, ok = S.test, S.eq, S.ok
local DESK, PRESENCE, EXT = ...

-- ── a permissive ui that records what is built ───────────────────────────
local all = {}
local builders = {}
local named = {}
-- Zeron freezes what a state holds: a write into it fails, as in the host
local function frozen(v, seen)
	if type(v) ~= "table" then
		return v
	end
	seen = seen or {}
	if seen[v] or table.isfrozen(v) then
		return v
	end
	seen[v] = true
	local c = {}
	for k, x in v do
		c[k] = frozen(x, seen)
	end
	return table.freeze(setmetatable(c, getmetatable(v)))
end
local function state(name, value)
	if type(name) == "string" and named[name] then
		return named[name]
	end
	local s = {}
	function s:get()
		return value
	end
	function s:peek()
		return value
	end
	function s:set(v)
		value = frozen(v)
	end
	if type(name) == "string" then
		named[name] = s
	end
	return s
end
local uses = {}
local cleanups = {}
local function node(kind)
	return function(t)
		t = t or {}
		t.__kind = kind
		table.insert(all, t)
		return t
	end
end
local ui = setmetatable({
	state = state,
	use_state = function(v)
		local s = state(nil, v)
		table.insert(uses, s)
		return s
	end,
	computed = function(f)
		return { get = f, peek = f }
	end,
	effect = function(f)
		f()
	end,
	show = function(_f, n)
		return n
	end,
	presence = function(f, b)
		table.insert(builders, { key = f, build = b })
		return b(f())
	end,
	component = function(f)
		return function()
			return f()
		end
	end,
	each = function(list, fn)
		for _, it in list:get() do
			fn(it)
		end
		return {}
	end,
	toggle = function(s)
		return function()
			s:set(not s:peek())
		end
	end,
	on_cleanup = function(f)
		table.insert(cleanups, f)
	end,
	now = function()
		return 0
	end,
	after = function(_ms, f)
		f()
	end,
}, { __index = function(_t, k)
	return node(k)
end })

local function find(label)
	for i = #all, 1, -1 do
		local t = all[i]
		if t.label == label or t.__label == label then
			return t
		end
	end
	return nil
end
local function first(label)
	for _, t in all do
		if t.label == label or t.__label == label then
			return t
		end
	end
	return nil
end
local function rebuild()
	for _, b in builders do
		local fine, err = pcall(b.build, b.key())
		if not fine then
			error("a pane failed to build: " .. tostring(err), 2)
		end
	end
end
local function click(label, pick)
	local t = (pick or find)(label)
	assert(t, "no control labelled " .. label)
	assert(t.on_click, label .. " has no on_click")
	t.on_click()
end

local Kit = setmetatable({
	icon = function(n)
		return { __kind = "icon", name = n }
	end,
	tip = function(_L, s)
		return s
	end,
	button = function(_L, o)
		o.__kind = "button"
		o.__label = o.label
		table.insert(all, o)
		return o
	end,
	icon_btn = function(_L, o)
		o.__kind = "icon_btn"
		table.insert(all, o)
		return o
	end,
	seg = function(_L, o)
		o.__kind = "seg"
		table.insert(all, o)
		return o
	end,
	num = function(_L, o)
		o.__kind = "num"
		table.insert(all, o)
		return o
	end,
	check = function(_L, o)
		o.__kind = "check"
		table.insert(all, o)
		return o
	end,
	menu_item = function(_L, o)
		o.__kind = "menu_item"
		table.insert(all, o)
		return o
	end,
	section = function(_L, title, _a, body)
		return { __kind = "section", title = title, body = body }
	end,
	empty = function(_L, o)
		return { __kind = "empty", title = o.title }
	end,
	pop_style = function()
		return {}
	end,
}, { __index = function()
	return function()
		return {}
	end
end })

-- ── service ──────────────────────────────────────────────────────────────
local calls, handlers, listeners = {}, {}, {}
local function promise(v, e)
	return { after = function(_s, okf, errf)
		if e ~= nil then
			if errf then
				errf(e)
			end
		elseif okf then
			okf(v)
		end
	end }
end
local svc = {
	call = function(_s, name, args)
		table.insert(calls, { name = name, args = args })
		local h = handlers[name]
		if h then
			return promise(h(args))
		end
		return promise({})
	end,
	on = function(_s, name, f)
		listeners[name] = f
		return function() end
	end,
}
local function last(name)
	for i = #calls, 1, -1 do
		if calls[i].name == name then
			return calls[i].args
		end
	end
	return nil
end

local L = setmetatable({}, { __index = function()
	return "#808080"
end })
local function loader(src, modules)
	local f = assert(loadstring(src))
	setfenv(f, setmetatable({ require = function(name)
		local m = modules[name]
		if m == nil then
			error("unexpected require " .. name)
		end
		return m
	end }, { __index = getfenv() }))
	return f()
end
local zmod = function()
	return { service = function()
		return svc
	end, sessions = function()
		return { ["chat-7"] = { title = "This chat", updated = 9 }, ["chat-3"] = { title = "Research notes", updated = 5 } }
	end, context_of = function(_k, id)
		return { id = id, project = "proj9", device = "dev1" }
	end }
end
local base = {
	["./pointer"] = { ui = ui }, ["../pointer"] = { ui = ui }, ["./kit"] = Kit,
	["./look"] = { UI = "Rubik", of = function()
		return L
	end }, ["./guard"] = { service = function(r)
		return r
	end }, ["../engine/agent_runs"] = Runs, ["../zeron"] = zmod,
}
local P = loader(PRESENCE, base)
base["./agent_presence"] = P
base["../agent_presence"] = P
local Desk = loader(DESK, base)
base["../agent_desk"] = Desk
local Ext = loader(EXT, base)

-- ── fixtures ─────────────────────────────────────────────────────────────
local DID = "D1"
local board = {
	did = DID, version = 3, prefs = {}, can_start = true, undo = "Dismiss run",
	runs = { { id = "r1", mode = "compete", state = "working", brief = "Premium", workers = {
		{ id = "w1", name = "Ada", chat = "c1", state = "working", scope = { "v1" }, version_frame = "v1", color = "#7c5cff", model = "claude-opus-5-5", done = 1, total = 4, refs = { "design:D1/p1/title", "design:D1/*/lib:card~1" } },
		{ id = "w2", name = "Bo", chat = "c2", state = "done", scope = { "v2" }, version_frame = "v2", color = "#16a34a", note = "Tighter grid" },
		{ id = "w3", name = "Cy", state = "failed", scope = { "v3" }, version_frame = "v3", color = "#e8590c", error = "Usage limit reached" },
	} } },
	usage = {
		c1 = Runs.breakdown((function()
			local u = Runs.new_usage(0)
			Runs.add_usage(u, "captures", 150000)
			table.insert(u.captures, { tokens = 1600, w = 1600, h = 1000 })
			return u
		end)(), "claude-opus-5-5"),
	},
}
board.total = board.usage.c1
handlers.agent_runs = function()
	return Runs.copy(board)
end
handlers.designs = function()
	return { designs = { { did = DID, name = "Shop", version = 3 }, { did = "D2", name = "Brand kit", version = 11 } } }
end
handlers.agent_runs_models = function()
	return { models = { { id = "claude-opus-5-5", label = "Opus 5.5" } } }
end
handlers.agent_runs_harnesses = function()
	return { harnesses = {
		{ id = "claude-code", label = "Claude Code", models = { { id = "claude-opus-5-5", label = "Opus 5.5" } } },
		{ id = "codex", label = "Codex", models = { { id = "gpt-6", label = "GPT-6" } } },
		{ id = "opencode", label = "OpenCode", models = {} },
	} }
end
handlers.agent_runs_merge = function(args)
	if args.into then
		return { merged = `Merged into {args.into}` }
	end
	return { region = args.region, choose = {
		{ id = "l2", name = "Label", type = "text", path = "Bottom", likely = true },
		{ id = "l1", name = "Label", type = "text", path = "Top" },
	} }
end
handlers.agent_runs_launch = function(args)
	return { run = { id = "r2", workers = { {}, {}, {} } } }
end
handlers.agent_runs_locate = function(args)
	local out = {}
	for _, id in args.ids do
		out[id] = { name = "Layer " .. id, path = { "home", id }, root = "home", page = "p1", sig = "s" }
	end
	return { version = 3, nodes = out }
end
local toasts = {}
local toast_bodies = {}
local function toast(t, b)
	table.insert(toasts, t)
	table.insert(toast_bodies, b or "")
end
local selection = state(nil, { "title" })
local source = { did = DID, selection = selection }
local prompt = state(nil, "Make it premium")

test("the toggle opens the desk and loads the board", function()
	Desk.toggle(L, DID)
	click("Agent runs")
	ok(P.open:peek()[DID], "open")
	ok(last("agent_runs"), "loaded")
	eq(P.data:peek()[DID].version, 3)
end)

test("the launcher builds and Run sends settings, chips, selection and where", function()
	all, builders, uses = {}, {}, {}
	Desk.drawer(L, source, "chat-7", prompt, toast)
	ok(find("Model for worker 1"), "one model menu per worker")
	ok(find("Worker 3 name"), "three workers by default")
	P.add_layers(DID, { "title" })
	-- context from another design and another chat (not this chat or board)
	ok(find("Brand kit"), "other designs listed")
	eq(find("Shop"), nil, "not this board")
	ok(find("Research notes"), "other chats listed")
	eq(find("This chat"), nil, "not the attached chat")
	click("Brand kit")
	click("Research notes")
	eq(#P.chips_of(DID), 3)
	click("Colour for worker 2")
	click("Run")
	local a = last("agent_runs_launch")
	eq(a.did, DID)
	eq(a.settings.brief, "Make it premium", "the bar's text is the brief")
	eq(a.settings.mode, "compete")
	eq(a.ids[1], "title")
	eq(#a.chips, 3)
	eq(a.chips[2].key, "document:D2@11")
	eq(a.chips[3].chat, "chat-3")
	eq(a.settings.workers[2].color, Runs.COLORS[3], "the colour cycles")
	eq(a.where.project, "proj9", "the chat's project")
	eq(prompt:peek(), "", "the bar clears after a launch")
	eq(toasts[#toasts], "3 agents starting")
end)

test("the preview shows assignments and the exploration diff", function()
	handlers.agent_runs_preview = function()
		return { errors = { "Select at least one frame on the board" }, frames = {}, workers = { { name = "Ada", color = "#7c5cff", direction = "Bold" } }, diff = { { op = "+", text = "Exploration: Surprise me" } } }
	end
	uses[1]:set("new")
	click("Preview")
	ok(last("agent_runs_preview"), "previewed")
	rebuild()
	local seen = false
	for _, t in all do
		if t[1] == "Exploration: Surprise me" then
			seen = true
		end
	end
	ok(seen, "diff line drawn")
end)

test("models come per harness from Zeron's catalogs and a pick sets both", function()
	uses[1]:set("new")
	rebuild()
	local n = 0
	for _, c in calls do
		if c.name == "agent_runs_harnesses" then
			n += 1
		end
	end
	eq(n, 0, "nothing read until the menu opens")
	click("Model for worker 1", first)
	ok(last("agent_runs_harnesses"), "read on open")
	rebuild()
	ok(find("GPT-6"), "another harness's models")
	ok(find("OpenCode default"), "a harness without a model list")
	click("GPT-6", first)
	rebuild()
	click("Run")
	local a = last("agent_runs_launch")
	eq(a.settings.workers[1].harness, "codex")
	eq(a.settings.workers[1].model, "gpt-6")
	click("Refresh models")
	eq(last("agent_runs_harnesses").refresh, true)
	eq(Runs.worker_model_label("codex", "gpt-6"), "Codex gpt-6")
end)

test("runs and context panes build; worker controls send calls", function()
	-- switch the desk to Runs, then Context, rebuilding each pane
	uses[1]:set("runs")
	rebuild()
	ok(find("Keep this version"), "keep")
	ok(find("Merge selected region into the original"), "merge")
	ok(find("Retry worker"), "retry for the failed worker")
	ok(find("Take back all frames"), "the run's take-back says what it does")
	eq(find("Stop all"), nil)
	ok(find("Reveal design:D1/p1/title"), "ref chip")
	all = {}
	rebuild()
	local named = false
	for _, t in all do
		if t[1] == "Layer title" then
			named = true
		end
	end
	ok(named, "the chip shows the layer's name once located")
	click("Keep this version", first)
	eq(last("agent_runs_keep").worker, "w2", "the finished version")
	selection:set({ "kid" })
	click("Merge selected region into the original")
	eq(last("agent_runs_merge").region, "kid")
	rebuild()
	local into = find("Merge into Label")
	ok(into, "ambiguous: the person picks the layer")
	into.on_hover(true)
	eq(P.hover:peek().id, "l1", "hover highlights the candidate")
	into.on_hover(false)
	click("Merge into Label", first)
	eq(last("agent_runs_merge").into, "l2", "the chosen layer")
	eq(toasts[#toasts], "Merged into l2")
	all = {}
	rebuild()
	eq(find("Merge into Label"), nil, "the chooser closes")
	click("Take back frames")
	eq(last("agent_runs_revoke").worker, "w1")
	eq(last("agent_runs_revoke").interrupted, nil, "no claim of a stopped turn")
	eq(find("Stop worker"), nil, "nothing says it stops the turn")
	click("Compact context")
	eq(last("agent_runs_compact").chat, "c1")
	eq(last("agent_runs_compact").did, nil, "compaction does not hold the Design")
	click("Undo dismiss run")
	ok(last("agent_runs_undo"))
	local ref = find("Reveal design:D1/p1/title")
	ref.on_hover(true)
	eq(P.hover:peek().id, "title")
	ref.on_hover(false)
	eq(P.hover:peek(), nil)
	local linked = find("Reveal design:D1/*/lib:card~1")
	linked.on_hover(true)
	eq(P.hover:peek(), nil, "linked targets never highlight a hidden root")
	uses[1]:set("usage")
	all = {}
	rebuild()
	ok(find("Compact"), "compaction offered on the oversized chat")
end)

test("palette, context menu and inspector rows", function()
	local acts = {}
	local ctx = { source = source, selection = function()
		return { "title" }
	end, L = L, Kit = Kit, toast = toast }
	Ext.actions(ctx, function(a)
		table.insert(acts, a)
	end)
	local labels = {}
	for _, a in acts do
		labels[a.label] = a
		eq(a.section, "Agent")
	end
	ok(labels["Agent runs"] and labels["Add selection to agent context"] and labels["Follow Ada"], "rows")
	ok(labels["Take back frames of agent run r1"], "take-back row for the active run")
	labels["Follow Ada"].run()
	eq(P.follow:peek()[DID], "c1")
	local rows = {}
	Ext.context_menu(ctx, { "title" }, function(label)
		table.insert(rows, label)
	end, function() end)
	eq(rows[1], "Add to agent context")
	local sec = Ext.inspector(ctx, { "v1" })
	ok(sec and sec.title == "Agent", "inspector for a leased frame")
	eq(Ext.inspector(ctx, { "elsewhere" }), nil)
end)

-- (169) other shown Designs: tests/agent_context_test.luau

S.finish()
