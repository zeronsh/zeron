--!nonstrict
-- Lane 27's cross-lane privacy probe (feedback.md "Visibility"): guests on lane
-- 28's review links and lane 27's internal threads on one combined tree, over
-- lane 27's real comment_visibility table. Offline: the assembled service on
-- the in-memory zeron of lane 28's review_support, driven by review_http.
-- tests/p27_xlane_check.py lays out the private copy and runs this:
--   RUN/build/design-lab (assembled, zeron.luau replaced), RUN/tests/{this,
--   review_support, review_host_bridge (lane 28), workspace_db (lane 29)}
-- Test names start with their group: guest:, malformed:, guard:, owner:.
-- Audience rule (lane 28 56fd65ecd): a guest's thread belongs to the link (and
-- generation) it was written through. ana2, a second session on ana's link, is
-- the positive control; bea, on another link, the negative one. Counts are
-- checked per audience, before and after.

local B = require("./review_host_bridge")
local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Images = require(ENGINE .. "images")
local Comments = require(ENGINE .. "comments")
local Files = require(ENGINE .. "files")
local Review = require(ENGINE .. "review").bind(S.zeron, Designs, Images, Comments, Files)
local json = S.json
local served, tools, DID = B.served, B.tools, B.did
local test, eq, ok = S.test, S.eq, S.ok
local z = S.zeron
-- (comment_visibility's key, which older copies of the shared fake db don't know:
-- the real INSERT OR REPLACE is one statement that replaces the thread's row)
do
	local exec = z.db.exec
	z.db.exec = function(sql: string, params: any?)
		if string.find(sql, "^%s*INSERT OR REPLACE INTO comment_visibility") and params then
			exec("DELETE FROM comment_visibility WHERE id = ?", { params[1] }):await()
		end
		return exec(sql, params)
	end
end

local ORIGIN = "http://127.0.0.1:4100"
local seq = 0
local function http(method: string, path: string, o: any?): any
	o = o or {}
	seq += 1
	local r = served.review_http({
		method = method, path = path, query = o.query, auth = o.auth, origin = ORIGIN,
		entropy = string.format("%064x", seq * 104729), body = if o.body then json.encode(o.body) else nil,
	})
	local data = nil
	if type(r.body) == "string" and string.find(r.headers["content-type"] or "", "json", 1, true) then
		data = json.decode(r.body)
	end
	return r.status, data, r
end
local function owner(method: string, args: any): any
	args.did = args.did or DID
	return served[method](args)
end
local function find(list: any, pred: any): any
	for _, x in list or {} do
		if pred(x) then
			return x
		end
	end
	return nil
end
local PNG = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFklEQVR4nGP8z8Dwn4GBgYGJAQoAAA4tAQP5ZOBBAAAAAElFTkSuQmCC"

local sid, base, ana, ana2, bea
local guest_thread, team, shared_ref, team_ref
local SECRETS = {}

-- every guest-visible reply for one session: state (latest and each revision), frames, download
local function guest_view(who: string): string
	local parts = {}
	local _, st = http("GET", base .. "state", { auth = who })
	table.insert(parts, json.encode(st or {}))
	for _, r in (st and st.revisions) or {} do
		local _, old = http("GET", base .. "state", { auth = who, query = "rev=" .. r.n })
		table.insert(parts, json.encode(old or {}))
		for _, sc in (st and st.screens) or {} do
			local _, f = http("GET", base .. "frame", { auth = who, query = "rev=" .. r.n .. "&screen=" .. sc.id })
			table.insert(parts, json.encode(f or {}))
		end
		local ds, _, dres = http("GET", base .. "download", { auth = who, query = "rev=" .. r.n })
		if ds == 200 and type(dres.body) == "string" then
			table.insert(parts, dres.body)
		end
	end
	return table.concat(parts, "\n"), st
end
local function leaks(raw: string): { string }
	local out = {}
	for _, needle in SECRETS do
		if string.find(raw, needle, 1, true) then
			table.insert(out, needle)
		end
	end
	return out
end
-- every check after setup needs it: a skipped setup must never pass vacuously
local function ready()
	assert(type(ana) == "string" and type(ana2) == "string" and type(bea) == "string" and type(guest_thread) == "string" and type(team) == "table" and type(team.id) == "string",
		"setup didn't complete: nothing below proves anything")
end
local function closed(label: string)
	ready()
	for _, who in { ana, ana2, bea } do
		local raw, st = guest_view(who)
		local l = leaks(raw)
		ok(#l == 0, label .. ": nothing internal reaches a guest (" .. table.concat(l, ", ") .. ")")
		eq(#((st and st.threads) or {}), 0, label .. ": no thread at all")
		for _, id in { guest_thread, team.id } do
			eq((http("POST", base .. "comment", { auth = who, body = { thread = id, text = "?" } })), 404, label .. ": reply refused")
		end
	end
end

test("guest: setup, two invited guests with the same name, one shared and one internal thread with pictures", function()
	eq((http("GET", "/__ping")), 200, "seeded by the host's entropy")
	local p = owner("share_publish", {})
	if p.needsConfirm then
		p = owner("share_publish", { force = true })
	end
	sid = p.sid
	base = "/r/" .. sid .. "/api/"
	local l1 = owner("share_link", { action = "create", kind = "anyone", rights = { comment = true, download = true } })
	local l2 = owner("share_link", { action = "create", kind = "anyone", rights = { comment = true, download = true } })
	local _, e1 = http("POST", base .. "exchange", { body = { k = l1.token } })
	local _, e2 = http("POST", base .. "exchange", { body = { k = l2.token } })
	ana, bea = e1.session, e2.session
	local _, e3 = http("POST", base .. "exchange", { body = { k = l1.token } })
	ana2 = e3.session
	eq((http("POST", base .. "identity", { auth = ana, body = { name = "Ana" } })), 200)
	eq((http("POST", base .. "identity", { auth = ana2, body = { name = "Ana" } })), 200, "a second session on ana's link")
	eq((http("POST", base .. "identity", { auth = bea, body = { name = "Ana" } })), 200, "a second Ana")
	local _, c = http("POST", base .. "comment", { auth = ana, body = { rev = p.n, screen = "home", x = 0.5, y = 0.5, text = "Guest asks: bigger logo" } })
	guest_thread = c.thread
	ok(type(guest_thread) == "string", "guest pin")
	team = tools.design_comments.run({ did = DID, action = "create", screen = "home", x = 30, y = 40, text = "Team only: margin 41%", internal = true }, { chat = "c1" })
	ok(team.internal == true, "agent made an internal thread")
	Comments.run(DID, { action = "reply", id = team.id, text = "Team reply: hold the price" }, { author = "Agent" })
	team_ref = owner("comment_attach", { comment = team.id, base64 = PNG, name = "team-secret.png" })
	shared_ref = owner("comment_attach", { comment = guest_thread, base64 = PNG, name = "guest-ref.png" })
	SECRETS = { "Team only: margin", "Team reply: hold", team.id, "team-secret.png", "guest-ref.png" }
	for _, f in { team_ref, shared_ref } do
		if type(f) == "table" and type(f.id) == "string" then
			table.insert(SECRETS, f.id)
		end
	end
end)

test("guest: internal threads, their replies and every comment picture stay out of state, revisions, frames and downloads", function()
	ready()
	for _, who in { ana, ana2, bea } do
		local raw, st = guest_view(who)
		local l = leaks(raw)
		ok(#l == 0, "nothing internal or attached reaches a guest (" .. table.concat(l, ", ") .. ")")
		local listed = find(st.threads, function(t)
			return t.id == guest_thread
		end) ~= nil
		if who == bea then
			ok(not listed, "another link never lists the guest's thread (negative control)")
			ok(not string.find(raw, "Guest asks: bigger", 1, true) and not string.find(raw, guest_thread, 1, true), "nor its text or id")
		else
			ok(listed, "the guest thread is listed on its own link (both sessions)")
		end
	end
end)

test("guest: the person flags the guest's own thread; it leaves both guests' views and its count", function()
	ready()
	-- per audience: the guest's link (both sessions) drops by one, the other link is unchanged
	local before = {}
	for _, who in { ana, ana2, bea } do
		local _, st = http("GET", base .. "state", { auth = who })
		before[who] = #st.threads
	end
	ok(before[ana] == before[ana2] and before[bea] == before[ana] - 1, "before: the guest's link lists one more thread than the other link")
	owner("comment_visibility", { id = guest_thread, internal = true })
	table.insert(SECRETS, "Guest asks: bigger")
	table.insert(SECRETS, guest_thread)
	for who, drop in { [ana] = 1, [ana2] = 1, [bea] = 0 } do
		local raw, st = guest_view(who)
		local l = leaks(raw)
		ok(#l == 0, "flagged thread gone (" .. table.concat(l, ", ") .. ")")
		eq(#st.threads, before[who] - drop, if drop == 1 then "count drops by one on the guest's link" else "count unchanged on the other link")
	end
end)

test("guest: reply, resolve and reopen on an internal thread are refused as missing, even by its author", function()
	ready()
	for _, who in { ana, ana2, bea } do
		for _, id in { guest_thread, team.id } do
			eq((http("POST", base .. "comment", { auth = who, body = { thread = id, text = "still there?" } })), 404, "reply")
			eq((http("POST", base .. "comment", { auth = who, body = { thread = id, action = "resolve" } })), 404, "resolve")
			eq((http("POST", base .. "comment", { auth = who, body = { thread = id, action = "reopen" } })), 404, "reopen")
		end
	end
	local t = find(Comments.list(DID), function(x)
		return x.id == team.id
	end)
	eq(#(t.replies or {}), 1, "nothing added to the internal thread")
end)

test("guest: input can't set or clear the flag (internal fields ignored, no visibility route)", function()
	ready()
	local _, st = http("GET", base .. "state", { auth = ana })
	local s2, c = http("POST", base .. "comment", { auth = ana, body = { rev = st.latest, screen = "home", x = 0.2, y = 0.2, text = "Guest tries private", internal = true } })
	eq(s2, 200, "a normal pin")
	eq(Comments.internal_ids(DID)[c.thread], nil, "an internal field from a guest is ignored")
	eq((http("POST", base .. "comment", { auth = ana, body = { thread = guest_thread, internal = false, text = "share it" } })), 404, "can't un-hide by naming it")
	local vs = http("POST", base .. "visibility", { auth = ana, body = { thread = guest_thread, internal = false } })
	ok(vs ~= 200, "no visibility route for guests")
	ok(Comments.internal_ids(DID)[guest_thread], "still internal")
end)

test("owner: .zreview leaves internal threads and their pictures out; agents can't share; the person can", function()
	ready()
	local bundle = json.encode(Review.pack(Designs.get(DID), { by = "Owner" }))
	local l = leaks(bundle)
	-- (the shared thread's picture may travel in a bundle: only internal ones must not)
	local bad = {}
	for _, x in l do
		if x ~= "guest-ref.png" and x ~= (shared_ref and shared_ref.id) then
			table.insert(bad, x)
		end
	end
	ok(#bad == 0, ".zreview leaves internal threads out (" .. table.concat(bad, ", ") .. ")")
	local refused = tools.design_comments.run({ did = DID, action = "visibility", threadId = guest_thread, internal = false }, { chat = "c1" })
	ok(type(refused) == "table" and (refused.error ~= nil or refused.ok == false), "agents can't clear the flag")
	ok(Comments.internal_ids(DID)[guest_thread], "still internal")
end)

-- malformed rows in lane 27's real table: every guest path closed, with and without the hook
local BAD = { { "mx-two", 2 }, { "", 1 }, { "mx-text", "1" }, { "mx-empty", "" }, { "mx-neg", -1 } }
for _, bad in BAD do
	test(`malformed: a flag row id="{bad[1]}" internal={json.encode(bad[2])} closes review links, with the hook`, function()
		z.db.exec("INSERT INTO comment_visibility (id, did, internal, at) VALUES (?, ?, ?, ?)", { bad[1], DID, bad[2], 1 }):await()
		local okc, err = pcall(closed, "malformed")
		z.db.exec("DELETE FROM comment_visibility WHERE id = ?", { bad[1] }):await()
		if not okc then
			error(err, 0)
		end
	end)
	test(`malformed: a flag row id="{bad[1]}" internal={json.encode(bad[2])} closes review links, without the hook`, function()
		z.db.exec("INSERT INTO comment_visibility (id, did, internal, at) VALUES (?, ?, ?, ?)", { bad[1], DID, bad[2], 1 }):await()
		local hook = Comments.internal_ids
		Comments.internal_ids = nil
		local okc, err = pcall(closed, "malformed, no hook")
		Comments.internal_ids = hook
		z.db.exec("DELETE FROM comment_visibility WHERE id = ?", { bad[1] }):await()
		if not okc then
			error(err, 0)
		end
	end)
end

-- the guard (lane 28): an unreadable or missing flag shows nothing rather than everything
test("guard: lane 27's hook missing (partial build) with internal threads present shows no thread", function()
	local hook = Comments.internal_ids
	Comments.internal_ids = nil
	local okc, err = pcall(closed, "no hook")
	Comments.internal_ids = hook
	if not okc then
		error(err, 0)
	end
end)
test("guard: lane 27's hook raising (storage error) shows no thread", function()
	local hook = Comments.internal_ids
	Comments.internal_ids = function()
		error("db: disk I/O error")
	end
	local okc, err = pcall(closed, "hook raises")
	Comments.internal_ids = hook
	if not okc then
		error(err, 0)
	end
end)

test("owner: the person shares the guest's thread again; it returns, the agent's internal thread doesn't", function()
	ready()
	owner("comment_visibility", { id = guest_thread, internal = false })
	local _, st = http("GET", base .. "state", { auth = ana })
	ok(find(st.threads, function(t)
		return t.id == guest_thread
	end), "back for guests")
	local _, st2 = http("GET", base .. "state", { auth = ana2 })
	ok(find(st2.threads, function(t)
		return t.id == guest_thread
	end), "back for the second session on the guest's link")
	local _, st3 = http("GET", base .. "state", { auth = bea })
	ok(not find(st3.threads, function(t)
		return t.id == guest_thread
	end), "still not on the other link")
	ok(not find(st.threads, function(t)
		return t.id == team.id
	end), "the agent's thread stays internal")
end)

S.finish()
