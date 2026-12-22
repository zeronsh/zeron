--!nonstrict
-- Lane 29's /w/ routes on lane 28's real review server (engine/review_share):
-- bearer exchange, a view-only review session that reads no workspace, an
-- invite with an explicit edit grant that claims and edits, fencing after
-- the owner's window takes over, and a rights downgrade and revocation that
-- drop the browser's lease through Share.on.
-- Needs lanes 28 and 29 assembled together (review_share.luau, review_web.luau
-- and workspace/web_workspace.luau in build/design-lab/engine). Run:
--   luau design-lab/tests/web_workspace_share_test.luau

local S = require("./review_support")
local ENGINE = "../build/design-lab/engine/"
local Designs = require(ENGINE .. "designs")
local Images = require(ENGINE .. "images")
local Comments = require(ENGINE .. "comments")
local Files = require(ENGINE .. "files")
local Export = require(ENGINE .. "export")
local Edit = require(ENGINE .. "edit")
local Ops = require(ENGINE .. "ops")
local Share = require(ENGINE .. "review_share")
local ShareWeb = require(ENGINE .. "review_web")
local Ws = require(ENGINE .. "workspace")
local Web = require(ENGINE .. "web_workspace")
require(ENGINE .. "text").use(function(s, o)
	return #s * (o.size or 14) * 0.55, (o.line_height or (o.size or 14) * 1.2)
end)

local zeron = S.zeron
local Steps = require("./workspace_db")
Steps.wrap(zeron)
S.use("lab")
Designs.init(zeron)
Images.init(zeron)
Comments.init(zeron)
S.Designs = Designs
local test, eq, ok = S.test, S.eq, S.ok

-- ── one server: 28's Share with 29's route registered on it ─────────────

local clock = 1800000000
local now = function()
	return clock
end
local kv: { [string]: string } = {}
local blobs: { [string]: any } = {}
local store = {
	get = function(k)
		local v = kv[k]
		return if v then S.json.decode(v) else nil
	end,
	set = function(k, v)
		kv[k] = S.json.encode(v)
	end,
	del = function(k)
		kv[k] = nil
	end,
	blob_has = function(h)
		return blobs[h] ~= nil
	end,
	blob_put = function(h, mime, data, size)
		blobs[h] = blobs[h] or { mime = mime, data = data, size = size }
	end,
	blob_get = function(h)
		return blobs[h]
	end,
}
local held = function(did)
	return assert(Designs.get(did), "no design")
end
local exclusive = function(_did, fn, ...)
	return fn(...)
end

Share._reset()
Share.bind({
	store = store, json = S.json, sha256 = Images.sha256, decode64 = Images.decode64, now = now,
	held = held, exclusive = exclusive, comments = Comments, write = Files.write,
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
	font_known = function()
		return true
	end,
	project_sources = function()
		return {}
	end,
	emit = function() end,
	shell = ShareWeb,
})

local told = 0
Ws.bind({ zeron = zeron, Designs = Designs, Edit = Edit, Ops = Ops, now = now, emit = function() end })
Web.bind({
	zeron = zeron, Ws = Ws, Designs = Designs, Share = Share, held = held, exclusive = exclusive,
	tell_changed = function(d, c, by, label)
		told += 1
		Ws.changed(d, c, by, label)
	end,
	emit = function() end,
	index = function(d)
		local out = {}
		for _, n in d.doc.children do
			table.insert(out, { id = n.id, name = n.name, t = n.type, v = d.rootv[n.id] or 0 })
		end
		return out
	end,
	scene = function()
		return {}
	end,
	links = function()
		return {}
	end,
	image = function()
		return nil
	end,
	assets = { js = "/* js */", css = "/* css */" },
})
Share.route("/w/", Web.handle)
Share.on(Web.on_share)

local d = Designs.create("Checkout", {
	version = "1.0",
	children = {
		{ id = "home", name = "Home", type = "frame", x = 0, y = 0, width = 390, height = 300, children = {
			{ id = "title", name = "Title", type = "text", x = 24, y = 24, content = "Hello", fontSize = 24 },
		} },
	},
})
local DID = d.did

local ENTROPY = string.rep("cd34", 16)
local function http(method: string, path: string, auth: string?, body: any?, query: string?): (number, any, any)
	clock += 1
	local r = Share.http({
		method = method, path = path, query = query, auth = auth, body = body and S.json.encode(body) or nil,
		entropy = ENTROPY .. string.format("%08x", clock), origin = "http://127.0.0.1:47019",
	})
	local data = nil
	if r.headers["content-type"] and string.find(r.headers["content-type"], "json", 1, true) and r.encoding == nil then
		data = S.json.decode(r.body)
	end
	return r.status, data, r
end

local SID = ""
local function w(name: string): string
	return "/w/" .. SID .. "/api/" .. name
end
local function exchange(token: string): string
	local st, data = http("POST", "/r/" .. SID .. "/api/exchange", nil, { k = token })
	eq(st, 200, "exchange")
	return data.session
end
local function title(): any
	return Edit.draft(Designs.get(DID)):find("title").node
end

-- ── tests ────────────────────────────────────────────────────────────────

local REVIEW, EDITOR, INVITE = "", "", nil

test("a published review link opens no workspace", function()
	eq((http("GET", "/__ping")), 200, "seeded")
	SID = Share.publish(DID).sid
	-- the review link a viewer gets: view, comment and download, asked for
	-- with live and edit too (28 never grants those on an anyone link)
	local any = Share.link_create(DID, { kind = "anyone", rights = { comment = true, download = true, live = true, edit = true } })
	eq(any.link.rights.edit, false)
	REVIEW = exchange(any.token)
	local st, b = http("POST", w("state"), REVIEW, { tab = "t1" })
	eq(st, 403)
	eq(b.error, "no_workspace")
	eq((http("POST", w("sync"), REVIEW, { tab = "t1" })), 403, "no live changes or presence")
	eq((http("POST", w("lease"), REVIEW, { tab = "t1", action = "claim" })), 403, "no lease")
	eq((http("POST", w("state"), nil, {})), 401, "no bearer")
	local s3, _, raw = http("GET", "/w/" .. SID, nil)
	eq(s3, 200, "shell")
	ok(not string.find(raw.body, DID, 1, true), "shell holds no design data")
end)

local TOKEN = 0
test("an invite with edit: state, claim, edit, one commit", function()
	INVITE = Share.link_create(DID, { kind = "invite", email = "bo@example.org", rights = { comment = true, edit = true } })
	EDITOR = exchange(INVITE.token)
	local st, b = http("POST", w("state"), EDITOR, { tab = "t1" })
	eq(st, 200)
	eq(b.did, DID)
	eq(b.rights.edit, true)
	ok(string.find(b.identity.label, "invited as bo@example.org", 1, true), b.identity.label)
	ok(not string.find(S.json.encode(b), INVITE.token, 1, true), "no token echoed")
	local s2, l = http("POST", w("lease"), EDITOR, { tab = "t1", action = "claim" })
	eq(s2, 200)
	eq(l.lease.held, true)
	TOKEN = l.lease.token
	local v0 = Designs.get(DID).version
	local s3, e = http("POST", w("edit"), EDITOR, { tab = "t1", token = TOKEN, label = "Text", ops = {
		{ op = "update", id = "title", props = { content = "Welcome" }, was = { content = "Hello" } },
	} })
	eq(s3, 200)
	eq(#e.applied, 1)
	eq(e.version, v0 + 1)
	eq(title().content, "Welcome")
	eq(told, 1, "windows told")
	local feed = Ws.feed(0, DID)
	ok(string.find(feed[#feed].who, "bo@example.org", 1, true), "feed names the editor")
end)

test("the owner's window takes over: the browser's token is fenced", function()
	local win = Ws.who({ session = "win:lab", name = "Design Lab", kind = "window" })
	eq(Ws.claim(DID, win, true).held, true)
	local st, e = http("POST", w("edit"), EDITOR, { tab = "t1", token = TOKEN, ops = {
		{ op = "update", id = "title", props = { name = "B" } },
	} })
	eq(st, 409)
	eq(e.error, "edit_locked")
	eq(title().name, "Title")
	local st2 = http("POST", w("lease"), EDITOR, { tab = "t1", action = "takeover" })
	eq(st2, 409, "an invited editor cannot take the owner's lease")
	Ws.release(DID, win, Ws.status(DID, win, nil).token)
	local s3, l = http("POST", w("lease"), EDITOR, { tab = "t1", action = "claim" })
	eq(s3, 200, "free again: claimed")
	TOKEN = l.lease.token
end)

test("downgrade to live: writes refused, reads kept, lease dropped by Share.on", function()
	Share.link_update(DID, INVITE.link.id, { rights = { comment = true, live = true } })
	eq(Ws.status(DID, nil).claimable, true, "lease dropped on the rights event")
	local st, e = http("POST", w("edit"), EDITOR, { tab = "t1", token = TOKEN, ops = {
		{ op = "update", id = "title", props = { name = "C" } },
	} })
	eq(st, 403)
	eq(e.error, "no_edit")
	eq((http("POST", w("state"), EDITOR, { tab = "t1" })), 200, "live reads kept")
	eq(title().name, "Title")
end)

test("revocation: no workspace at all", function()
	Share.link_update(DID, INVITE.link.id, { rights = { comment = true, edit = true } })
	local _, l = http("POST", w("lease"), EDITOR, { tab = "t1", action = "claim" })
	eq(l.lease.held, true, "edit restored, claimed")
	Share.link_revoke(DID, INVITE.link.id)
	eq(Ws.status(DID, nil).claimable, true, "lease dropped on revoke")
	local st = http("POST", w("state"), EDITOR, { tab = "t1" })
	ok(st == 401 or st == 403, "revoked session reads nothing: " .. st)
	eq((http("POST", w("edit"), EDITOR, { tab = "t1", token = l.lease.token, ops = {} })), st, "nor writes")
end)

test("no token in any stored workspace value", function()
	for _, t in { INVITE.token, EDITOR, REVIEW } do
		ok(type(t) == "string" and #t >= 16, "a real secret to look for")
		for k, v in kv do
			ok(not string.find(v, t, 1, true) and not string.find(k, t, 1, true), "share store: " .. k)
		end
	end
	for _, key in { "ws:lease:" .. DID, "ws:feed" } do
		local v = S.json.encode(Designs.kv_get(key) or {})
		ok(not string.find(v, INVITE.token, 1, true) and not string.find(v, EDITOR, 1, true), key)
	end
end)

S.finish()
