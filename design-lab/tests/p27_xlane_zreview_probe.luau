--!nonstrict
-- Lane 27's cross-lane .zreview probe: guest comments written through lane 28's
-- review links stay with the owner and that link's audience, so no ordinary or
-- team .zreview carries them, after a withdrawn revision, interrupted writes and
-- merged bundles. Raw bundle text is searched for their content, row ids, author
-- tags, pictures (keys and names) and references. Shared Lab content and the
-- internal flag rules are unchanged. Laid out and run by tests/p27_xlane_check.py
-- (same folder as p27_xlane_guest_probe.luau).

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
do
	local exec = z.db.exec
	z.db.exec = function(sql: string, params: any?)
		if string.find(sql, "^%s*INSERT OR REPLACE INTO comment_visibility") and params then
			exec("DELETE FROM comment_visibility WHERE id = ?", { params[1] }):await()
		end
		return exec(sql, params)
	end
end

local seq = 0
local function http(method: string, path: string, o: any?): any
	o = o or {}
	seq += 1
	local r = served.review_http({
		method = method, path = path, query = o.query, auth = o.auth, origin = "http://127.0.0.1:4100",
		entropy = string.format("%064x", seq * 130363), body = if o.body then json.encode(o.body) else nil,
	})
	local data = nil
	if type(r.body) == "string" and string.find(r.headers["content-type"] or "", "json", 1, true) then
		data = json.decode(r.body)
	end
	return r.status, data
end
local function owner(m: string, a: any): any
	a.did = a.did or DID
	return served[m](a)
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

local base, ana, bea, r1, lab, team
local guest_ids, SECRET, LAB = {}, {}, {}
local function ready()
	assert(type(ana) == "string" and type(bea) == "string" and type(lab) == "table" and #guest_ids >= 3,
		"setup didn't complete: nothing below proves anything")
end
local function scan(raw: string, what: string)
	for _, n in SECRET do
		ok(not string.find(raw, n, 1, true), `{what}: "{n}" left out`)
	end
	for _, n in LAB do
		ok(string.find(raw, n, 1, true), `{what}: shared Lab content "{n}" travels`)
	end
end

test("zreview: setup, two links, a withdrawn revision, guest pins and a guest reply on a Lab thread, an interrupted guest write", function()
	eq((http("GET", "/__ping")), 200)
	local p = owner("share_publish", {})
	if p.needsConfirm then
		p = owner("share_publish", { force = true })
	end
	r1 = p.n
	base = "/r/" .. p.sid .. "/api/"
	local function join(name: string): string
		local l = owner("share_link", { action = "create", kind = "anyone", rights = { comment = true } })
		local _, e = http("POST", base .. "exchange", { body = { k = l.token } })
		eq((http("POST", base .. "identity", { auth = e.session, body = { name = name } })), 200)
		return e.session
	end
	ana, bea = join("Ana"), join("Bea")
	lab = Comments.run(DID, { action = "add", screen = "home", x = 6, y = 6, text = "LAB-SHARED thread" }, { author = "You" })
	Comments.run(DID, { action = "reply", id = lab.id, text = "LAB-REPLY by the team" }, { author = "Lee" })
	team = tools.design_comments.run({ did = DID, action = "create", screen = "home", x = 8, y = 8, text = "TEAM-INTERNAL note", internal = true }, { chat = "c1" })
	local _, a1 = http("POST", base .. "comment", { auth = ana, body = { rev = r1, screen = "home", x = 0.5, y = 0.5, text = "ANA-PIN on r1" } })
	local _, b1 = http("POST", base .. "comment", { auth = bea, body = { rev = r1, screen = "home", x = 0.3, y = 0.3, text = "BEA-PIN on r1" } })
	local sr, rr = http("POST", base .. "comment", { auth = ana, body = { rev = r1, thread = lab.id, text = "ANA-REPLY on the Lab thread" } })
	eq(sr, 200, "a guest replies on a Lab thread")
	-- r2, then r1 withdrawn: its guest pins stay in the Lab
	local p2 = owner("share_publish", { force = true })
	local _, a2 = http("POST", base .. "comment", { auth = ana, body = { rev = p2.n, screen = "home", x = 0.6, y = 0.6, text = "ANA-PIN on r2" } })
	owner("share_withdraw", { n = r1 })
	-- interrupted: a guest row whose origin record never landed (the author mark is written with it)
	local cut = Comments.run(DID, { action = "add", screen = "home", x = 9, y = 9, text = "ZED-INTERRUPTED pin" }, { author = "Zed (guest 0a1b2c, unverified)" })
	for _, x in { a1, b1, a2 } do
		table.insert(guest_ids, x.thread)
	end
	table.insert(guest_ids, cut.id)
	if type(rr) == "table" and type(rr.id) == "string" then
		table.insert(guest_ids, rr.id)
	end
	-- the owner's own picture on a guest thread is that thread's private data too
	local pic = owner("comment_attach", { comment = a1.thread, base64 = PNG, name = "owner-on-guest.png" })
	local labpic = owner("comment_attach", { comment = lab.id, base64 = PNG, name = "lab-shared.png" })
	ok(type(labpic) == "table", "(lab picture)")
	SECRET = { "ANA-PIN", "BEA-PIN", "ANA-REPLY", "ZED-INTERRUPTED", "TEAM-INTERNAL", "unverified", "(guest", "owner-on-guest.png" }
	for _, id in guest_ids do
		table.insert(SECRET, id)
	end
	if type(pic) == "table" and type(pic.id) == "string" then
		table.insert(SECRET, pic.id)
	end
	LAB = { "LAB-SHARED thread", "LAB-REPLY by the team", "lab-shared.png" }
	ready()
end)

test("zreview: an ordinary bundle carries shared Lab content only: no guest text, ids, tags, pictures or references", function()
	ready()
	local raw = json.encode(Review.pack(Designs.get(DID), { by = "Owner" }))
	scan(raw, "ordinary")
	ok(not string.find(raw, "rs:", 1, true), "no audience records")
end)

test("zreview: a team bundle adds internal threads, never guests'", function()
	ready()
	local raw = json.encode(Review.pack(Designs.get(DID), { by = "Owner", internal = true }))
	ok(string.find(raw, "TEAM-INTERNAL", 1, true), "internal thread in the team bundle")
	for _, n in SECRET do
		if n ~= "TEAM-INTERNAL" and n ~= team.id then
			ok(not string.find(raw, n, 1, true), `team: "{n}" left out`)
		end
	end
end)

test("zreview: merged bundles never bring guest content back or widen it (round trip through another device, and a forged guest row)", function()
	ready()
	local bundle = json.decode(json.encode(Review.pack(Designs.get(DID), { by = "Owner" })))
	-- a forged or older bundle that does carry a guest row, with a label cut to its limit
	table.insert(bundle.comments, { uid = "forged-g", n = 90, screen = "home", x = 70, y = 70, text = "FORGED-GUEST pin", author = string.rep("y", 130) .. "@example.com (invited)", at = 5, replies = {} })
	local copy = Review.unpack(bundle)
	local row = find(Comments.list(copy.did), function(t)
		return t.text == "FORGED-GUEST pin"
	end)
	ok(row and string.find(string.lower(row.author or ""), "unverified", 1, true), "an imported guest row keeps a guest mark")
	local back = json.decode(json.encode(Review.pack(copy, { by = "Sam" })))
	local rawback = json.encode(back)
	ok(not string.find(rawback, "FORGED-GUEST", 1, true), "it never travels on")
	scan(rawback, "round trip")
	Review.merge(Designs.get(DID), bundle)
	local again = json.encode(Review.pack(Designs.get(DID), { by = "Owner" }))
	ok(not string.find(again, "FORGED-GUEST", 1, true), "merged into the Design, still left out of the next bundle")
	scan(again, "after merge")
	-- and review links: the merged guest-marked row has no audience record, so no link shows it
	for _, who in { ana, bea } do
		local _, st = http("GET", base .. "state", { auth = who })
		ok(not string.find(json.encode(st or {}), "FORGED-GUEST", 1, true), "no link shows the imported guest row")
	end
end)

test("zreview: guests still see their own thread on their own link (the exclusion is about bundles only)", function()
	ready()
	local _, st = http("GET", base .. "state", { auth = ana })
	ok(find(st.threads, function(t)
		return t.id == guest_ids[3]
	end), "ana's r2 pin listed for ana")
	local _, sb = http("GET", base .. "state", { auth = bea })
	ok(not find(sb.threads, function(t)
		return t.id == guest_ids[3]
	end), "never for bea")
end)

S.finish()
