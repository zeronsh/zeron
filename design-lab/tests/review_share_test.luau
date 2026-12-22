--!nonstrict
local SavedNames = (function() for _, f in { function() return require("../overlay/engine/saved_names") end, function() return require("./saved_names") end, function() return require("./engine/saved_names") end, function() return require("../engine/saved_names") end, function() return require("../build/design-lab/engine/saved_names") end } do local ok, m = pcall(f) if ok then return m end end error("saved_names not found") end)()
-- engine/review_share.luau (lane 28, audit 208–212): browser review links.
-- Publishing, dependency checklist, resumable upload, hash-only tokens,
-- per-request authorization (downgrade, revocation, rotation, withdrawn
-- and stale revisions on existing sessions, including assets and a route
-- registered by another lane), guest identity and comment sync.
-- Run after applying the lane to an assembled copy:
--   luau design-lab/tests/review_share_test.luau

local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Images = require(ENGINE .. "images")
local Comments = require(ENGINE .. "comments")
local Files = require(ENGINE .. "files")
local Export = require(ENGINE .. "export")
local Share = require(ENGINE .. "review_share")
local Web = require(ENGINE .. "review_web")
-- (zgx's shaper stands behind engine/text in the app: a fixed-width stand-in)
require(ENGINE .. "text").use(function(s, o)
	return #s * (o.size or 14) * 0.55, (o.line_height or (o.size or 14) * 1.2)
end)

local zeron = S.zeron
Designs.init(zeron)
Images.init(zeron)
Comments.init(zeron)
-- lane 27's visibility hook (engine/thread_feedback), here with nothing
-- internal: without the hook a review link shows no thread at all
local function none_internal(_did)
	return {}
end
Comments.internal_ids = none_internal
S.Designs = Designs
local test, eq, ok, raises = S.test, S.eq, S.ok, S.raises

-- ── harness ──────────────────────────────────────────────────────────────

local clock = 1800000000
local kv: { [string]: string } = {}
local blobs: { [string]: any } = {}
local puts, fail_put = 0, 0
-- fault injection: the next `fail_set.n` writes of keys starting `fail_set.prefix` fail;
-- reads of `fail_get` keys raise (a store that can't be read)
local fail_set = { n = 0, prefix = "" }
local fail_get: { [string]: boolean } = {}
local store = {
	get = function(k)
		if fail_get[k] then
			error("db: disk I/O error")
		end
		local v = kv[k]
		return if v then S.json.decode(v) else nil
	end,
	set = function(k, v)
		if fail_set.n > 0 and string.sub(k, 1, #fail_set.prefix) == fail_set.prefix then
			fail_set.n -= 1
			error("disk full")
		end
		kv[k] = S.json.encode(v)
	end,
	del = function(k)
		kv[k] = nil
	end,
	blob_has = function(h)
		return blobs[h] ~= nil
	end,
	blob_put = function(h, mime, data, size)
		if fail_put > 0 then
			fail_put -= 1
			error("disk full")
		end
		puts += 1
		blobs[h] = blobs[h] or { mime = mime, data = data, size = size }
	end,
	blob_get = function(h)
		return blobs[h]
	end,
}
local events = {}
local designs = {}
local exclusive_hook: any = nil

local function bind()
	Share.bind({
		store = store, json = S.json, sha256 = Images.sha256, decode64 = Images.decode64,
		now = function()
			return clock
		end,
		held = function(did)
			return assert(designs[did], "no design")
		end,
		exclusive = function(did, fn, ...)
			if exclusive_hook then
				local h = exclusive_hook
				exclusive_hook = nil
				h()
			end
			return fn(...)
		end,
		comments = Comments,
		write = Files.write,
		read = function(text)
			return (Files.read(zeron, text))
		end,
		html = function(doc, ids)
			return Export.html(doc, ids, { scaffold = true, css = "css" })
		end,
		links = function(d)
			return Images.links(d.did)
		end,
		image = function(key)
			return Images.get(key)
		end,
		font_known = function(f)
			return f == "Inter"
		end,
		project_sources = function()
			return { ["scripts/chart.js"] = "console.log(1)" }
		end,
		emit = function(name, ev)
			table.insert(events, { name = name, ev = ev })
		end,
		shell = Web,
	})
end
Share._reset()
bind()

local HERO = S.png(1200, 800, "hero", 3000)
local LOGO = S.png(64, 64, "logo")

S.use("A")
local hero = Images.put(HERO)
local logo = Images.put(LOGO)

local function doc_v1(): any
	return {
		version = "1.0",
		children = {
			{ id = "home", name = "Home", type = "frame", x = 0, y = 0, width = 390, height = 844,
				fill = { { type = "image", url = "media:" .. hero.key } },
				children = {
					{ id = "title", name = "Title", type = "text", content = "Hi", fontFamily = "Inter" },
					{ id = "cta", name = "CTA", type = "frame", width = 100, height = 40, fill = { { type = "image", url = "media:" .. logo.key } } },
				} },
			{ id = "settings", name = "Settings", type = "frame", x = 500, y = 0, width = 400, height = 800,
				children = { { id = "label", type = "text", content = "Toggle", fontFamily = "Brand Sans" } } },
		},
	}
end

local d = Designs.create("Checkout", doc_v1())
designs[d.did] = d
local DID = d.did

local ENTROPY = string.rep("ab12", 16)
local function http(method, path, o)
	o = o or {}
	clock += 1
	local r = Share.http({
		method = method, path = path, query = o.query, auth = o.auth, body = o.body and S.json.encode(o.body) or nil,
		entropy = ENTROPY .. string.format("%08x", clock), origin = "http://127.0.0.1:47011",
	})
	ok(r.headers["set-cookie"] == nil, "never a cookie")
	local data = nil
	if r.headers["content-type"] and string.find(r.headers["content-type"], "json", 1, true) and r.encoding == nil then
		data = S.json.decode(r.body)
	end
	return r.status, data, r
end

local SID: string = ""
local function api(name) return "/r/" .. SID .. "/api/" .. name end
local function exchange(token)
	local st, data = http("POST", api("exchange"), { body = { k = token } })
	return st, data and data.session
end
local function no_secret(token: string, what: string)
	for k, v in kv do
		ok(not string.find(v, token, 1, true) and not string.find(k, token, 1, true), what .. ": raw token stored under " .. k)
	end
end
local function last_event(action)
	for i = #events, 1, -1 do
		if events[i].ev.action == action then
			return events[i].ev
		end
	end
	return nil
end

-- ── tests ────────────────────────────────────────────────────────────────

test("tokens need OS entropy from the review server", function()
	raises(function()
		Share.link_create(DID, { kind = "anyone" })
	end, "review server", "unseeded")
	local st, data = http("GET", "/__ping")
	eq(st, 200, "ping")
	ok(data.seeded, "seeded by the ping's entropy")
	eq(Share.state(DID).server.running, true, "server seen")
	eq(Share.state(DID).server.origin, "http://127.0.0.1:47011", "origin recorded")
end)

test("dependency checklist: hashes, missing, remote, fonts, scripts, libraries", function()
	local doc = doc_v1()
	table.insert(doc.children, { id = "web", type = "frame", width = 10, height = 10, fill = { { type = "image", url = "https://example.com/a.png" } } })
	table.insert(doc.children, { id = "lost", type = "frame", width = 10, height = 10, fill = { { type = "image", url = "photos/lost.png" } } })
	table.insert(doc.children, { id = "code", type = "frame", width = 10, height = 10, [SavedNames.KEY] = { type = "script" }, scriptUri = "scripts/chart.js" })
	table.insert(doc.children, { id = "inst", type = "ref", ref = "Button" })
	local deps = Share.deps({ did = DID, doc = doc })
	local by = {}
	for _, r in deps.items do
		by[r.kind .. ":" .. r.ref] = r
	end
	local h = by["image:media:" .. hero.key]
	eq(h.status, "ok", "hero ok")
	eq(h.sha256, Images.sha256(Images.decode64(HERO)), "content hash over the bytes")
	eq(by["image:https://example.com/a.png"].status, "remote", "remote image")
	eq(by["image:photos/lost.png"].status, "missing", "missing image")
	eq(by["font:Inter"].status, "ok", "known font")
	eq(by["font:Brand Sans"].status, "fallback", "unknown font")
	eq(by["script:scripts/chart.js"].status, "inert", "script inert")
	eq(by["script:scripts/chart.js"].sha256, Images.sha256("console.log(1)"), "script hashed")
	eq(by["library:component:Button"].status, "missing", "missing library component")
	eq(deps.missing, 3, "three missing (remote, lost, component)")
	ok(kv["rs:h:" .. hero.key] ~= nil, "hash cached by image key")
end)

test("publish r1: explicit, frames reference scoped content hashes", function()
	local r = Share.publish(DID)
	eq(r.n, 1, "revision 1")
	eq(r.url, "http://127.0.0.1:47011/r/" .. r.sid, "same address for every revision")
	SID = r.sid
	local rev = S.json.decode(kv["rs:rev:" .. SID .. ":1"])
	local html = rev.frames.home
	ok(string.find(html, "zr-asset:" .. Images.sha256(Images.decode64(HERO)), 1, true), "hero placeholder")
	ok(not string.find(html, "media:", 1, true), "no local media url")
	ok(not string.find(string.lower(html), "<script", 1, true), "no scripts")
	ok(string.find(html, "body>div{padding:0!important", 1, true), "screen at its own origin")
	eq(Share.state(DID).share.latest, 1, "latest")
	eq(last_event("published").rev, 1, "published event")
end)

test("resumable publish: a failed upload retries from the first missing blob", function()
	local doc = doc_v1()
	local fresh = S.png(32, 32, "fresh-a")
	local fresh2 = S.png(16, 16, "fresh-b")
	local a, b = Images.put(fresh), Images.put(fresh2)
	table.insert(doc.children, { id = "more", type = "frame", width = 10, height = 10,
		fill = { { type = "image", url = "media:" .. a.key }, { type = "image", url = "media:" .. b.key } } })
	d.doc = doc
	d.version += 1
	puts = 0
	fail_put = 2 -- two new blobs, the first try fails at the first one
	local r1 = Share.publish(DID)
	ok(r1.error and string.find(r1.error, "disk full"), "failure reported")
	eq(Share.job(DID).state, "failed", "job failed")
	eq(Share.state(DID).share.latest, 1, "no partial revision visible")
	fail_put = 0
	local r2 = Share.publish(DID)
	eq(r2.n, 2, "retry published r2")
	eq(puts, 2, "only the missing blobs uploaded")
	eq(Share.job(DID).attempts, 2, "same job resumed")
	eq(Share.job(DID).text, nil, "frozen text dropped after success")
end)

local ANY, ANY_TOKEN = nil, nil
test("links: hash-only token, shown once; anyone links never get live or edit", function()
	local r = Share.link_create(DID, { kind = "anyone", rights = { comment = true, edit = true, live = true } })
	ok(string.match(r.token, "^%x+$") and #r.token == 32, "128-bit token")
	ok(string.find(r.url, "#k=" .. r.token, 1, true), "token in the fragment")
	eq(r.link.rights.edit, false, "no edit on anyone")
	eq(r.link.rights.live, false, "no live on anyone")
	no_secret(r.token, "link")
	for _, l in Share.state(DID).share.links do
		ok(l.hash == nil and l.token == nil, "state exposes no hash")
	end
	ANY, ANY_TOKEN = r.link.id, r.token
end)

local SESSION = nil
test("browser: shell has no data, exchange, state, frame, asset", function()
	local st, _, raw = http("GET", "/r/" .. SID)
	eq(st, 200, "shell")
	ok(string.find(raw.headers["content-security-policy"], "frame-ancestors 'none'", 1, true), "csp")
	ok(not string.find(raw.body, SID .. "\"", 1, true), "no share data in shell")
	st = http("GET", api("state"))
	eq(st, 401, "state needs a session")
	st = exchange(string.rep("0", 32))
	eq(st, 403, "wrong key")
	local s
	st, s = exchange(ANY_TOKEN)
	eq(st, 200, "exchange")
	SESSION = s
	no_secret(s, "session")
	local data
	st, data = http("GET", api("state"), { auth = s })
	eq(st, 200, "state")
	eq(data.rev, 2, "latest revision")
	eq(data.readOnly, true, "read-only snapshot")
	eq(data.rights.download, false, "no download")
	ok(string.match(data.session, "^s%x+$"), "non-secret session id")
	ok(data.session ~= s, "session id is not the bearer")
	st, data = http("GET", api("frame"), { auth = s, query = "rev=2&screen=home" })
	eq(st, 200, "frame")
	local h = Images.sha256(Images.decode64(HERO))
	local r
	st, _, r = http("GET", api("asset"), { auth = s, query = "h=" .. h })
	eq(st, 200, "asset")
	eq(r.encoding, "base64", "base64 body")
	eq(r.headers["content-type"], "image/png", "mime")
	st = http("GET", api("asset"), { auth = s, query = "h=" .. string.rep("f", 64) })
	eq(st, 404, "hash outside the share")
	st = http("GET", api("download"), { auth = s, query = "rev=2" })
	eq(st, 403, "download right is separate")
end)

test("rights change on an existing session at its next request", function()
	Share.link_update(DID, ANY, { rights = { comment = true, download = true } })
	local st, _, r = http("GET", api("download"), { auth = SESSION, query = "rev=1" })
	eq(st, 200, "upgrade applies at once")
	ok(string.find(r.headers["content-disposition"], "r1.zdesign", 1, true), "file name")
	local ev = last_event("rights")
	eq(#ev.sessions, 1, "event lists the session")
	Share.link_update(DID, ANY, { rights = { comment = false, download = false } })
	ok(last_event("rights").lower, "downgrade flagged")
	st = http("GET", api("download"), { auth = SESSION, query = "rev=1" })
	eq(st, 403, "download downgrade")
	st = http("POST", api("comment"), { auth = SESSION, body = { rev = 2, screen = "home", x = 0.5, y = 0.5, text = "hi" } })
	eq(st, 403, "comment downgrade")
	Share.undo(DID)
	st = http("GET", api("download"), { auth = SESSION, query = "rev=1" })
	eq(st, 200, "undo restores the previous rights")
	Share.undo(DID)
	st = http("GET", api("download"), { auth = SESSION, query = "rev=1" })
	eq(st, 403, "second undo back to no download")
end)

test("guest comments are design pins; Lab replies and resolutions return", function()
	Share.link_update(DID, ANY, { rights = { comment = true } })
	local st, data = http("POST", api("comment"), { auth = SESSION, body = { rev = 2, screen = "home", x = 0.25, y = 0.5, text = "Bigger CTA" } })
	eq(st, 428, "identity first")
	st, data = http("POST", api("identity"), { auth = SESSION, body = { name = "Ana", email = "ana@example.org" } })
	eq(st, 200, "identity")
	ok(string.find(data.identity.label, "unverified", 1, true), "self-declared is unverified")
	st, data = http("POST", api("comment"), { auth = SESSION, body = { rev = 2, screen = "home", x = 0.25, y = 0.5, text = "Bigger CTA" } })
	eq(st, 200, "comment")
	local pin = nil
	for _, t in Comments.list(DID) do
		if t.id == data.thread then
			pin = t
		end
	end
	ok(pin, "pin in the design")
	eq(pin.screen, "home", "screen")
	eq(pin.x, 0.25 * 390, "x in screen points")
	eq(pin.y, 0.5 * 844, "y in screen points")
	ok(string.match(pin.author, "^Ana %(guest %x%x%x%x%x%x, unverified%)$"), "author label: name, opaque tag, unverified: " .. pin.author)
	ok(not string.find(pin.author, "@", 1, true), "no email in the author")
	Comments.run(DID, { action = "reply", id = pin.id, text = "Done in r3" }, { author = "You" })
	st, data = http("GET", api("state"), { auth = SESSION })
	local t = data.threads[1]
	eq(t.replies[1].author, "Owner", "owner reply on the web")
	eq(t.rev, 2, "pin tagged with its revision")
	eq(t.x, 0.25, "normalized back")
	ok(t.chat == nil, "no chat ids leak")
	st = http("POST", api("comment"), { auth = SESSION, body = { thread = pin.id, rev = 2, action = "resolve" } })
	eq(st, 200, "resolve from web")
	eq(Comments.list(DID)[1].resolved, true, "resolved in design")
	Comments.run(DID, { action = "reopen", id = pin.id }, { author = "You" })
	st, data = http("GET", api("state"), { auth = SESSION })
	eq(data.threads[1].resolved, false, "reopened in Lab shows on web")
	st = http("POST", api("comment"), { auth = SESSION, body = { thread = "c-not-there", text = "x" } })
	eq(st, 404, "unknown thread")
end)

test("internal threads never reach a review link; an unreadable flag hides every thread", function()
	local internal: { [string]: boolean } = {}
	local mode = "ok"
	Comments.internal_ids = function(did)
		assert(did == DID, "asked for this Design")
		if mode == "error" then
			error("db: disk I/O error")
		elseif mode == "string" then
			return "c1" :: any
		elseif mode == "bad value" then
			return { [next(internal) or "x"] = "yes" } :: any
		end
		return internal
	end
	local team = Comments.run(DID, { action = "add", screen = "home", x = 10, y = 10, text = "Team only: pricing TBD" }, { author = "You" })
	Comments.run(DID, { action = "reply", id = team.id, text = "Legal says wait" }, { author = "Agent" })
	local function listed(q: string?): ({ string }, string, any)
		local _, data = http("GET", api("state"), { auth = SESSION, query = q })
		local ids = {}
		for _, t in data.threads do
			table.insert(ids, t.id)
		end
		return ids, S.json.encode(data), data
	end
	local function secret_free(raw: string, what: string)
		ok(not string.find(raw, "pricing TBD", 1, true) and not string.find(raw, "Legal says", 1, true) and not string.find(raw, team.id, 1, true), what .. ": no id or text of it or its replies")
	end
	local ids = listed()
	ok(table.find(ids, team.id), "shared by default")
	-- a page opened while shared, then the Lab marks it internal: the next poll drops it
	internal[team.id] = true
	local ids2, raw, data = listed()
	ok(not table.find(ids2, team.id), "internal thread left out")
	ok(#ids2 == #ids - 1, "and only it: the count drops with it")
	secret_free(raw, "state")
	ok(data.commentsOff == nil, "comments still on")
	-- the older revision's view, and every revision listed
	for _, r in data.revisions do
		local _, raw_r = listed("rev=" .. r.n)
		secret_free(raw_r, "revision " .. r.n)
	end
	-- the stale page still holds the id: every write by id is refused
	eq((http("POST", api("comment"), { auth = SESSION, body = { thread = team.id, text = "what is it?" } })), 404, "guest reply: no such thread")
	eq((http("POST", api("comment"), { auth = SESSION, body = { thread = team.id, action = "resolve" } })), 404, "guest resolve: no such thread")
	eq((http("POST", api("comment"), { auth = SESSION, body = { thread = team.id, action = "reopen" } })), 404, "guest reopen: no such thread")
	local row = nil
	for _, t in Comments.list(DID) do
		if t.id == team.id then
			row = t
		end
	end
	eq(#row.replies, 1, "nothing added to it")
	eq(row.resolved, false, "not resolved by the guest")
	-- downloads are the frozen document, which never carries comments
	Share.link_update(DID, ANY, { rights = { comment = true, download = true } })
	for _, r in data.revisions do
		local st, _, res = http("GET", api("download"), { auth = SESSION, query = "rev=" .. r.n })
		eq(st, 200, "download r" .. r.n)
		secret_free(res.body, "download r" .. r.n)
	end
	Share.link_update(DID, ANY, { rights = { comment = true } })
	-- the owner's events name the thread only for the owner's Lab; frames carry no comments
	for _, r in data.revisions do
		for _, sc in data.screens do
			local _, f = http("GET", api("frame"), { auth = SESSION, query = "rev=" .. r.n .. "&screen=" .. sc.id })
			secret_free(S.json.encode(f or {}), "frame")
		end
	end
	-- the flag can't be read: closed, not open
	for _, m in { "error", "string", "bad value", "absent" } do
		mode = m
		if m == "absent" then
			Comments.internal_ids = nil
		end
		local ids3, raw3, d3 = listed()
		eq(#ids3, 0, m .. ": no threads at all")
		secret_free(raw3, m)
		eq(d3.commentsOff, true, m .. ": the page is told comments are off")
		eq((http("POST", api("comment"), { auth = SESSION, body = { thread = ids[1], text = "x" } })), 404, m .. ": no replies either")
		eq((http("POST", api("comment"), { auth = SESSION, body = { thread = ids[1], action = "reopen" } })), 404, m .. ": no reopen")
		eq((http("POST", api("comment"), { auth = SESSION, body = { rev = d3.latest, screen = "home", x = 0.5, y = 0.5, text = "new" } })), 503, m .. ": no new pins")
	end
	Comments.internal_ids = none_internal
	ok(table.find((listed()), team.id), "shared again once the Lab clears the flag")
	Comments.run(DID, { action = "delete", id = team.id }, { author = "You" })
end)

test("guests with one name stay apart: opaque per-share tags, never an email", function()
	local other = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local _, s2 = exchange(other.token)
	eq((http("POST", api("identity"), { auth = s2, body = { name = "Ana", email = "other-ana@example.org" } })), 200, "second Ana")
	local _, me = http("GET", api("state"), { auth = SESSION })
	local _, d2 = http("GET", api("state"), { auth = s2 })
	local a, b = me.identity.author, d2.identity.author
	ok(a and b and a ~= b, "different authors for the same name: " .. tostring(a) .. " / " .. tostring(b))
	ok(not string.find(a .. b, "@", 1, true), "no email in public labels")
	ok(not string.find(a, SESSION, 1, true) and not string.find(b, s2, 1, true), "tags aren't from the token")
	ok(not string.find(a, me.session, 1, true), "tags aren't the session id")
	local _, again = http("GET", api("state"), { auth = SESSION })
	eq(again.identity.author, a, "stable across requests")
	local st, r = http("POST", api("comment"), { auth = s2, body = { rev = me.latest, screen = "home", x = 0.1, y = 0.1, text = "Second Ana here" } })
	eq(st, 200, "second Ana comments")
	-- (her pin stays with her link: another session on it sees the tagged label)
	local _, s3 = exchange(other.token)
	local _, view = http("GET", api("state"), { auth = s3 })
	local seen = nil
	for _, t in view.threads do
		if t.id == r.thread then
			seen = t
		end
		ok(not string.find(t.author or "", "@", 1, true), "no email in any author")
	end
	eq(seen.author, b, "others on her link see the tagged label")
	local _, first = http("GET", api("state"), { auth = SESSION })
	for _, t in first.threads do
		ok(t.id ~= r.thread, "the first Ana's link doesn't list the second Ana's pin")
	end
	-- an invite holder: tagged per invite (each session the same), no email to others
	local inv = Share.link_create(DID, { kind = "invite", email = "cy@example.org", rights = { comment = true } })
	local _, i1 = exchange(inv.token)
	local _, i2 = exchange(inv.token)
	local _, v1 = http("GET", api("state"), { auth = i1 })
	local _, v2 = http("GET", api("state"), { auth = i2 })
	eq(v1.identity.author, v2.identity.author, "one invite, one tag")
	ok(string.find(v1.identity.author, "unverified", 1, true) and not string.find(v1.identity.author, "@", 1, true), "invited: unverified, no email: " .. v1.identity.author)
	ok(string.find(v1.identity.label, "cy@example.org", 1, true), "the holder still sees which address the invite was for")
	-- older guest authors ("<email> (invited)", "(guest, unverified)") have no audience
	-- record: never shown to any link, whatever their case
	local olds = {}
	for _, a in { "Bo <bo@example.org> (invited)", "Cy (guest, unverified)", "DEE (GUEST, UNVERIFIED)", "eve@example.org (Invited)" } do
		table.insert(olds, Comments.run(DID, { action = "add", screen = "home", x = 5, y = 5, text = "legacy " .. a }, { author = a }))
	end
	local _, lv, lres = http("GET", api("state"), { auth = SESSION })
	for _, o in olds do
		for _, t in lv.threads do
			ok(t.id ~= o.id, "legacy guest row hidden: " .. o.id)
		end
		Comments.run(DID, { action = "delete", id = o.id }, { author = "You" })
	end
	ok(not string.find(lres.body, "legacy", 1, true) and not string.find(lres.body, "bo@example.org", 1, true) and not string.find(lres.body, "eve@example.org", 1, true), "no legacy text or email")
	-- the longest name still ends with the mark, within a .zreview label (120 bytes)
	local long = string.rep("\u{e9}", 200)
	eq((http("POST", api("identity"), { auth = s2, body = { name = long } })), 200, "a very long name")
	local _, lg = http("GET", api("state"), { auth = s2 })
	local la = lg.identity.author
	ok(#la <= Share._author_max and utf8.len(la) ~= nil, "author fits " .. Share._author_max .. " bytes, whole characters: " .. #la)
	ok(string.sub(la, -#"unverified)") == "unverified)", "and ends with the mark: " .. la)
	eq((http("POST", api("identity"), { auth = s2, body = { name = "Ana", email = "other-ana@example.org" } })), 200, "back to Ana")
	Comments.run(DID, { action = "delete", id = r.thread }, { author = "You" })
	Share.link_revoke(DID, inv.link.id)
	Share.link_revoke(DID, other.link.id)
end)

-- ── guest audiences: a guest's comments stay with where they were written ──

local function view(s: string, q: string?): (number, any, string)
	local st, data, r = http("GET", api("state"), { auth = s, query = q })
	return st, data, r.body
end
local function listed_in(data: any, id: string): any
	for _, t in (data and data.threads) or {} do
		if t.id == id then
			return t
		end
	end
	return nil
end
local function count(s: string): number
	local _, data = view(s)
	return #data.threads
end
local function row_of(id: string): any
	for _, t in Comments.list(DID) do
		if t.id == id then
			return t
		end
	end
	return nil
end
local function by_text(text: string): any
	for _, t in Comments.list(DID) do
		if t.text == text then
			return t
		end
	end
	return nil
end
local function named(s: string)
	eq((http("POST", api("identity"), { auth = s, body = { name = "Ana" } })), 200, "a name")
end
-- every write by id is refused as missing
local function no_writes(s: string, id: string, what: string)
	-- (named first: a nameless session is asked for a name before any lookup)
	http("POST", api("identity"), { auth = s, body = { name = "Probe" } })
	eq((http("POST", api("comment"), { auth = s, body = { thread = id, text = "peek" } })), 404, what .. ": reply")
	eq((http("POST", api("comment"), { auth = s, body = { thread = id, action = "resolve" } })), 404, what .. ": resolve")
	eq((http("POST", api("comment"), { auth = s, body = { thread = id, action = "reopen" } })), 404, what .. ": reopen")
end
local function unseen(s: string, id: string, text: string, what: string, q: string?)
	local _, data, raw = view(s, q)
	ok(not listed_in(data, id), what .. ": not listed")
	ok(not string.find(raw, text, 1, true) and not string.find(raw, id, 1, true), what .. ": no text or id in the reply")
end

test("guest comments stay with the link (and its generation) or invite they came from", function()
	local L1 = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local L2 = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local IV = Share.link_create(DID, { kind = "invite", email = "iv@example.org", rights = { comment = true } })
	local _, a1 = exchange(L1.token)
	local _, a2 = exchange(L1.token)
	local _, b = exchange(L2.token)
	local _, i = exchange(IV.token)
	named(a1)
	named(a2)
	named(b)
	-- a2: a second session on a1's link (positive control); b, the invite and
	-- the first link are other audiences (negative controls)
	local who = { a1 = a1, a2 = a2, b = b, i = i, first = SESSION }
	local function counts(): any
		local c = {}
		for k, s in who do
			c[k] = count(s)
		end
		return c
	end
	local c0 = counts()
	local lab = Comments.run(DID, { action = "add", screen = "home", x = 20, y = 20, text = "Lab note for all" }, { author = "You" })
	local c1 = counts()
	for k in who do
		eq(c1[k], c0[k] + 1, k .. ": the Lab's shared thread is listed")
	end
	local st, pin = http("POST", api("comment"), { auth = a1, body = { rev = 2, screen = "home", x = 0.3, y = 0.3, text = "L1 secret pin" } })
	eq(st, 200, "a1 pins")
	local c2 = counts()
	eq(c2.a1, c1.a1 + 1, "a1 sees its pin")
	eq(c2.a2, c1.a2 + 1, "a second session on the same link sees it")
	for _, k in { "b", "i", "first" } do
		eq(c2[k], c1[k], k .. ": count unchanged")
		unseen(who[k], pin.thread, "L1 secret", k)
		no_writes(who[k], pin.thread, k)
	end
	eq((http("POST", api("comment"), { auth = a2, body = { thread = pin.thread, rev = 2, text = "Same link, agreed" } })), 200, "a2 replies")
	local _, d1 = view(a1)
	eq(#listed_in(d1, pin.thread).replies, 1, "a1 sees a2's reply")
	eq(listed_in(d1, pin.thread).rev, 2, "tagged with its revision")
	-- guest replies on the Lab's shared thread stay with their audience
	eq((http("POST", api("comment"), { auth = a1, body = { thread = lab.id, text = "L1 says yes", rev = 2 } })), 200, "L1 replies on the Lab thread")
	eq((http("POST", api("comment"), { auth = b, body = { thread = lab.id, rev = 2, text = "L2 says no" } })), 200, "L2 replies on the Lab thread")
	Comments.run(DID, { action = "reply", id = lab.id, text = "Owner answers all" }, { author = "You" })
	local function lab_replies(s: string): string
		local _, d = view(s)
		local out = {}
		for _, r in listed_in(d, lab.id).replies do
			table.insert(out, r.text)
		end
		return table.concat(out, "|")
	end
	eq(lab_replies(a1), "L1 says yes|Owner answers all", "L1 sees its reply and the owner's")
	eq(lab_replies(a2), "L1 says yes|Owner answers all", "so does a second session on L1")
	eq(lab_replies(b), "L2 says no|Owner answers all", "L2 sees only its own")
	eq(lab_replies(i), "Owner answers all", "the invite sees neither guest's reply")
	eq(lab_replies(SESSION), "Owner answers all", "nor does the first link")
	eq(#row_of(lab.id).replies, 3, "the Lab has every reply")
	-- the invite's own pin
	local _, ip = http("POST", api("comment"), { auth = i, body = { rev = 2, screen = "settings", x = 0.5, y = 0.5, text = "Invite pin" } })
	local _, di = view(i)
	ok(listed_in(di, ip.thread), "the invite sees its pin")
	unseen(a1, ip.thread, "Invite pin", "L1")
	-- the page is told who sees what a guest writes
	eq(d1.audience, "link", "a link audience")
	eq(di.audience, "invite", "an invite audience")
	-- rotation: the new generation starts clean; the Lab thread stays
	local R = Share.link_rotate(DID, L1.link.id)
	eq((view(a1)), 401, "the old L1 session ends")
	local _, a3 = exchange(R.token)
	unseen(a3, pin.thread, "L1 secret", "rotated L1")
	ok(listed_in(select(2, view(a3)), lab.id), "the Lab thread is still listed")
	eq(lab_replies(a3), "Owner answers all", "the old generation's replies aren't")
	no_writes(a3, pin.thread, "rotated L1")
	-- revoke the invite, then undo: the same invite (same generation) is authorized again
	Share.link_revoke(DID, IV.link.id)
	eq((view(i)), 401, "revoked")
	Share.undo(DID)
	local _, i2 = exchange(IV.token)
	ok(listed_in(select(2, view(i2)), ip.thread), "back with the invite, which is still authorized")
	for _, id in { lab.id, pin.thread, ip.thread } do
		Comments.run(DID, { action = "delete", id = id }, { author = "You" })
	end
	for _, l in { L1, L2, IV } do
		Share.link_revoke(DID, l.link.id)
	end
end)

test("withdrawing the origin revision hides guest comments everywhere; undo restores them only while authorized", function()
	local L = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local _, g1 = exchange(L.token)
	local _, g2 = exchange(L.token)
	named(g1)
	local lab = Comments.run(DID, { action = "add", screen = "home", x = 40, y = 40, text = "Lab thread on home" }, { author = "You" })
	local _, p = http("POST", api("comment"), { auth = g1, body = { rev = 2, screen = "home", x = 0.6, y = 0.6, text = "Withdraw me" } })
	eq((http("POST", api("comment"), { auth = g1, body = { thread = lab.id, rev = 2, text = "Reply from r2" } })), 200, "a guest reply on r2")
	-- another link with nothing of its own (the first link has its own r2 pin)
	local O = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local _, o = exchange(O.token)
	local before = { g1 = count(g1), g2 = count(g2), other = count(o) }
	Share.withdraw(DID, 2)
	-- r1 still shows the home screen: the pin and the reply must not move there
	for k, s in { g1 = g1, g2 = g2 } do
		unseen(s, p.thread, "Withdraw me", k .. " after withdrawal")
		unseen(s, p.thread, "Withdraw me", k .. " on r1", "rev=1")
		eq(count(s), before[k] - 1, k .. ": the count drops by one")
		local _, d, raw = view(s)
		eq(#listed_in(d, lab.id).replies, 0, k .. ": the r2 reply is hidden on the Lab thread")
		ok(not string.find(raw, "Reply from r2", 1, true), k .. ": no reply text")
		no_writes(s, p.thread, k .. " after withdrawal")
	end
	eq(count(o), before.other, "another link: unchanged")
	eq((http("POST", api("comment"), { auth = g1, body = { rev = 2, screen = "home", x = 0.1, y = 0.1, text = "late" } })), 409, "no pin on a withdrawn revision")
	Share.undo(DID)
	ok(listed_in(select(2, view(g2)), p.thread), "undo: back for the same link")
	eq(#listed_in(select(2, view(g1)), lab.id).replies, 1, "undo: the reply too")
	-- withdrawn, the link rotated, then the withdrawal undone: the new generation isn't the audience
	Share.withdraw(DID, 2)
	local R = Share.link_rotate(DID, L.link.id)
	Share.undo(DID)
	local _, g3 = exchange(R.token)
	unseen(g3, p.thread, "Withdraw me", "rotated while withdrawn")
	no_writes(g3, p.thread, "rotated while withdrawn")
	-- withdrawn, the link revoked, both undone: the same link is authorized again
	local L4 = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local _, h1 = exchange(L4.token)
	named(h1)
	local _, q = http("POST", api("comment"), { auth = h1, body = { rev = 2, screen = "home", x = 0.7, y = 0.2, text = "Revoked then back" } })
	Share.withdraw(DID, 2)
	Share.link_revoke(DID, L4.link.id)
	Share.undo(DID)
	local _, h2 = exchange(L4.token)
	unseen(h2, q.thread, "Revoked then back", "link back, revision still withdrawn")
	Share.undo(DID)
	ok(listed_in(select(2, view(h2)), q.thread), "both undone: shown again")
	for _, id in { lab.id, p.thread, q.thread } do
		Comments.run(DID, { action = "delete", id = id }, { author = "You" })
	end
	Share.link_revoke(DID, R.link.id)
	Share.link_revoke(DID, L4.link.id)
	Share.link_revoke(DID, O.link.id)
end)

test("a reply or resolution is bound to the revision its page shows: no fallback, stale pages refused", function()
	local L = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local _, g = exchange(L.token)
	named(g)
	local lab = Comments.run(DID, { action = "add", screen = "home", x = 33, y = 33, text = "Lab thread on r1 and r2" }, { author = "You" })
	-- control: the same live screen on two revisions, both pages list the thread
	local _, v1 = view(g, "rev=1")
	local _, v2 = view(g)
	eq(v1.rev, 1, "an r1 page")
	eq(v2.rev, 2, "an r2 page")
	ok(listed_in(v1, lab.id) and listed_in(v2, lab.id), "listed on both")
	local function texts(s: string, q: string?): string
		local _, d = view(s, q)
		local out = {}
		for _, r in listed_in(d, lab.id).replies do
			table.insert(out, r.text)
		end
		return table.concat(out, "|")
	end
	-- the payload pages sent before this change (no revision) is refused, nothing written
	local st, e = http("POST", api("comment"), { auth = g, body = { thread = lab.id, text = "Reply from an old page" } })
	eq(st, 409, "no revision: refused, not guessed")
	eq(e.error, "reload", "the page is asked to reload")
	eq((http("POST", api("comment"), { auth = g, body = { thread = lab.id, action = "resolve" } })), 409, "resolve without a revision")
	eq((http("POST", api("comment"), { auth = g, body = { thread = lab.id, action = "reopen" } })), 409, "reopen without a revision")
	eq((http("POST", api("comment"), { auth = g, body = { thread = lab.id, rev = "x", text = "?" } })), 409, "a revision that isn't a number")
	eq((http("POST", api("comment"), { auth = g, body = { thread = lab.id, rev = 99, text = "?" } })), 410, "an unknown revision")
	eq(#row_of(lab.id).replies, 0, "nothing written")
	eq(row_of(lab.id).resolved, false, "not resolved")
	-- each page's reply goes with the revision it shows
	eq((http("POST", api("comment"), { auth = g, body = { thread = lab.id, rev = 1, text = "Composed on r1" } })), 200, "from the r1 page")
	eq((http("POST", api("comment"), { auth = g, body = { thread = lab.id, rev = 2, text = "Composed on r2" } })), 200, "from the r2 page")
	eq(texts(g), "Composed on r1|Composed on r2", "both listed while both revisions are live")
	-- withdraw r1: its reply leaves with it although r2 shows the thread
	Share.withdraw(DID, 1)
	eq(texts(g), "Composed on r2", "the r1 reply left with r1")
	local _, _, raw = view(g)
	ok(not string.find(raw, "Composed on r1", 1, true), "no text of it")
	-- the withdrawn page is stale: every write naming r1 is refused
	eq((http("POST", api("comment"), { auth = g, body = { thread = lab.id, rev = 1, text = "still here?" } })), 410, "reply from the withdrawn page")
	eq((http("POST", api("comment"), { auth = g, body = { thread = lab.id, rev = 1, action = "resolve" } })), 410, "resolve from the withdrawn page")
	eq((http("POST", api("comment"), { auth = g, body = { thread = lab.id, rev = 1, action = "reopen" } })), 410, "reopen from the withdrawn page")
	eq(#row_of(lab.id).replies, 2, "nothing written")
	eq(row_of(lab.id).resolved, false, "not resolved")
	-- undo: the reply returns with r1
	Share.undo(DID)
	eq(texts(g), "Composed on r1|Composed on r2", "undo: back")
	eq((http("POST", api("comment"), { auth = g, body = { thread = lab.id, rev = 2, action = "resolve" } })), 403, "a live page, but a Lab thread: the owner resolves it")
	eq(row_of(lab.id).resolved, false, "still open")
	Comments.run(DID, { action = "delete", id = lab.id }, { author = "You" })
	Share.link_revoke(DID, L.link.id)
end)

test("a Lab thread is resolved and reopened only in the Lab; guests reply, and resolve their own audience's threads", function()
	local L1 = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local L2 = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local _, a = exchange(L1.token)
	local _, b = exchange(L2.token)
	named(a)
	named(b)
	-- one screen, two links: a Lab thread both see, and each link's own pin
	local lab = Comments.run(DID, { action = "add", screen = "home", x = 44, y = 44, text = "Lab thread to resolve" }, { author = "You" })
	local _, pa = http("POST", api("comment"), { auth = a, body = { rev = 2, screen = "home", x = 0.15, y = 0.15, text = "L1 own pin" } })
	local _, pb = http("POST", api("comment"), { auth = b, body = { rev = 2, screen = "home", x = 0.85, y = 0.15, text = "L2 own pin" } })
	local function own_flag(s: string, id: string): any
		local t = listed_in(select(2, view(s)), id)
		return t and t.own
	end
	eq(own_flag(a, lab.id), nil, "a Lab thread isn't the guest's own (no resolve button)")
	eq(own_flag(b, lab.id), nil, "nor on the other link")
	eq(own_flag(a, pa.thread), true, "the link's own pin is")
	eq(own_flag(b, pb.thread), true, "on each link")
	-- direct requests (not the page) from both links: refused, nothing changes; replies still work
	for nm, s in { L1 = a, L2 = b } do
		eq((http("POST", api("comment"), { auth = s, body = { thread = lab.id, rev = 2, action = "resolve" } })), 403, nm .. ": resolve a Lab thread")
		eq((http("POST", api("comment"), { auth = s, body = { thread = lab.id, rev = 2, action = "reopen" } })), 403, nm .. ": reopen a Lab thread")
		eq((http("POST", api("comment"), { auth = s, body = { thread = lab.id, rev = 2, text = nm .. " replies" } })), 200, nm .. ": replies with comment rights")
	end
	eq(row_of(lab.id).resolved, false, "not resolved by any guest")
	-- the earlier checks come first, unchanged
	eq((http("POST", api("comment"), { auth = a, body = { thread = lab.id, action = "resolve" } })), 409, "no revision: 409")
	eq((http("POST", api("comment"), { auth = a, body = { thread = lab.id, rev = 99, action = "resolve" } })), 410, "unknown revision: 410")
	eq((http("POST", api("comment"), { auth = b, body = { thread = pa.thread, rev = 2, action = "resolve" } })), 404, "another link's pin: 404")
	-- own audience: resolve and reopen as before
	eq((http("POST", api("comment"), { auth = a, body = { thread = pa.thread, rev = 2, action = "resolve" } })), 200, "L1 resolves its own pin")
	eq(row_of(pa.thread).resolved, true, "resolved")
	eq((http("POST", api("comment"), { auth = a, body = { thread = pa.thread, rev = 2, action = "reopen" } })), 200, "and reopens it")
	-- withdrawal and undo: a withdrawn page is 410 first; live pages still 403 on the Lab thread
	Share.withdraw(DID, 1)
	eq((http("POST", api("comment"), { auth = a, body = { thread = lab.id, rev = 1, action = "resolve" } })), 410, "from the withdrawn r1 page: 410")
	eq((http("POST", api("comment"), { auth = a, body = { thread = lab.id, rev = 2, action = "resolve" } })), 403, "from r2 while r1 is withdrawn: 403")
	Share.undo(DID)
	eq((http("POST", api("comment"), { auth = b, body = { thread = lab.id, rev = 1, action = "resolve" } })), 403, "undo: the r1 page is live again, still 403")
	eq(row_of(lab.id).resolved, false, "still open")
	-- the owner resolves in the Lab: both links see it; reopens: both see that
	Comments.run(DID, { action = "resolve", id = lab.id }, { author = "You" })
	ok(listed_in(select(2, view(a)), lab.id).resolved and listed_in(select(2, view(b)), lab.id).resolved, "the owner's resolution reaches both links")
	Comments.run(DID, { action = "reopen", id = lab.id }, { author = "You" })
	ok(not listed_in(select(2, view(a)), lab.id).resolved and not listed_in(select(2, view(b)), lab.id).resolved, "and the owner's reopen")
	for _, id in { lab.id, pa.thread, pb.thread } do
		Comments.run(DID, { action = "delete", id = id }, { author = "You" })
	end
	Share.link_revoke(DID, L1.link.id)
	Share.link_revoke(DID, L2.link.id)
end)

test("an interrupted guest write, legacy pins and unreadable records never turn public, also after a restart", function()
	local L = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local _, g1 = exchange(L.token)
	local _, g2 = exchange(L.token)
	named(g1)
	local lab = Comments.run(DID, { action = "add", screen = "home", x = 50, y = 50, text = "Lab thread kept" }, { author = "You" })
	-- the comment row lands, its origin record doesn't
	fail_set.n, fail_set.prefix = 1, "rs:origin:"
	eq((http("POST", api("comment"), { auth = g1, body = { rev = 2, screen = "home", x = 0.4, y = 0.4, text = "Cut off pin" } })), 500, "the write fails")
	eq(fail_set.n, 0, "the injected fault fired")
	local cut = by_text("Cut off pin")
	ok(cut, "the comment row was written before the record")
	fail_set.n = 1
	eq((http("POST", api("comment"), { auth = g1, body = { thread = lab.id, rev = 2, text = "Cut off reply" } })), 500, "a reply cut off the same way")
	eq(fail_set.n, 0, "fired again")
	eq(#row_of(lab.id).replies, 1, "the reply row was written")
	local function closed(what: string)
		for k, s in { g1 = g1, g2 = g2, first = SESSION } do
			unseen(s, cut.id, "Cut off pin", what .. " " .. k)
			local _, d, raw = view(s)
			eq(#listed_in(d, lab.id).replies, 0, what .. " " .. k .. ": the cut-off reply is hidden")
			ok(not string.find(raw, "Cut off reply", 1, true), what .. " " .. k .. ": no reply text")
			no_writes(s, cut.id, what .. " " .. k)
		end
	end
	closed("before restart")
	Share._reset()
	bind()
	closed("after restart")
	ok(row_of(cut.id), "the owner keeps it in the Lab")
	-- legacy rs:pins entries (a revision number, no audience) and guest rows without a record
	local legacy = Comments.run(DID, { action = "add", screen = "home", x = 60, y = 60, text = "Legacy numeric pin" }, { author = "Old Name" })
	local orphan = Comments.run(DID, { action = "add", screen = "home", x = 70, y = 70, text = "Orphan guest pin" }, { author = "Bo (guest 0a0b0c, unverified)" })
	kv["rs:pins:" .. SID] = S.json.encode({ [legacy.id] = 2 })
	for k, s in { g1 = g1, g2 = g2, first = SESSION } do
		unseen(s, legacy.id, "Legacy numeric", k .. ": legacy pin")
		unseen(s, orphan.id, "Orphan guest", k .. ": guest row without a record")
		no_writes(s, legacy.id, k .. ": legacy pin")
		no_writes(s, orphan.id, k .. ": orphan")
		ok(listed_in(select(2, view(s)), lab.id), k .. ": the Lab thread stays")
	end
	-- a malformed record hides its row
	local _, good = http("POST", api("comment"), { auth = g1, body = { rev = 2, screen = "home", x = 0.8, y = 0.8, text = "Recorded pin" } })
	ok(listed_in(select(2, view(g2)), good.thread), "recorded: shown to its link")
	local saved = kv["rs:origin:" .. SID]
	for _, bad in { { rev = "2" }, { kind = "anyone" }, { gen = "1" }, { id = 5 }, { rev = 99 } } do
		local map = S.json.decode(saved)
		for f, v in bad do
			map[good.thread][f] = v
		end
		kv["rs:origin:" .. SID] = S.json.encode(map)
		unseen(g2, good.thread, "Recorded pin", "malformed " .. S.json.encode(bad))
	end
	kv["rs:origin:" .. SID] = saved
	-- a record store that can't be read: no thread at all, no writes
	for _, m in { "raises", "not a map" } do
		if m == "raises" then
			fail_get["rs:origin:" .. SID] = true
		else
			kv["rs:origin:" .. SID] = S.json.encode("oops")
		end
		local _, d = view(g1)
		eq(#d.threads, 0, m .. ": no thread at all")
		eq(d.commentsOff, true, m .. ": the page is told comments are off")
		eq((http("POST", api("comment"), { auth = g1, body = { thread = lab.id, text = "x" } })), 404, m .. ": no reply")
		eq((http("POST", api("comment"), { auth = g1, body = { rev = 2, screen = "home", x = 0.5, y = 0.5, text = "x" } })), 503, m .. ": no new pin")
		fail_get["rs:origin:" .. SID] = nil
		kv["rs:origin:" .. SID] = saved
	end
	kv["rs:pins:" .. SID] = S.json.encode("not a map")
	eq(select(2, view(g1)).commentsOff, true, "an unreadable legacy map closes too")
	kv["rs:pins:" .. SID] = nil
	ok(listed_in(select(2, view(g2)), good.thread), "readable again: shown")
	no_secret(L.token, "origin records")
	ok(not string.find(saved, "@", 1, true) and not string.find(saved, g1, 1, true), "no email or session token in the records")
	for _, id in { lab.id, cut.id, legacy.id, orphan.id, good.thread } do
		Comments.run(DID, { action = "delete", id = id }, { author = "You" })
	end
	Share.link_revoke(DID, L.link.id)
end)

test("fresh authorization inside the design's write lock", function()
	exclusive_hook = function()
		Share.link_update(DID, ANY, { rights = { comment = false } })
	end
	local st = http("POST", api("comment"), { auth = SESSION, body = { rev = 2, screen = "home", x = 0.1, y = 0.1, text = "race" } })
	eq(st, 403, "downgrade between check and write is caught")
	Share.link_update(DID, ANY, { rights = { comment = true } })
end)

test("stale and withdrawn revisions, including assets only in old revisions", function()
	-- r3 drops the hero picture
	local doc = doc_v1()
	doc.children[1].fill = {}
	d.doc = doc
	d.version += 1
	eq(Share.publish(DID).n, 3, "r3")
	local st, data = http("GET", api("state"), { auth = SESSION, query = "rev=2" })
	eq(st, 200, "old revision viewable")
	eq(data.stale, true, "marked stale")
	eq(data.latest, 3, "latest named")
	st = http("POST", api("comment"), { auth = SESSION, body = { rev = 2, screen = "home", x = 0.5, y = 0.5, text = "old" } })
	eq(st, 409, "new pins only on the latest revision")
	local h = Images.sha256(Images.decode64(HERO))
	eq((http("GET", api("asset"), { auth = SESSION, query = "h=" .. h })), 200, "hero still in r1/r2")
	Share.link_update(DID, ANY, { rights = { comment = true, download = true } })
	Share.withdraw(DID, 1)
	Share.withdraw(DID, 2)
	eq((http("GET", api("asset"), { auth = SESSION, query = "h=" .. h })), 404, "asset gone with its revisions")
	eq((http("GET", api("frame"), { auth = SESSION, query = "rev=2&screen=home" })), 410, "withdrawn frame")
	eq((http("GET", api("state"), { auth = SESSION, query = "rev=2" })), 410, "withdrawn state")
	eq((http("GET", api("download"), { auth = SESSION, query = "rev=2" })), 410, "withdrawn download")
	Share.undo(DID)
	eq((http("GET", api("frame"), { auth = SESSION, query = "rev=2&screen=home" })), 200, "undo restores r2")
	eq((http("GET", api("download"), { auth = SESSION, query = "rev=1" })), 410, "r1 still withdrawn")
	Share.link_update(DID, ANY, { rights = { comment = true } })
end)

test("rotation retires the old key and its sessions", function()
	local r = Share.link_rotate(DID, ANY)
	eq((http("GET", api("state"), { auth = SESSION })), 401, "old session ends")
	eq((exchange(ANY_TOKEN)), 403, "old key refused")
	local ev = last_event("rotated")
	eq(#ev.sessions, 1, "rotated event names the session")
	no_secret(r.token, "rotated")
	local st
	st, SESSION = exchange(r.token)
	eq(st, 200, "new key works")
	ANY_TOKEN = r.token
end)

-- 29's editor route on the shared server, with its own edit check.
local writes = 0
Share.route("/w/", function(req, ctx)
	if req.method == "POST" then
		if not Share.allowed(ctx.grant, "edit") then
			return ctx.fail(403, "no_edit", "Editing is not allowed")
		end
		local fresh = Share.recheck(ctx.grant, "edit")
		if not fresh then
			return ctx.fail(403, "no_edit", "Editing is not allowed")
		end
		writes += 1
		return ctx.reply(200, { ok = true, did = fresh.did })
	end
	if not Share.allowed(ctx.grant, "live") then
		return ctx.fail(403, "no_live", "Live view is not allowed")
	end
	return ctx.reply(200, { live = true })
end)

test("snapshot view never grants live or edit; edit is separate and revocable", function()
	raises(function()
		Share.route("/w/", function() end)
	end, "already", "one owner per prefix")
	raises(function()
		Share.route("/r/", function() end)
	end, "own prefix", "/r/ reserved")
	eq((http("GET", "/w/" .. SID .. "/api/state", { auth = SESSION })), 403, "view-only cannot read live")
	eq((http("POST", "/w/" .. SID .. "/api/edit", { auth = SESSION, body = {} })), 403, "view-only cannot edit")
	local inv = Share.link_create(DID, { kind = "invite", email = "Bo@Example.org", rights = { comment = true, edit = true } })
	eq(inv.link.email, "bo@example.org", "email normalized")
	eq(inv.link.rights.live, true, "edit implies live")
	local _, s = exchange(inv.token)
	local st, data = http("GET", api("state"), { auth = s })
	ok(string.find(data.identity.label, "invited as bo@example.org", 1, true), "invite identity")
	ok(not string.find(data.identity.label, "verified", 1, true) or string.find(data.identity.label, "unverified", 1, true), "never verified")
	st, data = http("POST", "/w/" .. SID .. "/api/edit", { auth = s, body = {} })
	eq(st, 200, "edit allowed")
	eq(data.did, DID, "grant names the design")
	Share.link_update(DID, inv.link.id, { rights = { comment = true, live = true } })
	eq((http("POST", "/w/" .. SID .. "/api/edit", { auth = s, body = {} })), 403, "edit downgrade on live session")
	eq((http("GET", "/w/" .. SID .. "/api/state", { auth = s })), 200, "live kept")
	Share.link_revoke(DID, inv.link.id)
	eq((http("GET", "/w/" .. SID .. "/api/state", { auth = s })), 403, "revoked: no live")
	eq((http("GET", api("state"), { auth = s })), 401, "revoked: no snapshot")
	eq(writes, 1, "one write went through")
	ok(#last_event("revoked").sessions == 1, "revoked event names the session")
end)

test("restricted access: requests need the owner; rules only decide who may ask", function()
	Share.policy(DID, "restricted", { { kind = "domain", value = "example.org" }, { kind = "email", value = "x@other.net" } })
	eq((http("GET", api("state"), { auth = SESSION })), 401, "anyone sessions end when restricted")
	local st = http("POST", api("exchange"), { body = { k = ANY_TOKEN } })
	eq(st, 403, "anyone link refused while restricted")
	st = http("POST", api("request"), { body = { name = "Eve", email = "eve@evil.test" } })
	eq(st, 403, "outside rules")
	local data
	st, data = http("POST", api("request"), { body = { name = "Cy", email = "cy@sub.example.org" } })
	eq(st, 200, "request filed")
	ok(data.pending, "pending, not approved")
	local s = data.session
	st, data = http("GET", api("state"), { auth = s })
	eq(data.pending, true, "pending state")
	eq((http("GET", api("frame"), { auth = s, query = "screen=home" })), 403, "pending sees nothing")
	local req = Share.state(DID).share.requests[1]
	eq(req.status, "pending", "never auto-approved even when the rule matches")
	ok(req.matches, "rule match shown to the owner")
	Share.decide(DID, req.id, "approve", { comment = true })
	st, data = http("GET", api("state"), { auth = s })
	eq(st, 200, "approved")
	eq(data.rights.comment, true, "approved rights")
	ok(string.find(data.identity.label, "unverified", 1, true), "requester still unverified")
	eq(data.audience, "request", "the page knows a request's comments are its own")
	-- an approved request's comments are its own audience
	local inv = Share.link_create(DID, { kind = "invite", email = "dee@example.org", rights = { comment = true } })
	local _, j = exchange(inv.token)
	local s2, rp = http("POST", api("comment"), { auth = s, body = { rev = data.latest, screen = "home", x = 0.2, y = 0.6, text = "Request pin" } })
	eq(s2, 200, "the requester pins")
	ok(listed_in(select(2, view(s)), rp.thread), "the requester sees it")
	unseen(j, rp.thread, "Request pin", "an invite on the same design")
	no_writes(j, rp.thread, "an invite on the same design")
	local _, jp = http("POST", api("comment"), { auth = j, body = { rev = data.latest, screen = "home", x = 0.3, y = 0.6, text = "Invite pin two" } })
	unseen(s, jp.thread, "Invite pin two", "the requester")
	Share.link_revoke(DID, inv.link.id)
	Share.decide(DID, req.id, "deny")
	eq((http("GET", api("state"), { auth = s })), 401, "denied after approval ends the session")
	Share.policy(DID, "link", {})
end)

test("persistence: a restart keeps sessions, needs fresh entropy for new tokens", function()
	local _, s = exchange(ANY_TOKEN)
	Share._reset()
	bind()
	raises(function()
		Share.link_create(DID, { kind = "anyone" })
	end, "review server", "no entropy after restart")
	local st = http("GET", api("state"), { auth = s })
	eq(st, 200, "session survives")
	ok(Share.link_create(DID, { kind = "anyone" }).token, "token after the server's next request")
end)

test("stop sharing ends every session", function()
	local _, s = exchange(ANY_TOKEN)
	Share.stop(DID)
	eq((http("GET", api("state"), { auth = s })), 401, "ended")
	eq((exchange(ANY_TOKEN)), 403, "links off")
	eq(#Share.state(DID).share.revisions, 3, "revisions kept for the owner")
end)

test("shared again after a stop: no earlier guest's comment comes back; a dropped origin revision hides its comments", function()
	eq((http("GET", "/__ping")), 200, "entropy")
	local old = 0
	for _, t in Comments.list(DID) do
		if string.find(t.author or "", "unverified)", 1, true) then
			old += 1
		end
	end
	ok(old > 0, "earlier guests' pins are still in the Lab")
	local L = Share.link_create(DID, { kind = "anyone", rights = { comment = true } })
	local _, g = exchange(L.token)
	local _, d0, raw0 = view(g)
	for _, t in d0.threads do
		ok(not string.find(t.author, "unverified)", 1, true), "only Lab threads after sharing again: " .. t.author)
	end
	ok(not string.find(raw0, "Bigger CTA", 1, true), "the first guest's pin stays out")
	named(g)
	local _, p = http("POST", api("comment"), { auth = g, body = { rev = d0.latest, screen = "home", x = 0.5, y = 0.1, text = "Pin on the oldest kept" } })
	ok(listed_in(select(2, view(g)), p.thread), "listed")
	-- the share keeps only the newest revision: the pin's revision is dropped
	local keep = Share.LIMITS.revisions
	Share.LIMITS.revisions = 1
	d.version += 1
	Share.publish(DID)
	Share.LIMITS.revisions = keep
	local _, d1 = view(g)
	ok(d1.latest > d0.latest and #d1.revisions == 1, "older revisions dropped")
	unseen(g, p.thread, "Pin on the oldest", "dropped origin revision")
	no_writes(g, p.thread, "dropped origin revision")
	Share.link_revoke(DID, L.link.id)
end)

test("input hardening", function()
	eq((http("POST", api("exchange"), { body = { k = "../../etc" } })), 403, "bad key shape")
	local r = Share.http({ method = "POST", path = api("identity"), auth = "zz", body = "{not json" })
	eq(r.status, 401, "bad bearer")
	eq(Share.http({ method = "GET", path = "/r/zzzz/api/state" }).status, 404, "bad sid")
	eq(Share.http({ method = "GET", path = string.rep("/a", 400) }).status, 400, "long path")
	eq(Share.http(nil).status, 400, "no request")
	eq(Share.clean_email("a@b"), nil, "email needs a dot domain")
	eq(Share.clean_email("A.B@Ex-ample.co"), "a.b@ex-ample.co", "email lowercased")
	eq(Share.clean_line("\0\1 x \n", 10), "x", "control characters")
	local html = Web.page()
	ok(string.find(html, "/r/_/review.js", 1, true) and not string.find(html, "<script>", 1, true), "external script only")
	ok(string.find(Web.js, 'sessionStorage', 1, true) and not string.find(Web.js, "document.cookie", 1, true), "no cookies in page")
	ok(string.find(Web.js, 'sandbox: ""', 1, true), "sandboxed frames")
end)

test("db_store over zeron.db", function()
	local rows, blob = {}, {}
	local fake = {
		json = S.json,
		db = {
			exec = function(sql, p)
				if string.find(sql, "INSERT INTO review_kv", 1, true) then
					rows[p[1]] = p[2]
				elseif string.find(sql, "DELETE FROM review_kv", 1, true) then
					rows[p[1]] = nil
				elseif string.find(sql, "INSERT INTO review_blobs", 1, true) then
					blob[p[1]] = blob[p[1]] or { mime = p[2], size = p[3], data = p[4] }
				end
				return { await = function() return true end }
			end,
			query = function(sql, p)
				local out = {}
				if string.find(sql, "FROM review_kv", 1, true) and rows[p[1]] then
					out = { { v = rows[p[1]] } }
				elseif string.find(sql, "SELECT h FROM review_blobs", 1, true) and blob[p[1]] then
					out = { { h = p[1] } }
				elseif string.find(sql, "FROM review_blobs", 1, true) and blob[p[1]] then
					out = { blob[p[1]] }
				end
				return { await = function() return out end }
			end,
		},
	}
	local s = Share.db_store(fake)
	s.set("a", { x = 1 })
	eq(s.get("a").x, 1, "kv round trip")
	s.del("a")
	eq(s.get("a"), nil, "deleted")
	s.blob_put("h1", "image/png", "QUJD", 3)
	ok(s.blob_has("h1"), "blob stored")
	eq(s.blob_get("h1").data, "QUJD", "blob read")
end)

S.finish()
