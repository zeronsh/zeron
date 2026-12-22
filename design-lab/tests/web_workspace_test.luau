--!nonstrict
-- engine/web_workspace.luau (lane 29): the /w/ routes behind lane 28's
-- review server. Grants, explicit workspace access, edit rechecks inside
-- exclusive, lease fencing after takeover and revocation, conflicts,
-- pictures, handoff and the heartbeat.
-- Run from an assembled copy: luau design-lab/tests/web_workspace_test.luau
-- (FIXTURE lines on stdout are scene answers for the browser demo.)

local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Edit = require(ENGINE .. "edit")
local Ops = require(ENGINE .. "ops")
local Resolve = require(ENGINE .. "resolve")
local Layout = require(ENGINE .. "layout")
local Scene = require(ENGINE .. "scene")
local Ws = require(ENGINE .. "workspace")
local Web = require(ENGINE .. "web_workspace")
require(ENGINE .. "text").use(function(s: string, o: any)
	local w = #s * (o.size or 14) * 0.5
	if o.width and w > o.width then
		return o.width, math.ceil(w / o.width) * (o.line_height or 20)
	end
	return w, o.line_height or 20
end)

local zeron = S.zeron
local Steps = require("./workspace_db")
Steps.wrap(zeron)
Designs.init(zeron)
S.Designs = Designs
local test, eq, ok = S.test, S.eq, S.ok
local json = zeron.json

-- ── a stand-in for lane 28's Share (allowed / recheck as in review_share) ──

local live: { [string]: any } = {} -- grant session → grant (what recheck reads)
local Share = {}
function Share.allowed(g: any, right: string): boolean
	if type(g) ~= "table" or g.pending or type(g.rights) ~= "table" then
		return false
	end
	if right == "live" then
		return g.rights.live == true or g.rights.edit == true
	end
	return g.rights[right] == true
end
function Share.recheck(g: any, right: string?): any
	local cur = live[g.session]
	if not cur or (right and not Share.allowed(cur, right)) then
		return nil
	end
	return cur
end

local events, told = {}, {}
local images: { [string]: any } = {}
local linked: { [string]: string } = {}
local clock = 5000

local function grant(session: string, rights: any, extra: any?): any
	local g = { sid = "ab12", did = nil, session = session, link = "L" .. session, rights = rights,
		identity = { kind = "invited", label = session .. ", invited as " .. session .. "@x.dev" } }
	for k, v in (extra or {}) do
		g[k] = v
	end
	live[session] = g
	return g
end

local D
local function fresh(): any
	S.use("dev" .. tostring(math.random(1, 1e9)))
	Steps.reset()
	table.clear(live)
	table.clear(events)
	table.clear(told)
	table.clear(linked)
	clock = 5000
	local now = function()
		return clock
	end
	Ws.bind({ zeron = zeron, Designs = Designs, Edit = Edit, Ops = Ops, now = now, emit = function(name, data)
		table.insert(events, { name = name, data = data })
	end })
	D = Designs.create("Shop", {
		version = "1.0",
		children = {
			{ id = "home", name = "Home", type = "frame", x = 0, y = 0, width = 390, height = 300, fill = "#FFFFFFFF", children = {
				{ id = "title", name = "Title", type = "text", x = 24, y = 24, content = "Hello", fontSize = 24, fill = "#111111FF" },
				{ id = "cta", name = "CTA", type = "rectangle", x = 24, y = 200, width = 200, height = 48, cornerRadius = 12, fill = "#2563EBFF" },
				{ id = "pic", name = "Picture", type = "rectangle", x = 240, y = 24, width = 120, height = 120, fill = { type = "image", url = "hero.png" } },
			} },
		},
	})
	linked["hero.png"] = "img:k1"
	images.k1 = { mime = "image/png", base64 = "iVBORw0KGgo=" }
	Web.bind({
		zeron = zeron, Ws = Ws, Designs = Designs, Share = Share,
		held = function(did)
			return Designs.get(did)
		end,
		exclusive = function(_did, fn, ...)
			return fn(...)
		end,
		tell_changed = function(d, c, by, label)
			table.insert(told, { did = d.did, version = c.version, by = by, label = label })
			Ws.changed(d, c, by, label)
		end,
		emit = function(name, data)
			table.insert(events, { name = name, data = data })
		end,
		index = function(d)
			local roots = Resolve.new(d.doc, d.view_theme):roots(d.doc)
			Layout.run(roots)
			local out = {}
			for _, n in roots do
				local b = n.__box
				table.insert(out, { id = n.id, name = n.name, t = n.type, box = { x = b.x, y = b.y, w = b.w, h = b.h }, v = d.rootv[n.id] or 0 })
			end
			return out
		end,
		scene = function(d, ids)
			local resolved = Resolve.new(d.doc, d.view_theme):roots(d.doc, ids)
			Layout.run(resolved)
			local out = {}
			for _, root in resolved do
				table.insert(out, { id = root.id, v = d.rootv[root.id] or 0, nodes = Scene.items(root, { images = linked }) })
			end
			return out
		end,
		links = function()
			return linked
		end,
		image = function(key)
			return images[key]
		end,
		put_image = function(base64)
			if string.sub(base64, 1, 6) ~= "iVBORw" then
				error("bad_params: that isn't a PNG, JPEG, WebP or GIF", 0)
			end
			local key = "p" .. tostring(#base64)
			images[key] = { mime = "image/png", base64 = base64 }
			return { key = key, mime = "image/png", w = 2, h = 2 }
		end,
		link_image = function(did, url, key)
			linked[url] = "img:" .. key
		end,
		assets = { js = "/* js */", css = "/* css */" },
	})
	return D
end

local function ctx_for(g: any?, body: any?, query: any?): any
	return {
		sid = "ab12", did = D.did, grant = g, query = query or {},
		json = function()
			if body == "bad" then
				error({ status = 400, code = "bad_json", message = "Expected a JSON object" })
			end
			return body or {}
		end,
	}
end

local function req(method: string, path: string, g: any?, body: any?, query: any?): (number, any, any)
	if g then
		g.did = D.did
	end
	local r = Web.handle({ method = method, path = path }, ctx_for(g, body, query))
	local decoded = nil
	if type(r.body) == "string" and string.find(r.headers["content-type"] or "", "json", 1, true) then
		decoded = json.decode(r.body)
	end
	return r.status, decoded, r
end

local EDITOR = { view = true, comment = true, download = false, live = true, edit = true }
local VIEWER = { view = true, comment = true, download = true, live = true, edit = false }
local REVIEW = { view = true, comment = true, download = true, live = false, edit = false }

local function node(id: string): any
	local f = Edit.draft(Designs.get(D.did)):find(id)
	return f and f.node
end

test("shell page and assets hold no data", function()
	fresh()
	local st, _, r = req("GET", "/w/ab12", nil)
	eq(st, 200)
	ok(string.find(r.headers["content-security-policy"], "default-src 'none'", 1, true), "CSP")
	ok(string.find(r.headers["content-security-policy"], "frame-ancestors 'none'", 1, true), "no framing")
	ok(not string.find(r.body, "Shop", 1, true), "no design name in the shell")
	ok(string.find(r.body, "/w/_/app.js", 1, true), "loads the script")
	eq((req("GET", "/w/", nil)), 200)
	local _, _, js = req("GET", "/w/_/app.js", nil)
	eq(js.body, "/* js */")
	eq((req("POST", "/w/ab12", nil)), 405)
	eq((req("GET", "/w/zz", nil)), 404)
end)

test("no session, pending, wrong share, review-only links: no workspace data", function()
	fresh()
	local st, b = req("POST", "/w/ab12/api/state", nil)
	eq(st, 401)
	eq(b.error, "no_session")
	st = req("POST", "/w/ab12/api/state", grant("p1", EDITOR, { pending = true }))
	eq(st, 403)
	local other = grant("o1", EDITOR)
	other.sid = "ff99"
	eq((req("POST", "/w/ab12/api/state", other)), 403)
	local review = grant("r1", REVIEW)
	for _, name in { "state", "scene", "sync", "lease", "edit", "snapshot", "handoff" } do
		local s2, b2 = req("POST", "/w/ab12/api/" .. name, review, { ops = { {} } })
		eq(s2, 403, name)
		eq(b2.error, "no_workspace", name)
	end
	eq((req("GET", "/w/ab12/api/image", review, nil, { key = "k1" })), 403)
end)

test("view-only workspace access reads but never writes", function()
	fresh()
	local g = grant("v1", VIEWER)
	local st, b = req("POST", "/w/ab12/api/state", g, { tab = "t1" })
	eq(st, 200)
	eq(b.role, "viewer")
	eq(b.rights.edit, false)
	eq(b.name, "Shop")
	ok(b.identity.key and #b.identity.key == 16, "identity key")
	for _, name in { "lease", "edit", "snapshot", "handoff" } do
		local s2, b2 = req("POST", "/w/ab12/api/" .. name, g, { action = "claim", ops = { { op = "update", id = "title", props = { name = "x" } } } })
		eq(s2, 403, name)
		eq(b2.error, "no_edit", name)
	end
	eq(node("title").name, "Title")
end)

test("editor claims, edits with its token, one undoable commit, feed and windows told", function()
	fresh()
	local g = grant("e1", EDITOR)
	local st, b = req("POST", "/w/ab12/api/lease", g, { tab = "t1", action = "claim" })
	eq(st, 200)
	eq(b.lease.held, true)
	local token = b.lease.token
	local v0 = D.version
	local s2, r = req("POST", "/w/ab12/api/edit", g, { tab = "t1", token = token, label = "Edit text", ops = {
		{ op = "update", id = "title", props = { content = "Welcome" }, was = { content = "Hello" } },
		{ op = "update", id = "cta", props = { x = 40 }, was = { x = 24 } },
	} })
	eq(s2, 200)
	eq(#r.applied, 2)
	eq(r.version, v0 + 1)
	eq(node("title").content, "Welcome")
	eq(#told, 1, "windows told once")
	local feed = Ws.feed(0, D.did)
	eq(feed[#feed].who, "e1, invited as e1@x.dev")
	eq(feed[#feed].by, "web")
	ok(Designs.undo(Designs.get(D.did)), "undoable in the Lab")
end)

test("a second editor is refused and cannot take over; the owner's window can", function()
	fresh()
	local a = grant("e1", EDITOR)
	local b = grant("e2", EDITOR)
	local _, la = req("POST", "/w/ab12/api/lease", a, { tab = "t1", action = "claim" })
	local st, lb = req("POST", "/w/ab12/api/lease", b, { tab = "t9", action = "claim" })
	eq(st, 409)
	eq(lb.lease.holder.name, "e1, invited as e1@x.dev")
	eq(lb.lease.canTakeOver, false)
	st = req("POST", "/w/ab12/api/lease", b, { tab = "t9", action = "takeover" })
	eq(st, 409)
	local s3, e = req("POST", "/w/ab12/api/edit", b, { tab = "t9", ops = { { op = "update", id = "title", props = { name = "B" } } } })
	eq(s3, 409)
	eq(e.error, "edit_locked")
	-- The owner's Design Lab window takes over: the browser's token is dead.
	local win = Ws.who({ session = "win:lab", name = "Design Lab", kind = "window" })
	eq(Ws.claim(D.did, win, true).held, true)
	local s4, e4 = req("POST", "/w/ab12/api/edit", a, { tab = "t1", token = la.lease.token, ops = { { op = "update", id = "title", props = { name = "A" } } } })
	eq(s4, 409)
	ok(string.find(e4.message, "Design Lab is editing", 1, true), e4.message)
	local _, sy = req("POST", "/w/ab12/api/sync", a, { tab = "t1", token = la.lease.token })
	eq(sy.lease.held, false)
	ok(sy.lease.lost and sy.lease.lost.takeover, "told it was taken over")
	eq(node("title").name, "Title")
end)

test("the same invite in another tab may take over its own lease", function()
	fresh()
	local a = grant("e1", EDITOR)
	req("POST", "/w/ab12/api/lease", a, { tab = "t1", action = "claim" })
	local st, b = req("POST", "/w/ab12/api/lease", a, { tab = "t2", action = "takeover" })
	eq(st, 200)
	eq(b.lease.held, true)
end)

test("tab ids can't name another grant's session", function()
	fresh()
	local a = grant("e1", EDITOR)
	local who = Web.who(a, "../../e2:t1")
	eq(who.session, "web:e1:t", "bad tab ids fall back")
	eq(Web.who(a, "t1").session, "web:e1:t1")
	eq(Web.who(a, "t1").identity, "web:Le1")
end)

test("revocation and downgrade between requests: the next write is refused", function()
	fresh()
	local g = grant("e1", EDITOR)
	local _, l = req("POST", "/w/ab12/api/lease", g, { tab = "t1", action = "claim" })
	-- The owner turns edit off: the request still carries the old grant (as
	-- 28 resolved it a moment ago) but the recheck inside exclusive sees it.
	live.e1 = nil
	local st, b = req("POST", "/w/ab12/api/edit", g, { tab = "t1", token = l.lease.token, ops = { { op = "update", id = "title", props = { name = "X" } } } })
	eq(st, 403)
	eq(b.error, "no_edit")
	eq(node("title").name, "Title")
	-- Share.on drops the lease at once for others.
	Web.on_share({ action = "revoked", did = D.did, sid = "ab12" })
	eq(Ws.status(D.did, nil).claimable, true)
	-- Downgrade to view-only on a fresh grant.
	local g2 = grant("e2", EDITOR)
	local _, l2 = req("POST", "/w/ab12/api/lease", g2, { tab = "t1", action = "claim" })
	live.e2.rights = VIEWER
	st = req("POST", "/w/ab12/api/snapshot", g2, { tab = "t1", token = l2.lease.token })
	eq(st, 403)
	Web.on_share({ action = "rights", did = D.did, sid = "ab12" })
	eq(Ws.status(D.did, nil).claimable, true, "downgraded lease dropped")
end)

test("conflicts: theirs kept, the rest applied, bad ops rejected", function()
	fresh()
	local g = grant("e1", EDITOR)
	local _, l = req("POST", "/w/ab12/api/lease", g, { tab = "t1", action = "claim" })
	local d = Designs.get(D.did)
	Ws.apply(d, Ws.who({ session = "win:x", kind = "window" }), { { op = "update", id = "title", props = { content = "Theirs" } } })
	local st, r = req("POST", "/w/ab12/api/edit", g, { tab = "t1", token = l.lease.token, ops = {
		{ op = "update", id = "title", props = { content = "Mine" }, was = { content = "Hello" } },
		{ op = "update", id = "cta", props = { opacity = 0.5 }, was = { opacity = 1 } },
		{ op = "update", id = "cta", props = { interactions = {} } },
	} })
	eq(st, 200)
	eq(#r.applied, 1)
	eq(#r.conflicts, 2)
	eq(r.conflicts[1].why, "content changed since")
	eq(r.conflicts[1].now.content, "Theirs")
	eq(node("title").content, "Theirs")
	eq(node("cta").opacity, 0.5, "opacity default 1 is no conflict")
	eq((req("POST", "/w/ab12/api/edit", g, { tab = "t1", token = l.lease.token, ops = {} })), 400)
	eq((req("POST", "/w/ab12/api/edit", g, "bad")), 400)
end)

test("pictures: only keys this design links, as base64", function()
	fresh()
	local g = grant("v1", VIEWER)
	local st, _, r = req("GET", "/w/ab12/api/image", g, nil, { key = "k1" })
	eq(st, 200)
	eq(r.encoding, "base64")
	eq(r.headers["content-type"], "image/png")
	eq(r.headers["cache-control"], "no-store", "a draft picture never stays in the browser cache")
	eq((req("GET", "/w/ab12/api/image", g, nil, { key = "k2" })), 404)
	eq((req("GET", "/w/ab12/api/image", g, nil, { key = "../x" })), 400)
	eq((req("POST", "/w/ab12/api/image", g, nil, { key = "k1" })), 405)
end)

test("heartbeat: lease kept while beating, changed roots, presence and feed", function()
	fresh()
	local g = grant("e1", EDITOR)
	local _, l = req("POST", "/w/ab12/api/lease", g, { tab = "t1", action = "claim" })
	local _, s0 = req("POST", "/w/ab12/api/sync", g, { tab = "t1", token = l.lease.token, have = {} })
	eq(#s0.changed, 1)
	local have = { home = s0.roots[1].v }
	for _ = 1, 4 do
		clock += 30
		local _, s = req("POST", "/w/ab12/api/sync", g, { tab = "t1", token = l.lease.token, have = have })
		eq(s.lease.held, true, "kept by the heartbeat")
		eq(#s.changed, 0)
	end
	local feed = s0.feed
	Ws.apply(Designs.get(D.did), Ws.who({ session = "win:x", kind = "window" }), { { op = "update", id = "cta", props = { x = 60 } } })
	Ws.record({ did = D.did, name = "Shop", version = 2, who = "Design Lab", label = "Move" })
	local _, s2 = req("POST", "/w/ab12/api/sync", g, { tab = "t1", token = l.lease.token, have = have, feed = 0 })
	eq(#s2.changed, 1, "the edited root")
	ok(#s2.feed >= 1, "live change notification")
	eq(s2.feed[#s2.feed].who, "Design Lab")
	ok(s2.here[1] and s2.here[1].editing, "presence")
	ok(not string.find(json.encode(s2.here), "web:", 1, true), "no session ids leak")
	local _ = feed
	-- Stopped beating: free after the TTL.
	clock += Ws.LEASE_TTL + 5
	eq(Ws.status(D.did, nil).claimable, true)
end)

test("scene pages: the browser's items", function()
	fresh()
	local g = grant("v1", VIEWER)
	local st, b = req("POST", "/w/ab12/api/scene", g, { ids = { "home" } })
	eq(st, 200)
	eq(#b.roots, 1)
	local items = b.roots[1].nodes
	eq(items[1].id, "home")
	local pic
	for _, it in items do
		if it.id == "pic" then
			pic = it
		end
	end
	eq(pic.fill[1].src, "img:k1")
	local _, state = req("POST", "/w/ab12/api/state", g, { tab = "t1" })
	print("FIXTURE state " .. json.encode(state))
	print("FIXTURE scene " .. json.encode(b))
end)

test("handoff: lease released for the Lab, windows told, feed says so", function()
	fresh()
	local g = grant("e1", EDITOR)
	local _, l = req("POST", "/w/ab12/api/lease", g, { tab = "t1", action = "claim" })
	local st = req("POST", "/w/ab12/api/handoff", g, { tab = "t1", token = l.lease.token })
	eq(st, 200)
	eq(Ws.status(D.did, nil).claimable, true)
	local saw = false
	for _, e in events do
		if e.name == "ws_handoff" and e.data.did == D.did then
			saw = true
		end
	end
	ok(saw, "ws_handoff emitted")
	local feed = Ws.feed(0, D.did)
	eq(feed[#feed].label, "Handed editing to Design Lab")
	-- Without the lease, handoff is refused.
	eq((req("POST", "/w/ab12/api/handoff", g, { tab = "t1", token = l.lease.token })), 409)
end)

test("fill races an agent: theirs kept per field, the rest applied, scene and value now returned", function()
	fresh()
	local g = grant("e1", EDITOR)
	local _, st = req("POST", "/w/ab12/api/state", g, { tab = "t1" })
	local _, sc = req("POST", "/w/ab12/api/scene", g, { ids = { "home" } })
	local df
	for _, n in sc.roots[1].nodes do
		if n.id == "cta" then
			df = n.df
		end
	end
	eq(df, "#2563EBFF", "the document's fill, as the browser reports it back")
	local _, l = req("POST", "/w/ab12/api/lease", g, { tab = "t1", action = "claim" })
	-- an agent turns the button red between the browser's read and write
	local d = Designs.get(D.did)
	local draft = Edit.draft(d)
	Ops.run(draft, { { op = "update", id = "cta", props = { fill = "#DC2626FF" } } })
	draft:finish()
	Designs.commit(d, "Agent edit", "agent")
	local s2, r = req("POST", "/w/ab12/api/edit", g, { tab = "t1", token = l.lease.token, ops = {
		{ op = "update", id = "cta", props = { fill = "#16A34AFF", y = 210 }, was = { fill = df, y = 200 } } } })
	eq(s2, 200)
	eq(#r.conflicts, 1)
	eq(r.conflicts[1].field, "fill")
	eq(r.conflicts[1].now.fill, "#DC2626FF")
	eq(node("cta").fill, "#DC2626FF", "no silent overwrite")
	eq(node("cta").y, 210)
	ok(r.scene and r.scene[1] and r.scene[1].id == "home", "the changed screen comes back laid out")
	eq(st.pictures[1].url, "hero.png")
end)

test("the service lays the changed screen out: auto layout siblings move", function()
	fresh()
	local d = Designs.get(D.did)
	table.insert(d.doc.children[1].children, { id = "row", name = "Row", type = "frame", x = 0, y = 0, layout = "horizontal", gap = 10, children = {
		{ id = "a", name = "A", type = "rectangle", width = 50, height = 20, fill = "#000000FF" },
		{ id = "b", name = "B", type = "rectangle", width = 50, height = 20, fill = "#000000FF" },
	} })
	Designs.commit(d, "Row", "person")
	local g = grant("e1", EDITOR)
	local _, l = req("POST", "/w/ab12/api/lease", g, { tab = "t1", action = "claim" })
	local s2, r = req("POST", "/w/ab12/api/edit", g, { tab = "t1", token = l.lease.token, ops = {
		{ op = "update", id = "a", props = { width = 120 }, was = { width = 50 } } } })
	eq(s2, 200)
	local box = {}
	for _, n in r.scene[1].nodes do
		box[n.id] = n.box
	end
	eq(box.a.w, 120)
	eq(box.b.x - box.a.x, 130, "B follows A: 120 + gap 10")
	eq(box.row.w, 180, "the row hugs both")
end)

test("pictures: upload needs the lease, keeps and links it, then fills with it", function()
	fresh()
	local g = grant("e1", EDITOR)
	local st = req("POST", "/w/ab12/api/upload", g, { tab = "t1", data = "iVBORw0KGgoAAAA" })
	eq(st, 200, "a free lease is claimed for the first write, as for edits")
	local s2, up = req("POST", "/w/ab12/api/upload", grant("e2", EDITOR), { tab = "t9", data = "iVBORw0KGgoAAAA" })
	eq(s2, 409, "another editor holds the lease")
	local _, l = req("POST", "/w/ab12/api/lease", g, { tab = "t1", action = "claim" })
	local s3, b = req("POST", "/w/ab12/api/upload", g, { tab = "t1", token = l.lease.token, data = "R0lGODlh" })
	eq(s3, 400)
	ok(string.find(b.message, "PNG", 1, true), b.message)
	eq((req("POST", "/w/ab12/api/upload", g, { tab = "t1", token = l.lease.token, data = string.rep("A", Web.UPLOAD_CHARS + 1) })), 413)
	eq((req("POST", "/w/ab12/api/upload", grant("v1", VIEWER), { tab = "t1", data = "iVBORw0KGgoAAAA" })), 403, "view only")
	local s4, ok4 = req("POST", "/w/ab12/api/upload", g, { tab = "t1", token = l.lease.token, data = "iVBORw0KGgoBBBBBB" })
	eq(s4, 200)
	local url = ok4.picture.url
	ok(string.match(url, "^media:p%d+$"), url)
	local s5, e = req("POST", "/w/ab12/api/edit", g, { tab = "t1", token = l.lease.token, ops = {
		{ op = "update", id = "cta", props = { fill = { type = "image", url = url, mode = "cover" } }, was = { fill = "#2563EBFF" } } } })
	eq(s5, 200)
	eq(#e.conflicts, 0)
	eq(node("cta").fill.url, url)
	local _, e2 = req("POST", "/w/ab12/api/edit", g, { tab = "t1", token = l.lease.token, ops = {
		{ op = "update", id = "cta", props = { fill = { type = "image", url = "media:elsewhere" } } } } })
	ok(e2.conflicts[1].rejected, "a picture the design doesn't have is refused")
	local s6, _, raw = req("GET", "/w/ab12/api/image", g, nil, { key = ok4.picture.key })
	eq(s6, 200, "the new picture is served to the browser")
	eq(raw.encoding, "base64")
end)

test("deleted design", function()
	fresh()
	local g = grant("e1", EDITOR)
	g.did = D.did
	Designs.delete(D.did)
	eq((Web.handle({ method = "POST", path = "/w/ab12/api/state" }, { sid = "ab12", grant = g, json = function()
		return {}
	end })).status, 404)
end)

S.finish()
