--!nonstrict
-- tab/dev.luau (the second window) under a fake `ui`: open, switch, close,
-- reopen and theme flips hold the shared source exactly once; one service
-- listener; the chooser works by keyboard; a host that never opens the
-- window gets a toast. Run from the repo root:
--   luau design-lab/tests/window_test.luau -a "$(cat design-lab/overlay/tab/dev.luau)"

local SRC = ...
assert(type(SRC) == "string" and #SRC > 0, "pass dev.luau's source after -a")

-- ── a fake ui: nodes are tables; sync() rebuilds what changed ────────────

local function make_ui()
	local U = {}
	local states, current = {}, nil
	U.timers, U.windows, U.commands = {}, {}, {}
	local function state(v)
		local s = { v = v }
		function s:get()
			return self.v
		end
		function s:peek()
			return self.v
		end
		function s:set(x)
			self.v = x
		end
		return s
	end
	local api = {}
	function api.state(key, v)
		states[key] = states[key] or state(v)
		return states[key]
	end
	api.use_state = state
	function api.computed(f)
		return { get = f, peek = f }
	end
	function api.effect(f)
		f()
	end
	function api.on_cleanup(f)
		assert(current, "on_cleanup with no owner")
		table.insert(current, f)
	end
	function api.after(ms, f)
		table.insert(U.timers, f)
	end
	function api.now()
		return 0
	end
	function api.component(f)
		return function(props)
			return { kind = "component", fn = f, props = props }
		end
	end
	function api.presence(key, build, opts)
		return { kind = "presence", key = key, build = build }
	end
	function api.each(list, build, opts)
		return { kind = "each", list = list, build = build }
	end
	function api.show(cond, node)
		return { kind = "show", cond = cond, node = node }
	end
	function api.window(t)
		assert(not U.windows[t.id], "window declared twice")
		U.windows[t.id] = t
	end
	function api.command(t)
		assert(not U.commands[t.id], "command declared twice")
		U.commands[t.id] = t
	end
	U.ui = setmetatable(api, {
		__index = function(_, kind)
			return function(props)
				return { kind = kind, props = props or {} }
			end
		end,
	})

	-- An instance: { node, kids, cleanups, key }.
	local mount, unmount
	local function owned(cleanups, f, ...)
		local was = current
		current = cleanups
		local out = table.pack(f(...))
		current = was
		return table.unpack(out, 1, out.n)
	end
	function unmount(inst)
		for _, k in inst.kids do
			unmount(k)
		end
		inst.kids = {}
		for i = #inst.cleanups, 1, -1 do
			inst.cleanups[i]()
		end
		inst.cleanups = {}
	end
	local function read(v)
		if type(v) == "function" then
			return v()
		elseif type(v) == "table" and v.get then
			return v:get()
		end
		return v
	end
	function mount(node)
		local inst = { node = node, kids = {}, cleanups = {} }
		U.sync(inst)
		return inst
	end
	function U.sync(inst)
		local n = inst.node
		if n.kind == "presence" then
			local k = n.key()
			if k ~= inst.key or inst.built == nil then
				unmount(inst)
				inst.key, inst.built = k, true
				if k ~= nil then
					local child = owned(inst.cleanups, n.build, k)
					table.insert(inst.kids, mount(child))
				end
				return
			end
		elseif n.kind == "component" then
			if not inst.built then
				inst.built = true
				table.insert(inst.kids, mount(owned(inst.cleanups, n.fn, n.props)))
				return
			end
		elseif n.kind == "each" then
			unmount(inst)
			for i, item in read(n.list) do
				table.insert(inst.kids, mount(owned(inst.cleanups, n.build, item, i)))
			end
			return
		elseif n.kind == "show" then
			local on = read(n.cond) and true or false
			if on ~= inst.on then
				unmount(inst)
				inst.on = on
				if on then
					table.insert(inst.kids, mount(n.node))
				end
				return
			end
		elseif not inst.built then
			inst.built = true
			for k, v in n.props or {} do
				if type(v) == "function" and type(k) == "number" then
					v() -- reactive text
				elseif type(v) == "table" and v.kind and type(k) == "number" then
					table.insert(inst.kids, mount(v))
				end
			end
			if n.props and n.props.bg then
				read(n.props.bg)
			end
			return
		end
		for _, k in inst.kids do
			U.sync(k)
		end
		if n.props and type(n.props.bg) == "function" then
			n.props.bg()
		end
	end
	U.mount, U.unmount = mount, unmount
	function U.find(inst, id)
		if inst.node.props and inst.node.props.id == id then
			return inst.node
		end
		for _, k in inst.kids do
			local f = U.find(k, id)
			if f then
				return f
			end
		end
		return nil
	end
	function U.count(inst, kind)
		local n = if inst.node.kind == kind then 1 else 0
		for _, k in inst.kids do
			n += U.count(k, kind)
		end
		return n
	end
	function U.flush()
		local t = U.timers
		U.timers = {}
		for _, f in t do
			f()
		end
	end
	return U
end

-- ── the plugin around it ─────────────────────────────────────────────────

local function make_world(with_hold)
	local U = make_ui()
	local W = { U = U, calls = 0, listeners = {}, toasts = {}, shells = {}, sources = {} }
	W.list = {
		{ did = "d1", name = "Alpha" },
		{ did = "d2", name = "Beta" },
		{ did = "d3", name = "Gamma" },
	}
	local service = {}
	function service:call(name, args)
		assert(name == "designs")
		W.calls += 1
		return {
			after = function(_, ok)
				ok({ designs = W.list })
			end,
		}
	end
	function service:on(name, f)
		table.insert(W.listeners, { name = name, f = f })
		return function() end
	end
	local zeron = {
		service = function()
			return service
		end,
		toast = function(t)
			table.insert(W.toasts, t)
		end,
	}
	local function look(dark)
		return { canvas = if dark then "#000" else "#fff", dark = dark }
	end
	local stubs = {
		["./pointer"] = { ui = U.ui },
		["./look"] = { of = look, UI = "Rubik" },
		["./guard"] = {
			service = function(s)
				return s
			end,
		},
		["./kit"] = {
			button = function(_, o)
				return U.ui.button { id = o.id, on_click = o.on_click }
			end,
		},
		["./states"] = {
			Loading = function()
				return U.ui.div { id = "state-loading" }
			end,
			Error = function(_, o)
				return U.ui.div { id = "state-error", on_click = o.other }
			end,
			Deleted = function(_, o)
				return U.ui.div { id = "state-deleted", on_click = o.other }
			end,
		},
	}
	local f = assert(loadstring(SRC, "=dev.luau"))
	setfenv(f, setmetatable({
		require = function(path)
			return assert(stubs[path], "unexpected require " .. path)
		end,
	}, { __index = getfenv(1) }))
	W.M = f()
	W.dark = U.ui.state("test.dark", false)
	W.Shell = {
		Shell = function(p)
			table.insert(W.shells, p)
			return U.ui.div { id = "shell-" .. p.id }
		end,
	}
	function W.source_of(did, name)
		local h = W.sources[did]
		if not h then
			h = { source = { did = did, status = U.ui.use_state("ready"), reload = function() end }, uses = 0 }
			W.sources[did] = h
		end
		return h.source, h
	end
	local hold = if with_hold
		then function(did, held)
			held.uses += 1
			U.ui.on_cleanup(function()
				held.uses -= 1
			end)
		end
		else nil
	W.M.register(zeron, W.Shell, W.source_of, W.dark, hold)
	W.win = U.windows["lab-window"]
	function W.mount()
		W.root = U.mount(W.win[1])
	end
	function W.sync()
		U.sync(W.root)
	end
	function W.uses(did)
		return if W.sources[did] then W.sources[did].uses else 0
	end
	function W.find(id)
		return U.find(W.root, id)
	end
	function W.emit(name, e)
		for _, l in W.listeners do
			if l.name == name then
				l.f(e)
			end
		end
	end
	return W
end

-- ── tests ────────────────────────────────────────────────────────────────

local passed, failed = 0, 0
local function test(name, f)
	local ok, err = pcall(f)
	if ok then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. ": " .. tostring(err))
	end
end
local function eq(a, b, what)
	if a ~= b then
		error(`{what or "value"}: expected {tostring(b)}, got {tostring(a)}`, 2)
	end
end

test("declares one window and the menu command, once", function()
	local W = make_world(true)
	eq(W.win.title, "Design Lab")
	local c = W.U.commands["open-window"]
	eq(c.title, "Design Lab: Open second window")
	eq(c.menu, "Window")
	W.M.register({ service = W.U.ui.state }, W.Shell, W.source_of, W.dark) -- again: ignored
	eq(#W.listeners, 1, "listeners")
end)

test("closed builds nothing and asks nothing", function()
	local W = make_world(true)
	W.mount()
	eq(W.calls, 0, "calls")
	eq(#W.root.kids[1].kids, 0, "built")
end)

test("menu opens the chooser of recent designs", function()
	local W = make_world(true)
	W.mount()
	W.U.commands["open-window"].run()
	W.sync()
	eq(W.win.open:peek(), true, "open")
	eq(W.calls, 1, "designs asked")
	assert(W.find("lab-window-chooser"), "chooser")
	assert(W.find("lab-window-design-d3"), "row d3")
	eq(W.find("lab-window-back"), nil, "no Cancel without a design")
	eq(#W.shells, 0, "no editor")
end)

test("keyboard: filter, arrows, enter opens; esc closes", function()
	local W = make_world(true)
	W.mount()
	W.M.open(nil)
	W.sync()
	local input = W.find("lab-window-filter")
	input.props.on_mount({ focus = function()
		return true
	end })
	input.props.value:set("a") -- Alpha, Beta, Gamma all match
	W.sync()
	input.props.on_key({ key = "ArrowDown" })
	input.props.on_key({ key = "ArrowDown" })
	input.props.on_key({ key = "ArrowDown" }) -- wraps to the first
	input.props.on_key({ key = "ArrowDown" })
	input.props.on_key({ key = "Enter" })
	W.sync()
	eq(W.shells[#W.shells].source.did, "d2", "picked")
	eq(W.shells[#W.shells].id, "lab-window-d2", "shell id")
	eq(W.uses("d2"), 1, "held")
	-- filter narrows
	W.find("lab-window-switch").props.on_click()
	W.sync()
	input = W.find("lab-window-filter")
	input.props.value:set("gam")
	W.sync()
	eq(W.find("lab-window-design-d1"), nil, "filtered out")
	assert(W.find("lab-window-design-d3"), "match")
	-- esc with a design behind goes back to it
	input.props.on_key({ key = "Escape" })
	W.sync()
	eq(W.uses("d2"), 1, "back")
	-- esc with none closes
	local V = make_world(true)
	V.mount()
	V.M.open(nil)
	V.sync()
	V.find("lab-window-filter").props.on_key({ key = "Escape" })
	eq(V.win.open:peek(), false, "closed")
end)

test("open(did) holds once; switch, reopen and theme keep the count right", function()
	local W = make_world(true)
	W.mount()
	W.M.open("d1", "Alpha")
	W.sync()
	eq(W.uses("d1"), 1, "d1 held")
	W.M.open("d2", "Beta")
	W.sync()
	eq(W.uses("d1"), 0, "d1 released")
	eq(W.uses("d2"), 1, "d2 held")
	W.dark:set(true)
	W.sync()
	eq(W.uses("d2"), 1, "theme flip")
	eq(W.shells[#W.shells].dark, true, "dark shell")
	eq(W.root.node.props.bg(), "#000", "dark bg")
	-- the chooser over a design lets it go; picking the same holds again
	W.find("lab-window-switch").props.on_click()
	W.sync()
	eq(W.uses("d2"), 0, "chooser")
	assert(W.find("lab-window-back"), "Cancel")
	W.find("lab-window-design-d2").props.on_click()
	W.sync()
	eq(W.uses("d2"), 1, "picked again")
	-- closed by the window's ×: let go
	W.win.open:set(false)
	W.sync()
	eq(W.uses("d2"), 0, "closed")
	eq(#W.root.kids[1].kids, 0, "nothing built")
	-- the menu reopens the last design
	W.U.commands["open-window"].run()
	W.sync()
	assert(W.find("lab-window-chooser"), "menu shows the chooser")
	W.find("lab-window-back").props.on_click()
	W.sync()
	eq(W.uses("d2"), 1, "reopened")
	eq(#W.listeners, 1, "one listener throughout")
end)

test("designs events refresh only while shown; renames show", function()
	local W = make_world(true)
	W.mount()
	W.emit("designs", {})
	eq(W.calls, 0, "closed")
	W.M.open("d1", "Alpha")
	W.sync()
	local before = W.calls
	W.list = { { did = "d1", name = "Alpha 2" } }
	W.emit("designs", {})
	eq(W.calls, before + 1, "asked")
	W.sync()
	local bar = W.find("lab-window-bar")
	eq(bar.props[1].props[1](), "Alpha 2", "renamed")
end)

test("deleted and error states offer the chooser", function()
	local W = make_world(true)
	W.mount()
	W.M.open("d1", "Alpha")
	W.sync()
	W.sources.d1.source.status:set("deleted")
	W.sync()
	local del = W.find("state-deleted")
	assert(del, "deleted state")
	del.props.on_click()
	W.sync()
	assert(W.find("lab-window-chooser"), "chooser")
	eq(W.uses("d1"), 0, "released")
	W.sources.d1.source.status:set("error: not_found")
	W.find("lab-window-design-d1").props.on_click()
	W.sync()
	assert(W.find("state-error"), "error state")
	eq(W.uses("d1"), 1, "held while erroring")
end)

test("without hold the source is still held while shown", function()
	local W = make_world(false)
	W.mount()
	W.M.open("d3")
	W.sync()
	eq(W.uses("d3"), 1, "held")
	W.win.open:set(false)
	W.sync()
	eq(W.uses("d3"), 0, "released")
end)

test("a host that never opens the window: toast, state reset", function()
	local W = make_world(true)
	W.M.open("d1") -- nothing mounts the window
	W.U.flush()
	eq(W.win.open:peek(), false, "reset")
	eq(#W.toasts, 1, "toast")
	local V = make_world(true)
	V.mount()
	V.M.open("d1")
	V.sync()
	V.U.flush()
	eq(V.win.open:peek(), true, "stays open")
	eq(#V.toasts, 0, "no toast")
end)

print(`{passed} passed, {failed} failed`)
if failed > 0 then
	error("window tests failed")
end
