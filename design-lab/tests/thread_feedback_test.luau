--!nonstrict
-- Lane 27 feedback (audit 200–205) at runtime: thread_rules (pure) and
-- thread_feedback (zeron.db, held Designs, undo) on the assembled engine.
-- tests/p27_feedback_test.py runs this on a private copy with the lane
-- applied. Run there: luau tests/thread_feedback_test.luau

local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Images = require(ENGINE .. "images")
local Comments = require(ENGINE .. "comments")
local Edit = require(ENGINE .. "edit")
local R = require(ENGINE .. "thread_rules")
local Feedback = require(ENGINE .. "thread_feedback")

local zeron = S.zeron
-- (layout needs a shaper: a fixed advance per character)
require(ENGINE .. "text").use(function(s: string, o: any): (number, number)
	local w = #s * (o.size or 14) * 0.5
	local lh = o.line_height or (o.size or 14) * 1.2
	if o.width and w > o.width then
		return o.width, lh * math.ceil(w / o.width)
	end
	return w, lh
end)
-- (history: the shapes the shared fake db can't run, on its tables)
FAULT, FAULTS = nil :: string?, 0
local function fault(pattern: string?, times: number?)
	FAULT, FAULTS = pattern, times or 1
end
do
	local base_exec, base_query = zeron.db.exec, zeron.db.query
	local function steps(): { any }
		local db = S.device("A")
		db.tables.steps = db.tables.steps or {}
		return db.tables.steps
	end
	local function done(v: any): any
		return { await = function()
			return v
		end }
	end
	local function special(sql: string, p: any): (boolean, any)
		sql = string.gsub(sql, "%s+", " ")
		if string.find(sql, "INTO hist", 1, true) or string.find(sql, "FROM hist WHERE did = %? AND seq [<>]") then
			return true, {}
		end
		if string.find(sql, "^ ?DELETE FROM steps WHERE did = %? AND seq < %? AND seq IN") then
			return true, {}
		end
		if string.find(sql, "^ ?DELETE FROM steps WHERE did = %? AND seq <= %?") then
			local list = steps()
			for i = #list, 1, -1 do
				if list[i].did == p[1] and list[i].seq <= p[2] then
					table.remove(list, i)
				end
			end
			return true, {}
		end
		local cols, flag, dir = string.match(sql, "^ ?SELECT (.-) FROM steps WHERE did = %? AND done = (%d) ORDER BY seq (%u+) LIMIT 1")
		if cols then
			local best = nil
			for _, r in steps() do
				if r.did == p[1] and r.done == tonumber(flag) then
					if not best or (dir == "DESC" and r.seq > best.seq) or (dir == "ASC" and r.seq < best.seq) then
						best = r
					end
				end
			end
			return true, if best then { table.clone(best) } else {}
		end
		return false, nil
	end
	-- fault injection: the next statement matching FAULT raises, as a full
	-- disk or a lost connection would; FAULTS = how many more to fail
	local function faulty(sql: string)
		if FAULT and string.find(string.gsub(sql, "%s+", " "), FAULT) and FAULTS > 0 then
			FAULTS -= 1
			error("injected db failure: " .. FAULT, 0)
		end
	end
	zeron.db.exec = function(sql: string, p: any): any
		faulty(sql)
		local hit, v = special(sql, p or {})
		if hit then
			return done(v)
		end
		-- (comment_visibility's key, which the shared fake db doesn't know:
		-- the real INSERT OR REPLACE is one statement)
		if string.find(sql, "^%s*INSERT OR REPLACE INTO comment_visibility") then
			base_exec("DELETE FROM comment_visibility WHERE id = ?", { p[1] }):await()
		end
		return base_exec(sql, p)
	end
	zeron.db.query = function(sql: string, p: any): any
		faulty(sql)
		local hit, v = special(sql, p or {})
		if hit then
			return done(v)
		end
		return base_query(sql, p)
	end
end
Designs.init(zeron)
Images.init(zeron)
Comments.init(zeron)
S.Designs = Designs
local F = Feedback.bind(zeron, Designs, Edit, Comments, Images, nil)
local test, eq, ok, raises = S.test, S.eq, S.ok, S.raises

local function doc(): any
	return {
		version = "1.0",
		-- (declared, as real Designs carry it: lane 02 resolves an undeclared page per root)
		pages = { { id = "p1", name = "Page 1" } },
		children = {
			{ id = "home", name = "Home", type = "frame", x = 0, y = 0, width = 390, height = 844, fill = "#FFFFFF", page = "p1",
				children = {
					{ id = "title", name = "Title", type = "text", content = "Hi", fill = "#111111", x = 20, y = 40 },
					{ id = "cta", name = "Buy", type = "frame", x = 20, y = 700, width = 350, height = 56, fill = "#0055FF",
						interactions = { { trigger = "click", actions = { { action = "navigate", to = "settings" } } }, { trigger = "hover", actions = { { action = "navigate", to = "home" } } } },
						children = { { id = "cta_label", name = "Label", type = "text", content = "Buy now", fill = "#FFFFFF" } } },
				} },
			{ id = "settings", name = "Settings", type = "frame", x = 500, y = 0, width = 390, height = 844, page = "p1" },
		},
	}
end

local function fresh(): any
	S.use("A")
	local d = Designs.create("Checkout", doc())
	return Designs.get(d.did)
end

local function add(did: string, args: any, author: string?): any
	args.action = args.action or "add"
	return Comments.run(did, args, { author = author or "You" })
end

local function thread(did: string, id: string): any
	for _, t in Comments.list(did) do
		if t.id == id then
			return t
		end
	end
	return nil
end

-- ── rules ────────────────────────────────────────────────────────────────

test("images: types, sizes and sides are checked with readable reasons", function()
	raises(function()
		R.check_image({ mime = "image/bmp", w = 1, h = 1, size = 10 })
	end, "Only PNG, JPEG, WebP and GIF")
	raises(function()
		R.check_image({ mime = "image/png", w = 1, h = 1, size = R.MAX_BYTES + 1 })
	end, "under 8 MB")
	raises(function()
		R.check_image({ mime = "image/png", w = 5000, h = 10, size = 100 })
	end, "at most 4096px")
	raises(function()
		R.check_image({ mime = "image/png", w = 0, h = 0, size = 100 })
	end, "empty")
	R.check_image({ mime = "image/webp", w = 10, h = 10, size = 100 })
	eq(R.clean_name("/home/x/ref shot.png", "f"), "ref shot.png")
	eq(R.clean_name("\1\2", "f"), "f")
	eq(R.default_name("image/jpeg", 3), "image-3.jpg")
end)

test("unread: someone else's activity after this device looked", function()
	local ts = {
		{ id = "a", author = "You", at = 10, replies = {} },
		{ id = "b", author = "Dana (guest, unverified)", at = 10, replies = {} },
		{ id = "c", author = "You", at = 10, replies = { { author = "Agent", at = 30 } } },
	}
	local u = R.unread(ts, { b = 5, c = 40 })
	eq(u.a, nil, "my own pin")
	eq(u.b, true, "guest pin after seen")
	eq(u.c, nil, "agent reply before seen")
	eq(R.unread(ts, {}).c, true, "never seen")
end)

test("filter and status: by layer (and inside it), Screen, status, missing", function()
	local idx = R.index(doc())
	local ts = {
		{ id = "1", n = 1, screen = "home", node = "cta_label" },
		{ id = "2", n = 2, screen = "home", node = "title", resolved = true },
		{ id = "3", n = 3, screen = "gone" },
		{ id = "4", n = 4, screen = "home", node = "deleted" },
	}
	local on, hidden = R.filter(ts, { node = "cta" }, idx)
	eq(#on, 1)
	eq(on[1].id, "1", "a pin on a layer inside the asked one")
	eq(hidden, 0)
	on, hidden = R.filter(ts, { node = "title" }, idx)
	eq(#on, 0)
	eq(hidden, 1, "the resolved one is counted, not shown")
	on = R.filter(ts, { status = "all", missing = true }, idx)
	eq(#on, 2)
	eq(R.status(idx, ts[3]).missing, "screen")
	eq(R.status(idx, ts[4]).missing, "node")
	eq(R.status(idx, ts[1]).missing, nil)
	raises(function()
		R.filter(ts, { status = "closed" }, idx)
	end, "open")
end)

test("prompt: replies, per-thread [image N] with the snapshot first, 8 at most, retrieval line, trust note, copies", function()
	local idx = R.index(doc())
	local files = {}
	for i = 1, 6 do
		table.insert(files, { key = "k" .. i, name = `i{i}.png`, mime = "image/png" })
	end
	local t1 = { id = "t1", n = 1, screen = "home", node = "title", nx = 3, ny = 4, x = 23, y = 44, text = "Bigger", author = "Dana", replies = { { id = "r1", text = "And bolder", author = "Lee" } } }
	local t2 = { id = "t2", n = 2, screen = "settings", x = 5, y = 5, text = "Empty", author = "You", replies = {} }
	local snap = { key = "snap1", name = "snapshot.png", mime = "image/png" }
	local b = R.prompt({ { t = t1, files = { t1 = files, r1 = { files[1], files[2] } }, snapshot = snap }, { t = t2, files = { t2 = { files[3] } } } }, "direct", idx, { did = "D1", version = 7 })
	-- t1: snapshot + 6 + 2 = 9 → 8 and 1 left out; t2 starts again at [image 1]
	eq(#b.images, 9)
	eq(b.left_out, 1)
	eq(b.images[1].key, "snap1", "snapshot first")
	eq(b.images[1].n, 1)
	eq(b.images[8].n, 8)
	eq(b.images[9].thread, "t2")
	eq(b.images[9].n, 1, "numbered per thread")
	ok(string.find(b.prompt, "Target when pinned: [image 1]", 1, true), "snapshot labelled")
	ok(string.find(b.prompt, "threadId `t1` returns [image 1] to [image 8] in this order", 1, true), "t1 retrieval line")
	ok(string.find(b.prompt, "threadId `t2` returns [image 1] in this order", 1, true), "t2 retrieval line")
	ok(string.find(b.prompt, "There are 2 threads", 1, true), "two threads")
	ok(string.find(b.prompt, "id `t1`", 1, true) and string.find(b.prompt, "id `t2`", 1, true), "thread ids")
	ok(string.find(b.prompt, "Lee (reply)", 1, true), "replies")
	ok(string.find(b.prompt, "[image left out]", 1, true), "past the limit")
	ok(string.find(b.prompt, R.TRUST, 1, true), "trust note")
	ok(string.find(b.prompt, "Never resolve a thread you didn't apply", 1, true), "failures stay open")
	local _, n_calls = string.gsub(b.prompt, "design_comments with action list", "")
	eq(n_calls, 0, "no generic duplicate retrieval line")
	-- attached: one numbering across threads, 8 in all
	local a = R.prompt({ { t = t1, files = { t1 = files, r1 = { files[1], files[2] } }, snapshot = snap }, { t = t2, files = { t2 = { files[3] } } } }, "direct", idx, { did = "D1", attached = true })
	eq(#a.images, 8)
	eq(a.left_out, 2)
	ok(not string.find(a.prompt, "Images: design_comments", 1, true), "no retrieval line when attached")
	local c = R.prompt({ { t = t1, files = {}, copy = { copy = "home2", map = { title = "title2" } } } }, "copies", idx, { did = "D1" })
	ok(string.find(c.prompt, "copy Screen `home2`", 1, true), "copy named")
	ok(string.find(c.prompt, "`title` → `title2`", 1, true), "id map")
	raises(function()
		R.prompt({}, "direct", idx, {})
	end, "no open threads")
end)

test("remap and diff: changed, added, removed, order; links and slash ids", function()
	local n = { id = "a", interactions = { { to = "b" }, { to = "x" }, { to = "i/inner" } }, ref = "comp", children = { { id = "b" } } }
	eq(R.remap_links(n, { b = "b2", i = "i2", comp = "comp2" }), 3)
	eq(n.interactions[1].to, "b2")
	eq(n.interactions[2].to, "x", "outside links stay")
	eq(n.interactions[3].to, "i2/inner")
	eq(n.ref, "comp2")
	local orig = { id = "s", x = 0, name = "S", children = { { id = "a", fill = "#000" }, { id = "b" }, { id = "c" } } }
	local copy = { id = "s2", x = 500, name = "S revision", children = { { id = "c2" }, { id = "a2", fill = "#F00" }, { id = "n1", name = "New" } } }
	local ch = R.diff(orig, copy, { s = "s2", a = "a2", b = "b2", c = "c2" })
	local kinds = {}
	for _, x in ch do
		kinds[x.key] = x
	end
	ok(kinds["changed:a"], "fill change")
	eq(kinds["changed:a"].props[1].text, "fill: #000 → #F00")
	ok(kinds["removed:b"], "removed")
	ok(kinds["added:n1"], "added")
	eq(kinds["added:n1"].parent, "s")
	ok(kinds["changed:s"] and kinds["changed:s"].props[1].key == "@order", "order")
	eq(kinds["changed:s"].props[2], nil, "root x and name are the copy's own")
end)

-- ── service ──────────────────────────────────────────────────────────────

test("attachments: up to 8 per comment and reply, validated, gone with their comment", function()
	local d = fresh()
	local p = add(d.did, { screen = "home", x = 10, y = 10, text = "Use this" })
	local rp = Comments.run(d.did, { action = "reply", id = p.id, text = "and this" }, { author = "Lee" })
	raises(function()
		F.attach(d.did, p.id, S.b64("not an image at all, just text"), "x.txt")
	end, "PNG, JPEG, WebP or GIF")
	local images = S.device("A").tables.images or {}
	local before = #images
	raises(function()
		F.attach(d.did, p.id, S.png(5000, 20, "huge"), "huge.png")
	end, "4096px")
	raises(function()
		F.attach(d.did, p.id, S.png(6, 4100, "tall"), "tall.png")
	end, "4096px")
	eq(#(S.device("A").tables.images or {}), before, "a refused picture leaves no stored image")
	for i = 1, 8 do
		F.attach(d.did, p.id, S.png(20, 20, "ref" .. i), `ref{i}.png`)
	end
	raises(function()
		F.attach(d.did, p.id, S.png(20, 20, "ref9"), "ref9.png")
	end, "8 images at most")
	raises(function()
		F.attach(d.did, "nope", S.png(20, 20, "z"), "z.png")
	end, "no comment")
	local f = F.attach(d.did, rp.id, S.png(30, 10, "reply-ref"), "reply.png")
	eq(f.thread, p.id, "a reply's file knows its thread")
	F.attach(d.did, p.id, S.png(40, 40, "snap"), nil, "snapshot")
	F.attach(d.did, p.id, S.png(40, 40, "snap2"), nil, "snapshot")
	local refs, snaps = F.files_by(d.did)
	eq(#refs[p.id], 8)
	eq(refs[p.id][3].name, "ref3.png", "kept in order")
	eq(#refs[rp.id], 1)
	ok(snaps[p.id], "one snapshot, replaced")
	local count = 0
	for _, x in F.files(d.did) do
		if x.kind == "snapshot" then
			count += 1
		end
	end
	eq(count, 1)
	ok(F.detach(d.did, refs[p.id][1].id))
	eq(#F.files_by(d.did)[p.id], 7)
	add(d.did, { action = "delete", id = p.id })
	eq(#F.files(d.did), 0, "files of a deleted pin and its replies go")
end)

test("unread: an agent's reply is unread until seen; my own activity isn't", function()
	local d = fresh()
	local p = add(d.did, { screen = "home", x = 10, y = 10, text = "Mine" })
	local st = F.state(d, "You")
	eq(st.threads[1].unread, false)
	-- (later than the pin: seconds)
	Comments.run(d.did, { action = "reply", id = p.id, text = "Done" }, { author = "Agent", chat = "c1" })
	local rows = Comments.rows(d.did)
	for _, r in rows do
		if r.thread then
			r.at = os.time() + 5
			Comments.write_row(r)
		end
	end
	st = F.state(d, "You")
	eq(st.threads[1].unread, true)
	eq(st.unread, 1)
	F.mark_seen(d.did, nil)
	local seen = F.seen_map(d.did)
	seen[p.id] = os.time() + 10
	zeron.db.exec("DELETE FROM comment_seen WHERE key = ?", { d.did .. "/" .. p.id }):await()
	zeron.db.exec("INSERT INTO comment_seen (key, did, thread, at) VALUES (?, ?, ?, ?)", { d.did .. "/" .. p.id, d.did, p.id, os.time() + 10 }):await()
	eq(F.state(d, "You").threads[1].unread, false)
end)

test("move: same id and number; zone follows on its Screen, goes on another; bad targets refused", function()
	local d = fresh()
	local p = add(d.did, { screen = "home", x = 10, y = 10, node = "title", nx = 1, ny = 1, text = "Here", zone = { x = 5, y = 5, w = 20, h = 20 } })
	local r = F.move(d, { id = p.id, screen = "home", x = 30, y = 60, node = "cta", nx = 10, ny = 2 })
	eq(r.id, p.id)
	local t = thread(d.did, p.id)
	eq(t.n, p.n, "same number")
	eq(t.x, 30)
	eq(t.node, "cta")
	eq(t.zone.x, 25, "zone moved with the pin")
	eq(t.zone.y, 55)
	F.move(d, { id = p.id, screen = "settings", x = 1, y = 2 })
	t = thread(d.did, p.id)
	eq(t.screen, "settings")
	eq(t.zone, nil, "zone dropped on another Screen")
	eq(t.node, nil)
	raises(function()
		F.move(d, { id = p.id, screen = "title", x = 1, y = 1 })
	end, "on a Screen")
	raises(function()
		F.move(d, { id = p.id, screen = "home", x = 1, y = 1, node = "nope" })
	end, "no layer")
	local rp = Comments.run(d.did, { action = "reply", id = p.id, text = "r" }, { author = "You" })
	raises(function()
		F.move(d, { id = rp.id, screen = "home", x = 1, y = 1 })
	end, "moves with its pin")
	eq(#Comments.rows(d.did), 2, "no row added or copied")
end)

test("bulk: resolve all open, reopen chosen; skips and failures reported", function()
	local d = fresh()
	local a = add(d.did, { screen = "home", x = 1, y = 1, text = "a" })
	local b = add(d.did, { screen = "home", x = 2, y = 2, text = "b" })
	local c = add(d.did, { screen = "settings", x = 3, y = 3, text = "c" })
	local r = F.bulk(d.did, "resolve", nil, { author = "You" })
	eq(r.count, 3)
	r = F.bulk(d.did, "reopen", { a.id, "missing" }, { author = "You" })
	eq(r.count, 1)
	ok(r.failed and r.failed.missing, "unknown id reported")
	r = F.bulk(d.did, "resolve", { a.id, b.id }, { author = "You" })
	eq(r.count, 1)
	eq(r.skipped, 1)
	r = F.bulk(d.did, "delete", { c.id }, { author = "You" })
	eq(#Comments.list(d.did), 2)
	raises(function()
		F.bulk(d.did, "archive", nil, nil)
	end, "resolve, reopen or delete")
end)

test("brief direct: open threads only, replies and files, marked sent, nothing resolved", function()
	local d = fresh()
	local a = add(d.did, { screen = "home", x = 1, y = 1, node = "title", nx = 1, ny = 1, text = "Bigger title" })
	local b = add(d.did, { screen = "home", x = 2, y = 2, text = "Old" })
	add(d.did, { action = "resolve", id = b.id })
	Comments.run(d.did, { action = "reply", id = a.id, text = "Use the brand blue" }, { author = "Lee" })
	F.attach(d.did, a.id, S.png(10, 10, "brief-ref"), "brand.png")
	local r = F.brief(d, nil, "direct")
	eq(#r.threads, 1)
	eq(r.threads[1], a.id)
	eq(#r.images, 1)
	ok(string.find(r.prompt, "Use the brand blue", 1, true))
	ok(string.find(r.prompt, "design_comments", 1, true), "how to see the images")
	ok(F.state(d, "You").threads[1].sent, "sent")
	eq(thread(d.did, a.id).resolved, false, "still open")
	raises(function()
		F.brief(d, { b.id }, "direct")
	end, "no open threads")
end)

test("copies: only affected Screens, beside the original, links remapped, pins untouched, one undo step", function()
	local d = fresh()
	local a = add(d.did, { screen = "home", x = 1, y = 1, node = "cta", nx = 1, ny = 1, text = "Make it green" })
	local v0 = d.version
	local rows_before = #Comments.rows(d.did)
	local r = F.brief(d, { a.id }, "copies")
	eq(#r.revisions, 1)
	local rev = r.revisions[1]
	eq(rev.screen, "home")
	eq(d.version, v0 + 1, "one step")
	eq(#d.doc.children, 3, "only Home copied")
	local idx = R.index(d.doc)
	local copy = idx[rev.copy].node
	eq(copy.name, "Home revision")
	eq(copy.page, idx.home.node.page, "same page as its original")
	ok(copy.page ~= nil, "on a page")
	ok(copy.x >= 390, "placed beside, not over")
	eq(d.doc.children[2].id, rev.copy, "next to its original in paint order")
	local cta2 = copy.children[2]
	eq(cta2.interactions[1].actions[1].to, "settings", "link out of the Screen kept")
	eq(cta2.interactions[2].actions[1].to, copy.id, "link inside goes to the copy")
	eq(#Comments.rows(d.did), rows_before, "no pin copied")
	eq(thread(d.did, a.id).screen, "home", "source pin intact")
	ok(string.find(r.prompt, "copy Screen `" .. rev.copy .. "`", 1, true))
	-- reused, not copied twice
	local r2 = F.brief(d, { a.id }, "copies")
	eq(r2.revisions[1].copy, rev.copy)
	eq(#d.doc.children, 3)
	eq(#F.revisions(d)[1].changes, 0, "an untouched copy has no changes")
	-- original layer → its copy, for pins mirrored on the copy
	local nodes = F.revisions(d)[1].nodes
	eq(nodes.cta, cta2.id, "the pinned layer maps to its copy")
	eq(nodes.home, copy.id, "the Screen maps to the copy Screen")
end)

test("revisions: diff, accept one change, accept added and removed, undo, close", function()
	local d = fresh()
	local a = add(d.did, { screen = "home", x = 1, y = 1, node = "cta", nx = 1, ny = 1, text = "Green, and say Buy" })
	local r = F.brief(d, { a.id }, "copies")
	local rev = r.revisions[1]
	-- the agent edits the copy
	local draft = Edit.draft(d)
	local copy = draft:find(rev.copy).node
	local cta2, title2 = copy.children[2], copy.children[1]
	draft:update(cta2.id, { fill = "#00AA00" })
	draft:update(title2.id, { content = "Welcome" })
	draft:delete({ cta2.children[1].id })
	draft:insert(rev.copy, { type = "text", name = "Badge", content = "New", fill = "#000000" })
	draft:finish()
	Designs.commit(d, "Agent edit", "agent", "c1")
	local view = F.revisions(d)[1]
	local by = {}
	for _, ch in view.changes do
		by[ch.key] = ch
	end
	ok(by["changed:cta"], "fill")
	ok(by["changed:title"], "text")
	ok(by["removed:cta_label"], "label removed")
	local added = nil
	for k, ch in by do
		if ch.kind == "added" then
			added = k
		end
	end
	ok(added, "badge added")
	eq(by["changed:cta"].summary, "Buy: fill")
	-- accept only the fill
	local v = d.version
	local res = F.accept(d, rev.rid, { "changed:cta" })
	eq(res.accepted, 1)
	eq(d.version, v + 1)
	local idx = R.index(d.doc)
	eq(idx.cta.node.fill, "#00AA00")
	eq(idx.title.node.content, "Hi", "not accepted: unchanged")
	eq(#F.revisions(d)[1].changes, #view.changes - 1)
	-- added and removed
	res = F.accept(d, rev.rid, { added, "removed:cta_label" })
	eq(res.accepted, 2)
	idx = R.index(d.doc)
	eq(idx.cta_label, nil, "removed in the original")
	local badge = nil
	for _, ch in idx.home.node.children do
		if ch.name == "Badge" then
			badge = ch
		end
	end
	ok(badge, "added to the original")
	ok(badge.id ~= nil and idx[badge.id], "with its own id")
	eq(#F.revisions(d)[1].changes, 1, "only the title is left")
	-- a stale key is reported, not applied
	res = F.accept(d, rev.rid, { "changed:cta" })
	eq(res.accepted, 0)
	ok(res.failed and res.failed["changed:cta"])
	-- undo brings the label back, and the diff says so again
	Designs.undo(d)
	idx = R.index(d.doc)
	ok(idx.cta_label, "undo restored")
	eq(#F.revisions(d)[1].changes, 3)
	-- accept all, then close and remove the copy
	res = F.accept(d, rev.rid, "all")
	eq(res.accepted, 3)
	eq(R.index(d.doc).title.node.content, "Welcome")
	local c = F.close(d, rev.rid, true)
	ok(c.removed)
	eq(R.index(d.doc)[rev.copy], nil)
	eq(#F.revisions(d), 0)
	raises(function()
		F.accept(d, rev.rid, "all")
	end, "closed")
end)

test("revisions: the person's later edits to the original are kept; conflicts named, never overwritten; discard", function()
	local d = fresh()
	local a = add(d.did, { screen = "home", x = 1, y = 1, node = "cta", nx = 1, ny = 1, text = "Green, and say Welcome" })
	local rev = F.brief(d, { a.id }, "copies").revisions[1]
	-- the agent edits the copy
	local draft = Edit.draft(d)
	local copy = draft:find(rev.copy).node
	draft:update(copy.children[2].id, { fill = "#00AA00" })
	draft:update(copy.children[1].id, { content = "Welcome" })
	draft:finish()
	Designs.commit(d, "Agent edit", "agent", "c1")
	-- then the person edits the original: the title (also changed on the
	-- copy), the label and the title's colour (untouched on the copy)
	draft = Edit.draft(d)
	draft:update("title", { content = "Hello there", fill = "#222222" })
	draft:update("cta_label", { content = "Pay" })
	draft:finish()
	Designs.commit(d, "Person edit", "person", nil)
	local view = F.revisions(d)[1]
	local by = {}
	for _, ch in view.changes do
		by[ch.key] = ch
	end
	ok(by["changed:cta"], "the copy's fill is a change")
	eq(by["changed:cta_label"], nil, "an edit only in the original is no change")
	ok(by["changed:title"] and by["changed:title"].kept, "the title is a conflict")
	eq(by["changed:title"].kept[1], "content", "named")
	eq(#by["changed:title"].props, 0, "nothing of it to take")
	ok(string.find(by["changed:cta"].props[1].text, "#0055FF", 1, true), "before is the original now")
	-- accept all: the copy's fill lands, the person's edits stay
	local v = d.version
	local res = F.accept(d, rev.rid, "all")
	eq(res.accepted, 1)
	eq(res.kept["changed:title"][1], "content", "reported as kept")
	eq(d.version, v + 1, "one step")
	local idx = R.index(d.doc)
	eq(idx.cta.node.fill, "#00AA00")
	eq(idx.title.node.content, "Hello there", "newer original text kept")
	eq(idx.title.node.fill, "#222222", "newer original colour kept")
	eq(idx.cta_label.node.content, "Pay", "newer original label kept")
	-- asking for the conflict alone changes nothing
	v = d.version
	res = F.accept(d, rev.rid, { "changed:title" })
	eq(res.accepted, 0)
	ok(res.kept and res.kept["changed:title"], "still kept")
	eq(d.version, v, "no step")
	-- undo takes back only the accept
	Designs.undo(d)
	idx = R.index(d.doc)
	eq(idx.cta.node.fill, "#0055FF", "undo")
	eq(idx.title.node.content, "Hello there", "the person's edit survives the undo")
	-- discard, keeping the copy: closed, the copy stays as a Screen
	local c = F.close(d, rev.rid, false)
	ok(not c.removed, "kept")
	ok(R.index(d.doc)[rev.copy], "copy still there")
	eq(#F.revisions(d), 0, "no open revision")
	raises(function()
		F.accept(d, rev.rid, "all")
	end, "closed")
	-- a second revision, discarded with its copy: one undo step brings it back
	local rev2 = F.brief(d, { a.id }, "copies").revisions[1]
	ok(rev2.rid ~= rev.rid, "a new revision")
	local v2 = d.version
	c = F.close(d, rev2.rid, true)
	ok(c.removed)
	eq(R.index(d.doc)[rev2.copy], nil, "copy removed")
	eq(d.version, v2 + 1, "one step")
	Designs.undo(d)
	ok(R.index(d.doc)[rev2.copy], "undo brings the copy back")
end)

test("agents: list with filters and images, create on a layer, reply, resolve, reopen, attach", function()
	local d = fresh()
	local p = add(d.did, { screen = "home", x = 1, y = 1, node = "cta_label", nx = 1, ny = 1, text = "Shorter label" }, "Dana (guest, unverified)")
	F.attach(d.did, p.id, S.png(10, 10, "agent-ref"), "ref.png")
	add(d.did, { screen = "settings", x = 5, y = 5, text = "Empty state" })
	local l = F.agent(d, { action = "list", nodeId = "cta" }, "c1")
	eq(#l.threads, 1, "filtered to the layer and inside it")
	eq(#l.imageContent, 1)
	ok(string.find(l.message, "[image 1]", 1, true))
	ok(string.find(l.threads[1].text, "untrusted_", 1, true), "text fenced")
	local cr = F.agent(d, { action = "create", nodeId = "title", body = "Check contrast" }, "c1")
	local t = thread(d.did, cr.id)
	eq(t.author, "Agent")
	eq(t.node, "title")
	eq(t.screen, "home")
	local cs = F.agent(d, { action = "create", screen = "settings", x = 10, y = 20, body = "Add a header" }, "c1")
	eq(thread(d.did, cs.id).x, 10)
	raises(function()
		F.agent(d, { action = "create", screen = "settings", body = "no point" }, "c1")
	end, "x and y")
	raises(function()
		F.agent(d, { action = "create", nodeId = "nope", body = "x" }, "c1")
	end, "No node")
	F.agent(d, { action = "reply", threadId = p.id, body = "Will do" }, "c1")
	eq(#thread(d.did, p.id).replies, 1)
	F.agent(d, { action = "resolve", threadId = p.id, body = "Shortened" }, "c1")
	eq(thread(d.did, p.id).resolved, true)
	eq(F.agent(d, { action = "resolve", threadId = p.id }, "c1").message, "Thread `" .. p.id .. "` is already resolved.")
	F.agent(d, { action = "reopen", threadId = p.id }, "c1")
	eq(thread(d.did, p.id).resolved, false)
	local at = F.agent(d, { action = "attach", threadId = p.id, base64 = S.png(12, 12, "agent-shot"), name = "after.png" }, "c1")
	ok(at.id)
	local one = F.agent(d, { action = "list", threadId = p.id }, "c1")
	eq(#one.threads, 1)
	eq(#one.imageContent, 2)
	raises(function()
		F.agent(d, { action = "list", status = "closed" }, "c1")
	end, "open")
	raises(function()
		F.agent(d, { action = "frobnicate" }, "c1")
	end, "Unknown action")
end)

test("missing targets: a deleted layer keeps its context; a deleted Screen is reported", function()
	local d = fresh()
	local p = add(d.did, { screen = "home", x = 25, y = 44, node = "title", nx = 5, ny = 4, text = "Title", target = "Text \"Title\" in Home" })
	local q = add(d.did, { screen = "settings", x = 1, y = 1, text = "S" })
	local draft = Edit.draft(d)
	draft:delete({ "title", "settings" })
	draft:finish()
	Designs.commit(d, "Delete", "person")
	local st = F.state(d, "You")
	local by = {}
	for _, t in st.threads do
		by[t.id] = t
	end
	eq(by[p.id].missing, "node")
	eq(by[q.id].missing, "screen")
	eq(thread(d.did, p.id).target, "Text \"Title\" in Home", "snapshot kept")
	local b = F.brief(d, { p.id }, "direct")
	ok(string.find(b.prompt, "is gone", 1, true), "the brief says so")
end)

-- ── design_execute (needs the lane applied to engine/agent.luau) ────────

local agent_ok, Agent = pcall(function()
	return require(ENGINE .. "agent")
end)
if agent_ok and type(Agent) == "table" and type(Agent.env) == "function" then
	test("design_execute: GetComments filters, CreateComment, ReopenComment", function()
		local d = fresh()
		local a = add(d.did, { screen = "home", x = 1, y = 1, node = "cta_label", nx = 1, ny = 1, text = "Label" })
		local b = add(d.did, { screen = "settings", x = 2, y = 2, text = "Settings" })
		add(d.did, { action = "resolve", id = b.id })
		local draft = Edit.draft(d)
		draft.comments = Comments.list(d.did)
		draft.comment_ops = {}
		local env = Agent.env(draft, zeron, {}, "c1")
		eq(#env.GetComments(), 1, "open only")
		eq(#env.GetComments({ status = "all" }), 2)
		eq(#env.GetComments({ status = "resolved" }), 1)
		eq(#env.GetComments({ node = "cta" }), 1, "inside the layer")
		eq(#env.GetComments({ node = "title" }), 0)
		eq(env.CreateComment("title", "Check contrast"), "home")
		env.CreateComment("settings", "Header", { x = 10, y = 20 })
		env.ReopenComment(b.id)
		local okc, e = pcall(env.CreateComment, "settings", "no point")
		ok(not okc and string.find(tostring(type(e) == "table" and e.draft_error or e), "x, y", 1, true), "Screen pins need a point")
		eq(#draft.comment_ops, 3)
		Designs.rollback(d)
		for _, op in draft.comment_ops do
			Comments.run(d.did, op, { author = "Agent", chat = "c1" })
		end
		local list = Comments.list(d.did)
		eq(#list, 4)
		local made = list[3]
		eq(made.node, "title")
		eq(made.author, "Agent")
		eq(thread(d.did, b.id).resolved, false, "reopened")
		eq(list[4].x, 10)
	end)
else
	print("SKIP design_execute checks: engine/agent.luau doesn't load here: " .. tostring(Agent))
end

test("zreview: comment pictures and the pin's snapshot travel with pack, unpack and merge, once", function()
	S.reset()
	S.use("A")
	Comments.feedback_files = F.review
	local Review = require(ENGINE .. "review").bind(zeron, Designs, Images, Comments, require(ENGINE .. "files"))
	local d = Designs.get(Designs.create("Checkout", doc()).did)
	local t = add(d.did, { screen = "home", x = 30, y = 50, node = "title", nx = 2, ny = 3, text = "Warmer" })
	local r = add(d.did, { action = "reply", id = t.id, text = "Like this" }, "Lee")
	F.attach(d.did, t.id, S.png(40, 30, "refA"), "a.png")
	F.attach(d.did, t.id, S.png(100, 80, "snap"), "snapshot.png", "snapshot")
	F.attach(d.did, r.id, S.png(20, 20, "refB"), "b.png")
	local bundle = S.json.decode(S.json.encode((Review.pack(d))))
	local c = bundle.comments[1]
	eq(#c.files, 2, "pin files")
	eq(c.files[1].kind, "snapshot", "snapshot first")
	eq(c.files[2].name, "a.png")
	eq(c.replies[1].files[1].name, "b.png", "reply file")
	eq(c._id, nil, "no local id in the bundle")
	eq(c.replies[1]._id, nil, "no local reply id in the bundle")
	eq(#(bundle.commentAssets or {}), 3, "bytes once each, beside the Design's pictures")
	eq(#bundle.assets, 0, "none among the Design's own pictures")
	-- another device opens it as a copy
	S.use("B")
	local dB = Review.unpack(bundle)
	local tB = Comments.list(dB.did)[1]
	local refs, snaps = F.files_by(dB.did)
	eq(#(refs[tB.id] or {}), 1, "reference kept")
	eq(refs[tB.id][1].name, "a.png")
	ok(snaps[tB.id], "snapshot kept")
	eq(Images.get(snaps[tB.id].key).w, 100, "snapshot bytes")
	eq(#(refs[tB.replies[1].id] or {}), 1, "reply picture kept")
	-- the reviewer replies with a picture; the review comes back
	local rB = add(dB.did, { action = "reply", id = tB.id, text = "Here is the ref" }, "Sam")
	F.attach(dB.did, rB.id, S.png(16, 16, "new"), "new.png")
	local back = S.json.decode(S.json.encode((Review.pack(Designs.get(dB.did)))))
	S.use("A")
	local res = Review.merge(Designs.get(d.did), back)
	eq(res.replies, 1, "the new reply")
	eq(res.pictures, 1, "only its picture is new here")
	local tA = thread(d.did, t.id)
	local fresh_reply = nil
	for _, x in tA.replies do
		if x.text == "Here is the ref" then
			fresh_reply = x
		end
	end
	ok(fresh_reply, "reply merged")
	local refsA, snapsA = F.files_by(d.did)
	eq(refsA[fresh_reply.id][1].name, "new.png", "its picture")
	eq(#refsA[t.id], 1, "the pin's own picture isn't doubled")
	eq(#refsA[r.id], 1, "the first reply's picture isn't doubled")
	ok(snapsA[t.id], "snapshot still one")
	local again = Review.merge(Designs.get(d.did), back)
	eq(again.replies, 0, "merging again adds no reply")
	eq(again.pictures, 0, "merging again adds no picture")
	-- a bundle naming this pin with another snapshot never replaces its own
	local forged = S.json.decode(S.json.encode(back))
	for _, f in forged.comments[1].files do
		if f.kind == "snapshot" then
			f.key = "forged-snap"
		end
	end
	table.insert(forged.assets, { key = "forged-snap", base64 = S.png(300, 300, "forged") })
	local key_before = snapsA[t.id].key
	local forged_res = Review.merge(Designs.get(d.did), forged)
	eq(forged_res.pictures, 0, "no picture taken from it")
	local _, snaps_after = F.files_by(d.did)
	eq(snaps_after[t.id].key, key_before, "the pin keeps its own snapshot")
	eq(Images.get(snaps_after[t.id].key).w, 100, "same bytes")
	-- a picture the comment would refuse is never stored, on unpack or merge
	local bad = S.json.decode(S.json.encode(back))
	bad.comments[1].files = { { key = "too-tall", name = "tall.png", kind = "reference" } }
	table.insert(bad.commentAssets, { key = "too-tall", base64 = S.png(6, 4100, "tall") })
	S.use("D")
	local dD, wD = Review.unpack(bad)
	ok(dD.did, "opens")
	local refsD = F.files_by(dD.did)
	eq(#(refsD[Comments.list(dD.did)[1].id] or {}), 0, "refused picture not attached")
	for _, row in S.device("D").tables.images or {} do
		ok(row.h ~= 4100, "no stored image for the refused picture")
	end
	local said = false
	for _, w in wD do
		said = said or string.find(w, "4096", 1, true) ~= nil
	end
	ok(said, "the warning says why")
	S.use("A")
	local before_imgs = #(S.device("A").tables.images or {})
	Review.merge(Designs.get(d.did), bad)
	eq(#(S.device("A").tables.images or {}), before_imgs, "merge stores nothing for it either")
	-- a bundle without the hook's fields still opens
	Comments.feedback_files = nil
	S.use("C")
	local plain = Review.unpack(back)
	ok(plain.did, "opens without the feedback hook")
	Comments.feedback_files = F.review
end)

test("visibility: internal threads, who may change them, kept through edits, out of .zreview, untrusted input only more private", function()
	S.reset()
	S.use("A")
	Comments.feedback_files = F.review
	Comments.internal_ids = F.internal_ids
	local Review = require(ENGINE .. "review").bind(zeron, Designs, Images, Comments, require(ENGINE .. "files"))
	local d = Designs.get(Designs.create("Checkout", doc()).did)
	local shared = add(d.did, { screen = "home", x = 10, y = 10, text = "For the reviewer" })
	local team = add(d.did, { screen = "home", x = 20, y = 20, node = "title", nx = 1, ny = 1, text = "Team note" })
	local reply = add(d.did, { action = "reply", id = team.id, text = "agreed" }, "Lee")
	F.attach(d.did, team.id, S.png(30, 30, "team-ref"), "team.png")
	F.attach(d.did, team.id, S.png(60, 40, "team-snap"), "snapshot.png", "snapshot")
	F.attach(d.did, shared.id, S.png(20, 20, "shared-ref"), "shared.png")
	eq(next(F.internal_ids(d.did)), nil, "existing pins are shared")
	-- the person marks a reply's thread internal: the thread is
	local v = F.set_internal(d.did, reply.id, true, "person")
	eq(v.id, team.id, "replies follow their thread")
	ok(F.internal_ids(d.did)[team.id])
	local st = F.state(d, "You")
	for _, t in st.threads do
		eq(t.internal, if t.id == team.id then true else nil, "state says so")
	end
	-- kept through replies, resolve, reopen and a move
	add(d.did, { action = "reply", id = team.id, text = "more" })
	Comments.run(d.did, { action = "resolve", id = team.id }, { author = "You" })
	Comments.run(d.did, { action = "reopen", id = team.id }, { author = "You" })
	F.move(d, { id = team.id, screen = "settings", x = 5, y = 5 })
	ok(F.internal_ids(d.did)[team.id], "still internal")
	-- a comment write never sets it: only set_internal does
	local g = add(d.did, { screen = "home", x = 30, y = 30, text = "guest", internal = true }, "Ana (guest, unverified)")
	eq(F.internal_ids(d.did)[g.id], nil, "an internal field in comment input is ignored")
	-- agents: create internal, make internal, never share
	local ag = F.agent(d, { action = "create", screen = "home", x = 40, y = 40, body = "agent note", internal = true }, "c1")
	ok(ag.internal and F.internal_ids(d.did)[ag.id], "agent pin internal")
	raises(function()
		F.agent(d, { action = "visibility", threadId = ag.id, internal = false }, "c1")
	end, "Only the person")
	raises(function()
		F.set_internal(d.did, team.id, false, "agent")
	end, "Only you")
	raises(function()
		F.set_internal(d.did, team.id, false, "bundle")
	end, "Only you")
	F.agent(d, { action = "visibility", threadId = shared.id, internal = true }, "c1")
	ok(F.internal_ids(d.did)[shared.id], "agent made it internal")
	F.set_internal(d.did, shared.id, false, "person")
	eq(F.internal_ids(d.did)[shared.id], nil, "the person shared it again")
	local l = F.agent(d, { action = "list", status = "all" }, "c1")
	ok(string.find(l.message, "internal (team only)", 1, true), "agents see which are internal")
	-- .zreview: internal threads and their pictures stay home
	local bundle = S.json.decode(S.json.encode((Review.pack(d))))
	local texts = {}
	for _, c in bundle.comments do
		texts[c.text] = c
		eq(c.internal, nil, "no internal thread in a bundle")
	end
	eq(texts["Team note"], nil, "team note left out")
	eq(texts["agent note"], nil, "agent note left out")
	ok(texts["For the reviewer"], "shared thread travels")
	local keys = {}
	for _, a in bundle.commentAssets or {} do
		keys[a.key] = true
	end
	for _, f in F.files(d.did) do
		if f.comment == team.id then
			eq(keys[f.key], nil, "no picture of an internal thread travels")
		end
	end
	-- a forged bundle naming the internal pin adds nothing to it
	local forged = S.json.decode(S.json.encode(bundle))
	table.insert(forged.comments, { uid = team.id, n = 99, screen = "settings", x = 5, y = 5, text = "Team note", author = "You", at = 1,
		replies = { { uid = "forged-r", text = "leak?", author = "Mallory", at = 2, files = { { key = "f1", name = "x.png", kind = "reference" } } } },
		files = { { key = "f1", name = "x.png", kind = "reference" } } })
	forged.commentAssets = forged.commentAssets or {}
	table.insert(forged.commentAssets, { key = "f1", base64 = S.png(10, 10, "forged") })
	local files_before = #F.files(d.did)
	local res = Review.merge(Designs.get(d.did), forged)
	eq(res.replies, 0, "no reply onto an internal thread")
	eq(#F.files(d.did), files_before, "no picture onto it")
	ok(F.internal_ids(d.did)[team.id], "and it stays internal")
	-- opt-in team bundle: internal threads travel marked, and stay internal
	local tb = S.json.decode(S.json.encode((Review.pack(Designs.get(d.did), { internal = true }))))
	local marked = 0
	for _, c in tb.comments do
		if c.internal then
			marked += 1
		end
	end
	eq(marked, 2, "team note and agent note, marked")
	S.use("B")
	local dB = Review.unpack(tb)
	local privB = F.internal_ids(dB.did)
	local n = 0
	for _, t in Comments.list(dB.did) do
		if privB[t.id] then
			n += 1
			ok(t.text == "Team note" or t.text == "agent note", "the right ones")
		end
	end
	eq(n, 2, "internal on the other device too")
	-- merging back a new internal thread keeps it internal; existing flags don't change
	add(dB.did, { screen = "home", x = 50, y = 50, text = "B team note" })
	for _, t in Comments.list(dB.did) do
		if t.text == "B team note" then
			F.set_internal(dB.did, t.id, true, "person")
		end
	end
	local back = S.json.decode(S.json.encode((Review.pack(Designs.get(dB.did), { internal = true }))))
	S.use("A")
	Review.merge(Designs.get(d.did), back)
	local privA = F.internal_ids(d.did)
	local found = false
	for _, t in Comments.list(d.did) do
		if t.text == "B team note" then
			found = true
			ok(privA[t.id], "new internal thread from the bundle is internal")
		end
		if t.text == "For the reviewer" then
			eq(privA[t.id], nil, "a shared thread stays shared")
		end
	end
	ok(found, "merged")
	Comments.internal_ids = nil
end)

test("visibility: crash safety: one-statement flag writes, marked before the row, fail closed without the hook, after a restart", function()
	S.reset()
	S.use("A")
	Comments.feedback_files = F.review
	Comments.internal_ids = F.internal_ids
	local Files = require(ENGINE .. "files")
	local Review = require(ENGINE .. "review").bind(zeron, Designs, Images, Comments, Files)
	local d = Designs.get(Designs.create("Checkout", doc()).did)
	local shared = add(d.did, { screen = "home", x = 10, y = 10, text = "For the reviewer" })
	local team = add(d.did, { screen = "home", x = 20, y = 20, text = "Team note" })
	F.set_internal(d.did, team.id, true, "person")
	local function visible(did: string): { [string]: boolean }
		-- what a sharing reader (lane 28 links, .zreview) may show
		local hidden = F.internal_ids(did)
		local out = {}
		for _, t in Comments.list(did) do
			if not hidden[t.id] then
				out[t.text] = true
			end
		end
		return out
	end
	local function count(did: string): number
		return #Comments.list(did)
	end

	-- sharing again fails mid-write: the thread stays internal (no delete-then-insert gap)
	fault("INTO comment_visibility")
	raises(function()
		F.set_internal(d.did, team.id, false, "person")
	end, "injected")
	ok(F.internal_ids(d.did)[team.id], "a failed share leaves it internal")
	-- making internal again is idempotent and one statement
	F.set_internal(d.did, team.id, true, "person")
	ok(F.internal_ids(d.did)[team.id])

	-- agent create internal: the mark fails, so nothing is written
	local n0 = count(d.did)
	fault("INTO comment_visibility")
	raises(function()
		F.agent(d, { action = "create", screen = "home", x = 40, y = 40, body = "agent secret", internal = true }, "c1")
	end, "injected")
	eq(count(d.did), n0, "no pin when its mark isn't stored")
	-- the row write fails after the mark: the row is taken back, the mark stays and hides nothing
	fault("INTO comments")
	raises(function()
		F.agent(d, { action = "create", screen = "home", x = 40, y = 40, body = "agent secret", internal = true }, "c1")
	end, "injected")
	eq(count(d.did), n0, "no half-made pin")
	-- a crash between the mark and the row (rollback never runs): the same, because the
	-- row was never written; a crash after the row: it is already marked
	local before = F.internal_ids(d.did)
	local ag = F.agent(d, { action = "create", screen = "home", x = 40, y = 40, body = "agent secret", internal = true }, "c1")
	ok(F.internal_ids(d.did)[ag.id], "agent pin marked")
	ok(not before[ag.id], "(a fresh id)")
	eq(visible(d.did)["agent secret"], nil, "never visible to a sharing reader")

	-- restart: a fresh bind over the same db reads the same flags
	local F2 = Feedback.bind(zeron, Designs, Edit, Comments, Images, nil)
	ok(F2.internal_ids(d.did)[team.id] and F2.internal_ids(d.did)[ag.id], "flags survive a restart")
	eq(F2.internal_ids(d.did)[shared.id], nil)

	-- a storage error while reading flags: sharing paths fail closed
	fault("FROM comment_visibility")
	raises(function()
		Review.pack(d)
	end, "injected")
	fault("FROM comment_visibility")
	raises(function()
		F.internal_ids(d.did)
	end, "injected")

	-- the hook isn't loaded (partial or reopened build): .zreview reads the table itself
	Comments.internal_ids = nil
	local saved_files = Comments.feedback_files
	Comments.feedback_files = nil
	local plain = S.json.decode(S.json.encode((Review.pack(Designs.get(d.did)))))
	local texts = {}
	for _, c in plain.comments do
		texts[c.text] = true
	end
	ok(texts["For the reviewer"], "shared thread travels")
	eq(texts["Team note"], nil, "an internal thread stays out without the hook")
	eq(texts["agent secret"], nil, "an agent's internal thread too")
	fault("FROM comment_visibility")
	raises(function()
		Review.pack(Designs.get(d.did))
	end, "injected")
	-- and a team bundle unpacked without the hook still marks its threads, before their rows
	Comments.internal_ids = F.internal_ids
	Comments.feedback_files = saved_files
	local tb = S.json.decode(S.json.encode((Review.pack(Designs.get(d.did), { internal = true }))))
	Comments.internal_ids = nil
	Comments.feedback_files = nil
	S.use("B")
	local dB = Review.unpack(tb)
	local privB = F.internal_ids(dB.did)
	for _, t in Comments.list(dB.did) do
		eq(privB[t.id] == true, t.text ~= "For the reviewer", `"{t.text}" keeps its visibility without the hook`)
	end
	-- unpack whose mark fails: the internal pin is never written shared
	fault("INTO comment_visibility")
	local okU = pcall(Review.unpack, tb)
	ok(not okU, "unpack stops when a mark can't be stored")
	for _, x in Designs.list() do
		local hidden = F.internal_ids(x.did)
		for _, t in Comments.list(x.did) do
			if t.text == "Team note" or t.text == "agent secret" then
				ok(hidden[t.id], `"{t.text}" is never stored unmarked`)
			end
		end
	end
	Comments.feedback_files = saved_files
	Comments.internal_ids = F.internal_ids

	-- merge whose mark fails: nothing from the review is written
	add(dB.did, { screen = "home", x = 60, y = 60, text = "B secret" })
	for _, t in Comments.list(dB.did) do
		if t.text == "B secret" then
			F.set_internal(dB.did, t.id, true, "person")
		end
	end
	local back = S.json.decode(S.json.encode((Review.pack(Designs.get(dB.did), { internal = true }))))
	S.use("A")
	local nA = count(d.did)
	fault("INTO comment_visibility")
	local okM = pcall(Review.merge, Designs.get(d.did), back)
	ok(not okM, "merge stops when a mark can't be stored")
	eq(count(d.did), nA, "and writes no row")
	local res = Review.merge(Designs.get(d.did), back)
	local privA = F.internal_ids(d.did)
	for _, t in Comments.list(d.did) do
		if t.text == "B secret" then
			ok(privA[t.id], "merged internal thread is marked")
		end
	end
	ok(res.changed, "merged once the store works")
	fault(nil)
	Comments.internal_ids = nil
end)

test("visibility: ids reused across Designs and imports, collisions with an internal thread, downgrade by bundle, malformed flags fail closed", function()
	S.reset()
	S.use("A")
	Comments.feedback_files = F.review
	Comments.internal_ids = F.internal_ids
	local Files = require(ENGINE .. "files")
	local Review = require(ENGINE .. "review").bind(zeron, Designs, Images, Comments, Files)
	local d = Designs.get(Designs.create("Checkout", doc()).did)
	local shared = add(d.did, { screen = "home", x = 10, y = 10, text = "For the reviewer" })
	local team = add(d.did, { screen = "home", x = 20, y = 20, text = "Team note" })
	F.set_internal(d.did, team.id, true, "person")
	local function texts(bundle: any): { [string]: any }
		local out = {}
		for _, c in bundle.comments do
			out[c.text] = c
		end
		return out
	end
	local function pack(dd: any, o: any?): any
		return S.json.decode(S.json.encode((Review.pack(Designs.get(dd.did), o))))
	end

	-- an id reused under another Design (an import that keeps ids moves the row): the flag follows the id
	local d2 = Designs.get(Designs.create("Other", doc()).did)
	local other = add(d2.did, { screen = "home", x = 5, y = 5, text = "Other shared" })
	local row = nil
	for _, r in Comments.rows(d.did) do
		if r.id == team.id then
			row = r
		end
	end
	row.did = d2.did
	Comments.write_row(row)
	ok(F.internal_ids(d2.did)[team.id], "internal under the other Design too")
	local b2 = texts(pack(d2))
	eq(b2["Team note"], nil, "left out of the other Design's bundle")
	ok(b2["Other shared"], "its own shared thread travels")
	Comments.internal_ids = nil
	eq(texts(pack(d2))["Team note"], nil, "and without the hook")
	Comments.internal_ids = F.internal_ids
	row.did = d.did
	Comments.write_row(row)
	ok(F.internal_ids(d.did)[team.id], "back home, still internal")
	eq(F.internal_ids(d2.did)[other.id], nil, "a shared thread elsewhere stays shared")

	-- the same team bundle unpacked twice, here and on another device: fresh ids, each marked
	local tb = pack(d, { internal = true })
	local seen_ids = { [team.id] = true, [shared.id] = true }
	for _, dev in { "A", "B", "B" } do
		S.use(dev)
		local u = Review.unpack(tb)
		local priv = F.internal_ids(u.did)
		for _, t in Comments.list(u.did) do
			ok(not seen_ids[t.id], "a fresh id per import")
			seen_ids[t.id] = true
			eq(priv[t.id] == true, t.text == "Team note", `"{t.text}" on {dev}`)
		end
	end
	S.use("A")
	ok(F.internal_ids(d.did)[team.id], "the original's flag is untouched by the imports")

	-- a bundle colliding with the internal thread (same uid, other text, a reply, a picture): nothing lands on it
	local forged = pack(d)
	table.insert(forged.comments, { uid = team.id, n = 77, screen = "home", x = 1, y = 1, text = "Different text", author = "Mallory", at = 3,
		internal = false, replies = { { uid = "r-forged", text = "now public?", author = "Mallory", at = 4 } } })
	local before_rows = #Comments.rows(d.did)
	local res = Review.merge(Designs.get(d.did), forged)
	eq(res.replies, 0, "no reply onto the internal thread")
	eq(#Comments.rows(d.did), before_rows, "nothing added beside it")
	ok(F.internal_ids(d.did)[team.id], "still internal")
	for _, t in Comments.list(d.did) do
		if t.id == team.id then
			eq(t.text, "Team note", "its text untouched")
		end
	end

	-- downgrade: the other device shares its copy and sends a plain bundle back
	S.use("B")
	local dB = Review.unpack(tb)
	for _, t in Comments.list(dB.did) do
		if t.text == "Team note" then
			F.set_internal(dB.did, t.id, false, "person")
			add(dB.did, { action = "reply", id = t.id, text = "shared on B" }, "Kim")
		end
	end
	local plain = pack(dB)
	ok(texts(plain)["Team note"], "B shares it in a plain bundle")
	for _, c in plain.comments do
		c.internal = false
	end
	S.use("A")
	Review.merge(Designs.get(d.did), plain)
	ok(F.internal_ids(d.did)[team.id], "a bundle never shares a thread here")
	for _, t in Comments.list(d.did) do
		if t.id == team.id then
			for _, rp in t.replies or {} do
				ok(rp.text ~= "shared on B", "and adds nothing to it")
			end
		end
	end
	-- odd values for internal in a bundle are dropped: a new pin from it is shared, never a flag change
	local odd = pack(d)
	table.insert(odd.comments, { uid = "odd-1", n = 90, screen = "home", x = 70, y = 70, text = "Odd flag", author = "Bo", at = 5, internal = "false", replies = {} })
	Review.merge(Designs.get(d.did), odd)
	for _, t in Comments.list(d.did) do
		if t.text == "Odd flag" then
			eq(F.internal_ids(d.did)[t.id], nil, "only internal == true counts")
		end
	end

	-- malformed flag rows: readers fail closed, with and without the hook; missing rows stay shared
	for _, bad in { { "m1", 2 }, { "", 1 }, { "m3", "1" }, { "m4", "" }, { "m5", -1 } } do
		zeron.db.exec("INSERT INTO comment_visibility (id, did, internal, at) VALUES (?, ?, ?, ?)", { bad[1], d.did, bad[2], 1 }):await()
		raises(function()
			F.internal_ids(d.did)
		end, "malformed")
		raises(function()
			Review.pack(Designs.get(d.did))
		end, "malformed")
		Comments.internal_ids = nil
		raises(function()
			Review.pack(Designs.get(d.did))
		end, "malformed")
		Comments.internal_ids = F.internal_ids
		-- the Lab and agents still work, treating every thread as internal
		local st = F.state(d, "You")
		ok(st.visibility_unreadable, "the state says the flags can't be read")
		for _, t in st.threads do
			ok(t.internal, "every thread treated as internal")
		end
		local l = F.agent(d, { action = "list", status = "all" }, "c1")
		ok(string.find(l.message, "can't be read", 1, true), "agents are told")
		zeron.db.exec("DELETE FROM comment_visibility WHERE id = ?", { bad[1] }):await()
		ok(F.internal_ids(d.did)[team.id], "readable again once it's gone: " .. tostring(bad[1]))
	end
	eq(F.internal_ids(d.did)[shared.id], nil, "no row: shared, as before")
	ok(texts(pack(d))["For the reviewer"], "and it travels")
	Comments.internal_ids = nil
end)

test("guest comments from review links never travel in .zreview: ordinary and team bundles, guest replies on Lab threads, pictures, interrupted writes; imports keep the guest mark", function()
	S.reset()
	S.use("A")
	Comments.feedback_files = F.review
	Comments.internal_ids = F.internal_ids
	local Files = require(ENGINE .. "files")
	local Review = require(ENGINE .. "review").bind(zeron, Designs, Images, Comments, Files)
	local d = Designs.get(Designs.create("Checkout", doc()).did)
	local ANA, BEA = "Ana (guest 3fa9c1, unverified)", "Bea (guest 77aa01, unverified)"
	local lab = add(d.did, { screen = "home", x = 10, y = 10, text = "Lab shared note" })
	add(d.did, { action = "reply", id = lab.id, text = "Lab reply ok" }, "Lee")
	local greply = add(d.did, { action = "reply", id = lab.id, text = "GUEST-REPLY on a Lab thread" }, ANA)
	local g1 = add(d.did, { screen = "home", x = 20, y = 20, text = "GUEST-PIN-1 from link one" }, ANA)
	local g2 = add(d.did, { screen = "home", x = 30, y = 30, text = "GUEST-PIN-2 from link two" }, BEA)
	-- older guest labels, and a row whose origin record never landed (interrupted write): the author mark decides
	local g3 = add(d.did, { screen = "home", x = 40, y = 40, text = "LEGACY-INVITED pin" }, "kim@example.com (invited)")
	local g4 = add(d.did, { screen = "home", x = 50, y = 50, text = "OLD-GUEST pin" }, "Old (guest, unverified)")
	add(d.did, { action = "reply", id = g1.id, text = "LAB-REPLY-ON-GUEST thread" }, "You")
	F.attach(d.did, g1.id, S.png(20, 20, "guest-ref"), "guest-ref.png")
	F.attach(d.did, greply.id, S.png(22, 22, "guest-reply-ref"), "guest-reply-ref.png")
	F.attach(d.did, lab.id, S.png(24, 24, "lab-ref"), "lab-ref.png")
	local team = add(d.did, { screen = "home", x = 60, y = 60, text = "Team note" })
	F.set_internal(d.did, team.id, true, "person")
	local guest_keys = {}
	for _, f in F.files(d.did) do
		if f.comment == g1.id or f.comment == greply.id then
			table.insert(guest_keys, f.key)
		end
	end
	eq(#guest_keys, 2, "(guest pictures stored)")
	local SECRET = { "GUEST-REPLY", "GUEST-PIN-1", "GUEST-PIN-2", "LEGACY-INVITED", "OLD-GUEST", "LAB-REPLY-ON-GUEST", "unverified", "(invited",
		"kim@example.com", "3fa9c1", "77aa01", "guest-ref.png", "guest-reply-ref.png", g1.id, g2.id, g3.id, g4.id, greply.id, guest_keys[1], guest_keys[2] }
	for _, o in { {}, { internal = true } } do
		local what = if o.internal then "team bundle" else "ordinary bundle"
		local raw = S.json.encode((Review.pack(Designs.get(d.did), o)))
		for _, n in SECRET do
			ok(not string.find(raw, n, 1, true), `{what}: "{n}" left out`)
		end
		for _, n in { "Lab shared note", "Lab reply ok", "lab-ref.png" } do
			ok(string.find(raw, n, 1, true), `{what}: shared Lab content "{n}" travels`)
		end
		eq(string.find(raw, "Team note", 1, true) ~= nil, o.internal == true, `{what}: internal flag rules unchanged`)
	end

	-- imports keep the guest mark, even when the label is cut to its limit, so nothing is widened
	local b = S.json.decode(S.json.encode((Review.pack(Designs.get(d.did)))))
	local long = string.rep("x", 130)
	table.insert(b.comments, { uid = "imp-1", n = 70, screen = "home", x = 70, y = 70, text = "IMPORTED-GUEST pin", author = long .. "@example.com (invited)", at = 1,
		replies = { { uid = "imp-r", text = "IMPORTED-GUEST reply", author = long .. " (guest 1a2b3c, unverified)", at = 2 } } })
	table.insert(b.comments, { uid = "imp-2", n = 71, screen = "home", x = 72, y = 72, text = "IMPORTED-ZED pin", author = "Zed (guest 0a1b2c, unverified)", at = 3, replies = {} })
	S.use("B")
	local dB = Review.unpack(b)
	local function guest_marked(a: any): boolean
		local l = string.lower(tostring(a or ""))
		return string.find(l, "unverified", 1, true) ~= nil or string.find(l, "(invited", 1, true) ~= nil or string.find(l, "(guest", 1, true) ~= nil
	end
	local seen = 0
	for _, t in Comments.list(dB.did) do
		if string.find(t.text, "IMPORTED", 1, true) then
			seen += 1
			ok(guest_marked(t.author), `"{t.text}" keeps a guest mark ({tostring(t.author)})`)
			for _, rp in t.replies or {} do
				ok(guest_marked(rp.author), "its reply too")
			end
		end
	end
	eq(seen, 2, "imported")
	local rawB = S.json.encode((Review.pack(Designs.get(dB.did))))
	ok(not string.find(rawB, "IMPORTED", 1, true), "an imported guest row never travels on")
	ok(string.find(rawB, "Lab shared note", 1, true), "Lab content does")
	-- merging that bundle back adds the guest rows here marked, still left out of the next bundle
	S.use("A")
	Review.merge(Designs.get(d.did), b)
	local rawA = S.json.encode((Review.pack(Designs.get(d.did))))
	ok(not string.find(rawA, "IMPORTED", 1, true) and not string.find(rawA, "unverified", 1, true), "merged guest rows stay out of .zreview")
	Comments.internal_ids = nil
end)

S.finish()
