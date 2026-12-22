-- Lane 19 + lane 20 together, offline: browser_live's pool and agent policy
-- with lane 20's real dom_session relay, mocked service and web handles.
-- Runs inside an assembled copy (it needs lane 20's tab/dom_session):
--   mkdir <copy>/design-lab/p19_check
--   cp design-lab/tests/browser_combined_test.luau <copy>/design-lab/p19_check/
--   luau <copy>/design-lab/p19_check/browser_combined_test.luau
local Live = require("../tab/browser_live")
Live._reset()
local Agents = require("../tab/browser_agents") -- registers the revoke hook
local Dom = require("../tab/dom_session")
local Preview = require("../tab/browser_preview")
local _ = Agents

local passed, failed = 0, 0
local function check(name, cond, detail)
	if cond then
		passed += 1
	else
		failed += 1
		print("FAIL " .. name .. (if detail ~= nil then ": " .. tostring(detail) else ""))
	end
end

-- the service: events in, replies and status out
local svc = { handlers = {}, calls = {} }
function svc:on(name, fn)
	self.handlers[name] = fn
	return function() end
end
function svc:call(name, args)
	table.insert(self.calls, { name = name, args = args })
	return { after = function(_, ok)
		if ok then
			ok({})
		end
	end }
end
local seq = 0
local function request(call)
	seq += 1
	local id = "r" .. seq
	svc.handlers.dom_request({ id = id, call = call })
	for i = #svc.calls, 1, -1 do
		local c = svc.calls[i]
		if c.name == "dom_reply" and c.args.id == id then
			return c.args.result
		end
	end
	return nil
end
local function last_status()
	for i = #svc.calls, 1, -1 do
		if svc.calls[i].name == "dom_status" then
			return svc.calls[i].args
		end
	end
	return nil
end

-- a page answering lane 20's call expressions (and lane 19's probe)
local function web(url)
	local w = { url = url, held = nil, closed = false, evals = 0 }
	local function answer(js)
		if string.find(js, "querySelectorAll('input,textarea')", 1, true) then
			return 0
		end
		local fn = string.match(js, '"fn":"(%w+)"')
		if fn == "screenshot" then
			return { dataUrl = "data:image/png;base64,iVBORw0KGgo=", width = 390, height = 844, url = w.url, title = "t", unsupported = {}, redacted = 0 }
		end
		return { ok = true, fn = fn }
	end
	function w:eval(js, cb)
		self.evals += 1
		if self.held then
			table.insert(self.held, function()
				cb(answer(js))
			end)
		else
			cb(answer(js))
		end
	end
	function w:run() end
	function w:close()
		self.closed = true
	end
	function w:load(u)
		self.url = u
	end
	return w
end
local function sess(key, url, place)
	return { key = key, did = "d1", node_id = "n", place = place or "board", url = url, web = web(url), device = { id = "phone" }, title = "" }
end

Dom.start_relay({ service = svc, live = Live })
local deps = { service = svc, live = Live }

-- a board page, focused: reads work; actions need consent
local A = Live.activate(sess("d1:a", "http://localhost:4000/"))
local r = request({ fn = "query", selector = "h1" })
check("read on the focused board page", r and r.ok == true, r and r.error)
r = request({ fn = "act", action = "click", selector = "a" })
check("action refused without consent", r and r.error ~= nil)
Dom.set_agents("http://localhost:4000", true, deps)
r = request({ fn = "act", action = "click", selector = "a" })
check("action allowed with consent", r and r.ok == true, r and r.error)

-- presenting: closed to agents, reads included; consent never carries back
Live.update("d1:a", { place = "present" })
r = request({ fn = "query", selector = "h1" })
check("present: read refused", r and r.error and string.find(r.error, "presented", 1, true) ~= nil, r and r.error)
r = request({ fn = "screenshot" })
check("present: capture refused to agents", r and r.error ~= nil)
check("present: status closed", last_status() and last_status().open == false)
check("present: no opt-in", Dom.set_agents("http://localhost:4000", true, deps) == false)
Live.update("d1:a", { place = "board" })
r = request({ fn = "act", action = "click", selector = "a" })
check("back on the board: consent not carried", r and r.error ~= nil and string.find(r.error, "hasn't let agents", 1, true) ~= nil, r and r.error)
r = request({ fn = "query", selector = "h1" })
check("back on the board: reads again", r and r.ok == true, r and r.error)

-- a place set on the table before update
Dom.set_agents("http://localhost:4000", true, deps)
A.place = "play"
Live.update("d1:a", { zoom = 1 })
check("pre-set Play: grant gone", next(Dom.agents) == nil)
r = request({ fn = "query", selector = "h1" })
check("pre-set Play: read refused", r and r.error and string.find(r.error, "Play", 1, true) ~= nil, r and r.error)
Live.update("d1:a", { place = "board" })

-- focus swap and back: a new epoch, no consent
Dom.set_agents("http://localhost:4000", true, deps)
local Bs = Live.activate(sess("d1:b", "http://localhost:5000/"))
Live.focus("d1:a")
r = request({ fn = "act", action = "click", selector = "a" })
check("focus swap and back: consent gone", r and r.error ~= nil, r and r.error)

-- navigation to another origin
Dom.set_agents("http://localhost:4000", true, deps)
A.web.url = "http://127.0.0.1:9999/"
Live.update("d1:a", { url = "http://127.0.0.1:9999/" })
check("navigation: grant gone", next(Dom.agents) == nil)

-- a page restored under the same key
A.web.url = "http://localhost:4000/"
Live.update("d1:a", { url = "http://localhost:4000/" })
Dom.set_agents("http://localhost:4000", true, deps)
Live.freeze("d1:a")
local A2 = Live.activate(sess("d1:a", "http://localhost:4000/"))
r = request({ fn = "act", action = "click", selector = "a" })
check("restored page: consent gone", r and r.error ~= nil, r and r.error)

-- stale answers: the focus moves while the page is answering
A2.web.held = {}
seq += 1
local id = "r" .. seq
svc.handlers.dom_request({ id = id, call = { fn = "query", selector = "h1" } })
Live.focus("d1:b")
for _, f in A2.web.held do
	f()
end
A2.web.held = nil
local stale = nil
for i = #svc.calls, 1, -1 do
	local c = svc.calls[i]
	if c.name == "dom_reply" and c.args.id == id then
		stale = c.args.result
		break
	end
end
check("stale answer withheld", stale and stale.error ~= nil and stale.ok == nil, stale and (stale.error or "answered"))

-- a Play page: closed from the start
local P = Live.activate(sess("play:d1:n", "https://example.com/", "play"))
r = request({ fn = "query", selector = "h1" })
check("Play page: read refused", r and r.error and string.find(r.error, "Play", 1, true) ~= nil, r and r.error)
check("Play page closed", P.agents == false)

-- the person's own controls stay usable: a trusted preview while presenting
Preview._set_deps({ service = svc, signal = false, decode = false })
Live.focus("d1:a")
Live.update("d1:a", { place = "present" })
local cap = nil
Preview.capture("d1:a", function(p, why)
	cap = { p, why }
end)
check("preview while presenting (person's action)", cap and cap[1] ~= nil, cap and cap[2])
-- and of a page without the focus, through its own gate
local capb = nil
Preview.capture("d1:b", function(p, why)
	capb = { p, why }
end)
check("preview of an unfocused page", capb and capb[1] ~= nil, capb and capb[2])
local _ = Bs

print(`browser_combined: {passed} passed, {failed} failed`)
if failed > 0 then
	error("browser_combined failed")
end
