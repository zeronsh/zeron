--!nonstrict
-- Ledger 133, lane 29's part: iterate on the design while its running page
-- stays served, old revision beside the new. The assembled service only:
-- lane 28 publishes each screen as a page (lane 22's HTML export) at
-- /r/<sid>; lane 29's browser editor (/w/) and an agent edit the Design;
-- publishing again serves the change as the next revision, and the one
-- before stays readable with ?rev=. Lane 20's compare and overlay take it
-- from there in its own harness. Offline, loopback origin only.
-- Run with tests/acceptance29.sh ROOT, which makes the host copy.
local B = require("./web_workspace_host")
local served, own, json, did = B.served, B.own, B.json, B.did

local passed, failed = 0, 0
local function test(name: string, fn: () -> ())
	local ok, err = pcall(fn)
	if ok then
		passed += 1
		print("ok   " .. name)
	else
		failed += 1
		print("FAIL " .. name .. "\n     " .. tostring(err))
	end
end
local function ok(c: any, msg: string)
	if not c then
		error(msg, 2)
	end
end
local function has(s: string, part: string): boolean
	return string.find(s, part, 1, true) ~= nil
end

local ORIGIN = "http://127.0.0.1:40999"
local function http(method: string, path: string, body: any?, auth: string?, query: string?): any
	return served.review_http({ method = method, path = path, query = query or "", auth = auth, origin = ORIGIN,
		entropy = string.rep("ab", 32), contentType = if body then "application/json" else nil,
		body = if body then json.encode(body) else "" })
end

http("GET", "/__ping")
local sid, session = "", ""
local function state(): any
	return json.decode(http("GET", "/r/" .. sid .. "/api/state", nil, session).body)
end
local function page(rev: number?): (number, string)
	local r = http("GET", "/r/" .. sid .. "/api/frame", nil, session, "screen=screen" .. (if rev then "&rev=" .. rev else ""))
	return r.status, if r.status == 200 then json.decode(r.body).html else tostring(r.body)
end

test("the design runs as a page on the loopback review host", function()
	local p = served.share_publish({ did = did })
	ok(p.n == 1, "first revision")
	ok(string.sub(p.url, 1, #ORIGIN) == ORIGIN, "served at the loopback origin only: " .. tostring(p.url))
	sid = p.sid
	local link = served.share_link({ did = did, action = "create", kind = "invite", email = "ed@example.org", rights = { comment = true, edit = true } })
	session = json.decode(http("POST", "/r/" .. sid .. "/api/exchange", { k = link.token }).body).session
	local st, html = page()
	ok(st == 200, "page " .. st)
	ok(has(html, "Draft total 4242") and has(html, "<html"), "the screen's HTML")
	ok(not has(string.lower(html), "<script"), "no script in the page")
end)

test("an edit in the browser editor, published again, is the next revision; the first stays beside it", function()
	local l = json.decode(http("POST", "/w/" .. sid .. "/api/lease", { tab = "t1", action = "claim" }, session).body)
	local e = http("POST", "/w/" .. sid .. "/api/edit", { tab = "t1", token = l.lease.token, label = "Text",
		ops = { { op = "update", id = "title", props = { content = "Total 99" }, was = { content = "Draft total 4242" } } } }, session)
	ok(e.status == 200 and #json.decode(e.body).applied == 1, "edit " .. e.status)
	local _, before = page()
	ok(has(before, "4242"), "the running page changes only when published")
	ok(served.share_publish({ did = did, note = "Browser edit" }).n == 2, "second revision")
	local s = state()
	ok(s.latest == 2 and s.rev == 2, "latest is 2")
	local _, now = page()
	ok(has(now, "Total 99") and not has(now, "4242"), "the new page has the edit")
	local _, old = page(1)
	ok(has(old, "Draft total 4242"), "revision 1 still served beside it")
	http("POST", "/w/" .. sid .. "/api/lease", { tab = "t1", action = "release", token = l.lease.token }, session)
end)

test("an agent's edit iterates the same way", function()
	own.agent_update({ did = did, id = "card", props = { fill = "#7C3AED" } })
	ok(served.share_publish({ did = did, note = "Agent edit" }).n == 3, "third revision")
	local _, now = page()
	local _, prev = page(2)
	ok(has(string.upper(now), "7C3AED"), "the agent's fill is on the page")
	ok(not has(string.upper(prev), "7C3AED"), "revision 2 kept as it was")
end)

print(("\n%d passed, %d failed"):format(passed, failed))
