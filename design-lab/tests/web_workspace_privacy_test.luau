--!nonstrict
-- Comments never reach the browser workspace (lanes 27, 28, 29 together):
-- an internal (team only) thread and a shared one, each with a picture, on
-- the fixture Design; an invited editor then reads and writes everything
-- /w/ offers. Neither thread's words, ids nor pictures may appear in state,
-- scene, heartbeat, activity, snapshots, lease, edit and conflict replies,
-- or be served as an image, with lane 27's visibility hook present or gone.
-- An older lane 27 (no pictures or team-only threads) skips those parts.
-- Run with tests/acceptance29.sh ROOT, which makes the host copy.
local B = require("./web_workspace_host")
local served, own, json = B.served, B.own, B.json
local did = B.did

local passed, failed, skipped = 0, 0, 0
local function skip(name: string, why: string)
	skipped += 1
	print("skip " .. name .. ": " .. why)
end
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

local PNG = "iVBORw0KGgoAAAANSUhEUgAAAAIAAAACCAIAAAD91JpzAAAAEElEQVR4nGP4z8AARAwQCgAf7gP9i18U1AAAAABJRU5ErkJggg=="
-- a second, different picture for the shared thread
local PNG2 = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAIAAACQd1PeAAAADElEQVR4nGNgYPgPAAEDAQAIicLsAAAAAElFTkSuQmCC"

-- the browser's own upload, a third picture
local PNG3 = "iVBORw0KGgoAAAANSUhEUgAAAAMAAAADCAIAAADZSiLoAAAAD0lEQVR4nGNgOMEARVhYAGmWBwm+B8cVAAAAAElFTkSuQmCC"

-- An assembly with an older lane 27 (no pictures, no team-only threads)
-- still runs: what it lacks is reported as skipped, never as passed.
assert(served.comment, "no comment service")
local HAS_ATTACH = served.comment_attach ~= nil
local HAS_INTERNAL = served.comment_visibility ~= nil
local secret = served.comment({ did = did, action = "add", screen = "screen", x = 30, y = 30, node = "card", text = "SECRET-INTERNAL-77 the CEO hates blue" })
local shared = served.comment({ did = did, action = "add", screen = "screen", x = 60, y = 30, text = "SHARED-NOTE-55 nudge the title" })
local MUST_NOT = { "SECRET-INTERNAL-77", "SHARED-NOTE-55", secret.id, shared.id }
local KEYS = {}
if HAS_ATTACH then
	local a1 = served.comment_attach({ did = did, comment = secret.id, base64 = PNG, name = "private.png", kind = "reference" })
	local a2 = served.comment_attach({ did = did, comment = shared.id, base64 = PNG2, name = "shared.png", kind = "reference" })
	KEYS = { a1.key, a2.key }
	for _, v in { a1.key, a2.key, a1.id, a2.id, "private.png", "shared.png" } do
		table.insert(MUST_NOT, v)
	end
end
if HAS_INTERNAL then
	served.comment_visibility({ did = did, id = secret.id, internal = true })
end

-- lane 28's loop in front: a ping, an edit invite, its session
local ORIGIN = "http://127.0.0.1:40999"
local function http(method: string, path: string, body: any?, auth: string?, query: string?): any
	local r = served.review_http({ method = method, path = path, query = query or "", auth = auth, origin = ORIGIN, entropy = string.rep("ab", 32),
		contentType = if body then "application/json" else nil, body = if body then json.encode(body) else "" })
	return r
end
http("GET", "/__ping")
local link = served.share_link({ did = did, action = "create", kind = "invite", email = "ed@example.org", rights = { comment = true, edit = true } })
local sid = served.share_state({ did = did }).share.sid
local ex = http("POST", "/r/" .. sid .. "/api/exchange", { k = link.token })
ok(ex.status == 200, "exchange " .. tostring(ex.status))
local bearer = json.decode(ex.body).session

local seen = {}
local function call(name: string, body: any?): any
	local r = http("POST", "/w/" .. sid .. "/api/" .. name, body or { tab = "t1" }, bearer)
	table.insert(seen, { name = name, status = r.status, body = tostring(r.body) })
	return r.status, (pcall(json.decode, r.body) and json.decode(r.body) or {})
end
local function clean(label: string)
	-- the capture is real: the Design's own words and the browser's picture went by
	local all = ""
	for _, s in seen do
		all ..= s.body
	end
	ok(string.find(all, "Draft total 4242", 1, true), label .. ": the Design's text never came back (capture broken)")
	for _, s in seen do
		for _, bad in MUST_NOT do
			ok(not string.find(s.body, bad, 1, true), label .. ": " .. s.name .. " carried " .. bad)
		end
	end
	seen = {}
end

local function round(label: string)
	local st, s = call("state")
	ok(st == 200, "state " .. st)
	local ids = {}
	for _, r in s.roots or {} do
		table.insert(ids, r.id)
	end
	call("scene", { tab = "t1", ids = ids })
	call("sync", { tab = "t1", have = {}, feed = 0, token = s.lease and s.lease.token })
	local _, l = call("lease", { tab = "t1", action = "claim" })
	local token = l.lease and l.lease.token
	ok(token, label .. ": claimed")
	local ss = call("snapshot", { tab = "t1", token = token, label = "Before " .. label })
	ok(ss == 200, label .. ": snapshot " .. ss)
	-- the browser's own picture: served, unlike any comment's
	local us, u = call("upload", { tab = "t1", token = token, data = PNG3 })
	ok(us == 200 and u.picture, label .. ": upload " .. us)
	local mine = http("GET", "/w/" .. sid .. "/api/image", nil, bearer, "key=" .. u.picture.key)
	ok(mine.status == 200, label .. ": the browser's picture is served (" .. mine.status .. ")")
	call("state")
	-- a conflict: an agent's write the browser hasn't seen
	own.agent_update({ did = did, id = "card", props = { fill = "#7C3AED" } })
	local es, e = call("edit", { tab = "t1", token = token, base = 0, label = "Fill", ops = { { op = "update", id = "card", props = { fill = "#00FF00" }, was = { fill = "#2563EB" } } } })
	ok(es == 200 and type(e.conflicts) == "table" and #e.conflicts == 1, label .. ": the stale fill conflicts")
	call("edit", { tab = "t1", token = token, base = 0, label = "Move", ops = { { op = "update", id = "title", props = { x = 260 }, was = { x = 250 } } } })
	call("sync", { tab = "t1", have = {}, feed = 0, token = token })
	-- a stale view: an old version of every root, the whole feed again
	local stale = {}
	for _, id in ids do
		stale[id] = 1
	end
	call("sync", { tab = "t1", have = stale, feed = 0, token = token })
	-- the pictures of comments are never served by the workspace
	for _, key in KEYS do
		local r = http("GET", "/w/" .. sid .. "/api/image", nil, bearer, "key=" .. key)
		ok(r.status == 404, label .. ": a comment picture is served (" .. r.status .. ")")
	end
	call("handoff", { tab = "t1", token = token })
	call("state")
	clean(label)
end

test("no comment, internal or shared, reaches the workspace", function()
	round("with the visibility hook")
end)

if not HAS_ATTACH then
	skip("comment pictures", "this assembly's lane 27 has no comment_attach")
end
if not HAS_INTERNAL then
	skip("team-only threads and the missing visibility hook", "this assembly's lane 27 has no comment_visibility (before b63b5cbde)")
else test("still none with lane 27's visibility hook gone", function()
	local Comments = require("../build/design-lab/engine/comments")
	ok(Comments.internal_ids ~= nil, "the hook was installed")
	local hook = Comments.internal_ids
	Comments.internal_ids = nil
	local okr, err = pcall(round, "without the hook")
	Comments.internal_ids = hook
	ok(okr, tostring(err))
end) end

test("the Lab still has both threads (the fixture is real)", function()
	local list = served.comments({ did = did }).comments
	local text = json.encode(list)
	ok(string.find(text, "SECRET-INTERNAL-77", 1, true) and string.find(text, "SHARED-NOTE-55", 1, true), "threads missing")
	if HAS_INTERNAL then
		local fs = served.feedback_state({ did = did })
		ok(string.find(json.encode(fs), '"internal":true', 1, true), "the internal mark is missing")
	end
end)

print(("\n%d passed, %d failed, %d skipped"):format(passed, failed, skipped))
