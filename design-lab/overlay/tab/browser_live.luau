--!nonstrict
-- The live browser pages of this plugin window (Pen parity 122), and the gate
-- everything else talks to a page through. Lane 20's DOM bridge reads
-- `current().web` and listens with `on_message`; see reports/browser.md.
--
-- A session: { key, did, node_id?, place = "board"|"sidebar"|"present"|"play",
--   web, url, origin, title, device = {id,label,w,h,mobile}, zoom, scope }
--
-- Independent pages, bounded: at most M.MAX sessions run at once, each with
-- its own web view, scope, history, device and page state. One of them has
-- the focus: only it takes input (the others draw under a shield), and only it
-- answers `current()`, `run`, `eval` and page messages, so agents and the DOM
-- bridge never reach a page the person isn't using. Past the bound the
-- session focused longest ago freezes (its `on_freeze` runs first, so its
-- owner can save scroll; its web view closes).

local Model = require("../engine/browser_model")

local M = {}
M.MAX = 3

-- Agent policy (this lane owns it; lane 20's relay checks it again):
--   * a page being presented or shown in Play is closed to agents, reads
--     included: `session.agents == false` there;
--   * a caller may close any session (`agents = false` on activate/update);
--     that sticks (`no_agents`) until the caller passes `agents = true`, and
--     a closed place stays closed either way; elsewhere `agents` is nil;
--   * consent ends (revoke hooks run, `epoch` moves) when a session goes
--     live, is replaced or frozen, changes place, loses the focus, or its
--     page moves to another origin, including a place or address set on the
--     session table before `update` (the policy compares with what it last
--     saw, not with the call's arguments);
--   * `eval` results come back only from the same page at the same epoch.
local CLOSED = { present = true, play = true }
function M.closed_to_agents(place: any): boolean
	return CLOSED[place] == true
end

local live: { [string]: any } = {}
local order: { string } = {} -- most recently focused first
local focus: string? = nil
local subs: { [number]: (any) -> () } = {}
local revokers: { [number]: (any, string?) -> () } = {}
local msgs: { [number]: (any, any, string, boolean) -> () } = {}
local next_id = 0
local signal: any = nil
local rev = 0

-- A reactive mirror for the UI (named state is per module in ZGX, so it is
-- made here, once, and shared through `M.signal()`). Tests run without it.
function M.signal(): any
	if signal == nil then
		local ok, ui = pcall(function()
			return require("./pointer").ui
		end)
		signal = if ok and ui and ui.state then ui.state("design-lab.browser.live", 0) else false
	end
	return signal or nil
end

function M.current(): any
	return if focus then live[focus] else nil
end

local function notify()
	rev += 1
	local s = M.signal()
	if s then
		s:set(rev)
	end
	local cur = M.current()
	for _, fn in table.clone(subs) do
		local ok, err = pcall(fn, cur)
		if not ok then
			print("Design Lab browser: listener failed: " .. tostring(err))
		end
	end
end

-- Read in a computed/effect to follow the live sessions.
function M.follow(): any
	local s = M.signal()
	if s then
		local _ = s:get()
	end
	return M.current()
end

function M.get(key: string?): any
	return if key then live[key] else nil
end

-- The running sessions, focused first (optionally only those `keep(s)`).
function M.list(keep: ((any) -> boolean)?): { any }
	local out = {}
	for _, k in order do
		local s = live[k]
		if s and (keep == nil or keep(s)) then
			table.insert(out, s)
		end
	end
	return out
end

function M.count(): number
	return #order
end

function M.subscribe(fn: (any) -> ()): () -> ()
	next_id += 1
	local id = next_id
	subs[id] = fn
	return function()
		subs[id] = nil
	end
end

-- `fn(session, url)` runs whenever a session's agent consent on `url` must
-- end: it went live, moved to another place, lost the focus, or navigated to
-- another origin (then `url` is the one it left).
function M.on_revoke(fn: (any, string?) -> ()): () -> ()
	next_id += 1
	local id = next_id
	revokers[id] = fn
	return function()
		revokers[id] = nil
	end
end

local live_url: (any) -> string?
-- Ends agent consent for session `s` on `url` (default: its page now).
local function revoke(s: any, url: string?)
	s.epoch = (s.epoch or 0) + 1
	local u = url or live_url(s)
	for _, fn in table.clone(revokers) do
		local ok, err = pcall(fn, s, u)
		if not ok then
			print("Design Lab browser: revoke failed: " .. tostring(err))
		end
	end
end

-- Applies the policy to `s` after anything changed; `explicit` is what a
-- caller asked for `agents` (true/false) this time, if anything.
local function policy(s: any, explicit: any)
	if explicit == false then
		s.no_agents = true
	elseif explicit == true then
		s.no_agents = nil
	end
	s.agents = if CLOSED[s.place] or s.no_agents then false else nil
	-- (the session's address and its web view's can differ while a page
	-- loads: a change of either one's origin ends consent)
	local origin = tostring(Model.origin(s.url)) .. " " .. tostring(Model.origin(live_url(s)))
	local moved = s._seen == nil or s._seen_place ~= s.place
	local left = s._seen ~= nil and s._seen_origin ~= origin
	local left_url = s._seen_url
	s._seen, s._seen_place, s._seen_origin, s._seen_url = true, s.place, origin, s.url
	if left and left_url then
		revoke(s, left_url)
	end
	if moved then
		revoke(s)
	end
end

function M.on_message(fn: (any, any, string, boolean) -> ()): () -> ()
	next_id += 1
	local id = next_id
	msgs[id] = fn
	return function()
		msgs[id] = nil
	end
end

local function front(key: string)
	local i = table.find(order, key)
	if i then
		table.remove(order, i)
	end
	table.insert(order, 1, key)
end

local function drop(key: string)
	local was = live[key]
	if not was then
		return
	end
	live[key] = nil
	local i = table.find(order, key)
	if i then
		table.remove(order, i)
	end
	if focus == key then
		focus = nil
	end
	revoke(was)
	if type(was.on_freeze) == "function" then
		local ok, err = pcall(was.on_freeze, was)
		if not ok then
			print("Design Lab browser: freeze failed: " .. tostring(err))
		end
	end
end

-- Runs `session` and gives it the focus (unless opts.background). Another
-- session with the same key is replaced. Past M.MAX the session focused
-- longest ago (never this one) freezes. opts.solo freezes every other one.
function M.activate(session: any, opts: any?): any
	assert(type(session) == "table" and type(session.key) == "string", "a session needs a key")
	local o = opts or {}
	local key = session.key
	if live[key] and live[key] ~= session then
		drop(key)
	end
	if o.solo then
		for _, k in table.clone(order) do
			if k ~= key then
				drop(k)
			end
		end
	end
	session.scope = session.scope or Model.scope_for(session.url)
	session.origin = Model.origin(session.url)
	live[key] = session
	session._seen = nil -- (a session table reused after replacement starts over)
	policy(session, session.agents)
	if o.background and focus and focus ~= key then
		table.insert(order, 2, key)
	else
		local before = focus and live[focus]
		front(key)
		focus = key
		if before and before ~= session then
			revoke(before) -- (consent stays with the page it was given on)
		end
	end
	local victim = Model.evict(order, M.MAX, key)
	while victim do
		drop(victim)
		victim = Model.evict(order, M.MAX, key)
	end
	notify()
	return session
end

-- Moves input to `key` (a running session). The others keep running.
function M.focus(key: string): boolean
	if not live[key] then
		return false
	end
	if focus ~= key then
		local before = focus and live[focus]
		focus = key
		front(key)
		if before then
			revoke(before)
		end
		notify()
	end
	return true
end

-- Ends the focused session, or `key`'s. Its owner's `on_freeze` runs.
function M.freeze(key: string?)
	local k = key or focus
	if not k or not live[k] then
		return
	end
	drop(k)
	notify()
end

-- Ends every session (of Design `did`, or at `place`, when given).
function M.freeze_all(did: string?, place: string?)
	local any = false
	for _, k in table.clone(order) do
		local s = live[k]
		if s and (did == nil or s.did == did) and (place == nil or s.place == place) then
			drop(k)
			any = true
		end
	end
	if any then
		notify()
	end
end

-- Changes fields of a running session (url, title, place, device, zoom).
function M.update(key: string, fields: { [string]: any })
	local s = live[key]
	if not s then
		return
	end
	-- Callers often set the field on the session first (it is this table), so
	-- an update always tells the followers.
	local any = false
	local explicit = fields.agents
	for k, v in fields do
		if k ~= "agents" then
			s[k] = v
		end
		any = true
	end
	if fields.url then
		s.origin = Model.origin(fields.url)
	end
	-- (the place decides `agents`; a caller can close, never open, one)
	policy(s, explicit)
	if any then
		notify()
	end
end

-- Adds `url`'s origin to a session's scope (the focused one by default).
function M.allow(url: string, key: string?)
	local s = live[key or focus or ""]
	if s then
		s.scope = Model.allow(s.scope or {}, url)
		notify()
	end
end

function M.in_scope(url: any, key: string?): boolean
	local s = live[key or focus or ""]
	return s ~= nil and Model.in_scope(s.scope, url)
end

live_url = function(s: any): string?
	local url = s.url
	local ok, u = pcall(function()
		return s.web.url
	end)
	if ok and type(u) == "string" and u ~= "" then
		url = u
	end
	return url
end
M.live_url = live_url

local function gate(key: string?): (any, string?)
	local s = live[key or focus or ""]
	if not s or not s.web then
		return nil, "no live page"
	end
	if not Model.in_scope(s.scope, live_url(s)) then
		return nil, "out of scope"
	end
	return s, nil
end

function M.run(js: string): boolean
	local s = gate(nil)
	if not s then
		return false
	end
	local ok = pcall(function()
		s.web:run(js)
	end)
	return ok
end

local function eval_gated(key: string?, js: string, cb: (any, string?) -> ())
	local s, why = gate(key)
	if not s then
		cb(nil, why)
		return
	end
	local skey, web, epoch = s.key, s.web, s.epoch
	local ok, err = pcall(function()
		web:eval(js, function(v, e)
			-- the page may have moved on while the script ran: a result is
			-- given only if the same page still runs and is still in scope;
			-- for the focused page (agents, the DOM bridge) also at the same
			-- consent epoch (no place change, focus loss or origin change)
			local now, why2 = gate(skey)
			if not now or now.web ~= web or (key == nil and (focus ~= skey or now.epoch ~= epoch)) then
				cb(nil, why2 or "page changed")
				return
			end
			cb(v, e)
		end)
	end)
	if not ok then
		cb(nil, tostring(err))
	end
end

-- On the focused page only (what agents and the DOM bridge use).
function M.eval(js: string, cb: (any, string?) -> ())
	eval_gated(nil, js, cb)
end

-- On session `key`'s page, gated by its own scope (previews of one layer).
function M.eval_in(key: string, js: string, cb: (any, string?) -> ())
	eval_gated(key, js, cb)
end

-- From a page's `on_message`: dropped unless it is the focused page and the
-- sender's origin is in its scope, then given to every listener as it came.
function M.deliver(key: string, value: any, origin: string, main_frame: boolean): boolean
	local s = live[key]
	if not s or focus ~= key then
		return false
	end
	if not Model.in_scope(s.scope, origin) and not (origin == "null" and s.artifact) then
		return false
	end
	for _, fn in table.clone(msgs) do
		local ok, err = pcall(fn, s, value, origin, main_frame)
		if not ok then
			print("Design Lab browser: message listener failed: " .. tostring(err))
		end
	end
	return true
end

-- Tests start clean.
function M._reset()
	live = {}
	order = {}
	focus = nil
	subs = {}
	msgs = {}
	revokers = {}
	signal = false
	M.MAX = 3
end

return M
