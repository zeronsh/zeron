--!nonstrict
-- tab/workspace_lease.luau (lane 29), the window side of the edit lease, on
-- the real service handlers (engine/ext/p29_workspace.luau, workspace.luau)
-- and the real write fence (Workspace.fence_call, as service.luau's serve()
-- runs it). Each "window VM" is its own copy of the tab module with its own
-- ui states and timers; service replies and events reach a window only when
-- the test pumps them, so replies can be held back and delivered late or out
-- of order. Every VM reads the same fixed os.clock and os.time and starts
-- from the same math.random state, so nothing but the service can tell the
-- windows apart.
-- Needs tests/lease_vm/src.luau, returning the source of
-- build/design-lab/tab/workspace_lease.luau as a string (the Luau CLI has no
-- file reading); tests/acceptance29.sh writes it.
-- Run from an assembled copy: luau tests/workspace_lease_test.luau

local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Edit = require(ENGINE .. "edit")
local Ops = require(ENGINE .. "ops")
local Ws = require(ENGINE .. "workspace")
require(ENGINE .. "text").use(function(s: string, o: any)
	return #s * (o.size or 14) * 0.5, o.line_height or 20
end)

local zeron = S.zeron
local Steps = require("./workspace_db")
Steps.wrap(zeron)
S.use("lease-ui")
Designs.init(zeron)
S.Designs = Designs
local test, eq, ok = S.test, S.eq, S.ok

-- ── one service: the real p29 handlers, the real fence ──────────────────

local handlers: { [string]: (any) -> any } = {}
local listeners: { any } = {} -- every window's raw:on, with its window
local events: { any } = {} -- emitted, not yet delivered
local function emit(name: string, data: any)
	table.insert(events, { name = name, data = data })
end
local held = function(did: string)
	return assert(Designs.get(did), "no design " .. tostring(did))
end
-- Handlers run as coroutines (one per call): storage can wait between a
-- read and a write (ASYNC), as the host's Designs.kv_get/kv_set :await().
-- pump() resumes waiting handlers in turn, so simultaneous calls interleave.
local handlerCo: { [thread]: boolean } = {}
local ASYNC = false
local KV_FAIL: { [string]: string } = {} -- key -> error for its next kv_set
local function wait_storage()
	if ASYNC and handlerCo[coroutine.running()] then
		coroutine.yield()
	end
end
local DesignsKv = setmetatable({
	kv_get = function(k: string): any
		wait_storage()
		local v = Designs.kv_get(k)
		wait_storage()
		return v
	end,
	kv_set = function(k: string, v: any)
		wait_storage()
		local f = KV_FAIL[k]
		if f then
			KV_FAIL[k] = nil
			error(f, 0)
		end
		Designs.kv_set(k, v)
	end,
}, { __index = Designs })
-- service.luau's exclusive(), as it is there: wait while the key is held,
-- run under pcall, let go whatever happened. Its zeron.sleep(0.01):await()
-- is a yield here.
local writing: { [string]: boolean } = {}
local function exclusive(key: string, fn: (...any) -> ...any, ...: any): ...any
	while writing[key] do
		coroutine.yield()
	end
	writing[key] = true
	local r = table.pack(pcall(fn, ...))
	writing[key] = nil
	if not r[1] then
		error(r[2], 0)
	end
	return table.unpack(r, 2, r.n)
end
local P29 = require(ENGINE .. "ext/p29_workspace")
local zeronNoTool = setmetatable({ tool = false }, { __index = zeron })
P29.install({
	zeron = zeronNoTool, emit = emit, held = held,
	-- as service.luau's serve(): a call naming a Design runs in its exclusive
	serve = function(name, fn, safe)
		handlers[name] = function(args)
			if not safe and type(args.did) == "string" then
				return exclusive(args.did, fn, args)
			end
			return fn(args)
		end
	end,
	exclusive = exclusive,
	tell_changed = function(d, c, by, label)
		Ws.changed(d, c, by, label)
	end,
})
local clock = 5000
local function bind()
	Ws.bind({ zeron = zeron, Designs = DesignsKv, Edit = Edit, Ops = Ops, emit = emit, now = function()
		return clock
	end })
end
bind()
-- service.luau's edit, as far as the lease sees it: fence, apply, commit
local function edit(args)
	Ws.fence_call("edit", args)
	local okRun, err = pcall(function()
		local d = held(args.did)
		local draft = Edit.draft(d)
		Ops.run(draft, args.ops)
		draft:finish()
		Designs.commit(d, args.label or "Edit", "window")
	end)
	Ws.done_call()
	if not okRun then
		error(err, 0)
	end
	return { version = held(args.did).version }
end
handlers.edit = function(args)
	return exclusive(args.did, edit, args)
end

-- deep frozen copies, as the host hands replies and state to a window
local function frozen(v: any): any
	if type(v) ~= "table" then
		return v
	end
	local c = {}
	for k, x in v do
		c[k] = frozen(x)
	end
	return table.freeze(c)
end

-- ── window VMs ───────────────────────────────────────────────────────────

local SOURCE: string = require("./lease_vm/src")

local replies: { any } = {} -- { vm, ok, value, cb } waiting for delivery
local running: { any } = {} -- calls whose handler waits (on storage or a lock)
local calls: { any } = {} -- every call as the service got it
local FAIL: { [string]: string } = {} -- method -> error to answer with

local vms = 0
local function vm(name: string): any
	vms += 1
	local w: any = { name = name, states = {}, timers = {}, toasts = {}, t = 0 }
	w.ui = {
		state = function(key: string, init: any)
			local s = w.states[key]
			if not s then
				local v = frozen(init)
				s = {
					get = function(_)
						return v
					end,
					peek = function(_)
						return v
					end,
					set = function(_, x)
						v = frozen(x)
					end,
				}
				w.states[key] = s
			end
			return s
		end,
		every = function(ms: number, f: () -> ())
			local t = { ms = ms, f = f, next = w.t + ms, on = true }
			table.insert(w.timers, t)
			return function()
				t.on = false
			end
		end,
	}
	w.zeron = { toast = function(text)
		table.insert(w.toasts, text)
	end }
	-- the same clock and random state for every window: 2^31 and this clock
	-- reading are where the old clock-seeded session ids collided
	local fixedOs = setmetatable({
		clock = function()
			return 93686.341232541
		end,
		time = function()
			return 1797190000
		end,
	}, { __index = os })
	math.randomseed(2147483648)
	local chunk = assert(loadstring(SOURCE, "=tab/workspace_lease"))
	setfenv(chunk, setmetatable({ ui = w.ui, os = fixedOs }, { __index = getfenv(0) }))
	w.Lease = chunk()
	w.raw = {}
	function w.raw.call(_self, method: string, args: any)
		table.insert(calls, { vm = name, method = method, args = args })
		local rec: any = { vm = w, method = method, args = args, done = false }
		function rec.finish(okCall: boolean, value: any)
			rec.done, rec.ok, rec.value = true, okCall, frozen(value)
			if rec.registered then
				table.insert(replies, rec)
			end
		end
		if FAIL[method] then
			rec.finish(false, FAIL[method])
		elseif not handlers[method] then
			rec.finish(false, "unknown method " .. method)
		else
			local h = handlers[method]
			local a = frozen(args)
			rec.co = coroutine.create(function()
				return h(a)
			end)
			handlerCo[rec.co] = true
			rec.step = function()
				local okr, v = coroutine.resume(rec.co)
				if coroutine.status(rec.co) == "dead" then
					handlerCo[rec.co] = nil
					rec.finish(okr, v)
				else
					table.insert(running, rec)
				end
			end
			rec.step()
		end
		return {
			after = function(_pr, okf, badf)
				rec.okf, rec.badf, rec.registered = okf, badf, true
				if rec.done then
					table.insert(replies, rec)
				end
			end,
			await = function(_pr)
				while not rec.done do
					local rs = running
					running = {}
					for _, r in rs do
						r.step()
					end
				end
				if rec.ok then
					return rec.value
				end
				error(rec.value, 0)
			end,
		}
	end
	function w.raw.on(_self, ev: string, f: any)
		local l = { vm = w, name = ev, f = f, on = true }
		table.insert(listeners, l)
		return function()
			l.on = false
		end
	end
	return w
end

local function within(_w: any, f: () -> ())
	f()
end

local function deliver(r: any)
	within(r.vm, function()
		if r.ok then
			if r.okf then
				r.okf(r.value)
			end
		elseif r.badf then
			r.badf(r.value)
		end
	end)
end

-- Deliver everything (replies in order, then events), until quiet.
-- `hold(r)` true keeps a reply back.
local function pump(hold: ((any) -> boolean)?): { any }
	local kept = {}
	for _ = 1, 500 do
		if #replies == 0 and #events == 0 and #running == 0 then
			break
		end
		-- waiting handlers, one step each, in turn
		local rs = running
		running = {}
		for _, r in rs do
			r.step()
		end
		local batch = replies
		replies = {}
		for _, r in batch do
			if hold and hold(r) then
				table.insert(kept, r)
			else
				deliver(r)
			end
		end
		local evs = events
		events = {}
		for _, e in evs do
			for _, l in listeners do
				if l.on and l.name == e.name then
					within(l.vm, function()
						l.f(frozen(e.data))
					end)
				end
			end
		end
	end
	return kept
end

-- Advance a window's timers (its heartbeat) by `ms`.
local function tick(w: any, ms: number)
	w.t += ms
	for _, t in w.timers do
		while t.on and t.next <= w.t do
			t.next += t.ms
			within(w, t.f)
			pump()
		end
	end
end

local function open(w: any, did: string): any
	local proxy
	within(w, function()
		proxy = w.Lease.fenced(w.raw, did, w.zeron)
	end)
	pump()
	return proxy
end

local function write(w: any, proxy: any, did: string, id: string, width: number): (boolean?, any)
	local done, why = nil, nil
	within(w, function()
		proxy:call("edit", { did = did, ops = { { op = "update", id = id, props = { width = width } } }, label = "Resize" }):after(
			function(r)
				done, why = true, r
			end, function(e)
				done, why = false, e
			end)
	end)
	pump()
	return done, why
end

local function design(name: string): (string, string)
	local d = Designs.create(name, { version = "1.0", children = {
		{ id = "s", name = "Screen", type = "frame", x = 0, y = 0, width = 400, height = 300, children = {
			{ id = "c", name = "Card", type = "rectangle", x = 20, y = 20, width = 100, height = 60, fill = "#2563EB" },
		} },
	} })
	return d.did, "c"
end
local function width(did: string): number
	return Edit.draft(held(did)):find("c").node.width
end
local function lease(w: any, did: string): any
	return w.Lease.state(did):peek().lease
end

-- the windows of this run: w1..w4 (one module copy each)
local A, B, C, D = vm("A"), vm("B"), vm("C"), vm("D")

-- ── sessions ─────────────────────────────────────────────────────────────

test("independent windows at the same clock and random state get distinct sessions from the service", function()
	local did = design("Sessions")
	local pa, pb = open(A, did), open(B, did)
	ok(A.Lease.SESSION and B.Lease.SESSION, "both have a session")
	ok(A.Lease.SESSION ~= B.Lease.SESSION, "distinct: " .. tostring(A.Lease.SESSION) .. " " .. tostring(B.Lease.SESSION))
	ok(string.match(A.Lease.SESSION, "^win:w%-%d+$") and string.match(B.Lease.SESSION, "^win:w%-%d+$"), "service-allocated sessions")
	eq(lease(A, did).held, true, "the first window edits")
	eq(B.Lease.read_only(did), true, "the second is read-only")
	local okB, why = write(B, pb, did, "c", 150)
	eq(okB, false, "the second window's write is refused")
	ok(string.find(tostring(why), "edit_locked", 1, true), tostring(why))
	eq(width(did), 100, "nothing changed")
	local okA = write(A, pa, did, "c", 120)
	eq(okA, true, "the holder writes")
	eq(width(did), 120)
	local asked = 0
	for _, c in calls do
		if c.method == "ws_session" then
			asked += 1
		end
	end
	eq(asked, 2, "each window asked once")
end)

test("a window keeps one session for all its Canvases and Designs; shared tabs both write", function()
	local did, did2 = design("Tabs"), design("Other")
	local before = A.Lease.SESSION
	local p1 = open(A, did)
	local p2 = open(A, did) -- a second Canvas tab of the same Design in this window
	eq(p1, p2, "one fenced service per Design and window")
	open(A, did2)
	eq(A.Lease.SESSION, before, "same session for every Design of this window")
	eq((write(A, p1, did, "c", 110)), true, "tab 1 writes")
	eq((write(A, p2, did, "c", 111)), true, "tab 2 writes")
	eq(width(did), 111)
	local n = 0
	for _, c in calls do
		if c.method == "ws_session" and c.vm == "A" then
			n += 1
		end
	end
	eq(n, 1, "never asked again")
end)

test("reopen in the same window: the same session claims again and writes", function()
	local did = design("Reopen")
	local p = open(C, did)
	eq(lease(C, did).held, true)
	within(C, function()
		p.ws_dispose()
	end)
	pump()
	eq(Ws.status(did, nil).claimable, true, "closing let go of the lease")
	local session = C.Lease.SESSION
	local p2 = open(C, did)
	eq(C.Lease.SESSION, session, "same session after reopening")
	eq(lease(C, did).held, true, "claimed again")
	eq((write(C, p2, did, "c", 130)), true)
	-- reopened without letting go (a crash): its own held lease is kept
	local p3 = open(C, design("Crash"))
	ok(p3 ~= nil)
end)

test("takeover, then the old token is refused, also once the lease is free again", function()
	local did = design("Takeover")
	local pa, pb = open(A, did), open(B, did)
	local oldToken = lease(A, did).token
	eq(B.Lease.read_only(did), true)
	within(B, function()
		B.Lease.claim(did, true)
	end)
	pump()
	eq(lease(B, did).held, true, "B took over")
	eq((write(A, pa, did, "c", 140)), false, "A's write is refused after the takeover")
	eq(width(did), 100)
	eq((write(B, pb, did, "c", 141)), true, "B writes")
	-- A's token from before stays dead while B holds and once the lease is free
	local whoA = Ws.who({ session = A.Lease.SESSION, kind = "window" })
	local okHeld, whyHeld = pcall(Ws.fence, did, whoA, oldToken)
	eq(okHeld, false, "a stale token never writes while another window holds")
	ok(string.find(tostring(whyHeld), "edit_locked", 1, true), tostring(whyHeld))
	local held = Ws.status(did, Ws.who({ session = B.Lease.SESSION, kind = "window" }))
	eq(Ws.release(did, Ws.who({ session = B.Lease.SESSION, kind = "window" }), held.token), true)
	eq(Ws.status(did, nil).claimable, true)
	local okStale, why = pcall(Ws.fence, did, whoA, oldToken)
	eq(okStale, false, "a stale token never writes on a free lease")
	ok(string.find(tostring(why), "claim it again", 1, true), tostring(why))
	eq(width(did), 141)
end)

test("a write before the session arrives waits and goes out fenced; if no session comes it is refused, never sent unfenced", function()
	local did = design("Early")
	local before = #calls
	local proxy
	within(D, function()
		proxy = D.Lease.fenced(D.raw, did, D.zeron)
	end)
	-- hold the session answer back
	local kept = pump(function(r)
		return r.method == "ws_session"
	end)
	eq(#kept, 1, "the session answer is held")
	eq(D.Lease.SESSION, nil, "no session yet")
	local done, why = nil, nil
	within(D, function()
		proxy:call("edit", { did = did, ops = { { op = "update", id = "c", props = { width = 155 } } } }):after(function(r)
			done = true
		end, function(e)
			done, why = false, e
		end)
	end)
	for i = before + 1, #calls do
		ok(calls[i].method ~= "edit", "nothing written before the session")
	end
	for _, r in kept do
		deliver(r)
	end
	pump()
	ok(D.Lease.SESSION, "session arrived")
	eq(done, true, "the waiting write ran: " .. tostring(why))
	local sent
	for i = before + 1, #calls do
		if calls[i].method == "edit" then
			sent = calls[i].args
		end
	end
	ok(sent and sent.lease and sent.lease.session == D.Lease.SESSION, "sent with this window's lease")
	eq(width(did), 155)
end)

test("no session from the service: the window's write fails and nothing goes out without a lease; the next call asks again", function()
	local did = design("No session")
	FAIL.ws_session = "engine busy"
	local E = vm("E")
	ok(E.Lease ~= D.Lease, "own module")
	local before = #calls
	local proxy = open(E, did)
	eq(E.Lease.SESSION, nil, "no session")
	local okW, why = write(E, proxy, did, "c", 177)
	eq(okW, false, "the write is refused")
	ok(string.find(tostring(why), "workspace_unavailable", 1, true), tostring(why))
	for i = before + 1, #calls do
		ok(calls[i].method ~= "edit" and calls[i].method ~= "ws_open", "nothing sent without a session: " .. calls[i].method)
	end
	eq(width(did), 100, "nothing changed")
	FAIL.ws_session = nil
	within(E, function()
		E.Lease.refresh(did)
	end)
	pump()
	ok(E.Lease.SESSION and string.match(E.Lease.SESSION, "^win:w%-%d+$"), "asked again and got one")
	local okW2 = write(E, proxy, did, "c", 178)
	eq(okW2, true, "now it writes (the lease was free)")
end)

test("sessions stay unique across service restarts and never take the older random form", function()
	local first = Ws.window_session()
	bind()
	local second = Ws.window_session()
	ok(first ~= second, first .. " " .. second)
	local n1, n2 = tonumber(string.match(first, "%d+$")), tonumber(string.match(second, "%d+$"))
	ok(n2 > n1, "the counter is kept")
	ok(string.find(second, "-", 1, true), "never a 12-letter random session")
	ok(not string.match(second, "^win:[a-z0-9]+$"), "apart from the old form")
end)

-- ── recovery of refused writes ───────────────────────────────────────────

local function stash(w: any, did: string): any
	return w.Lease.state(did):peek().stash
end
local function lost(w: any, did: string): any
	return w.Lease.state(did):peek().lost
end
local function whoOf(w: any): any
	return Ws.who({ session = w.Lease.SESSION, kind = "window" })
end
-- every timer of a window once (its heartbeats), replies not delivered
local function beat_now(w: any)
	for _, t in w.timers do
		if t.on then
			t.f()
		end
	end
end
local function recover(w: any, did: string, mode: string)
	within(w, function()
		w.Lease.recover(did, mode)
	end)
end
local function refresh(w: any, did: string)
	within(w, function()
		w.Lease.refresh(did)
	end)
end
local function claim(w: any, did: string, takeover: boolean?)
	within(w, function()
		w.Lease.claim(did, takeover)
	end)
	pump()
end
local function toasted(w: any, needle: string): boolean
	for _, t in w.toasts do
		if string.find(t, needle, 1, true) then
			return true
		end
	end
	return false
end

-- A holds; B was editing until A took over, so B's write is refused and
-- stashed: B shows one unsaved change and why editing moved.
local function refused(name: string): (string, any, any)
	local did = design(name)
	local pb = open(B, did)
	local pa = open(A, did)
	eq(lease(B, did).held, true, "B opened first and edits")
	claim(A, did, true)
	eq(lease(A, did).held, true, "A took over")
	ok(lost(B, did), "B shows that editing moved")
	local okW = write(B, pb, did, "c", 210)
	eq(okW, false, "B's write is refused")
	eq(stash(B, did) and stash(B, did).count, 1, "and kept for recovery")
	ok(Ws.stashed(did, whoOf(B)), "stashed in the service")
	return did, pa, pb
end

test("Discard removes the unsaved changes and why editing moved, and they stay gone after a heartbeat and a refresh", function()
	local did = refused("Discard")
	recover(B, did, "discard")
	pump()
	eq(stash(B, did), nil, "gone after Discard")
	eq(lost(B, did), nil, "the warning is gone too")
	eq(Ws.stashed(did, whoOf(B)), nil, "and from the service")
	eq(Designs.kv_get("ws:lost:" .. did .. ":" .. B.Lease.SESSION), nil, "why editing moved is removed")
	tick(B, 11000)
	eq(stash(B, did), nil, "still gone after a heartbeat")
	refresh(B, did)
	pump()
	eq(stash(B, did), nil, "still gone after a refresh")
	eq(lost(B, did), nil)
	eq(width(did), 100, "nothing was written")
end)

test("Discard failing keeps the changes, says why, and they come back on refresh", function()
	local did = refused("Discard fails")
	FAIL.ws_recover = "engine busy"
	recover(B, did, "discard")
	pump()
	FAIL.ws_recover = nil
	eq(stash(B, did) and stash(B, did).count, 1, "still shown")
	ok(toasted(B, "engine busy"), "the failure is said")
	ok(Ws.stashed(did, whoOf(B)), "still stashed")
	refresh(B, did)
	pump()
	eq(stash(B, did) and stash(B, did).count, 1, "and after a refresh")
end)

test("Apply again writes the changes once the window edits, then the stash is gone; refused while another edits, it stays", function()
	local did = refused("Apply again")
	-- A still edits: the retry is fenced and refused, nothing removed
	recover(B, did, "retry")
	pump()
	ok(toasted(B, "edit_locked"), "refused while A edits")
	eq(width(did), 100)
	eq(stash(B, did) and stash(B, did).count, 1, "kept after the refusal")
	ok(Ws.stashed(did, whoOf(B)), "kept in the service")
	-- B takes editing back and applies them
	claim(B, did, true)
	eq(lease(B, did).held, true)
	eq(stash(B, did) and stash(B, did).count, 1, "taking editing back keeps them")
	recover(B, did, "retry")
	pump()
	eq(width(did), 210, "applied")
	eq(stash(B, did), nil, "gone after Apply again")
	eq(lost(B, did), nil)
	ok(toasted(B, "applied"))
	tick(B, 11000)
	refresh(B, did)
	pump()
	eq(stash(B, did), nil, "still gone after a heartbeat and a refresh")
end)

test("Copy makes a Design with the changes and the stash is gone; a failed copy keeps them", function()
	local did = refused("Copy")
	FAIL.ws_recover = "out of space"
	recover(B, did, "copy")
	pump()
	FAIL.ws_recover = nil
	eq(stash(B, did) and stash(B, did).count, 1, "kept after a failed copy")
	ok(toasted(B, "out of space"))
	local made
	within(B, function()
		B.Lease.recover(did, "copy", function(r)
			made = r
		end)
	end)
	pump()
	ok(made and made.did and made.did ~= did, "a new Design")
	eq(width(made.did), 210, "with the changes")
	eq(width(did), 100, "the original untouched")
	eq(stash(B, did), nil, "gone after Copy")
	ok(toasted(B, "Saved your changes as"))
	tick(B, 11000)
	refresh(B, did)
	pump()
	eq(stash(B, did), nil, "still gone after a heartbeat and a refresh")
end)

test("late heartbeat and refresh answers from before a Discard never bring the changes back", function()
	local did = refused("Late answers")
	-- a heartbeat and a refresh go out; their answers (one change) are slow
	beat_now(B)
	refresh(B, did)
	local slow = pump(function(r)
		return r.vm == B and (r.method == "ws_lease" or r.method == "ws_state")
	end)
	ok(#slow >= 2, "answers held back")
	recover(B, did, "discard")
	pump(function(r)
		return r.vm == B and (r.method == "ws_lease" or r.method == "ws_state")
	end)
	eq(stash(B, did), nil, "gone after Discard")
	for _, r in slow do
		deliver(r)
	end
	pump()
	eq(stash(B, did), nil, "late answers leave it gone")
end)

test("a change refused while Discard, Apply again or Copy is on its way survives it, and late answers never hide it", function()
	-- B's answers that carry its stash, held back: stash calls, refreshes, heartbeats
	local function slowB(r: any): boolean
		return r.vm == B and (r.method == "ws_stash" or r.method == "ws_state"
			or (r.method == "ws_lease" and type(r.args) == "table" and r.args.action == "beat"))
	end
	for _, mode in { "discard", "retry", "copy" } do
		local did, _pa, pb = refused("Newer " .. mode)
		local okW = write(B, pb, did, "c", 260)
		eq(okW, false)
		eq(stash(B, did).count, 2, "two shown")
		-- a third refused write: its stash reaches the service, every answer
		-- that would show it is slow
		local okW3 = nil
		within(B, function()
			pb:call("edit", { did = did, ops = { { op = "update", id = "c", props = { width = 270 } } }, label = "Resize" }):after(function()
				okW3 = true
			end, function()
				okW3 = false
			end)
		end)
		local slow = pump(slowB)
		eq(okW3, false, "the third write is refused")
		ok(#slow >= 1, "its stash answer is on its way")
		if mode == "retry" then
			within(B, function()
				B.Lease.claim(did, true)
			end)
			for _, r in pump(slowB) do
				table.insert(slow, r)
			end
			eq(lease(B, did).held, true, mode .. ": B edits again")
		end
		eq(Ws.stashed(did, whoOf(B)).count, 3, "the service holds three")
		eq(stash(B, did).count, 2, "the window shows two")
		recover(B, did, mode)
		for _, r in pump(slowB) do
			table.insert(slow, r)
		end
		local left = Ws.stashed(did, whoOf(B))
		ok(left and left.count == 1, mode .. ": the change refused after what was shown survives")
		eq(stash(B, did) and stash(B, did).count, 1, mode .. ": the window shows it")
		eq(width(did), if mode == "retry" then 260 else 100, mode .. ": only what was shown was applied")
		-- the late answers (three) arrive after: older, ignored
		for _, r in slow do
			deliver(r)
		end
		pump()
		eq(stash(B, did) and stash(B, did).count, 1, mode .. ": late answers neither hide nor inflate it")
		tick(B, 11000)
		refresh(B, did)
		pump()
		eq(stash(B, did) and stash(B, did).count, 1, mode .. ": heartbeat and refresh agree")
		-- and it is the newest change that stayed
		if mode ~= "retry" then
			claim(B, did, true)
		end
		recover(B, did, "retry")
		pump()
		eq(width(did), 270, mode .. ": the surviving change is the newest one")
		eq(stash(B, did), nil)
	end
end)

local function designs_count(): number
	return #Designs.list()
end
local function ids_of(w: any, did: string): { string }
	local st = stash(w, did)
	return if st and st.ids then st.ids else {}
end
-- another refused change of B's window session, stashed in the service
-- directly (the order of arrival is the point here)
local function stash_more(did: string, w: number, label: string): string
	local st = Ws.stash(did, whoOf(B), { { op = "update", id = "c", props = { width = w } } }, label)
	return if st.ids then st.ids[#st.ids] else nil
end
-- the stash holds only B: one entry, B's id (where ids are given), and
-- B's width when applied (checked by the caller)
local function only(kept: any, id: string?): boolean
	return kept ~= nil and kept.count == 1 and (id == nil or (kept.ids ~= nil and kept.ids[1] == id))
end

test("a second click on Discard, Apply again or Copy never takes a change refused after the first was done", function()
	for _, mode in { "discard", "retry", "copy" } do
		local did = refused("Double " .. mode)
		if mode == "retry" then
			claim(B, did, true)
			eq(lease(B, did).held, true)
		end
		local idA = ids_of(B, did)[1]
		local nDesigns = designs_count()
		-- first click: done in the service, its answer slow
		recover(B, did, mode)
		local slow = pump(function(r)
			return r.vm == B
		end)
		eq(Ws.stashed(did, whoOf(B)), nil, mode .. ": the first click took A")
		-- B: a newer refused change, after A was done
		local idB = stash_more(did, 290, "Resize B")
		ok(idB == nil or idB ~= idA, "a change of its own")
		-- second click, the window still showing A
		eq(stash(B, did) and stash(B, did).count, 1, "the window still shows A")
		recover(B, did, mode)
		for _, r in pump(function(r)
			return r.vm == B
		end) do
			table.insert(slow, r)
		end
		local kept = Ws.stashed(did, whoOf(B))
		ok(only(kept, idB), mode .. ": B survives the second click: " .. tostring(kept and kept.count))
		eq(width(did), if mode == "retry" then 210 else 100, mode .. ": A applied once at most, B not at all")
		eq(designs_count(), nDesigns + (if mode == "copy" then 1 else 0), mode .. ": one copy at most")
		for _, r in slow do
			deliver(r)
		end
		pump()
		eq(stash(B, did) and stash(B, did).count, 1, mode .. ": the window shows B")
		eq(ids_of(B, did)[1], idB)
		ok(idB ~= nil, "B has an id")
		-- B is still B
		if mode ~= "retry" then
			claim(B, did, true)
		end
		recover(B, did, "retry")
		pump()
		eq(width(did), 290, mode .. ": B applies")
		eq(stash(B, did), nil)
	end
end)

test("a change refused before the first click is done survives it and a second click", function()
	for _, mode in { "discard", "retry", "copy" } do
		local did = refused("Before " .. mode)
		if mode == "retry" then
			claim(B, did, true)
		end
		local idA = ids_of(B, did)[1]
		local idB = stash_more(did, 295, "Resize B")
		eq(stash(B, did).count, 1, "the window shows only A")
		recover(B, did, mode)
		recover(B, did, mode)
		pump()
		local kept = Ws.stashed(did, whoOf(B))
		ok(only(kept, idB), mode .. ": B stays, A went once: " .. tostring(kept and kept.count))
		ok(idA ~= nil and idB ~= nil and idA ~= idB, "each change has its own id")
		eq(width(did), if mode == "retry" then 210 else 100, mode)
		eq(ids_of(B, did)[1], idB, mode .. ": the window shows B")
	end
end)

test("rows from before ids: taken only whole, a change appended later stays its own; bad or missing ids are safe", function()
	local did = refused("Legacy row")
	local key = "ws:stash:" .. did .. ":" .. B.Lease.SESSION
	local legacy = { ops = {
		{ op = "update", id = "c", props = { width = 230 } },
		{ op = "update", id = "c", props = { width = 240 } },
	}, labels = { "Resize", "Resize" }, at = 1 }
	Designs.kv_set(key, legacy)
	local st = Ws.stashed(did, whoOf(B))
	eq(st.count, 2)
	eq(st.ids[1], "l1")
	eq(st.ids[2], "l2")
	eq(Ws.stashed(did, whoOf(B)).ids[2], "l2", "the same ids every read")
	-- part of a group without boundaries: nothing taken
	local part = Ws.recover(held(did), whoOf(B), "discard", { "l1" })
	eq(part.stale, true, "only part of an old group: refused")
	eq(Ws.stashed(did, whoOf(B)).count, 2, "nothing taken")
	-- a change appended now is an entry of its own
	local idNew = stash_more(did, 250, "Resize new")
	st = Ws.stashed(did, whoOf(B))
	eq(st.count, 3)
	eq(st.ids[3], idNew)
	-- a window that showed only the old ones takes only those
	local r = Ws.recover(held(did), whoOf(B), "discard", { "l1", "l2" })
	eq(r.discarded, 2)
	ok(r.stash and r.stash.count == 1 and r.stash.ids[1] == idNew, "the new change stays")
	-- bad ids: refused, nothing taken
	for _, bad in { {}, { 1 }, "l1", { string.rep("x", 41) } } do
		local okBad, why = pcall(Ws.recover, held(did), whoOf(B), "discard", bad)
		eq(okBad, false)
		ok(string.find(tostring(why), "bad_params", 1, true), tostring(why))
	end
	eq(Ws.stashed(did, whoOf(B)).count, 1, "still there")
	-- ids that don't match: stale, nothing taken
	eq(Ws.recover(held(did), whoOf(B), "discard", { "c999999" }).stale, true)
	eq(Ws.recover(held(did), whoOf(B), "discard", { idNew, "extra" }).stale, true)
	eq(Ws.stashed(did, whoOf(B)).count, 1)
	-- no ids (a caller showing no list): all of them
	eq(Ws.recover(held(did), whoOf(B), "discard").discarded, 1)
	eq(Ws.stashed(did, whoOf(B)), nil)
	local okNone, whyNone = pcall(Ws.recover, held(did), whoOf(B), "discard")
	eq(okNone, false, "nothing left")
	ok(string.find(tostring(whyNone), "nothing", 1, true))
	eq(Ws.recover(held(did), whoOf(B), "discard", { idNew }).stale, true, "with ids: stale, not an error")
	-- a row that can't be read: nothing to recover, nothing raised for a window
	Designs.kv_set(key, { ops = "broken", labels = 3 })
	eq(Ws.stashed(did, whoOf(B)), nil)
	eq(Ws.recover(held(did), whoOf(B), "discard", { "l1" }).stale, true)
	-- the window: nothing shown, nothing sent
	refresh(B, did)
	pump()
	local before = #calls
	recover(B, did, "discard")
	pump()
	for i = before + 1, #calls do
		ok(calls[i].method ~= "ws_recover", "nothing shown: no recovery sent")
	end
end)

-- ── waiting writes and closing ───────────────────────────────────────────

local function sent_since(before: number, vmName: string, method: string): number
	local n = 0
	for i = before + 1, #calls do
		if calls[i].vm == vmName and calls[i].method == method then
			n += 1
		end
	end
	return n
end
local function dispose(proxy: any)
	proxy.ws_dispose()
end

test("a waiting write whose caller was told it failed is never sent once the session comes", function()
	local did = design("Await early")
	local N = vm("N")
	local before = #calls
	local proxy
	within(N, function()
		proxy = N.Lease.fenced(N.raw, did, N.zeron)
	end)
	local kept = pump(function(r)
		return r.vm == N and r.method == "ws_session"
	end)
	eq(#kept, 1, "the session answer is held")
	local okN, failN, whyN = 0, 0, nil
	local pending
	within(N, function()
		pending = proxy:call("edit", { did = did, ops = { { op = "update", id = "c", props = { width = 333 } } }, label = "Resize" })
		pending:after(function()
			okN += 1
		end, function(e)
			failN += 1
			whyN = e
		end)
	end)
	local okAwait, whyAwait = pcall(function()
		return pending:await()
	end)
	eq(okAwait, false, "await says it failed")
	ok(string.find(tostring(whyAwait), "workspace_unavailable", 1, true), tostring(whyAwait))
	eq(failN, 1, "and every waiting callback is told it failed")
	ok(string.find(tostring(whyN), "workspace_unavailable", 1, true))
	for _, r in kept do
		deliver(r)
	end
	pump()
	ok(N.Lease.SESSION, "the session came")
	eq(sent_since(before, "N", "edit"), 0, "the failed write was never sent")
	eq(width(did), 100, "nothing applied")
	eq(okN, 0, "never told it worked")
	eq(failN, 1, "told once")
	-- a later after() on it fails too, at once
	local late = nil
	within(N, function()
		pending:after(function()
			late = true
		end, function()
			late = false
		end)
	end)
	eq(late, false)
	-- new writes go out normally
	eq((write(N, proxy, did, "c", 334)), true)
end)

test("closed before the session comes: the waiting write fails and nothing is sent, not even the open", function()
	local did = design("Closed early")
	local P = vm("P")
	local before = #calls
	local proxy
	within(P, function()
		proxy = P.Lease.fenced(P.raw, did, P.zeron)
	end)
	local kept = pump(function(r)
		return r.vm == P and r.method == "ws_session"
	end)
	local told = nil
	within(P, function()
		proxy:call("edit", { did = did, ops = { { op = "update", id = "c", props = { width = 344 } } }, label = "Resize" })
			:after(function()
				told = "ok"
			end, function(e)
				told = tostring(e)
			end)
	end)
	within(P, function()
		dispose(proxy)
	end)
	for _, r in kept do
		deliver(r)
	end
	pump()
	ok(told and told ~= "ok" and string.find(told, "workspace_unavailable", 1, true), "the write is told it failed: " .. tostring(told))
	eq(sent_since(before, "P", "edit"), 0, "never sent")
	eq(sent_since(before, "P", "ws_open"), 0, "no open for a closed Design")
	eq(sent_since(before, "P", "ws_lease"), 0, "no claim")
	eq(Ws.status(did, nil).claimable, true, "the lease stays free")
	eq(width(did), 100)
end)

test("answers from before closing never touch the Design reopened in the same window", function()
	local did = design("Reopen late")
	local Q = vm("Q")
	local p1 = open(Q, did)
	eq(lease(Q, did).held, true)
	local t1 = lease(Q, did).token
	-- a refresh and a heartbeat go out; their answers (lease t1) are slow
	refresh(Q, did)
	beat_now(Q)
	local slow = pump(function(r)
		return r.vm == Q
	end)
	ok(#slow >= 2)
	within(Q, function()
		dispose(p1)
	end)
	pump()
	eq(Ws.status(did, nil).claimable, true, "closing let go")
	local p2 = open(Q, did)
	local t2 = lease(Q, did).token
	ok(t2 ~= t1, "a new lease")
	for _, r in slow do
		deliver(r)
	end
	pump()
	eq(lease(Q, did).token, t2, "late answers leave the new lease alone")
	eq((write(Q, p2, did, "c", 355)), true, "the reopened Design writes")
	eq(width(did), 355)
	-- the closed view never writes, not under the reopened view's lease
	local before = #calls
	local okOld, whyOld = write(Q, p1, did, "c", 356)
	eq(okOld, false, "the closed view's write fails")
	ok(string.find(tostring(whyOld), "closed", 1, true), tostring(whyOld))
	eq(sent_since(before, "Q", "edit"), 0, "and is not sent")
	eq(width(did), 355)
end)

test("a write answered after closing still tells its caller; a refused one is kept for when it opens again", function()
	local did = design("Closed answer")
	local R1, R2 = vm("R1"), vm("R2")
	local pr2 = open(R2, did) -- R2 edits
	local pr1 = open(R1, did)
	eq(R1.Lease.read_only(did), true)
	local told = nil
	within(R1, function()
		pr1:call("edit", { did = did, ops = { { op = "update", id = "c", props = { width = 366 } } }, label = "Resize" })
			:after(function()
				told = "ok"
			end, function(e)
				told = tostring(e)
			end)
	end)
	local held = pump(function(r)
		return r.vm == R1 and r.method == "edit"
	end)
	eq(#held, 1)
	within(R1, function()
		dispose(pr1)
	end)
	pump()
	for _, r in held do
		deliver(r)
	end
	pump()
	ok(told and string.find(told, "edit_locked", 1, true), "the caller is told: " .. tostring(told))
	local st = Ws.stashed(did, whoOf(R1))
	ok(st and st.count == 1, "the refused change is kept for this window")
	open(R1, did)
	eq(stash(R1, did) and stash(R1, did).count, 1, "and shown when the Design opens again")
	eq(width(did), 100)
	ok(pr2)
end)

-- ── what fits in recovery ────────────────────────────────────────────────

local CAP = Ws.STASH_OPS
-- B opened first; A took over: B's writes are refused and stashed
local function lost_window(name: string): (string, any)
	local did = design(name)
	local pb = open(B, did)
	open(A, did)
	claim(A, did, true)
	eq(lease(A, did).held, true)
	return did, pb
end
-- a refused write of n ops (widths from w0 up), delivered
local function refuse_ops(did: string, pb: any, n: number, w0: number): boolean?
	local ops = {}
	for i = 1, n do
		ops[i] = { op = "update", id = "c", props = { width = w0 + i - 1 } }
	end
	local done = nil
	within(B, function()
		pb:call("edit", { did = did, ops = ops, label = "Resize" }):after(function()
			done = true
		end, function()
			done = false
		end)
	end)
	pump()
	return done
end
local function row_of(did: string): any
	return Designs.kv_get("ws:stash:" .. did .. ":" .. B.Lease.SESSION)
end
local function snap(did: string): any
	local r = row_of(did)
	return {
		json = if r then zeron.json.encode(r) else "nil",
		rev = Ws.stash_rev(did, whoOf(B)),
	}
end
local function toasts_since(w: any, n: number, needle: string): boolean
	for i = n + 1, #w.toasts do
		if string.find(w.toasts[i], needle, 1, true) then
			return true
		end
	end
	return false
end

test("exactly the limit is kept whole; one more op is refused whole, nothing changes and the person is told", function()
	eq(CAP, 500)
	local did, pb = lost_window("Cap exact")
	eq(refuse_ops(did, pb, CAP, 1000), false)
	local st = Ws.stashed(did, whoOf(B))
	ok(st and st.count == 1 and st.ops == CAP, "all 500 kept as one change")
	eq(stash(B, did).ops, CAP, "and shown")
	local before, shownIds, nt = snap(did), ids_of(B, did)[1], #B.toasts
	eq(refuse_ops(did, pb, 1, 2000), false)
	local after = snap(did)
	ok(after.json == before.json, "the row is as it was")
	eq(after.rev, before.rev, "and its number")
	eq(stash(B, did).count, 1, "the window shows the one change still")
	eq(ids_of(B, did)[1], shownIds, "with its id")
	-- ("Not saved" again within 2.5 s is not repeated: the toast rule)
	ok(toasts_since(B, nt, "Not kept for recovery"), "told it was not kept")
	-- the kept change applies whole
	claim(B, did, true)
	recover(B, did, "retry")
	pump()
	eq(width(did), 1000 + CAP - 1, "all 500 applied")
	eq(stash(B, did), nil)
end)

test("499 kept, then a two-op write is refused whole: never half of it", function()
	local did, pb = lost_window("Cap 499+2")
	eq(refuse_ops(did, pb, CAP - 1, 3000), false)
	eq(Ws.stashed(did, whoOf(B)).ops, CAP - 1)
	local before, nt = snap(did), #B.toasts
	eq(refuse_ops(did, pb, 2, 4000), false)
	ok(snap(did).json == before.json, "no op of the two kept")
	eq(snap(did).rev, before.rev)
	local st = Ws.stashed(did, whoOf(B))
	eq(st.count, 1, "no partial change listed")
	eq(st.ops, CAP - 1)
	eq(stash(B, did).count, 1)
	ok(toasts_since(B, nt, "Not kept for recovery"), "told")
	-- one more op still fits
	eq(refuse_ops(did, pb, 1, 5000), false)
	st = Ws.stashed(did, whoOf(B))
	eq(st.count, 2)
	eq(st.ops, CAP)
	eq(stash(B, did).count, 2)
end)

test("a first write larger than the limit is not kept at all, and the person is told", function()
	local did, pb = lost_window("Cap oversized")
	local nt = #B.toasts
	eq(refuse_ops(did, pb, CAP + 1, 6000), false)
	eq(row_of(did), nil, "nothing stored")
	eq(Ws.stashed(did, whoOf(B)), nil)
	eq(stash(B, did), nil, "nothing shown as recoverable")
	ok(toasts_since(B, nt, "too large"), "told it was too large to keep")
end)

test("a refusal for room and a recovery racing it: the shown ids still recover; recovered first, the newer write fits", function()
	-- (a) the full refusal first, then Discard of what is shown
	local did, pb = lost_window("Cap race a")
	eq(refuse_ops(did, pb, CAP, 7000), false)
	eq(refuse_ops(did, pb, 1, 7600), false)
	recover(B, did, "discard")
	pump()
	eq(Ws.stashed(did, whoOf(B)), nil, "the shown change was discarded: its ids still matched")
	eq(stash(B, did), nil)
	-- (b) Discard reaches the service first, the newer write's stash after
	local did2, pb2 = lost_window("Cap race b")
	eq(refuse_ops(did2, pb2, CAP, 8000), false)
	recover(B, did2, "discard")
	local slow = pump(function(r)
		return r.vm == B and r.method == "ws_recover"
	end)
	eq(Ws.stashed(did2, whoOf(B)), nil, "discarded in the service")
	eq(refuse_ops(did2, pb2, 3, 8600), false)
	local st = Ws.stashed(did2, whoOf(B))
	ok(st and st.count == 1 and st.ops == 3, "the newer write is kept whole")
	for _, r in slow do
		deliver(r)
	end
	pump()
	eq(stash(B, did2) and stash(B, did2).ops, 3, "and shown, the late Discard answer notwithstanding")
end)

test("storage failing to keep a refused write: the person is told, what was kept stays as shown", function()
	local did, pb = lost_window("Stash store fails")
	eq(refuse_ops(did, pb, 2, 9000), false)
	local shown = ids_of(B, did)[1]
	local before, nt = row_of(did), #B.toasts
	KV_FAIL["ws:stash:" .. did .. ":" .. B.Lease.SESSION] = "disk full"
	eq(refuse_ops(did, pb, 1, 9100), false)
	eq(KV_FAIL["ws:stash:" .. did .. ":" .. B.Lease.SESSION], nil, "the store failed")
	ok(toasts_since(B, nt, "Not kept for recovery: disk full"), "told")
	ok(zeron.json.encode(row_of(did)) == zeron.json.encode(before), "the row is as it was")
	eq(stash(B, did).count, 1)
	eq(ids_of(B, did)[1], shown)
end)

test("refused after closing and no room to keep it: told in the window, another view undisturbed", function()
	local did, pb = lost_window("Late full")
	eq(refuse_ops(did, pb, CAP, 10000), false)
	local before = snap(did)
	local function aView(): string
		local v = A.Lease.state(did):peek()
		return zeron.json.encode({ lease = v.lease, stash = v.stash or false, lost = v.lost or false })
	end
	local aState = aView()
	local aToasts = #A.toasts
	local told = nil
	within(B, function()
		pb:call("edit", { did = did, ops = { { op = "update", id = "c", props = { width = 10600 } } }, label = "Resize" })
			:after(function()
				told = "ok"
			end, function(e)
				told = tostring(e)
			end)
	end)
	local held = pump(function(r)
		return r.vm == B and r.method == "edit"
	end)
	local nt = #B.toasts
	within(B, function()
		dispose(pb)
	end)
	pump()
	for _, r in held do
		deliver(r)
	end
	pump()
	ok(told and string.find(told, "edit_locked", 1, true), "the caller is told: " .. tostring(told))
	ok(toasts_since(B, nt, "Not kept for recovery"), "the window says the change was not kept")
	ok(snap(did).json == before.json, "the row is as it was")
	ok(aView() == aState, "the other view's lease, stash and warning are untouched")
	eq(#A.toasts, aToasts, "and it is not told anything")
end)

test("after recovering what was kept, the next refused write is kept again", function()
	local did, pb = lost_window("Cap then room")
	eq(refuse_ops(did, pb, CAP, 11000), false)
	eq(refuse_ops(did, pb, 1, 11600), false)
	eq(Ws.stashed(did, whoOf(B)).ops, CAP, "full")
	claim(B, did, true)
	recover(B, did, "retry")
	pump()
	eq(width(did), 11000 + CAP - 1)
	eq(stash(B, did), nil)
	claim(A, did, true)
	eq(refuse_ops(did, pb, 2, 12000), false)
	local st = Ws.stashed(did, whoOf(B))
	ok(st and st.count == 1 and st.ops == 2, "kept whole")
	eq(stash(B, did).ops, 2, "and shown")
	claim(B, did, true)
	recover(B, did, "retry")
	pump()
	eq(width(did), 12001)
end)

-- ── allocation under concurrency ─────────────────────────────────────────

local LOCK = " ws29 window sessions"

-- Opens a Design in each window at once: every window's ws_session call is
-- in the service before any finishes (storage waits between read and write).
local function open_together(ws: { any }, did: string): { any }
	local proxies = {}
	for i, w in ws do
		within(w, function()
			proxies[i] = w.Lease.fenced(w.raw, did, w.zeron)
		end)
	end
	return proxies
end
local function waiting(method: string): number
	local n = 0
	for _, r in running do
		if r.method == method then
			n += 1
		end
	end
	return n
end
local function number_of(session: string): number
	return assert(tonumber(string.match(session, "^win:w%-(%d+)$")), session)
end

test("windows opening at the same moment, storage waiting between the counter's read and write, get distinct sessions", function()
	ASYNC = true
	local did = design("Together")
	local ws = { vm("T1"), vm("T2"), vm("T3"), vm("T4"), vm("T5") }
	local before = tonumber(Designs.kv_get("ws:windows")) or 0
	local proxies = open_together(ws, did)
	eq(waiting("ws_session"), #ws, "all five allocations are in the service at once")
	pump()
	ASYNC = false
	local seen = {}
	for _, w in ws do
		local sn = w.Lease.SESSION
		ok(sn and string.match(sn, "^win:w%-%d+$"), "a session: " .. tostring(sn))
		ok(not seen[sn], "distinct: " .. tostring(sn) .. " given twice")
		seen[sn] = true
		local n = number_of(sn)
		ok(n > before and n <= before + #ws, "one of the next numbers: " .. sn)
	end
	eq(tonumber(Designs.kv_get("ws:windows")), before + #ws, "the counter stored every one")
	eq(writing[LOCK], nil, "the lock is let go")
	-- one edits, the rest are read-only and refused
	local holders = 0
	for _, w in ws do
		if lease(w, did) and lease(w, did).held then
			holders += 1
		end
	end
	eq(holders, 1, "one window edits")
	local refusedN = 0
	for i, w in ws do
		if not lease(w, did).held then
			local okW = write(w, proxies[i], did, "c", 300 + i)
			if okW == false then
				refusedN += 1
			end
		end
	end
	eq(refusedN, #ws - 1, "the others' writes are refused")
	eq(width(did), 100)
end)

test("an allocation that fails lets go of the lock: a window waiting behind it gets a session, the failed one asks again and gets its own", function()
	ASYNC = true
	local did = design("Alloc fails")
	local H, J = vm("H"), vm("J")
	local before = tonumber(Designs.kv_get("ws:windows")) or 0
	KV_FAIL["ws:windows"] = "storage full"
	local proxies = open_together({ H, J }, did)
	eq(waiting("ws_session"), 2, "both in the service at once")
	pump()
	ASYNC = false
	eq(KV_FAIL["ws:windows"], nil, "one store failed")
	eq(writing[LOCK], nil, "the lock is let go after the failure")
	-- the first to store failed: its number was never handed out, the one
	-- waiting behind it got the next; the failed window's next call (the
	-- lease event of the other's claim) asked again and got its own
	local failed = if number_of(H.Lease.SESSION) == before + 1 then J else H
	local got = if failed == H then J else H
	eq(number_of(got.Lease.SESSION), before + 1, "the window waiting behind the failure got the next number")
	eq(number_of(failed.Lease.SESSION), before + 2, "the failed window asked again and got its own")
	local asks = 0
	for _, c in calls do
		if c.vm == failed.name and c.method == "ws_session" then
			asks += 1
		end
	end
	eq(asks, 2, "asked twice: the failure, then again")
	eq(lease(got, did).held, true, "the window that opened first edits")
	eq(failed.Lease.read_only(did), true)
	local fp = if failed == H then proxies[1] else proxies[2]
	eq((write(failed, fp, did, "c", 321)), false, "the other is refused")
	eq(width(did), 100)
end)

test("the counter is kept: after a restart new windows go on from it, and a counter that can't be read is refused, never started again", function()
	local stored = tonumber(Designs.kv_get("ws:windows"))
	ok(stored and stored > 0)
	bind() -- a restart: nothing held in memory
	local K = vm("K")
	open(K, design("After restart"))
	eq(number_of(K.Lease.SESSION), stored + 1, "goes on from the stored counter")
	Designs.kv_set("ws:windows", "not a number")
	local M1 = vm("M1")
	local badDid = design("Bad counter")
	local pm = open(M1, badDid)
	eq(M1.Lease.SESSION, nil, "no session from an unreadable counter")
	eq(writing[LOCK], nil, "the lock is let go")
	eq(Designs.kv_get("ws:windows"), "not a number", "left as it was, not reset")
	local okW = write(M1, pm, badDid, "c", 333)
	eq(okW, false)
	Designs.kv_set("ws:windows", stored + 1)
	refresh(M1, badDid)
	pump()
	eq(number_of(M1.Lease.SESSION), stored + 2, "once readable, numbering goes on")
end)

S.finish()
