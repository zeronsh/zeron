--!nonstrict
-- Review acceptance on one assembly of lanes 01, 27, 28 and 29: the real
-- service.luau with every engine extension (review_host_bridge), real
-- Comments.run rows (no comment storage of our own), lane 27's feedback
-- calls and design_comments tool, and the .zreview bundle (engine/review).
-- share → publish r1 → guest feedback → the Lab and 27 see it → owner reply
-- reaches the web → r2 with new pictures → stale pins refused → r1 withdrawn
-- (its own assets gone, shared ones kept) → .zreview leaves guests' comments
-- out; a reviewer's reply to a shared Lab thread merges back and the web sees
-- it; hand-built guest rows merge marked and hidden → revoke.
-- Run from the assembled copy (build/design-lab/zeron.luau replaced as the
-- bridge says): luau tests/review_accept_test.luau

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

local ORIGIN = "http://127.0.0.1:4100"
local seq = 0
local function http(method: string, path: string, o: any?): any
	o = o or {}
	seq += 1
	local r = served.review_http({
		method = method, path = path, query = o.query, auth = o.auth, origin = ORIGIN,
		entropy = string.format("%064x", seq * 7919), body = if o.body then json.encode(o.body) else nil,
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
local function find(list, pred)
	for _, x in list do
		if pred(x) then
			return x
		end
	end
	return nil
end

-- A second shared picture and the published state of r1.
local PNG_A = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAYAAABytg0kAAAAFklEQVR4nGP8z8Dwn4GBgYGJAQoAAA4tAQP5ZOBBAAAAAElFTkSuQmCC"
local shared = Images.put(S.png(8, 8, "badge"))
local d = Designs.get(DID)
table.insert(d.doc.children[2].children or {}, { id = "badge", name = "Badge", type = "frame", x = 10, y = 10, width = 40, height = 40,
	fill = { { type = "image", url = "media:" .. shared.key, mode = "cover" } } })
if not d.doc.children[2].children then
	d.doc.children[2].children = { { id = "badge", name = "Badge", type = "frame", x = 10, y = 10, width = 40, height = 40,
		fill = { { type = "image", url = "media:" .. shared.key, mode = "cover" } } } }
end
d.version += 1

local sid, link, session, thread
local r1hashes, r2hashes

test("publish r1 and an anyone link with comment", function()
	eq((http("GET", "/__ping")), 200, "seeded by the host's entropy")
	local p = owner("share_publish", {})
	if p.needsConfirm then
		p = owner("share_publish", { force = true })
	end
	eq(p.n, 1, "r1")
	sid = p.sid
	link = owner("share_link", { action = "create", kind = "anyone", rights = { comment = true } })
	ok(type(link.token) == "string" and #link.token == 32, "token shown once")
	local st = owner("share_state", {})
	ok(not string.find(json.encode(st), link.token, 1, true), "the token is never in state")
	local status, data = http("POST", "/r/" .. sid .. "/api/exchange", { body = { k = link.token } })
	eq(status, 200, "exchange")
	session = data.session
	local _, state = http("GET", "/r/" .. sid .. "/api/state", { auth = session })
	eq(state.latest, 1, "latest")
	local _, home = http("GET", "/r/" .. sid .. "/api/frame", { auth = session, query = "rev=1&screen=home" })
	r1hashes = home.assets
	eq(#r1hashes, 2, "hero and badge")
end)

test("guest feedback is a real Comments.run pin the Lab and lane 27 see", function()
	local status = http("POST", "/r/" .. sid .. "/api/comment", { auth = session, body = { rev = 1, screen = "home", x = 0.5, y = 0.25, text = "Hero taller" } })
	eq(status, 428, "a name first")
	eq((http("POST", "/r/" .. sid .. "/api/identity", { auth = session, body = { name = "Ana" } })), 200, "identity")
	local s2, data = http("POST", "/r/" .. sid .. "/api/comment", { auth = session, body = { rev = 1, screen = "home", x = 0.5, y = 0.25, text = "Hero taller" } })
	eq(s2, 200, "comment")
	thread = data.thread
	local row = find(Comments.list(DID), function(t)
		return t.id == thread
	end)
	ok(row, "a row in the Lab's own comments")
	ok(string.match(row.author, "^Ana %(guest %x%x%x%x%x%x, unverified%)$"), "never a verified identity, an opaque tag, no email: " .. row.author)
	eq(row.screen, "home", "screen")
	eq(row.x, 195, "x in screen units")
	eq(row.y, 125, "y in screen units")
	eq(row.chat, nil, "no chat")
	-- lane 27: the feedback state counts it unread, the agent tool lists it
	local fs = owner("feedback_state", {})
	local entry = find(fs.threads or {}, function(t)
		return t.id == thread
	end)
	ok(entry, "in feedback_state")
	ok(entry.unread == true, "unread for the owner (activity by others)")
	local listed = tools.design_comments.run({ did = DID, action = "list" }, { chat = "c1" })
	ok(string.find(json.encode(listed), "Hero taller", 1, true), "design_comments lists the guest pin")
	-- 27's own write paths work on the guest thread
	local seen = owner("comment_seen", { ids = { thread } })
	ok(seen ~= nil, "mark read")
	eq(find(owner("feedback_state", {}).threads, function(t)
		return t.id == thread
	end).unread, false, "read")
end)

test("the owner's reply and resolve reach the web; the guest's reopen reaches the Lab", function()
	Comments.run(DID, { action = "reply", id = thread, text = "Will do" }, { author = "You" })
	owner("comment_bulk", { action = "resolve", ids = { thread } })
	local _, state = http("GET", "/r/" .. sid .. "/api/state", { auth = session })
	local t = find(state.threads, function(x)
		return x.id == thread
	end)
	eq(t.replies[1].author, "Owner", "the owner's own word stays in the Lab")
	eq(t.replies[1].text, "Will do", "reply")
	ok(t.resolved, "resolved on the web")
	eq(t.rev, 1, "pinned to r1")
	eq((http("POST", "/r/" .. sid .. "/api/comment", { auth = session, body = { thread = thread, rev = 1, action = "reopen" } })), 200, "reopen")
	ok(not find(Comments.list(DID), function(x)
		return x.id == thread
	end).resolved, "reopened in the Lab")
end)

test("r2 with a new hero: stale pins refused, replies allowed, r1 withdrawn hides only its own assets", function()
	local d2 = Designs.get(DID)
	local hero = Images.put(S.png(16, 16, "hero2"))
	d2.doc.children[1].children[1].fill = { { type = "image", url = "media:" .. hero.key, mode = "cover" } }
	d2.version += 1
	local p = owner("share_publish", { force = true })
	eq(p.n, 2, "r2")
	local _, home2 = http("GET", "/r/" .. sid .. "/api/frame", { auth = session, query = "rev=2&screen=home" })
	r2hashes = home2.assets
	local only1, both, only2
	for _, h in r1hashes do
		if table.find(r2hashes, h) then
			both = h
		else
			only1 = h
		end
	end
	for _, h in r2hashes do
		if not table.find(r1hashes, h) then
			only2 = h
		end
	end
	ok(only1 and both and only2, "one picture changed, one shared")
	eq((http("POST", "/r/" .. sid .. "/api/comment", { auth = session, body = { rev = 1, screen = "home", x = 0.1, y = 0.1, text = "late" } })), 409, "new pins only on the latest")
	eq((http("POST", "/r/" .. sid .. "/api/comment", { auth = session, body = { thread = thread, rev = 2, text = "Still taller please" } })), 200, "a reply to an r1 thread from the r2 page")
	local s3, d3 = http("POST", "/r/" .. sid .. "/api/comment", { auth = session, body = { rev = 2, screen = "home", x = 0.2, y = 0.8, text = "New hero works" } })
	eq(s3, 200, "a pin on r2")
	local _, st = http("GET", "/r/" .. sid .. "/api/state", { auth = session })
	eq(find(st.threads, function(x)
		return x.id == d3.thread
	end).rev, 2, "pinned to r2")
	-- withdraw r1
	owner("share_withdraw", { n = 1 })
	eq((http("GET", "/r/" .. sid .. "/api/frame", { auth = session, query = "rev=1&screen=home" })), 410, "r1 frames gone")
	eq((http("GET", "/r/" .. sid .. "/api/asset", { auth = session, query = "h=" .. only1 })), 404, "r1's own picture gone")
	eq((http("GET", "/r/" .. sid .. "/api/asset", { auth = session, query = "h=" .. both })), 200, "a picture r2 still uses stays")
	eq((http("GET", "/r/" .. sid .. "/api/asset", { auth = session, query = "h=" .. only2 })), 200, "r2's picture")
	-- the guest's r1 thread goes with r1, although r2 still shows its screen:
	-- hidden from the list and its count, every write by id missing
	local _, st2, raw2 = http("GET", "/r/" .. sid .. "/api/state", { auth = session })
	ok(not find(st2.threads, function(x)
		return x.id == thread
	end), "r1 thread hidden with r1")
	eq(#st2.threads, #st.threads - 1, "the count drops by one")
	ok(not string.find(raw2.body, "Hero taller", 1, true) and not string.find(raw2.body, thread, 1, true), "no text or id of it")
	ok(find(st2.threads, function(x)
		return x.id == d3.thread
	end), "the r2 pin stays")
	eq((http("POST", "/r/" .. sid .. "/api/comment", { auth = session, body = { thread = thread, text = "still there?" } })), 404, "reply refused")
	eq((http("POST", "/r/" .. sid .. "/api/comment", { auth = session, body = { thread = thread, action = "resolve" } })), 404, "resolve refused")
	eq((http("POST", "/r/" .. sid .. "/api/comment", { auth = session, body = { thread = thread, action = "reopen" } })), 404, "reopen refused")
	-- undo the withdrawal: the same link is still authorized, so it returns
	owner("share_undo", {})
	eq((http("GET", "/r/" .. sid .. "/api/asset", { auth = session, query = "h=" .. only1 })), 200, "undo brings it back")
	local _, st3 = http("GET", "/r/" .. sid .. "/api/state", { auth = session })
	ok(find(st3.threads, function(x)
		return x.id == thread
	end), "undo: the r1 thread is back for its link")
	eq(#st3.threads, #st.threads, "and the count")
end)

test(".zreview round trip: guests' comments stay out; a reviewer's reply to a shared Lab thread merges back and reaches the web", function()
	-- a shared Lab thread on a live screen: the content an ordinary .zreview carries
	local labt = Comments.run(DID, { action = "add", screen = "home", x = 24, y = 24, text = "Lab: tighten the hero spacing" }, { author = "You" })
	local lab = Designs.get(DID)
	local bundle = json.decode(json.encode(Review.pack(lab, { by = "Owner" })))
	local raw = json.encode(bundle)
	-- guest omission (lane 27 993272086): the guest's pin, its id, its label and its replies never travel
	eq(find(bundle.comments, function(c)
		return c.text == "Hero taller"
	end), nil, "the guest's pin is left out")
	for _, needle in { "Hero taller", thread, "unverified", "(guest", link.token, session, "rs:" } do
		ok(not string.find(raw, needle, 1, true), "raw bundle: no " .. needle)
	end
	for _, c in bundle.comments do
		ok(not string.find(string.lower(c.author or ""), "unverified", 1, true), "no guest author in the bundle")
		for _, r in c.replies or {} do
			ok(not string.find(string.lower(r.author or ""), "unverified", 1, true), "no guest reply in the bundle")
		end
	end
	ok(find(bundle.comments, function(c)
		return c.text == "Lab: tighten the hero spacing"
	end), "the shared Lab thread travels")
	-- another person's device
	S.use("reviewer")
	local copy = Review.unpack(bundle)
	local mine = find(Comments.list(copy.did), function(c)
		return c.text == "Lab: tighten the hero spacing"
	end)
	ok(mine, "the Lab thread arrived")
	Comments.run(copy.did, { action = "reply", id = mine.id, text = "Agree, 20% tighter" }, { author = "Sam" })
	-- untrusted copies of guest content made on the copy: an ordinary pack filters them
	Comments.run(copy.did, { action = "add", screen = "home", x = 9, y = 9, text = "Copied guest pin" }, { author = "Ana (guest 0f0f0f, unverified)" })
	Comments.run(copy.did, { action = "reply", id = mine.id, text = "Copied guest reply" }, { author = "Bo (guest 1a1a1a, unverified)" })
	local back = json.decode(json.encode(Review.pack(copy, { by = "Sam" })))
	local rawback = json.encode(back)
	ok(not string.find(rawback, "Copied guest", 1, true) and not string.find(rawback, "unverified", 1, true), "an ordinary pack filters the copied guest pin and reply")
	ok(string.find(rawback, "Agree, 20% tighter", 1, true), "the shared Lab reply travels back")
	-- synthesize them into the returning bundle by hand, as an older or forged bundle would carry them,
	-- so the merge below has untrusted guest rows to handle (never vacuous)
	local lt = find(back.comments, function(c)
		return c.text == "Lab: tighten the hero spacing"
	end)
	table.insert(lt.replies, { uid = "untrusted-guest-reply", text = "Copied guest reply", author = "Bo (guest 1a1a1a, unverified)", at = 5 })
	table.insert(back.comments, { uid = "untrusted-guest-pin", n = 90, screen = "home", x = 9, y = 9, text = "Copied guest pin",
		author = "Ana (guest 0f0f0f, unverified)", at = 6, resolved = 0, replies = {} })
	S.use("lab")
	local guest_before = #find(Comments.list(DID), function(c)
		return c.id == thread
	end).replies
	local r = Review.merge(Designs.get(DID), back)
	eq(r.replies, 2, "the Lab reply and the untrusted guest reply merged")
	eq(#r.added, 1, "the untrusted guest pin added, no duplicate Lab pin")
	local row = find(Comments.list(DID), function(c)
		return c.id == labt.id
	end)
	ok(find(row.replies, function(x)
		return x.text == "Agree, 20% tighter" and x.author == "Sam"
	end), "merged into the Lab thread (same id)")
	eq(#find(Comments.list(DID), function(c)
		return c.id == thread
	end).replies, guest_before, "nothing added to the guest's thread")
	local cpin = find(Comments.list(DID), function(c)
		return c.text == "Copied guest pin"
	end)
	ok(cpin and string.find(cpin.author, "unverified)", 1, true), "the untrusted guest pin keeps its mark")
	local _, st, res = http("GET", "/r/" .. sid .. "/api/state", { auth = session })
	local t = find(st.threads, function(x)
		return x.id == labt.id
	end)
	ok(t, "the guest's link lists the shared Lab thread")
	ok(find(t.replies, function(x)
		return x.author == "Sam" and x.text == "Agree, 20% tighter"
	end), "the web sees the merged Lab reply")
	ok(not string.find(res.body, "Copied guest", 1, true), "no link shows the untrusted guest rows (no audience record)")
	ok(not find(st.threads, function(x)
		return x.id == cpin.id
	end), "the untrusted guest pin is not listed")
	-- and the next ordinary bundle leaves them out again
	local next_raw = json.encode(Review.pack(Designs.get(DID), { by = "Owner" }))
	ok(not string.find(next_raw, "Copied guest", 1, true) and not string.find(next_raw, "unverified", 1, true), "merged guest rows never travel on")
	ok(string.find(next_raw, "Agree, 20% tighter", 1, true), "the merged Lab reply does")
	local again = Review.merge(Designs.get(DID), back)
	eq(again.replies, 0, "merging twice adds nothing")
	eq(#again.added, 0, "nor any pin")
	for _, id in { labt.id, cpin.id } do
		Comments.run(DID, { action = "delete", id = id }, { author = "You" })
	end
end)

test("internal threads (lane 27's real flag) stay out of every review path; unreadable or missing flags show nothing", function()
	local base = "/r/" .. sid .. "/api/"
	-- a download-capable second link, so downloads are covered too
	local dl = owner("share_link", { action = "create", kind = "anyone", rights = { comment = true, download = true } })
	local _, ex = http("POST", base .. "exchange", { body = { k = dl.token } })
	local g2 = ex.session
	eq((http("POST", base .. "identity", { auth = g2, body = { name = "Ana" } })), 200, "a second Ana")
	-- an agent starts an internal thread; the person flags the guest's own thread
	local made = tools.design_comments.run({ did = DID, action = "create", screen = "home", x = 30, y = 40, text = "Team: pricing TBD", internal = true }, { chat = "c1" })
	ok(made.internal == true and type(made.id) == "string", "agent created an internal thread")
	Comments.run(DID, { action = "reply", id = made.id, text = "Legal says wait" }, { author = "Agent" })
	-- a reference picture on a shared thread: never sent to review links
	local att = owner("comment_attach", { comment = thread, base64 = PNG_A, name = "ref.png" })
	local _, before = http("GET", base .. "state", { auth = session })
	local open_ids = {}
	for _, t in before.threads do
		table.insert(open_ids, t.id)
	end
	ok(table.find(open_ids, thread), "the guest thread is listed while shared")
	ok(not table.find(open_ids, made.id), "the agent's internal thread never was")
	local raw_before = json.encode(before)
	ok(not string.find(raw_before, "ref.png", 1, true) and not (att and att.id and string.find(raw_before, att.id, 1, true)), "attachments never reach the page")
	-- per audience: the guest's own link sees its thread, the second link never does
	local _, before2 = http("GET", base .. "state", { auth = g2 })
	ok(not find(before2.threads, function(t)
		return t.id == thread
	end), "another link never lists the guest's thread")
	local counts = { [session] = { #before.threads, 1 }, [g2] = { #before2.threads, 0 } }
	owner("comment_visibility", { id = thread, internal = true })
	local function clean(raw: string, what: string)
		for _, needle in { "Team: pricing", "Legal says", "Hero taller", "Will do", made.id, thread } do
			ok(not string.find(raw, needle, 1, true), what .. ": " .. needle .. " left out")
		end
	end
	for _, who in { session, g2 } do
		local _, st = http("GET", base .. "state", { auth = who })
		clean(json.encode(st), "state")
		eq(#st.threads, counts[who][1] - counts[who][2], "the count drops by the flagged thread only, where it was listed")
		for _, r in st.revisions do
			local _, old = http("GET", base .. "state", { auth = who, query = "rev=" .. r.n })
			clean(json.encode(old), "revision " .. r.n)
			for _, sc in st.screens do
				local _, f = http("GET", base .. "frame", { auth = who, query = "rev=" .. r.n .. "&screen=" .. sc.id })
				clean(json.encode(f or {}), "frame r" .. r.n)
			end
			local ds, _, dres = http("GET", base .. "download", { auth = g2, query = "rev=" .. r.n })
			eq(ds, 200, "download r" .. r.n)
			clean(dres.body, "download r" .. r.n)
		end
		-- a page opened before the flag still holds both ids
		for _, id in { thread, made.id } do
			eq((http("POST", base .. "comment", { auth = who, body = { thread = id, text = "?" } })), 404, "reply refused")
			eq((http("POST", base .. "comment", { auth = who, body = { thread = id, action = "resolve" } })), 404, "resolve refused")
			eq((http("POST", base .. "comment", { auth = who, body = { thread = id, action = "reopen" } })), 404, "reopen refused")
		end
	end
	-- .zreview leaves them out with their pictures
	local bundle = json.encode(Review.pack(Designs.get(DID), { by = "Owner" }))
	ok(not string.find(bundle, "Team: pricing", 1, true) and not string.find(bundle, "Hero taller", 1, true), ".zreview leaves internal threads out")
	-- the agent can't share again; the person can
	local refused = tools.design_comments.run({ did = DID, action = "visibility", threadId = thread, internal = false }, { chat = "c1" })
	ok(type(refused.error) == "string", "agents can't clear the flag")
	ok(not find((http("GET", base .. "state", { auth = session }) and select(2, http("GET", base .. "state", { auth = session })).threads), function(t)
		return t.id == thread
	end), "still hidden after the agent tried")
	-- unreadable, malformed or missing flag: nothing at all
	local hook = Comments.internal_ids
	for name, fn in { error = function() error("db: disk I/O error") end, malformed = function() return "x" end, missing = false } do
		Comments.internal_ids = if fn then fn else nil
		local _, st = http("GET", base .. "state", { auth = session })
		eq(#st.threads, 0, name .. ": no thread")
		eq(st.commentsOff, true, name .. ": comments off")
		eq((http("POST", base .. "comment", { auth = session, body = { rev = st.latest, screen = "home", x = 0.5, y = 0.5, text = "x" } })), 503, name .. ": no new pin")
		eq((http("POST", base .. "comment", { auth = session, body = { thread = open_ids[1], text = "x" } })), 404, name .. ": no reply")
	end
	Comments.internal_ids = hook
	owner("comment_visibility", { id = thread, internal = false })
	local _, back = http("GET", base .. "state", { auth = session })
	ok(find(back.threads, function(t)
		return t.id == thread
	end), "shared again by the person")
	ok(not find(back.threads, function(t)
		return t.id == made.id
	end), "the agent's thread stays internal")
	owner("share_link", { action = "revoke", id = dl.link.id })
end)

test("lane 12 crops: turned, mirrored and clipped pictures draw from snapshot assets only", function()
	-- this build must carry lane 12's current crop export (5cb7fd535 or later), or say so
	local okc, IC = pcall(function()
		return require(ENGINE .. "image_crop")
	end)
	local okS, Scene = pcall(function()
		return require(ENGINE .. "scene")
	end)
	local missing = {}
	if not okc or type(IC) ~= "table" then
		table.insert(missing, "engine/image_crop")
	else
		for _, fn in { "geometry", "html_layers", "is_turned", "sizes_only", "from_transform" } do
			if type(IC[fn]) ~= "function" then
				table.insert(missing, "image_crop." .. fn)
			end
		end
	end
	if not okS or type(Scene) ~= "table" or type(Scene.paints) ~= "function" then
		table.insert(missing, "scene.paints")
	end
	if #missing > 0 then
		error("incomplete build: lane 12's crop export (5cb7fd535 or later) is missing " .. table.concat(missing, ", "))
	end
	local d3 = Designs.get(DID)
	local wide = Images.put(S.png(40, 20, "wide"))
	local tall = Images.put(S.png(10, 30, "tall"))
	local unused = Images.put(S.png(12, 12, "private-unused"))
	-- placed pictures are linked to their Design, as the Lab does (sizes come from links)
	Images.link(DID, "media:" .. wide.key, wide.key)
	Images.link(DID, "media:" .. tall.key, tall.key)
	local home = d3.doc.children[1]
	home.children = home.children or {}
	local function frame(id, key, transform, mode)
		table.insert(home.children, { id = id, name = id, type = "frame", x = 20, y = 200, width = 120, height = 80,
			fill = { { type = "image", url = "media:" .. key, mode = mode or "fill", transform = transform } } })
	end
	frame("turned", wide.key, { 0, 1, -1, 0, 1, 0 })
	frame("mirrored", tall.key, { -1, 0, 0, 1, 1, 0 })
	frame("clipped", wide.key, { 2, 0, 0, 2, -0.5, -0.5 }, "cover")
	d3.version += 1
	local p = owner("share_publish", { force = true })
	ok(type(p.n) == "number", "published r" .. tostring(p.n))
	local _, f = http("GET", "/r/" .. sid .. "/api/frame", { auth = session, query = "rev=" .. p.n .. "&screen=home" })
	local html = f.html
	-- lane 12 drew the turn and the mirror as layers: only possible with the pictures' sizes
	local layers = 0
	for _ in string.gmatch(html, "transform%-origin:0 0;transform:matrix%(") do
		layers += 1
	end
	ok(layers >= 2, "turned and mirrored crops drawn as matrix layers (" .. layers .. ")")
	-- each layer's matrix is lane 12's own geometry for that picture, and its url a snapshot asset
	local function n(v: number): string
		local r = math.floor(v * 10000 + 0.5) / 10000
		if r == 0 then
			return "0"
		end
		return if r == math.floor(r) then tostring(math.floor(r)) else tostring(r)
	end
	local links = Images.links(DID)
	local hashes = {}
	for _, id in { "turned", "mirrored" } do
		local node = nil
		for _, c in home.children do
			if c.id == id then
				node = c
			end
		end
		local p1 = Scene.paints(node.fill[1], links)[1]
		ok(p1 and IC.is_turned(p1), id .. ": a turned crop with its picture's size")
		local g = IC.geometry(p1.crop, p1.mode, node.width, node.height, p1.iw, p1.ih)
		ok(g, id .. ": geometry")
		local dx, dy = 0, 0
		if g.clip then
			dx, dy = g.clip.x, g.clip.y
		end
		local m = g.m
		local want = `transform:matrix({n(m[1])},{n(m[2])},{n(m[3])},{n(m[4])},{n(m[5] - dx)},{n(m[6] - dy)})`
		local at = string.find(html, want, 1, true)
		ok(at, id .. ": the snapshot draws " .. want)
		if at then
			-- the layer's own picture, just before its matrix
			local before = string.sub(html, math.max(1, at - 400), at)
			local h = nil
			for x in string.gmatch(before, "zr%-asset:(%x+)") do
				h = x
			end
			ok(h and table.find(f.assets, h), id .. ": its picture is a revision asset")
			hashes[id] = h
		end
	end
	ok(hashes.turned and hashes.mirrored and hashes.turned ~= hashes.mirrored, "turned and mirrored draw their own pictures")
	-- every picture reference is a snapshot asset of this revision
	ok(not string.find(html, "media:", 1, true), "no Lab picture keys")
	ok(not string.find(html, "data:image", 1, true), "no inline picture bytes")
	ok(not string.find(html, "http://", 1, true) and not string.find(html, "https://", 1, true), "no remote urls")
	local refs = {}
	for h in string.gmatch(html, "zr%-asset:(%x+)") do
		refs[h] = true
		ok(table.find(f.assets, h), "referenced asset belongs to the revision")
	end
	local n = 0
	for _ in refs do
		n += 1
	end
	ok(n >= 2, "the wide and tall pictures are referenced (" .. n .. ")")
	-- the unused private picture is never published
	local st = owner("share_state", {})
	ok(not string.find(json.encode(st), unused.key, 1, true), "unused picture not in the share")
	for _, h in f.assets do
		local s2, _, res = http("GET", "/r/" .. sid .. "/api/asset", { auth = session, query = "h=" .. h })
		eq(s2, 200, "asset served")
		ok(res.body ~= Images.get(unused.key).base64, "never the unused picture")
	end
end)

test("audiences on the real service: two links, a late invite, a request and the original link; withdrawal, undo, guest replies and .zreview", function()
	local base = "/r/" .. sid .. "/api/"
	local function join(token: string, name: string?): string
		local st, ex = http("POST", base .. "exchange", { body = { k = token } })
		eq(st, 200, "exchange")
		if name then
			eq((http("POST", base .. "identity", { auth = ex.session, body = { name = name } })), 200, "a name")
		end
		return ex.session
	end
	local function state(s: string, q: string?): (any, string)
		local st, data, r = http("GET", base .. "state", { auth = s, query = q })
		eq(st, 200, "state")
		return data, r.body
	end
	local function has(s: string, id: string): boolean
		return find(state(s).threads, function(t)
			return t.id == id
		end) ~= nil
	end
	local function hidden(s: string, id: string, text: string, what: string)
		local data, raw = state(s)
		ok(not find(data.threads, function(t)
			return t.id == id
		end), what .. ": not listed")
		ok(not string.find(raw, text, 1, true) and not string.find(raw, id, 1, true), what .. ": no text or id")
		-- (named first: a nameless session is asked for a name before any lookup)
		http("POST", base .. "identity", { auth = s, body = { name = "Probe" } })
		for _, body in { { thread = id, text = "peek" }, { thread = id, action = "resolve" }, { thread = id, action = "reopen" } } do
			eq((http("POST", base .. "comment", { auth = s, body = body })), 404, what .. ": " .. (body.action or "reply") .. " missing")
		end
	end
	-- the original link's guest pinned `thread` on r1; a new revision keeps its screen
	local d4 = Designs.get(DID)
	d4.doc.children[1].name = "Home again"
	d4.version += 1
	local latest = owner("share_publish", { force = true }).n
	local a2 = join(link.token) -- a second session on the original link (positive control)
	local B = owner("share_link", { action = "create", kind = "invite", email = "late@fixture.test", rights = { comment = true } })
	local b = join(B.token) -- invited after r1
	local C = owner("share_link", { action = "create", kind = "anyone", rights = { comment = true } })
	local c = join(C.token, "Ana") -- a separate link, the same name (negative control)
	local function counts(): any
		return { a = #state(session).threads, a2 = #state(a2).threads, b = #state(b).threads, c = #state(c).threads }
	end
	local c0 = counts()
	ok(has(session, thread) and has(a2, thread), "the original link (both sessions) sees the r1 pin on the new revision")
	hidden(b, thread, "Hero taller", "late invite")
	hidden(c, thread, "Hero taller", "separate link")
	local _, bp = http("POST", base .. "comment", { auth = b, body = { rev = latest, screen = "home", x = 0.3, y = 0.7, text = "Invitee pin" } })
	local _, cp = http("POST", base .. "comment", { auth = c, body = { rev = latest, screen = "home", x = 0.6, y = 0.7, text = "Separate link pin" } })
	ok(has(b, bp.thread) and has(c, cp.thread), "each sees its own pin")
	hidden(session, bp.thread, "Invitee pin", "original link, invitee's pin")
	hidden(c, bp.thread, "Invitee pin", "separate link, invitee's pin")
	hidden(b, cp.thread, "Separate link pin", "invitee, separate link's pin")
	local c1 = counts()
	eq(c1.a, c0.a, "original: unchanged")
	eq(c1.a2, c0.a2, "second session: unchanged")
	eq(c1.b, c0.b + 1, "invitee: its own pin only")
	eq(c1.c, c0.c + 1, "separate link: its own pin only")
	-- guest replies on a Lab thread, and the owner's reply for all
	local lab = Comments.run(DID, { action = "add", screen = "home", x = 15, y = 15, text = "Lab asks everyone" }, { author = "You" })
	eq((http("POST", base .. "comment", { auth = b, body = { thread = lab.id, rev = latest, text = "Invitee answers" } })), 200, "invitee replies")
	eq((http("POST", base .. "comment", { auth = c, body = { thread = lab.id, rev = latest, text = "Separate answers" } })), 200, "separate link replies")
	Comments.run(DID, { action = "reply", id = lab.id, text = "Owner thanks all" }, { author = "You" })
	-- guests can't resolve the Lab's thread on any link; the owner's resolution reaches all
	for nm, s in { invitee = b, separate = c, original = session } do
		eq((http("POST", base .. "comment", { auth = s, body = { thread = lab.id, rev = latest, action = "resolve" } })), 403, nm .. ": Lab thread resolve refused")
	end
	owner("comment_bulk", { action = "resolve", ids = { lab.id } })
	for nm, s in { invitee = b, separate = c, original = session } do
		ok(find(state(s).threads, function(t)
			return t.id == lab.id
		end).resolved, nm .. ": sees the owner's resolution")
	end
	owner("comment_bulk", { action = "reopen", ids = { lab.id } })
	local function replies(s: string): string
		local t = find(state(s).threads, function(x)
			return x.id == lab.id
		end)
		local out = {}
		for _, r in t.replies do
			table.insert(out, r.text)
		end
		return table.concat(out, "|")
	end
	eq(replies(b), "Invitee answers|Owner thanks all", "invitee: its reply and the owner's")
	eq(replies(c), "Separate answers|Owner thanks all", "separate link: its reply and the owner's")
	eq(replies(session), "Owner thanks all", "original link: the owner's only")
	local fs = find(owner("feedback_state", {}).threads, function(t)
		return t.id == lab.id
	end)
	ok(fs, "the Lab (lane 27) lists the thread")
	eq(#find(Comments.list(DID), function(t)
		return t.id == lab.id
	end).replies, 3, "the Lab has every reply")
	-- withdraw r1: the r1 pin goes everywhere, though the new revision shows its screen
	local c2 = counts()
	owner("share_withdraw", { n = 1 })
	hidden(session, thread, "Hero taller", "original link, r1 withdrawn")
	hidden(a2, thread, "Hero taller", "second session, r1 withdrawn")
	local c3 = counts()
	eq(c3.a, c2.a - 1, "original: the count drops by one")
	eq(c3.a2, c2.a2 - 1, "second session: the count drops by one")
	eq(c3.b, c2.b, "invitee: unchanged")
	eq(c3.c, c2.c, "separate link: unchanged")
	owner("share_undo", {})
	ok(has(session, thread) and has(a2, thread), "undo: back for the original link, still authorized")
	local c4 = counts()
	eq(c4.a, c2.a, "undo: the count is back")
	eq(c4.b, c2.b, "undo: the invitee's count unchanged")
	ok(not has(b, thread) and not has(c, thread), "undo: still not for the others")
	-- a request (restricted access) is its own audience
	owner("share_policy", { policy = "restricted", rules = {} })
	eq((http("GET", base .. "state", { auth = session })), 401, "anyone links pause while restricted")
	local st, rq = http("POST", base .. "request", { body = { name = "Rae", email = "rae@fixture.test" } })
	eq(st, 200, "request filed")
	local req = find(owner("share_state", {}).share.requests, function(r)
		return r.name == "Rae"
	end)
	owner("share_request", { id = req.id, decision = "approve", rights = { comment = true } })
	local _, rp = http("POST", base .. "comment", { auth = rq.session, body = { rev = latest, screen = "home", x = 0.5, y = 0.9, text = "Requester pin" } })
	ok(has(rq.session, rp.thread), "the requester sees its pin")
	eq(state(rq.session).audience, "request", "and is told it is private to the request")
	hidden(rq.session, bp.thread, "Invitee pin", "requester, invitee's pin")
	hidden(b, rp.thread, "Requester pin", "invitee, requester's pin")
	owner("share_policy", { policy = "link", rules = {} })
	hidden(session, rp.thread, "Requester pin", "original link, requester's pin")
	hidden(c, rp.thread, "Requester pin", "separate link, requester's pin")
	-- .zreview: guests' comments never travel; a round trip through another device never makes one public
	local bundle = json.decode(json.encode(Review.pack(Designs.get(DID), { by = "Owner" })))
	local braw = json.encode(bundle)
	local guests = 0
	for _, x in bundle.comments do
		if string.find(x.author or "", "unverified)", 1, true) then
			guests += 1
		end
		for _, r in x.replies or {} do
			if string.find(r.author or "", "unverified)", 1, true) then
				guests += 1
			end
		end
	end
	eq(guests, 0, "the owner's bundle carries no guest's pin or reply")
	for _, needle in { "Hero taller", "Invitee pin", "Separate link pin", "Requester pin", "Invitee answers", "Separate answers",
		thread, bp.thread, cp.thread, rp.thread, "unverified", "rs:" } do
		ok(not string.find(braw, needle, 1, true), "raw bundle: no " .. needle)
	end
	ok(string.find(braw, "Lab asks everyone", 1, true) and string.find(braw, "Owner thanks all", 1, true), "the Lab thread and the owner's reply travel")
	S.use("reviewer")
	local copy = Review.unpack(bundle)
	local theirs = find(Comments.list(copy.did), function(x)
		return x.text == "Lab asks everyone"
	end)
	ok(theirs, "the Lab thread arrived")
	Comments.run(copy.did, { action = "reply", id = theirs.id, text = "Reviewer replies to everyone" }, { author = "Sam" })
	Comments.run(copy.did, { action = "add", screen = "home", x = 9, y = 9, text = "Copied guest pin" }, { author = "Ana (guest 0f0f0f, unverified)" })
	local back = json.decode(json.encode(Review.pack(copy, { by = "Sam" })))
	ok(not find(back.comments, function(x)
		return x.text == "Copied guest pin"
	end), "an ordinary pack of the copy filters the copied guest pin")
	-- synthesized by hand, as an older or forged bundle would carry it, so the merge has one to handle
	table.insert(back.comments, { uid = "untrusted-copied-guest-pin", n = 91, screen = "home", x = 9, y = 9, text = "Copied guest pin",
		author = "Ana (guest 0f0f0f, unverified)", at = 7, resolved = 0, replies = {} })
	S.use("lab")
	local merged = Review.merge(Designs.get(DID), back)
	eq(merged.replies, 1, "merged the reviewer's reply")
	eq(#merged.added, 1, "and the synthesized guest pin")
	local copied = find(Comments.list(DID), function(x)
		return x.text == "Copied guest pin"
	end)
	ok(copied and string.find(copied.author, "unverified)", 1, true), "the merged guest pin is in the Lab with its mark")
	for name, s in { original = session, second = a2, invitee = b, separate = c, requester = rq.session } do
		hidden(s, copied.id, "Copied guest pin", name .. ": merged guest pin (no audience record)")
	end
	ok(has(b, bp.thread), "the invitee still sees its own pin after the merge (same id)")
	ok(string.find(replies(b), "Owner thanks all", 1, true), "and the Lab thread")
	for nm, s in { invitee = b, separate = c, original = session } do
		ok(string.find(replies(s), "Reviewer replies to everyone", 1, true), nm .. ": a Lab reviewer's merged reply reaches the Lab thread")
	end
	ok(not string.find(json.encode(Review.pack(Designs.get(DID), { by = "Owner" })), "Copied guest pin", 1, true), "the merged guest pin never travels on")
	for _, id in { lab.id, bp.thread, cp.thread, rp.thread, copied.id } do
		Comments.run(DID, { action = "delete", id = id }, { author = "You" })
	end
	owner("share_link", { action = "revoke", id = B.link.id })
	owner("share_link", { action = "revoke", id = C.link.id })
end)

test("guest marks survive storage and .zreview: a merged copy of a long-named guest's pin and reply stays hidden", function()
	local base = "/r/" .. sid .. "/api/"
	local L = owner("share_link", { action = "create", kind = "anyone", rights = { comment = true } })
	local _, ex = http("POST", base .. "exchange", { body = { k = L.token } })
	local g = ex.session
	-- the longest name, multibyte, with spaces and control characters around it
	local name = "  \t" .. string.rep("\u{17d}", 120) .. "\n "
	eq((http("POST", base .. "identity", { auth = g, body = { name = name } })), 200, "a long name")
	local _, st = http("GET", base .. "state", { auth = g })
	local author = st.identity.author
	ok(#author <= 120 and string.sub(author, -#"unverified)") == "unverified)" and utf8.len(author) ~= nil, "stored author fits a .zreview label with its mark: " .. #author)
	local _, pin = http("POST", base .. "comment", { auth = g, body = { rev = st.latest, screen = "home", x = 0.9, y = 0.9, text = "Long-named guest pin" } })
	local lab = Comments.run(DID, { action = "add", screen = "home", x = 12, y = 80, text = "Lab thread for the copy" }, { author = "You" })
	eq((http("POST", base .. "comment", { auth = g, body = { thread = lab.id, rev = st.latest, text = "Long-named guest reply" } })), 200, "a reply")
	local row = find(Comments.list(DID), function(t)
		return t.id == pin.thread
	end)
	eq(row.author, author, "stored as labelled")
	local rrow = find(find(Comments.list(DID), function(t)
		return t.id == lab.id
	end).replies, function(r)
		return r.text == "Long-named guest reply"
	end)
	eq(rrow.author, author, "the reply stored as labelled")
	-- the owner's bundle carries neither (lane 27: guests' comments never travel)
	local bundle = json.decode(json.encode(Review.pack(Designs.get(DID), { by = "Owner" })))
	local braw = json.encode(bundle)
	eq(find(bundle.comments, function(c)
		return c.text == "Long-named guest pin"
	end), nil, "the guest's pin is left out")
	local lc = find(bundle.comments, function(c)
		return c.text == "Lab thread for the copy"
	end)
	ok(lc, "the Lab thread travels")
	eq(find(lc.replies, function(r)
		return r.text == "Long-named guest reply"
	end), nil, "the guest's reply is left out")
	for _, needle in { "Long-named guest", pin.thread, rrow.id, author, "unverified" } do
		ok(not string.find(braw, needle, 1, true), "raw bundle: no " .. needle)
	end
	-- an older or forged bundle could still carry copies: built by hand from the stored rows (same labels), new uids
	local cp = { uid = "copy-of-guest-pin", n = row.n, screen = row.screen, x = row.x, y = row.y, text = "Copied long guest pin",
		author = row.author, at = row.at, resolved = 0, replies = {} }
	local rp = { uid = "copy-of-guest-reply", text = "Copied long guest reply", author = rrow.author, at = rrow.at }
	table.insert(bundle.comments, cp)
	table.insert(lc.replies, rp)
	eq(cp.author, author, "the synthesized pin keeps the label whole")
	eq(rp.author, author, "and the reply's")
	local merged = Review.merge(Designs.get(DID), bundle)
	ok(#merged.added >= 1 and merged.replies >= 1, "merged a new pin and a new reply")
	local cpin = find(Comments.list(DID), function(t)
		return t.text == "Copied long guest pin"
	end)
	ok(cpin and string.sub(cpin.author, -#"unverified)") == "unverified)", "the merged pin kept the mark")
	local _, s2 = http("POST", base .. "exchange", { body = { k = L.token } })
	for nm, who in { author = g, ["same link"] = s2.session, original = session } do
		local _, v, r = http("GET", base .. "state", { auth = who })
		ok(not string.find(r.body, "Copied long guest", 1, true), nm .. ": no merged copy is shown (no audience record)")
		ok(not find(v.threads, function(t)
			return t.id == cpin.id
		end), nm .. ": not listed")
	end
	ok(string.find(select(3, http("GET", base .. "state", { auth = g })).body, "Long-named guest reply", 1, true), "the recorded reply still reaches its link")
	for _, id in { pin.thread, lab.id, cpin.id } do
		Comments.run(DID, { action = "delete", id = id }, { author = "You" })
	end
	owner("share_link", { action = "revoke", id = L.link.id })
end)

test("revoke: the guest is out, their threads stay in the Lab", function()
	owner("share_link", { action = "revoke", id = link.link.id })
	eq((http("GET", "/r/" .. sid .. "/api/state", { auth = session })), 401, "session ended")
	eq((http("POST", "/r/" .. sid .. "/api/comment", { auth = session, body = { thread = thread, text = "after" } })), 401, "no more comments")
	eq((http("POST", "/r/" .. sid .. "/api/exchange", { body = { k = link.token } })), 403, "the link is dead")
	ok(find(Comments.list(DID), function(c)
		return c.id == thread
	end), "the feedback stays with the Design")
	ok(find(owner("feedback_state", {}).threads, function(t)
		return t.id == thread
	end), "and in lane 27's list")
end)

S.finish()
