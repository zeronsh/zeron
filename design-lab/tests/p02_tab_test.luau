--!nonstrict
-- Lane 02 window side: tab/page_source.luau (only the current page's roots
-- and layers, switching, reveal events) and tab/page_find.luau (Find over a
-- page or the document). Run by tests/p02_pages_test.py, which wraps the two
-- sources as ./p02_tab_src and the patched plugin at ../build/design-lab.
local SRC = require("./p02_tab_src")
local Pages = require("../build/design-lab/engine/doc_pages")

local passed, failed = 0, 0
local function test(name, fn)
	local ok, err = pcall(fn)
	if ok then
		passed += 1
		print("ok   " .. name)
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

-- a small `ui`: states and timers
local timers = {}
local function state(_key, value)
	local s = {}
	function s:get() return value end
	function s:peek() return value end
	function s:set(v) value = v end
	return s
end
local ui = { state = state, after = function(_ms, fn) table.insert(timers, fn) end, now = function() return 0 end }

local function load(name, extra)
	local fn = assert(loadstring(SRC[name], name))
	setfenv(fn, setmetatable({
		require = function(path)
			if path == "./pointer" then return { ui = ui } end
			if path == "../engine/doc_pages" then return Pages end
			if extra and extra[path] then return extra[path] end
			error("unexpected require " .. path)
		end,
	}, { __index = getfenv() }))
	return fn()
end

local PSM = load("page_source")
local Find = load("page_find")

local function service()
	local handlers, calls = {}, {}
	return {
		calls = calls,
		on = function(_self, name, fn)
			handlers[name] = fn
			return function() handlers[name] = nil end
		end,
		fire = function(name, e) handlers[name](e) end,
		call = function(_self, name, args)
			table.insert(calls, { name = name, args = args })
			return { after = function(_s, ok) if name == "pages" then ok({ pages = { { id = "a", name = "A" }, { id = "b", name = "Bee" } } }) end end }
		end,
	}
end

local PAGES = { { id = "a", name = "A", count = 2 }, { id = "b", name = "Bee", count = 1 } }
local OF = { s1 = "a", s2 = "a", s3 = "b" }

test("an unpaged design is never filtered", function()
	local ps = PSM.new("d1")
	local r = ps.filter({ pages = { { id = "page", name = "Page 1" } }, order = { "s1", "s2" }, roots = {} }, true)
	eq(#r.order, 2); eq(ps.paged(), false); eq(ps.page:peek(), "page")
	local args = ps.args({ did = "d1" })
	eq(args.page, "page")
end)

test("opening load adopts the service's page and filters order, more, overview", function()
	local ps = PSM.new("d2")
	local a = ps.args({ did = "d2" })
	eq(a.page_current, true, "no page yet: ask for the current one")
	local r = ps.filter({ pages = PAGES, page_of = OF, page = "b", order = { "s1", "s2", "s3", "lib~x" },
		more = { "s1", "s3" }, overview = { { "s1" }, { "s3" } }, roots = {} }, true)
	eq(ps.page:peek(), "b")
	eq(#r.order, 2); eq(r.order[1], "s3"); eq(r.order[2], "lib~x", "linked roots stay on every page")
	eq(#r.more, 1); eq(#r.overview, 1); eq(r.overview[1][1], "s3")
	eq(#ps.full_order(), 4)
end)

test("switching pages reloads and refilters the tree", function()
	local ps = PSM.new("d3")
	local reloaded = 0
	ps.reload = function() reloaded += 1 end
	local tree = state(nil, {})
	ps.attach_tree(tree)
	ps.filter({ pages = PAGES, page_of = OF, page = "a", order = { "s1", "s2", "s3" } }, true)
	local nodes = {
		{ id = "s1", d = 0, t = "frame", name = "One" }, { id = "s1t", d = 1, p = "s1", t = "text", txt = "hello" },
		{ id = "s3", d = 0, t = "frame", name = "Three" }, { id = "s3t", d = 1, p = "s3", t = "text", txt = "hello there" },
	}
	local shown = ps.tree({ nodes = nodes, pages = PAGES, page_of = OF })
	eq(#shown, 2); eq(shown[1].id, "s1")
	eq(ps.set("b"), true); eq(reloaded, 1)
	eq(#tree:peek(), 2); eq(tree:peek()[1].id, "s3")
	eq(ps.set("b"), false, "same page: nothing")
	eq(ps.set("zzz"), false, "unknown page: nothing")
	eq(#ps.tree_all(), 4)
end)

test("a deleted current page falls back to the first and reloads", function()
	local ps = PSM.new("d4")
	local reloaded = 0
	ps.reload = function() reloaded += 1 end
	ps.filter({ pages = PAGES, page_of = OF, page = "b", order = {} }, true)
	ps.filter({ pages = { PAGES[1] }, page_of = { s1 = "a", s2 = "a" }, order = { "s1", "s2" } })
	eq(ps.page:peek(), "a")
	for _, fn in timers do fn() end
	table.clear(timers)
	eq(reloaded, 1)
end)

test("events: pages refresh, agent switch and reveal", function()
	local ps = PSM.new("d5")
	local svc = service()
	local source, offs = {}, {}
	ps.attach(source, svc, offs)
	eq(source.page_source, ps); eq(#offs, 3)
	ps.filter({ pages = { PAGES[1] }, page_of = OF, page = "a", order = {} }, true)
	svc.fire("pages", { did = "d5" })
	eq(#source.pages:peek(), 2, "list refreshed from the service")
	svc.fire("page_view", { did = "d5", current = "b" })
	eq(source.page_reveal:peek(), nil, "the window's own switch is not followed")
	svc.fire("page_view", { did = "d5", current = "b", chat = "c" })
	eq(source.page_reveal:peek().page, "b")
	svc.fire("page_reveal", { did = "d5", page = "a", id = "s1t" })
	eq(source.page_reveal:peek().id, "s1t")
	svc.fire("page_reveal", { did = "other", page = "b", id = "x" })
	eq(source.page_reveal:peek().id, "s1t", "other designs ignored")
end)

test("Find over the page or the whole document", function()
	local ps = PSM.new("d6")
	local tree = state(nil, {})
	ps.attach_tree(tree)
	local source = { did = "d6" }
	ps.attach(source, service(), {})
	ps.filter({ pages = PAGES, page_of = OF, page = "a", order = {} }, true)
	source.tree = tree
	local nodes = {
		{ id = "s1", d = 0, t = "frame", name = "Home" }, { id = "s1t", d = 1, p = "s1", t = "text", name = "", txt = "Price list" },
		{ id = "inst", d = 1, p = "s1", t = "instance", name = "Btn" }, { id = "inst/lbl", d = 2, p = "inst", t = "text", txt = "Price" },
		{ id = "s3", d = 0, t = "frame", name = "Pricing page" }, { id = "s3r", d = 1, p = "s3", t = "rectangle" },
	}
	tree:set(ps.tree({ nodes = nodes, pages = PAGES, page_of = OF }))
	local here = Find.hits(source, "price", "page")
	eq(here.total, 1); eq(here.hits[1].id, "s1t"); eq(here.hits[1].name, "Text"); eq(here.hits[1].ctx, "Home")
	local all = Find.hits(source, "pric", "document")
	eq(all.total, 2)
	eq(all.hits[1].id, "s3", "name match first"); eq(all.hits[1].other, true); eq(all.hits[1].ctx, "Bee")
	eq(Find.hits(source, "#s3r", "page").total, 0, "page scope")
	local byId = Find.hits(source, "#s3r", "document")
	eq(byId.hits[1].name, "Rectangle"); eq(byId.hits[1].ref, "design:d6/b/s3r")
	eq(Find.hits(source, "design:d6/b/s3r", "page").hits[1].id, "s3r", "a link finds its layer anywhere")
	eq(Find.hits(source, "type:rectangle", "document").total, 1)
	eq(Find.hits(source, "   ", "document").total, 0)
	-- the 200 shown, the exact total kept
	local many = {}
	for i = 1, 260 do table.insert(many, { id = "n" .. i, d = 1, p = "s1", t = "text", txt = "row" }) end
	table.insert(many, 1, { id = "s1", d = 0, t = "frame", name = "Home" })
	tree:set(ps.tree({ nodes = many, pages = PAGES, page_of = OF }))
	local r = Find.hits(source, "row", "page")
	eq(#r.hits, 200); eq(r.total, 260)
end)

test("switch mid-glide: camera stops, views kept per page, selection restored", function()
	local toasts = {}
	local Nav = load("page_nav", { ["./kit"] = {}, ["./look"] = {}, ["./toast"] = { show = function(o) table.insert(toasts, o) end } })
	local ps = PSM.new("d7")
	ps.reload = function() end
	local calls = {}
	local source = {
		selection = state(nil, { "s1" }),
		select = function() end,
	}
	ps.attach(source, { on = function() return function() end end, call = function(_s, name, args)
		table.insert(calls, { name = name, args = args })
		return { after = function() end }
	end }, {})
	source.did = "d7"
	ps.filter({ pages = PAGES, page_of = OF, page = "a", order = {} }, true)
	local log = {}
	local view = { x = 10, y = 20, zoom = 2 }
	local api = {
		view = state(nil, view),
		index = state(nil, { by = { s1 = {}, s3 = {} } }),
		zoom_to_root = function(id) table.insert(log, "zoom " .. id) end,
		camera = {
			cancel = function() table.insert(log, "cancel") end,
			get = function() table.insert(log, "get"); return api and api.view:peek() end,
			set = function(v) table.insert(log, "set " .. v.zoom); api.view:set(v) end,
		},
	}
	local get = function() return api end
	eq(Nav.switch(source, get, "b"), true)
	eq(log[1], "cancel", "glide cancelled before the camera is read"); eq(log[2], "get")
	eq(source.page:peek(), "b")
	eq(#source.selection:peek(), 0, "selection is per page")
	eq(api.view:peek(), nil, "first visit: the Canvas fits the page")
	local pv
	for _, c in calls do if c.name == "page_view" and c.args.page == "b" then pv = c.args end end
	eq(pv.for_page, "a"); eq(pv.camera.zoom, 2); eq(pv.selection[1], "s1")
	api.view:set({ x = 0, y = 0, zoom = 0.25 })
	source.selection:set({ "s3" })
	table.clear(log)
	eq(Nav.switch(source, get, "a"), true)
	eq(log[1], "cancel")
	eq(log[3], "set 2", "page a's camera back")
	eq(source.selection:peek()[1], "s1", "page a's selection back")
	-- reveal a layer on another page: switch, select, fit
	table.clear(log)
	Nav.reveal(source, get, "s3")
	eq(source.page:peek(), "b"); eq(source.selection:peek()[1], "s3"); eq(log[#log], "zoom s3")
	-- step wraps around
	Nav.step(source, get, 1)
	eq(source.page:peek(), "a")
	-- links
	eq(Nav.link(source, "b", "s3"), "design:d7/b/s3"); eq(Nav.link(source, nil, "lib~x"), "design:d7/*/lib~x")
end)

-- a service whose answers come from `answers[name](args)`; `hold` keeps a
-- call's answer until release(name)
local function fake_service(answers)
	local calls, held = {}, {}
	local svc = { calls = calls }
	function svc.on() return function() end end
	function svc.call(_s, name, args)
		table.insert(calls, { name = name, args = args })
		return { after = function(_x, ok, _bad)
			local f = answers[name]
			if not f then return end
			if answers.hold and answers.hold[name] then
				held[name] = function() ok(f(args)) end
			else
				ok(f(args))
			end
		end }
	end
	function svc.release(name)
		local f = held[name]
		held[name] = nil
		if f then f() end
	end
	function svc.count(name)
		local n = 0
		for _, c in calls do if c.name == name then n += 1 end end
		return n
	end
	return svc
end
-- runs the timers due now (not the ones they schedule)
local function flush()
	local due = table.clone(timers)
	table.clear(timers)
	for _, fn in due do fn() end
end

local function nav_setup(did, answers, view0)
	local Nav = load("page_nav", { ["./kit"] = {}, ["./look"] = {}, ["./toast"] = { show = function() end } })
	local ps = PSM.new(did)
	ps.reload = function() end
	local source = { selection = state(nil, {}), select = function() end }
	local svc = fake_service(answers)
	ps.attach(source, svc, {})
	source.did = did
	ps.filter({ pages = PAGES, page_of = OF, page = "b", order = {} }, true)
	local api = { view = state(nil, view0), index = state(nil, { by = { s1 = {}, s3 = {} } }) }
	api.camera = {
		cancel = function() end,
		get = function() return api.view:peek() end,
		set = function(v) api.view:set({ x = v.x, y = v.y, zoom = v.zoom }) end,
	}
	return Nav, source, svc, api, function() return api end
end

test("first open: the page's saved camera and selection replace the first fit", function()
	table.clear(timers)
	local saved = { views = { b = { camera = { x = 5, y = 6, zoom = 3 }, selection = { "s3", "gone" } } } }
	local Nav, source, svc, api, get = nav_setup("d8", { page_view = function() return saved end }, nil)
	local stop = Nav.keep_view(source, get, { every = 10 })
	-- the Canvas fits as the first roots appear
	api.view:set({ x = 0, y = 0, zoom = 1 })
	flush()
	eq(api.view:peek().zoom, 3, "saved camera shown"); eq(api.view:peek().x, 5)
	eq(#source.selection:peek(), 1, "only layers still there"); eq(source.selection:peek()[1], "s3")
	-- settled: nothing to save yet
	local before = svc.count("page_view")
	flush()
	eq(svc.count("page_view"), before, "unchanged view is not saved again")
	-- the person pans: saved once it settles, for the current page only
	api.view:set({ x = 50, y = 6, zoom = 3 })
	flush()
	local last = svc.calls[#svc.calls]
	eq(last.name, "page_view"); eq(last.args.for_page, "b"); eq(last.args.camera.x, 50); eq(last.args.page, nil, "no page switch")
	eq(last.args.selection[1], "s3")
	stop()
	flush()
	eq(#timers, 0, "stopped: no more ticks")
end)

test("first open: a camera the person already moved is kept", function()
	table.clear(timers)
	local saved = { views = { b = { camera = { x = 5, y = 6, zoom = 3 } } } }
	local Nav, source, svc, api, get = nav_setup("d9", { page_view = function() return saved end, hold = { page_view = true } }, nil)
	Nav.keep_view(source, get, { every = 10 })
	api.view:set({ x = 0, y = 0, zoom = 1 })
	flush() -- shown: the fit is remembered
	api.view:set({ x = 99, y = 0, zoom = 1 }) -- the person drags before page_view answers
	svc.release("page_view")
	eq(api.view:peek().x, 99, "not overridden")
	table.clear(timers)
end)

test("first open without a saved view keeps the fit; a page switch is saved by switch()", function()
	table.clear(timers)
	local Nav, source, svc, api, get = nav_setup("d10", { page_view = function() return { views = {} } end }, nil)
	Nav.keep_view(source, get, { every = 10 })
	api.view:set({ x = 1, y = 2, zoom = 0.5 })
	flush()
	eq(api.view:peek().zoom, 0.5)
	flush() -- a tick: the view is recorded (a fit is not worth saving)
	local n = svc.count("page_view")
	Nav.switch(source, get, "a")
	eq(svc.count("page_view"), n + 1, "switch saves page b and moves to a")
	flush()
	eq(svc.count("page_view"), n + 1, "the tick after a switch doesn't save again")
	table.clear(timers)
end)

test("components: every page's Components, fetched once, refreshed when the version moves", function()
	local list = { { id = "btn", name = "Button", page = "b", root = "btn", instances = 2 }, { id = "chip", page = "a", root = "s1" } }
	local version = 4
	local svc = fake_service({
		components_doc = function() return { version = version, components = list } end,
		scene = function(args) return { roots = { { id = args.roots[1], nodes = {} } } } end,
	})
	local ps = PSM.new("d11")
	local source = {}
	ps.attach(source, svc, {})
	ps.filter({ pages = PAGES, page_of = OF, page = "a", order = {}, version = 4 }, true)
	eq(svc.count("components_doc"), 0, "nothing fetched before someone asks")
	eq(source.components_loaded(), false)
	source.components_all() -- (this fake answers at once)
	eq(svc.count("components_doc"), 1)
	eq(#source.components_all(), 2, "every page's Components, not only page a's")
	eq(source.components_loaded(), true)
	ps.filter({ pages = PAGES, page_of = OF, order = {}, version = 4 })
	eq(svc.count("components_doc"), 1, "same version: no refetch")
	version = 5
	ps.filter({ pages = PAGES, page_of = OF, order = {}, version = 5 })
	eq(svc.count("components_doc"), 2, "new version: refetched")
	local roots
	source.component_roots({ "btn" }, function(r) roots = r end)
	eq(roots[1].id, "btn"); eq(svc.calls[#svc.calls].args.roots[1], "btn")
	eq(svc.calls[#svc.calls].args.page, nil, "a roots call is never page-filtered")
end)

test("deleting the shown page from its row moves to the next and gives keys back to the canvas", function()
	local Nav, source, svc, api, get = nav_setup("d12", { page = function(a)
		return { pages = { PAGES[1] }, removed = { "s3" } }
	end, page_view = function() return { views = {} } end }, nil)
	local focused = 0
	api.focus = function() focused += 1 end
	eq(source.page:peek(), "b")
	Nav.delete(source, get, "b")
	eq(svc.count("page"), 1)
	eq(source.page:peek(), "a", "the next page is shown")
	eq(focused, 1, "the canvas has the keys again (Ctrl+Z undoes the delete)")
end)

test("after a restart the window opens on its page even when the layer tree answers first", function()
	local list = { { id = "p2", name = "Boards", count = 1 }, { id = "page", name = "Page 1", count = 2 } }
	local of = { s1 = "page", s3 = "p2" }
	local function fresh(did)
		local ps = PSM.new(did)
		ps.reload = function() end
		local source = { selection = state(nil, {}), select = function() end }
		ps.attach(source, fake_service({}), {})
		source.did = did
		return ps, source
	end
	-- this engine's tree names the page
	local ps, source = fresh("d13")
	ps.tree({ nodes = {}, pages = list, page_of = of, page = "page" })
	eq(source.page:peek(), "page")
	ps.filter({ pages = list, page_of = of, page = "page", order = { "s1", "s3" } }, true)
	eq(source.page:peek(), "page")
	-- a tree without the page (an older engine) only guesses: the opening scene answer wins
	local ps2, source2 = fresh("d14")
	ps2.tree({ nodes = {}, pages = list, page_of = of })
	eq(source2.page:peek(), "p2", "a guess until the scene answers")
	local r = ps2.filter({ pages = list, page_of = of, page = "page", order = { "s1", "s3" } }, true)
	eq(source2.page:peek(), "page", "the scene's page replaces the guess")
	eq(#r.order, 1); eq(r.order[1], "s1")
	-- once the person picks a page, later answers never move it
	ps2.set("p2")
	ps2.filter({ pages = list, page_of = of, page = "page", order = {} }, true)
	eq(source2.page:peek(), "p2")
end)

print(`p02 tab: {passed} passed, {failed} failed`)
if failed > 0 then
	error("p02 tab tests failed")
end
