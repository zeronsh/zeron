--!nonstrict
-- Ledger 133, the running site: lane 28 publishes the Design's screen as a
-- page (lane 22's HTML export) on the loopback review host; an edit to the
-- Design, published again, is revision 2 while revision 1 stays readable.
-- Prints both pages' HTML as one line `@@P133 <json>` for
-- tests/dom/site_fixture.py, which captures them with lane 20's bridge and
-- compares them in tests/dom_import_test.luau ("site: …").
-- Runs inside lane 29's host copy (tests/web_workspace_host, made the way
-- lane 29's tests/acceptance29.sh makes it); offline, no engine or GUI.
local B = require("./web_workspace_host")
local served, own, json, did = B.served, B.own, B.json, B.did

local ORIGIN = "http://127.0.0.1:40999"
local function http(method: string, path: string, body: any?, auth: string?, query: string?): any
	return served.review_http({ method = method, path = path, query = query or "", auth = auth, origin = ORIGIN,
		entropy = string.rep("cd", 32), contentType = if body then "application/json" else nil,
		body = if body then json.encode(body) else "" })
end

http("GET", "/__ping")
local p1 = served.share_publish({ did = did })
assert(p1.n == 1, "first revision")
local sid = p1.sid
local link = served.share_link({ did = did, action = "create", kind = "invite", email = "p133@example.org", rights = { comment = true, edit = false } })
local session = json.decode(http("POST", "/r/" .. sid .. "/api/exchange", { k = link.token }).body).session
local function page(rev: number): string
	local r = http("GET", "/r/" .. sid .. "/api/frame", nil, session, "screen=screen&rev=" .. rev)
	assert(r.status == 200, "frame rev " .. rev .. ": " .. tostring(r.status))
	return json.decode(r.body).html
end

-- iterate on the design: an agent rewords the total and recolours the card
own.agent_update({ did = did, id = "title", props = { content = "Total 99" } })
own.agent_update({ did = did, id = "card", props = { fill = "#7C3AED" } })
local p2 = served.share_publish({ did = did, note = "Agent edit" })
assert(p2.n == 2, "second revision")

local rev1, rev2 = page(1), page(2)
assert(string.find(rev1, "Draft total 4242", 1, true), "revision 1 is the original")
assert(string.find(rev2, "Total 99", 1, true), "revision 2 has the edit")
print("@@P133 " .. json.encode({ sid = sid, rev1 = rev1, rev2 = rev2 }))
