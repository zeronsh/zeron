--!nonstrict
-- tab/agent_presence.luau (lane 24) with a mocked ui and service: board
-- data loading, live chips, hover highlight (never navigates or selects),
-- reveal through the service's `reveal` with a local fallback, follow, and
-- worker visibility. Run from design-lab:
--   luau tests/agent_presence_test.luau -a "$(cat overlay/tab/agent_presence.luau)"
local S = require("./review_support")
local Runs = require("../overlay/engine/agent_runs")
local test, eq, ok = S.test, S.eq, S.ok

-- ── a small reactive ui ──────────────────────────────────────────────────
local effects = {}
local function rerun()
	for _, f in table.clone(effects) do
		f()
	end
end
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
		rerun()
	end
	if type(name) == "string" then
		named[name] = s
	end
	return s
end
local built = 0
local function node(kind)
	return function(t)
		built += 1
		return { kind = kind, props = t }
	end
end
local ui = {
	state = state,
	use_state = function(v)
		return state(nil, v)
	end,
	computed = function(f)
		return { get = function()
			return f()
		end, peek = function()
			return f()
		end }
	end,
	effect = function(f)
		table.insert(effects, f)
		f()
	end,
	each = function(list, fn, _o)
		for _, it in list:get() do
			fn(it)
		end
		return { kind = "each" }
	end,
	show = function(_f, n)
		return n
	end,
	presence = function(_f, b)
		return { kind = "presence", build = b }
	end,
	div = node("div"), row = node("row"), column = node("column"), text = node("text"), button = node("button"),
	now = function()
		return 1000000
	end,
}

-- ── the service ──────────────────────────────────────────────────────────
local calls, handlers, listeners = {}, {}, {}
local function promise(okv, errv)
	return { after = function(_self, okf, errf)
		if errv ~= nil then
			if errf then
				errf(errv)
			end
		elseif okf then
			okf(okv)
		end
	end }
end
local svc = {
	call = function(_self, name, args)
		table.insert(calls, { name = name, args = args })
		local h = handlers[name]
		if not h then
			return promise(nil, "failed: no " .. name)
		end
		local r, e = h(args)
		return promise(r, e)
	end,
	on = function(_self, name, fn)
		listeners[name] = fn
		return function() end
	end,
}
local function count(name)
	local n = 0
	for _, c in calls do
		if c.name == name then
			n += 1
		end
	end
	return n
end

local L = { accent = "#4f5bff", fg = "#000000" }
local Kit = { icon = function(n, s)
	return { kind = "icon", name = n, size = s }
end }
local mod = assert(loadstring(...))
setfenv(mod, setmetatable({ require = function(name)
	if name == "./pointer" then
		return { ui = ui }
	elseif name == "./kit" then
		return Kit
	elseif name == "./look" then
		return { UI = "Rubik", of = function()
			return L
		end }
	elseif name == "./guard" then
		return { service = function(raw)
			return raw
		end }
	elseif name == "../engine/agent_runs" then
		return Runs
	elseif name == "../zeron" then
		return function()
			return { service = function()
				return svc
			end }
		end
	end
	error("unexpected require " .. name)
end }, { __index = getfenv() }))
local P = mod()

-- ── fixtures ─────────────────────────────────────────────────────────────
local DID = "D1"
local board = {
	did = DID, version = 7, prefs = {},
	runs = { { id = "r1", state = "working", workers = {
		{ id = "w1", name = "Ada", chat = "c1", state = "working", scope = { "v1" }, color = "#7c5cff", model = "claude-opus-5-5", done = 1, total = 4 },
		{ id = "w2", name = "Bo", chat = "c2", state = "done", scope = { "v2" }, color = "#16a34a" },
	} } },
}
handlers.agent_runs = function(args)
	return Runs.copy(board)
end
local nodes = {
	title = { name = "Title", path = { "home", "title" }, root = "home", page = "p1", sig = "1:a" },
	home = { name = "Home", path = { "home" }, root = "home", page = "p1", sig = "9:z" },
}
handlers.agent_runs_locate = function(args)
	local out = {}
	for _, id in args.ids do
		out[id] = nodes[id]
	end
	return { version = 7, nodes = out }
end
handlers.agent_runs_prefs = function(args)
	for k, v in args.prefs do
		board.prefs[k] = v
	end
	return { prefs = board.prefs }
end

test("load fetches the board once per call and listens for changes", function()
	P.load(DID)
	eq(count("agent_runs"), 1)
	eq(P.data:get()[DID].version, 7)
	board.version = 8
	listeners.agent_runs({ did = DID })
	eq(P.data:get()[DID].version, 8, "the event reloads")
	listeners.agent_runs({ did = "other" })
	eq(count("agent_runs"), 2, "other boards are ignored")
end)

test("layer chips: located, revision aware, refreshed, in the message", function()
	local got
	P.add_layers(DID, { "title", "ghost" }, nil, function(n)
		got = n
	end)
	eq(got, 1, "only layers that exist")
	local chips = P.chips_of(DID)
	eq(#chips, 1)
	eq(chips[1].key, "layer:D1@7:title")
	eq(chips[1].ref, "design:D1/p1/title")
	local lines = P.chip_lines(DID)
	eq(lines[1], "Context:")
	ok(string.find(lines[2], "design:D1/p1/title", 1, true))
	nodes.title.sig = "2:b"
	P.refresh_chips(DID)
	eq(P.chips_of(DID)[1].status, "changed")
	nodes.title = nil
	P.refresh_chips(DID)
	eq(P.chips_of(DID)[1].status, "missing")
	eq(#P.chip_lines(DID), 0, "a deleted layer leaves the message")
	P.remove_chip(DID, "layer:D1@7:title")
	eq(#P.chips_of(DID), 0)
end)

local selected, zoomed = {}, {}
local view = state(nil, { x = 10, y = 20, zoom = 2 })
local index = state(nil, { by = {
	v1 = { bounds = { 0, 0, 100, 50 } }, v2 = { bounds = { 200, 0, 100, 50 } }, n9 = { bounds = { 5, 5, 10, 10 } },
} })
local api = {
	view = view, index = index,
	select = function(ids)
		table.insert(selected, ids[1])
	end,
	zoom_to_node = function(id)
		table.insert(zoomed, id)
	end,
}
local fx = state(nil, {})
local layer
test("the canvas layer builds cursors and frame progress for visible workers", function()
	built = 0
	layer = P.Layer { id = "t", did = DID, source = { agent_fx = fx }, api = function()
		return api
	end, ready = function()
		return true
	end, size = function()
		return { w = 800, h = 600 }
	end, dark = function()
		return false
	end }
	ok(layer and layer.kind == "div")
	ok(built > 10, "badges and cursor built")
	eq(#selected + #zoomed, 0, "mounting moves nothing")
end)

test("hover highlights without selecting or moving the camera", function()
	P.hover:set({ did = DID, id = "n9" })
	eq(#selected, 0)
	eq(#zoomed, 0)
	P.hover:set(nil)
	eq(#selected + #zoomed, 0)
end)

test("reveal goes through the service, else selects and zooms here, once", function()
	handlers.reveal = function(args)
		return { did = args.did, page = "p1", id = args.id }
	end
	P.reveal(DID, "n9")
	eq(count("reveal"), 1)
	eq(selected[#selected], "n9", "selected after the page switch")
	eq(#zoomed, 0, "the service fitted it")
	handlers.reveal = nil
	P.reveal(DID, "v2")
	eq(count("reveal"), 2)
	eq(zoomed[#zoomed], "v2", "local fallback zooms")
	rerun()
	eq(count("reveal"), 2, "a request runs once")
	P.reveal("other-board", "x")
	eq(count("reveal"), 2, "other boards' requests are left alone")
end)

test("follow zooms to the followed worker's newest change", function()
	local before = #zoomed
	P.put(P.follow, DID, "c1")
	eq(#zoomed, before + 1, "falls back to the worker's frame or focus")
	ui.now = function()
		return 2000000
	end
	fx:set({ { id = "v1", chat = "c1", at = 1, kind = "edit" }, { id = "n9", chat = "c1", at = 5, kind = "new" }, { id = "v2", chat = "c2", at = 9 } })
	eq(zoomed[#zoomed], "n9")
	P.put(P.follow, DID, nil)
	local n = #zoomed
	fx:set({ { id = "v1", chat = "c1", at = 10 } })
	eq(#zoomed, n, "not following")
end)

test("prefs: hidden workers and cursors persist through the service", function()
	P.set_prefs(DID, { hidden = { c1 = true }, size = "l", cursors = false })
	eq(count("agent_runs_prefs"), 1)
	local p = P.prefs(DID)
	eq(p.size, "l")
	eq(p.cursors, false)
	ok(p.hidden.c1)
end)

S.finish()
