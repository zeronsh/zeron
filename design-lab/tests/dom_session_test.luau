--!nonstrict
-- Lane 20: the window side of the DOM bridge (tab/dom_session): the JSON the
-- page gets, injection and retry, promise results by polling, picker events,
-- page loss, timeouts, agent consent and the service relay.
-- Run: luau design-lab/tests/dom_session_test.luau
-- Needs the assembled plugin at design-lab/build/design-lab (parity/loader.py
-- --only 01,20 output, or a private copy with the overlay and
-- engine/dom_bridge_js.luau in it).

local S = require("./review_support")
local Session = require("../build/design-lab/tab/dom_session")
local test, eq, ok = S.test, S.eq, S.ok

-- A page: `answer(fn, args_json, id)` decides what each call returns.
local function page(answer: (string, string, string) -> any)
	local p = { evals = {}, installed = false, queue = {}, throws = false, gone = false, refuse = false }
	function p.eval(js: string, cb: (any, string?) -> ())
		table.insert(p.evals, js)
		if p.throws then
			error("webview closed")
		end
		if string.find(js, "window.__zeronDom.take()", 1, true) then
			if p.gone then
				cb("gone", nil)
				return
			end
			local q = p.queue
			p.queue = {}
			cb(q, nil)
			return
		end
		if string.find(js, "__zeronDom ? window.__zeronDom.version", 1, true) then
			if p.refuse then
				cb(0, nil)
			else
				p.installed = true
				cb(3, nil)
			end
			return
		end
		if not p.installed then
			cb("__missing__", nil)
			return
		end
		local args = string.match(js, "var a=(.-);a%.id=")
		local id = string.match(js, 'a%.id="([^"]+)"')
		local fn = string.match(args or "", '"fn":"(%w+)"')
		cb(answer(fn, args, id), nil)
	end
	return p
end

-- Timers run when the test says so.
local function clock()
	local c = { pending = {} }
	function c.after(_sec: number, fn: () -> ())
		table.insert(c.pending, fn)
	end
	function c.run(n: number?)
		for _ = 1, n or 1 do
			local list = c.pending
			c.pending = {}
			for _, fn in list do
				fn()
			end
		end
	end
	return c
end

local function session(p: any, c: any?): any
	return Session.new({}, "pg", { eval = p.eval, after = (c or clock()).after, script = function()
		return "/*bridge*/"
	end })
end

test("encode: JSON the page can read", function()
	eq(Session.encode({ 1, 2, "a" }), '[1,2,"a"]')
	eq(Session.encode({}), "{}")
	eq(Session.encode({ fn = "inspect" }), '{"fn":"inspect"}')
	eq(Session.encode('a"b\\c\n\t\1'), '"a\\"b\\\\c\\n\\t\\u0001"')
	eq(Session.encode("x\226\128\168y\226\128\169"), '"x\\u2028y\\u2029"')
	eq(Session.encode({ n = 0 / 0, i = math.huge, b = false }) ~= nil, true)
	ok(string.find(Session.encode({ n = 0 / 0 }), '"n":null', 1, true), "NaN is null")
	ok(string.find(Session.encode({ i = -math.huge }), '"i":null', 1, true), "infinity is null")
	eq(Session.encode({ f = function() end }), '{"f":null}')
	eq(Session.encode({ a = { b = { 1.5 } } }), '{"a":{"b":[1.5]}}')
	-- keys that are not strings are left out of objects
	local mixed = { x = 1 }
	mixed[true] = 2
	eq(Session.encode(mixed), '{"x":1}')
end)

test("call: injects on first use, retries once and answers", function()
	local p = page(function(fn, args)
		return { fn = fn, args = args }
	end)
	local s = session(p)
	local got, err
	s:call({ fn = "inspect", selector = "#hero" }, function(r, e)
		got, err = r, e
	end)
	eq(err, nil)
	eq(got.fn, "inspect")
	ok(string.find(got.args, '"selector":"#hero"', 1, true), "args reach the page")
	eq(#p.evals, 3, "missing, inject, retry")
	ok(string.find(p.evals[2], "/*bridge*/", 1, true), "the bridge script is injected")
	-- once there, one eval per call
	s:call({ fn = "ping" }, function() end)
	eq(#p.evals, 4)
end)

test("call: a page that refuses the script is an error, not a loop", function()
	local p = page(function()
		return {}
	end)
	p.refuse = true
	local err
	session(p):call({ fn = "ping" }, function(_, e)
		err = e
	end)
	eq(err, "The page refused the inspector script")
	eq(#p.evals, 2)
end)

test("call: the script vanishing again after injection gives up", function()
	local p = page(function()
		return "__missing__"
	end)
	local err
	session(p):call({ fn = "ping" }, function(_, e)
		err = e
	end)
	eq(err, "The inspector script isn't running on this page")
end)

test("call: page errors and broken handles come back as errors", function()
	local p = page(function(fn)
		return { error = "No element matches #nope" }
	end)
	p.installed = true
	local r, err
	session(p):call({ fn = "inspect", selector = "#nope" }, function(a, b)
		r, err = a, b
	end)
	eq(err, "No element matches #nope")
	eq(r.error, err)
	p.throws = true
	session(p):call({ fn = "ping" }, function(_, b)
		err = b
	end)
	ok(string.find(err, "webview closed", 1, true), err)
	local cyclic = {}
	cyclic.self = cyclic
	session(page(function() end)):call({ fn = "ping", c = cyclic }, function(_, b)
		err = b
	end)
	eq(err, "The request could not be encoded")
end)

test("promise calls: polled with take until their result arrives", function()
	local p = page(function(fn, _, id)
		return { __pending = id }
	end)
	p.installed = true
	local c = clock()
	local s = session(p, c)
	local got, err
	s:call({ fn = "capture", scope = "page" }, function(r, e)
		got, err = r, e
	end)
	eq(got, nil)
	eq(#c.pending, 1, "polling started")
	c.run() -- empty take
	eq(got, nil)
	table.insert(p.queue, { type = "result", id = "pg:1", result = { format = "zeron-dom-capture/1" } })
	table.insert(p.queue, { type = "result", id = "someone-else", result = {} })
	c.run()
	eq(err, nil)
	eq(got.format, "zeron-dom-capture/1")
	-- nothing waiting: the next tick stops polling
	c.run()
	eq(#c.pending, 0)
	eq(s.polling, false)
	-- a promise that fails
	s:call({ fn = "screenshot" }, function(r, e)
		got, err = r, e
	end)
	table.insert(p.queue, { type = "result", id = "pg:2", result = { error = "The page is too large to picture" } })
	c.run()
	eq(err, "The page is too large to picture")
end)

test("promise calls: page loss and timeouts fail what is waiting", function()
	local p = page(function(_, _, id)
		return { __pending = id }
	end)
	p.installed = true
	local c = clock()
	local s = session(p, c)
	local err
	s:call({ fn = "capture" }, function(_, e)
		err = e
	end)
	p.gone = true
	c.run()
	eq(err, "The page changed before it answered")
	eq(next(s.waiting), nil)

	p.gone = false
	local was = Session.TIMEOUT
	Session.TIMEOUT = 0.3
	err = nil
	s:call({ fn = "capture" }, function(_, e)
		err = e
	end)
	c.run(2)
	eq(err, nil)
	c.run(2)
	eq(err, "The page took too long to answer")
	Session.TIMEOUT = was
end)

test("picker: events reach listeners until stop", function()
	local p = page(function(fn)
		return { ok = true, fn = fn }
	end)
	p.installed = true
	local c = clock()
	local s = session(p, c)
	local seen = {}
	local off = s:on_event(function(e)
		table.insert(seen, e.type)
	end)
	s:on_event(function()
		error("a listener that throws doesn't stop the others")
	end)
	local started
	s:pick("inspect", { accent = "#4f7cff" }, function(r)
		started = r
	end)
	eq(started.fn, "pick")
	eq(s.picking, true)
	table.insert(p.queue, { type = "select", ref = "d3", nonce = 2 })
	table.insert(p.queue, { type = "measure", a = "d3", b = "d4" })
	c.run()
	eq(table.concat(seen, ","), "select,measure")
	table.insert(p.queue, { type = "stop", items = {} })
	c.run()
	eq(s.picking, false)
	c.run()
	eq(#c.pending, 0, "polling ends with the picker")
	off()
	s:pick("measure")
	table.insert(p.queue, { type = "select" })
	c.run()
	eq(#seen, 3, "an unsubscribed listener hears nothing")
	-- the page going away ends picking with a stop event
	local stops = {}
	s:on_event(function(e)
		if e.type == "stop" then
			table.insert(stops, e)
		end
	end)
	p.gone = true
	c.run()
	eq(#stops, 1)
	eq(stops[1].gone, true)
	eq(s.picking, false)
	-- stop() asks the page too
	p.gone = false
	s:stop()
	ok(string.find(p.evals[#p.evals], '"fn":"stop"', 1, true), "stop sent")
end)

test("agents: reads always, actions only with consent", function()
	eq(Session.allowed("k", { fn = "capture" }), true)
	eq(Session.allowed("k", { fn = "inspect" }), true)
	local yes, why = Session.allowed("k", { fn = "act", action = "click" })
	eq(yes, false)
	ok(string.find(why, "Let agents control", 1, true), why)
	eq((Session.allowed("k", { fn = "eval" })), false)
	eq((Session.allowed("k", nil)), false)
	eq((Session.allowed("k", { fn = 3 })), false)
	Session.set_agents("k", true, { live = false, service = {} })
	eq(Session.allowed("k", { fn = "act" }), true)
	eq(Session.allowed("other", { fn = "act" }), false)
	Session.set_agents("k", false, { live = false })
	eq(Session.allowed("k", { fn = "act" }), false)
end)

-- The service as the relay sees it.
local function service()
	local sv = { handlers = {}, calls = {} }
	function sv:on(name, fn)
		self.handlers[name] = fn
	end
	function sv:call(name, args)
		table.insert(self.calls, { name = name, args = args })
		return {
			after = function(_, okf)
				okf(nil)
			end,
		}
	end
	function sv:replies()
		local out = {}
		for _, c in self.calls do
			if c.name == "dom_reply" then
				table.insert(out, c.args)
			end
		end
		return out
	end
	return sv
end

test("relay: answers agents from the live page, with its gates", function()
	local sv = service()
	local cur = nil
	local subs = {}
	local p = page(function(fn, args)
		return { fn = fn, args = args }
	end)
	p.installed = true
	local scope_ok = true
	local live = {
		current = function()
			return cur
		end,
		subscribe = function(fn)
			table.insert(subs, fn)
			return function() end
		end,
		eval = p.eval,
		in_scope = function()
			return scope_ok
		end,
	}
	Session.start_relay({ service = sv, live = live })
	-- told at start: nothing open
	eq(sv.calls[1].name, "dom_status")
	eq(sv.calls[1].args.open, false)

	local h = sv.handlers.dom_request
	h({ id = "r1", call = { fn = "capture" } })
	eq(sv:replies()[1].result.error, "No live browser. Select a browser layer and choose Go live.")

	cur = { key = "live-1", web = {}, url = "https://example.test/", title = "Example" }
	for _, fn in subs do
		fn(cur)
	end
	local last = sv.calls[#sv.calls]
	eq(last.name, "dom_status")
	eq(last.args.open, true)
	eq(last.args.url, "https://example.test/")
	eq(last.args.agents, false)

	h({ id = "r2", call = { fn = "capture", scope = "page" } })
	local r2 = sv:replies()[2]
	eq(r2.id, "r2")
	eq(r2.result.fn, "capture")
	ok(string.find(r2.result.args, '"post":true', 1, true), "relay results are posted for the window")

	h({ id = "r3", call = { fn = "act", action = "click", selector = "#buy" } })
	ok(string.find(sv:replies()[3].result.error, "Let agents control", 1, true), "act needs consent")

	Session.set_agents("https://example.test", true, { live = live, service = sv })
	eq(sv.calls[#sv.calls].args.agents, true)
	h({ id = "r4", call = { fn = "act", action = "click", selector = "#buy" } })
	eq(sv:replies()[4].result.fn, "act")

	scope_ok = false
	h({ id = "r5", call = { fn = "inspect" } })
	eq(sv:replies()[5].result.error, "The page left the site this browser was opened for")

	-- malformed requests are ignored, not answered
	local before = #sv:replies()
	h({ call = { fn = "inspect" } })
	h("junk")
	eq(#sv:replies(), before)
	eq(Session.key_of("https://example.test/a/b?c"), "https://example.test")
	eq(Session.key_of(nil), "page")
	Session.set_agents("https://example.test", false, { live = live, service = sv })
end)

test("consent: one live session, its current origin, gone when the session changes", function()
	local sv = service()
	local subs = {}
	local p = page(function(fn, args)
		return { fn = fn, args = args }
	end)
	p.installed = true
	local web = { url = "https://shop.test/cart" }
	local cur = { key = "s1", web = web, url = "https://shop.test/", title = "Shop" }
	local live = {
		current = function() return cur end,
		subscribe = function(fn) table.insert(subs, fn) return function() end end,
		eval = p.eval,
		in_scope = function(u) return string.sub(u, 1, 17) == "https://shop.test" end,
	}
	Session.start_relay({ service = sv, live = live })
	local h = sv.handlers.dom_request
	Session.set_agents("https://shop.test", true, { live = live, service = sv })
	eq(Session.agents["https://shop.test"], "s1@0", "consent names the session and its epoch")
	h({ id = "a1", call = { fn = "act", action = "click", selector = "#buy" } })
	local r = sv:replies()[#sv:replies()].result
	eq(r.fn, "act")
	ok(string.find(r.args, '"origin":"https://shop.test"', 1, true), "the page re-checks the origin")
	-- the webview navigated to another site before the session record caught up
	web.url = "https://evil.test/"
	h({ id = "a2", call = { fn = "act", action = "click", selector = "#buy" } })
	ok(string.find(sv:replies()[#sv:replies()].result.error, "Let agents control", 1, true), "no consent on another origin")
	web.url = "https://shop.test/cart"
	-- another session goes live: the consent of s1 ends
	cur = { key = "s2", web = web, url = "https://shop.test/", title = "Shop" }
	for _, fn in subs do fn(cur) end
	eq(Session.agents["https://shop.test"], nil)
	h({ id = "a3", call = { fn = "act", action = "click", selector = "#buy" } })
	ok(string.find(sv:replies()[#sv:replies()].result.error, "Let agents control", 1, true), "a new session asks again")
	-- consent from a session that isn't live doesn't count
	Session.agents["https://shop.test"] = "s1@0"
	eq((Session.allowed("https://shop.test", { fn = "act" }, "s2@0")), false)
	eq((Session.allowed("https://shop.test", { fn = "act" }, "s1@0")), true)
	eq((Session.allowed("https://shop.test", { fn = "act" }, "s1@1")), false, "a later epoch asks again")
	Session.agents["https://shop.test"] = nil
	-- Play sessions and sessions closed to agents answer nothing, not even reads
	cur = { key = "s3", web = web, url = "https://shop.test/", title = "Shop", place = "play" }
	for _, fn in subs do fn(cur) end
	eq(sv.calls[#sv.calls].args.open, false)
	h({ id = "a4", call = { fn = "inspect" } })
	ok(string.find(sv:replies()[#sv:replies()].result.error, "presented in Play", 1, true), "play refuses agents")
	cur = { key = "s4", web = web, url = "https://shop.test/", title = "Shop", agents = false }
	h({ id = "a5", call = { fn = "capture" } })
	eq(sv:replies()[#sv:replies()].result.error, "The live browser is closed to agents")
end)

-- With lane 19's real browser_live (its epoch, revoke hooks and place policy):
-- a browser being presented or in Play answers agents nothing; replies and
-- queued scripts from before a change of epoch or session are dropped, even
-- after switching back; consent ends and needs a fresh opt-in; the person's
-- own Inspect panel keeps working.
test("presentation: lane 19's sessions closed to agents, stale work dropped", function()
	local Live = require("../build/design-lab/tab/browser_live")
	assert(type(Live.on_revoke) == "function" and type(Live.closed_to_agents) == "function", "needs lane 19's epoch contract in browser_live")
	Live._reset()
	local sv = service()
	local held, hold, missing, acts = {}, false, false, 0
	local function web_for(url)
		local web = { url = url }
		function web:eval(js, cb)
			if string.find(js, "window.__zeronDom.take()", 1, true) then
				cb({}, nil)
				return
			end
			if string.find(js, "__zeronDom ? window.__zeronDom.version", 1, true) then
				table.insert(held, function() missing = false; cb(3, nil) end)
				return
			end
			if missing then
				cb("__missing__", nil)
				return
			end
			local fn = string.match(js, '"fn":"(%w+)"')
			if fn == "act" then
				acts += 1
			end
			local res = { fn = fn }
			if hold then
				table.insert(held, function() cb(res, nil) end)
			else
				cb(res, nil)
			end
		end
		return web
	end
	local function release()
		local list = held
		held = {}
		for _, f in list do
			f()
		end
	end
	local web = web_for("https://shop.test/cart")
	Live.activate({ key = "s1", did = "d1", url = "https://shop.test/", web = web, place = "board" })
	Session.start_relay({ service = sv, live = Live })
	local h = sv.handlers.dom_request
	local n = 0
	local function ask(call)
		n += 1
		local id = "q" .. n
		h({ id = id, call = call })
		for _, r in sv:replies() do
			if r.id == id then
				return r.result
			end
		end
		return nil, id
	end
	local function answer(id)
		for _, r in sv:replies() do
			if r.id == id then
				return r.result
			end
		end
		return nil
	end
	local ORIGIN = "https://shop.test"
	local CLICK = { fn = "act", action = "click", selector = "#buy" }

	eq(Session.set_agents(ORIGIN, true, { live = Live, service = sv }), true)
	eq(ask(CLICK).fn, "act")
	eq(acts, 1)

	-- a read in flight when the same session moves to Present: dropped
	hold = true
	local _, pending = ask({ fn = "inspect" })
	eq(answer(pending), nil)
	Live.update("s1", { place = "present" })
	release()
	hold = false
	ok(string.find(answer(pending).error, "being presented", 1, true), "stale reply refused")
	eq(Session.agents[ORIGIN], nil, "consent ended on entering Present")
	local status
	for _, c in sv.calls do
		if c.name == "dom_status" then
			status = c.args
		end
	end
	eq(status.open, false)
	ok(string.find(status.closed, "being presented", 1, true), "status says why")

	-- while presenting: reads, screenshots, the picker, overlays, actions
	for _, call in { { fn = "inspect" }, { fn = "capture" }, { fn = "screenshot" }, { fn = "query", role = "button" }, { fn = "pick", mode = "inspect" }, { fn = "select", selector = "#buy" }, { fn = "overlay" }, CLICK } do
		ok(string.find(ask(call).error, "being presented", 1, true), call.fn .. " refused")
	end
	eq(acts, 1, "no action reached the page")
	eq(Session.set_agents(ORIGIN, true, { live = Live, service = sv }), false, "no opt-in while presenting")
	eq(Session.agents[ORIGIN], nil)

	-- the presenter's own Inspect panel still works
	local mine
	Session.for_web(web, ORIGIN):call({ fn = "inspect" }, function(r) mine = r end)
	eq(mine and mine.fn, "inspect")

	-- Play is closed the same way
	Live.update("s1", { place = "play" })
	ok(string.find(ask({ fn = "screenshot" }).error, "Play", 1, true), "play refused")

	-- back on the board: a fresh opt-in is needed
	Live.update("s1", { place = "board" })
	ok(string.find(ask(CLICK).error, "Let agents control", 1, true), "old consent gone")
	eq(Session.set_agents(ORIGIN, true, { live = Live, service = sv }), true)
	eq(ask(CLICK).fn, "act")
	eq(acts, 2)

	-- switching to another session and back: the reply from before is stale
	hold = true
	local _, p2 = ask({ fn = "capture" })
	Live.activate({ key = "s2", did = "d1", url = "https://shop.test/", web = web_for("https://shop.test/"), place = "board" })
	Live.focus("s1")
	release()
	hold = false
	ok(string.find(answer(p2).error, "changed", 1, true), "reply from an older epoch refused")
	eq(Session.agents[ORIGIN], nil, "consent ended when the session lost focus")

	-- a queued action whose script must be injected first: the epoch changes
	-- while injecting, so the retry never runs
	eq(Session.set_agents(ORIGIN, true, { live = Live, service = sv }), true)
	missing = true
	local _, p3 = ask(CLICK)
	Live.update("s1", { place = "present" })
	release()
	eq(acts, 2, "queued action not sent")
	ok(string.find(answer(p3).error, "being presented", 1, true), "queued action refused")
	Live.update("s1", { place = "board" })

	-- a place set on the session table without an update (no new epoch):
	-- refused per call all the same, and consent ends
	eq(Session.set_agents(ORIGIN, true, { live = Live, service = sv }), true)
	Live.get("s1").place = "present"
	ok(string.find(ask(CLICK).error, "being presented", 1, true), "unannounced Present refused")
	Live.get("s1").place = "board"
	ok(string.find(ask(CLICK).error, "Let agents control", 1, true), "and consent did not survive it")
	eq(acts, 2)
	Live._reset()
end)

-- Dragging an inspected element from the Inspect panel onto the board
-- (tab/dom_drop), with lane 19's real browser_live: the payload names the
-- session and its epoch; the drop captures that element and imports it at the
-- drop point; a page that changed meanwhile is refused.
test("drag: an inspected element dropped on the board, refused once the page changed", function()
	local Drop = require("../build/design-lab/tab/dom_drop")
	local Live = require("../build/design-lab/tab/browser_live")
	Live._reset()
	local web = { url = "https://shop.test/plans" }
	Live.activate({ key = "b1", did = "d1", url = "https://shop.test/", web = web, place = "board" })
	local info = { ref = "e7", selector = "#plan-team", component = "PlanCard", box = { width = 200, height = 120 } }
	local p = Drop.payload(info, Live.current(), "responsive")
	eq(p.kind, Drop.KIND); eq(p.ref, "e7"); eq(p.key, "b1"); eq(p.epoch, Live.current().epoch)
	eq(p.origin, "https://shop.test"); eq(p.title, "PlanCard"); eq(p.w, 200); eq(p.mode, "responsive")
	eq(Drop.payload(nil, Live.current()), nil)
	eq(Drop.accepts(p), true)
	eq(Drop.accepts({ layer = "x" }), false, "a layer row's drag is not ours")

	local captures, imports, toasts = {}, {}, {}
	local hold = nil
	local deps = {
		live = Live,
		session_for = function(w, origin)
			return { call = function(_, args, cb)
				table.insert(captures, { web = w, origin = origin, args = args })
				local function answer() cb({ format = "zeron-dom-capture/1", root = {} }, nil) end
				if hold then hold = answer else answer() end
			end }
		end,
		service = { call = function(_, name, args)
			table.insert(imports, { name = name, args = args })
			return { after = function(_, okf) okf({ did = args.did, layers = 4 }) end }
		end },
		toast = function(title, body) table.insert(toasts, title .. (if body then ": " .. body else "")) end,
	}
	-- dropped on a Frame of the board at (512.5, 300)
	eq(Drop.drop(p, { did = "d1", x = 512.5, y = 300, target = "f9" }, deps), true)
	eq(#captures, 1); eq(captures[1].web, web); eq(captures[1].args.fn, "capture"); eq(captures[1].args.scope, "element")
	eq(captures[1].args.ref, "e7"); eq(captures[1].args.selector, "#plan-team")
	eq(#imports, 1); eq(imports[1].name, "dom_import")
	local a = imports[1].args
	eq(a.did, "d1"); eq(a.drop_x, 512.5); eq(a.drop_y, 300); eq(a.target, "f9"); eq(a.mode, "responsive")
	eq(toasts[#toasts], "Added 4 layers")
	-- on the bare board: no target
	Drop.drop(p, { did = "d1", x = -10, y = 4, target = "" }, deps)
	eq(imports[2].args.target, nil); eq(imports[2].args.drop_x, -10)

	-- the page moved on while the element was being captured: nothing imported
	hold = true
	Drop.drop(p, { did = "d1", x = 1, y = 1, target = "" }, deps)
	web.url = "https://other.test/"
	hold()
	hold = nil
	eq(#imports, 2, "no import after navigating away")
	ok(string.find(toasts[#toasts], "pick it again", 1, true), toasts[#toasts])
	web.url = "https://shop.test/plans"

	-- a new consent epoch (the layer was presented and came back): refused before capturing
	Live.update("b1", { place = "present" })
	Live.update("b1", { place = "board" })
	local n = #captures
	eq(Drop.drop(p, { did = "d1", x = 1, y = 1, target = "" }, deps), false)
	eq(#captures, n, "stale payload never captures")
	ok(string.find(toasts[#toasts], "pick it again", 1, true), toasts[#toasts])
	-- a fresh pick works again, also while presenting (the person's own gesture)
	Live.update("b1", { place = "present" })
	eq(Drop.drop(Drop.payload(info, Live.current()), { did = "d1", x = 2, y = 3, target = "" }, deps), true)
	eq(#imports, 3)
	-- no Design open, or a session that is gone
	eq(Drop.drop(p, { x = 1, y = 1 }, deps), false)
	Live.freeze("b1")
	eq(Drop.drop(Drop.payload(info, { key = "b1", web = web, url = web.url }), { did = "d1", x = 1, y = 1 }, deps), false)
	ok(string.find(toasts[#toasts], "no longer live", 1, true), toasts[#toasts])
	Live._reset()
end)

test("placement: the selected Frame of the same Design, else beside the browser layer", function()
	Session.board = { did = "d1", ids = { "f1" } }
	local p1 = Session.placement("d1", { node_id = "b1", did = "d1" })
	eq(p1.prefer, "f1"); eq(p1.beside, "b1")
	local p2 = Session.placement("d2", { node_id = "b1", did = "d1" })
	eq(p2.prefer, nil); eq(p2.beside, nil)
	Session.board = { did = "d1", ids = { "a", "b" } }
	eq(Session.placement("d1", nil).prefer, nil)
	Session.board = nil
end)

test("script: the generated page script is the bridge", function()
	local js = Session.script()
	ok(#js > 20000, "bridge present")
	ok(string.find(js, "__zeronDom", 1, true), "defines window.__zeronDom")
	ok(not string.find(js, "\n%s+"), "indentation compacted")
end)

S.finish()
