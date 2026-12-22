--!nonstrict
-- The DOM bridge on one web page, window side (lane 20).
--
--   local s = Session.for_web(web, key)       -- one per page handle
--   s:call({ fn = "inspect", selector = "#hero" }, function(result, err) end)
--   s:on_event(function(e) end)               -- picker: select, measure, stop
--
-- The page script (engine/dom_bridge_js) is injected on first use and again
-- after a navigation drops it. Quick calls answer from `eval`; calls that
-- return a promise (capture, screenshot, responsive, overlay) and picker events
-- are collected by polling `take` every 100 ms while anything is waiting.
-- Page data is untrusted: results are JSON decoded and never run.
--
-- Agents (design_browser) reach the live page through Relay: the service emits
-- `dom_request`, the window answers `dom_reply`. Reads always work on a live
-- page in scope; clicks and typing need the person's "Let agents control this
-- page" for that session.
local zeron_ = nil
local function service(): any
	if not zeron_ then
		zeron_ = require("../zeron")("design-lab")
	end
	return zeron_.service()
end

local M = {}
M.POLL = 0.1
M.TIMEOUT = 60

-- `web:eval` hands JS values over as Luau values (objects as tables).
local function json_decode(v: any): (any, string?)
	if v == nil then
		return nil, "The page gave no answer"
	end
	return v, nil
end
M._decode = json_decode

-- Arguments go to the page as a JSON literal (a JS expression).
local ESC = { ['"'] = '\\"', ["\\"] = "\\\\", ["\n"] = "\\n", ["\r"] = "\\r", ["\t"] = "\\t" }
local function encode(v: any, out: { string }, depth: number)
	assert(depth < 40, "too deep")
	local t = type(v)
	if t == "table" then
		local n = #v
		local is_list = n > 0 or next(v) == nil
		if is_list then
			for k in v do
				if type(k) ~= "number" then
					is_list = false
					break
				end
			end
		end
		if is_list and n > 0 then
			table.insert(out, "[")
			for i = 1, n do
				if i > 1 then
					table.insert(out, ",")
				end
				encode(v[i], out, depth + 1)
			end
			table.insert(out, "]")
		else
			table.insert(out, "{")
			local first = true
			for k, x in v do
				if type(k) == "string" then
					if not first then
						table.insert(out, ",")
					end
					first = false
					encode(k, out, depth + 1)
					table.insert(out, ":")
					encode(x, out, depth + 1)
				end
			end
			table.insert(out, "}")
		end
	elseif t == "string" then
		local s2 = string.gsub(v, '[%c"\\]', function(c: string): string
			local e = ESC[c]
			if e then
				return e
			end
			local b = string.byte(c)
			if b < 32 or b == 127 then
				return string.format("\\u%04x", b)
			end
			return c
		end)
		-- U+2028/2029 end lines in JS source
		s2 = string.gsub(s2, "\226\128\168", "\\u2028")
		s2 = string.gsub(s2, "\226\128\169", "\\u2029")
		table.insert(out, '"' .. s2 .. '"')
	elseif t == "number" then
		table.insert(out, if v ~= v or v == math.huge or v == -math.huge then "null" else tostring(v))
	elseif t == "boolean" then
		table.insert(out, tostring(v))
	else
		table.insert(out, "null")
	end
end
function M.encode(v: any): string
	local out = {}
	encode(v, out, 0)
	return table.concat(out)
end

local script_text: string? = nil
function M.script(): string
	if not script_text then
		script_text = require("../engine/dom_bridge_js")
	end
	return script_text :: string
end

local sessions: { [any]: any } = setmetatable({}, { __mode = "k" })
local S = {}
S.__index = S

-- deps (tests): { encode, after = function(seconds, fn), script }
function M.new(web: any, key: string?, deps: any?): any
	local d = if type(deps) == "table" then deps else {}
	local self = setmetatable({
		web = web, key = key or "page", seq = 0, waiting = {}, listeners = {}, polling = false, picking = false,
		encode = d.encode or M.encode,
		after = d.after or function(sec: number, fn: () -> ())
			ui.after(math.floor(sec * 1000), fn)
		end,
		script = d.script or M.script,
		eval = d.eval,
	}, S)
	return self
end

function M.for_web(web: any, key: string?): any
	local s = sessions[web]
	if not s then
		s = M.new(web, key)
		sessions[web] = s
	end
	return s
end

function S:_eval(js: string, cb: (any, string?) -> ())
	local ok, err = pcall(function()
		if self.eval then
			self.eval(js, cb)
		else
			self.web:eval(js, cb)
		end
	end)
	if not ok then
		cb(nil, tostring(err))
	end
end

function S:inject(cb: (boolean, string?) -> ())
	self:_eval(self.script() .. "\n;(window.__zeronDom ? window.__zeronDom.version : 0)", function(v, err)
		if err then
			cb(false, err)
			return
		end
		local n = json_decode(v)
		cb(type(n) == "number" and n > 0, if type(n) == "number" and n > 0 then nil else "The page refused the inspector script")
	end)
end

local function expr(args_json: string, id: string): string
	return "(function(){var d=window.__zeronDom;if(!d)return '__missing__';var a=" .. args_json .. ";a.id=" .. M.encode(id)
		.. ";var r=d.call(a);if(r&&typeof r.then==='function')return {__pending:" .. M.encode(id)
		.. "};return r===undefined?null:r})()"
end

-- `gate()` (agent calls) is asked before every script this call runs, the
-- injection and its retry included: (false, why) ends the call unsent.
function S:call(args: any, cb: (any, string?) -> (), retried: boolean?, gate: (() -> (boolean, string?))?)
	if gate then
		local open, why = gate()
		if not open then
			cb(nil, why or "Refused")
			return
		end
	end
	self.seq += 1
	local id = self.key .. ":" .. tostring(self.seq)
	local ok, text = pcall(self.encode, args)
	if not ok then
		cb(nil, "The request could not be encoded")
		return
	end
	self:_eval(expr(text, id), function(v, err)
		if err then
			cb(nil, tostring(err))
			return
		end
		local r, derr = json_decode(v)
		if derr then
			cb(nil, derr)
			return
		end
		if r == "__missing__" then
			if retried then
				cb(nil, "The inspector script isn't running on this page")
				return
			end
			if gate then
				local open, why = gate()
				if not open then
					cb(nil, why or "Refused")
					return
				end
			end
			self:inject(function(injected, why)
				if not injected then
					cb(nil, why)
					return
				end
				self:call(args, cb, true, gate)
			end)
			return
		end
		if type(r) == "table" and r.__pending then
			self.waiting[id] = { cb = cb, left = M.TIMEOUT / M.POLL }
			self:_poll()
			return
		end
		if type(r) == "table" and type(r.error) == "string" then
			cb(r, r.error)
			return
		end
		cb(r, nil)
	end)
end

function S:on_event(fn: (any) -> ()): () -> ()
	table.insert(self.listeners, fn)
	return function()
		local i = table.find(self.listeners, fn)
		if i then
			table.remove(self.listeners, i)
		end
	end
end

function S:_busy(): boolean
	return self.picking or next(self.waiting) ~= nil
end

function S:_poll()
	if self.polling then
		return
	end
	self.polling = true
	local function tick()
		if not self:_busy() then
			self.polling = false
			return
		end
		self:_eval("(window.__zeronDom ? window.__zeronDom.take() : 'gone')", function(v, err)
			local list = if err then nil else json_decode(v)
			if list == "gone" or err then
				-- the page navigated or closed: everything waiting fails
				for id, w in self.waiting do
					self.waiting[id] = nil
					w.cb(nil, "The page changed before it answered")
				end
				if self.picking then
					self.picking = false
					self:_emit({ type = "stop", items = {}, gone = true })
				end
			elseif type(list) == "table" then
				for _, m in list do
					if type(m) == "table" then
						if m.type == "result" and type(m.id) == "string" and self.waiting[m.id] then
							local w = self.waiting[m.id]
							self.waiting[m.id] = nil
							local r = m.result
							w.cb(r, if type(r) == "table" and type(r.error) == "string" then r.error else nil)
						elseif m.type ~= "result" then
							if m.type == "stop" then
								self.picking = false
							end
							self:_emit(m)
						end
					end
				end
			end
			for id, w in self.waiting do
				w.left -= 1
				if w.left <= 0 then
					self.waiting[id] = nil
					w.cb(nil, "The page took too long to answer")
				end
			end
			self.after(M.POLL, tick)
		end)
	end
	self.after(M.POLL, tick)
end

function S:_emit(e: any)
	for _, fn in table.clone(self.listeners) do
		pcall(fn, e)
	end
end

function S:pick(mode: string, theme: any?, cb: ((any, string?) -> ())?)
	self:call({ fn = "pick", mode = mode, theme = theme, nonce = self.seq + 1 }, function(r, err)
		if not err then
			self.picking = true
			self:_poll()
		end
		if cb then
			cb(r, err)
		end
	end)
end

function S:stop(cb: ((any, string?) -> ())?)
	self.picking = false
	self:call({ fn = "stop" }, cb or function() end)
end

-- ── agents ───────────────────────────────────────────────────────────────

-- page origin -> the live session (browser_live key) the person allowed agents
-- to act in. Consent ends when that session ends or another one goes live, and
-- an action is checked against the page's current address every time (in the
-- window and again in the page), so a navigation elsewhere never inherits it.
M.agents = {} :: { [string]: string }

-- Consent and sessions are per origin: the Inspect panel and the relay agree.
function M.key_of(url: any): string
	if type(url) ~= "string" then
		return "page"
	end
	return string.match(url, "^%a+://[^/]+") or url
end
local READS = { ping = true, inspect = true, query = true, capture = true, screenshot = true, measure = true, verify = true, responsive = true, select = true, clear = true, overlay = true }

-- Whether an agent call may run on page `key` (its origin) in live session
-- `session`, and why not.
function M.allowed(key: string, call: any, session: string?): (boolean, string?)
	if type(call) ~= "table" or type(call.fn) ~= "string" then
		return false, "Malformed request"
	end
	if READS[call.fn] then
		return true, nil
	end
	if call.fn == "act" then
		local who = M.agents[key]
		if who and (session == nil or who == session) then
			return true, nil
		end
		return false, "The person hasn't let agents control this page. Ask them to turn on Let agents control in the browser's Inspect panel."
	end
	return false, "Unknown request"
end

-- The address the page is at now (the webview's, which follows navigations
-- before the session record does).
local function live_url(cur: any): string?
	local ok, u = pcall(function()
		return cur.web.url
	end)
	if ok and type(u) == "string" and u ~= "" then
		return u
	end
	return cur.url
end
M._live_url = live_url

-- The board selection as the editor last showed it ({did, ids}), so the
-- browser's Inspect panel can add into a selected Frame.
M.board = nil :: any

-- Where the Inspect panel's Add puts a capture: into the selected Frame of the
-- same Design (if it can take it), else right of the live browser layer.
function M.placement(did: string?, cur: any?): any
	local out: any = {}
	local b = M.board
	if b and did and b.did == did and type(b.ids) == "table" and #b.ids == 1 then
		out.prefer = b.ids[1]
	end
	if cur and type(cur.node_id) == "string" and cur.did == did then
		out.beside = cur.node_id
	end
	return out
end

local relay_started = false
-- Answers the service's dom_request with the live session (tab/browser_live).
-- deps (tests): { service, live }
-- A browser being presented (Present or Play) and one the browser marks
-- agents = false answer agents nothing, not reads or screenshots either.
-- Entering one ends every control consent: agents need a fresh opt-in after.
-- The person's own Inspect panel keeps working (it doesn't use the relay).
local CLOSED_PLACES = { present = true, play = true }

local live_policy: any = nil -- browser_live, when it has closed_to_agents

local function closed_to_agents(cur: any): boolean
	if type(cur) ~= "table" then
		return false
	end
	if cur.agents == false or CLOSED_PLACES[cur.place] == true then
		return true
	end
	if live_policy and type(live_policy.closed_to_agents) == "function" then
		local ok, closed = pcall(live_policy.closed_to_agents, cur.place)
		return ok and closed == true
	end
	return false
end
M.closed_to_agents = closed_to_agents

-- Consent belongs to one session in one consent epoch (browser_live bumps
-- `epoch` whenever control must end: place, focus, origin or a new page).
local function sid(cur: any): string
	if type(cur) ~= "table" or type(cur.key) ~= "string" then
		return "page"
	end
	return cur.key .. "@" .. tostring(cur.epoch or 0)
end
M.sid = sid

local function closed_why(cur: any): string
	if cur.place == "play" then
		return "The live browser is being presented in Play; agents can't use it"
	elseif cur.place == "present" then
		return "The live browser is being presented; agents can't use it"
	end
	return "The live browser is closed to agents"
end

-- Counts entries into a closed state; an agent reply started before one is stale.
M.closures = 0

local function close_for_agents()
	M.closures += 1
	table.clear(M.agents)
end

function M.start_relay(deps: any?)
	if relay_started and not deps then
		return
	end
	relay_started = true
	local d = if type(deps) == "table" then deps else {}
	local svc = d.service or service()
	local live = d.live
	if live == nil then
		local ok, m = pcall(function() return require("./browser_live") end)
		live = if ok then m else false
	end
	live_policy = live or nil
	-- browser_live's revoke hook: the session's consent ends at once
	if live and type(live.on_revoke) == "function" then
		live.on_revoke(function(s: any)
			local prefix = if type(s) == "table" and type(s.key) == "string" then s.key .. "@" else nil
			for origin, who in table.clone(M.agents) do
				if prefix and string.sub(who, 1, #prefix) == prefix then
					M.agents[origin] = nil
				end
			end
		end)
	end
	local function reply(id: any, result: any)
		svc:call("dom_reply", { id = id, result = result }):after(function() end, function() end)
	end
	svc:on("dom_request", function(e: any)
		if type(e) ~= "table" or type(e.id) ~= "string" then
			return
		end
		local cur = live and live.current and live.current()
		if not cur or not cur.web then
			reply(e.id, { error = "No live browser. Select a browser layer and choose Go live." })
			return
		end
		if closed_to_agents(cur) then
			if next(M.agents) ~= nil then
				close_for_agents() -- in case the change wasn't announced
			end
			reply(e.id, { error = closed_why(cur) })
			return
		end
		local url = live_url(cur)
		local key = M.key_of(url)
		local ok, why = M.allowed(key, e.call, sid(cur))
		if not ok then
			reply(e.id, { error = why })
			return
		end
		if live.in_scope and url and not live.in_scope(url) then
			reply(e.id, { error = "The page left the site this browser was opened for" })
			return
		end
		local s = M.for_web(cur.web, key)
		if live.eval then
			s.eval = live.eval -- origin-gated
		end
		local call = table.clone(e.call)
		call.post = true
		if call.fn == "act" and string.match(key, "^https?://") then
			call.origin = key -- the page refuses if it has moved on meanwhile
		end
		-- Before every script it sends and before its answer goes out, the call
		-- needs the same session object in the same consent epoch, open to
		-- agents, on the same origin and (for actions) still consented. A
		-- switch away and back is a new epoch, so stale work stays dropped.
		local cur0, epoch0, closures0 = cur, cur.epoch, M.closures
		local function still(): (boolean, string?)
			local now = live.current and live.current()
			if closed_to_agents(now) then
				close_for_agents()
				return false, closed_why(now)
			end
			if now ~= cur0 or now.epoch ~= epoch0 or M.closures ~= closures0 then
				return false, "The live browser changed before the answer came"
			end
			if M.key_of(live_url(now)) ~= key then
				return false, "The page changed before the answer came"
			end
			local allowed, why2 = M.allowed(key, e.call, sid(now))
			if not allowed then
				return false, why2
			end
			return true, nil
		end
		s:call(call, function(r, err)
			local open, why2 = still()
			if not open then
				reply(e.id, { error = why2 })
				return
			end
			if err and type(r) ~= "table" then
				reply(e.id, { error = err })
			else
				reply(e.id, r)
			end
		end, nil, still)
	end)
	-- tell the service which page is open, so agents get a clear error otherwise
	if live and live.subscribe then
		local was_closed = false
		local function tell(cur: any)
			-- entering a presentation (same session or another) ends all consent
			local closed = closed_to_agents(cur)
			if closed and (not was_closed or next(M.agents) ~= nil) then
				close_for_agents()
			end
			was_closed = closed
			-- consent belongs to one live session: drop what another one gave
			for origin, who in M.agents do
				if not cur or who ~= sid(cur) then
					M.agents[origin] = nil
				end
			end
			local url = cur and live_url(cur)
			local args = if cur and closed_to_agents(cur) then { window = "live", open = false, closed = closed_why(cur) }
				elseif cur then { window = "live", open = true, url = url, title = cur.title, agents = M.agents[M.key_of(url)] ~= nil }
				else { window = "live", open = false }
			svc:call("dom_status", args):after(function() end, function() end)
		end
		live.subscribe(tell)
		tell(live.current and live.current())
	end
end

-- Lets (or stops) agents acting on origin `key` in the live session. Returns
-- whether agents may now act (never while the browser is presented).
function M.set_agents(key: string, on: boolean, deps: any?)
	local d = if type(deps) == "table" then deps else {}
	local ok, live = true, d.live
	if live == nil then
		ok, live = pcall(function() return require("./browser_live") end)
	end
	local cur = ok and live and live.current and live.current()
	if on and closed_to_agents(cur) then
		M.agents[key] = nil -- no opt-in while presenting
		return false
	end
	if on then
		M.agents[key] = sid(cur)
	else
		M.agents[key] = nil
	end
	if cur and M.key_of(live_url(cur)) == key then
		(d.service or service()):call("dom_status", { window = "live", open = true, url = live_url(cur), title = cur.title, agents = on }):after(function() end, function() end)
	end
	return on
end

return M
