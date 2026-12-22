--!nonstrict
-- The browser editor's routes (lane 29, audit 018/213/214), served by lane
-- 28's one loopback review server under Share.route("/w/", ...). No second
-- server, no tokens of its own: the bearer is the review session, checked
-- by 28 on every request.
--
-- Access: the shell page and static assets hold no data. Every /api/ call
-- needs a grant with explicit workspace access (`live`, which `edit`
-- implies); a view-only review link never reads drafts, state, changes,
-- presence or source here. Writes need `edit` and are rechecked inside the
-- Design's `exclusive` with `Share.recheck(grant, "edit")`, then the lease
-- token is fenced, then each op's `was` values are compared, so a takeover,
-- revocation or downgrade between two requests refuses the second.
--
-- Sessions are bound server-side: a browser tab's lease session is
-- "web:<grant session>:<tab>", its identity "web:<link or request>". The
-- tab id only tells one tab of a grant from another; it can't name another
-- grant's session.

local M = {}

local D: any = nil

-- deps = { zeron, Ws, Designs, Share, held, exclusive, tell_changed,
--          scene = fn(d, ids) -> { {id, v, nodes} }, index = fn(d) -> roots,
--          image = fn(key) -> {mime, base64}?, links = fn(d) -> {url -> "img:key"},
--          put_image = fn(base64) -> {key, mime, w, h}, link_image = fn(did, url, key),
--          assets = { js, css } }
function M.bind(deps: any)
	D = deps
	return M
end

M.SCENE_BYTES = 700000
M.HOME_MAX = 64
-- A picture sent from the browser, as base64: under lane 28's 2 MiB body.
M.UPLOAD_CHARS = 1800000

local CSP = "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' data: blob:; font-src data:; "
	.. "connect-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"

local function esc(s: string): string
	return (string.gsub(s, "[<>&\"']", { ["<"] = "&lt;", [">"] = "&gt;", ["&"] = "&amp;", ['"'] = "&quot;", ["'"] = "&#39;" }))
end

-- The page holds no data: the script reads the sid from the address, the
-- bearer from sessionStorage, and asks.
function M.page(title: string): string
	return '<!DOCTYPE html><html lang="en"><head><meta charset="utf-8">'
		.. '<meta name="viewport" content="width=device-width, initial-scale=1">'
		.. '<meta name="referrer" content="no-referrer">'
		.. "<title>" .. esc(title) .. "</title>"
		.. '<link rel="icon" href="data:,">'
		.. '<link rel="stylesheet" href="/w/_/app.css"></head>'
		.. '<body><div id="app" aria-live="polite"></div><script src="/w/_/app.js"></script></body></html>'
end

local function reply(ctx: any, status: number, body: any, ctype: string?, headers: any?): any
	if ctx and ctx.reply then
		return ctx.reply(status, body, ctype, headers)
	end
	local h = headers or {}
	if type(body) == "table" then
		body = D.zeron.json.encode(body)
		ctype = ctype or "application/json; charset=utf-8"
	end
	h["content-type"] = ctype or "text/plain; charset=utf-8"
	return { status = status, headers = h, body = body or "" }
end

local function fail(ctx: any, status: number, code: string, message: string, extra: any?): any
	local body = { error = code, message = message }
	for k, v in (extra or {}) do
		body[k] = v
	end
	return reply(ctx, status, body)
end

local function allowed(grant: any, right: string): boolean
	if D.Share and D.Share.allowed then
		return D.Share.allowed(grant, right)
	end
	return type(grant) == "table" and type(grant.rights) == "table" and grant.rights[right] == true
end

-- A non-secret key for partitioning browser storage by identity: a short
-- hash, never the bearer.
local function key_of(s: string): string
	local h1, h2 = 5381, 7
	for i = 1, #s do
		local b = string.byte(s, i)
		h1 = (h1 * 33 + b) % 4294967296
		h2 = (h2 * 65599 + b) % 4294967296
	end
	return string.format("%08x%08x", h1, h2)
end
M.key_of = key_of

function M.who(grant: any, tab: any): any
	local t = if type(tab) == "string" and string.match(tab, "^[%w]+$") and #tab <= 24 then tab else "t"
	local ident = grant.link or grant.request or grant.session
	local name = (type(grant.identity) == "table" and grant.identity.label) or "Browser"
	return D.Ws.who({
		session = "web:" .. tostring(grant.session) .. ":" .. t,
		name = name,
		kind = "web",
		identity = "web:" .. tostring(ident),
	})
end

-- What the browser may know about the lease (no other session's ids).
local function lease_view(s: any): any
	return {
		held = s.held, token = s.token, claimable = s.claimable, canTakeOver = s.canTakeOver, version = s.version,
		holder = if s.holder then { name = s.holder.name, kind = s.holder.kind, idle = s.holder.idle, sameUser = s.holder.sameUser } else nil,
		lost = if s.lost then { by = s.lost.by, takeover = s.lost.takeover, revoked = s.lost.revoked } else nil,
		refused = s.refused, taken = s.taken,
	}
end

local function presence_view(did: string): { any }
	local out = {}
	for _, p in D.Ws.presence(did) do
		table.insert(out, { name = p.name, kind = p.kind, editing = p.editing, at = p.at })
	end
	return out
end

local function feed_view(since: any, did: string): { any }
	local out = {}
	for _, e in D.Ws.feed(tonumber(since) or 0, did, 50) do
		table.insert(out, { seq = e.seq, version = e.version, by = e.by, who = e.who, label = e.label, at = e.at })
	end
	return out
end

local function token_of(v: any): number?
	return if type(v) == "number" and v == math.floor(v) and v > 0 and v < 1e12 then v else nil
end

-- The Design's pictures: url -> key, without GIF markers.
local function pictures_of(d: any): ({ any }, { [string]: boolean })
	local list, urls = {}, {}
	local ok, links = pcall(D.links, d)
	for url, v in (if ok and type(links) == "table" then links else {}) do
		if type(url) == "string" and string.byte(url, 1) ~= 0 and type(v) == "string" and string.sub(v, 1, 4) == "img:" then
			urls[url] = true
			table.insert(list, { url = url, key = string.sub(v, 5) })
		end
	end
	table.sort(list, function(a, b)
		return a.url < b.url
	end)
	return list, urls
end

-- Every document node by id (the browser edits these; instance children,
-- "inst/child", are drawn but not in this map).
local function doc_nodes(d: any): { [string]: any }
	local out = {}
	local function walk(list: any)
		if type(list) ~= "table" then
			return
		end
		for _, n in list do
			if type(n) == "table" then
				if type(n.id) == "string" then
					out[n.id] = n
				end
				walk(n.children)
			end
		end
	end
	walk(d.doc and d.doc.children)
	return out
end

-- Scene entries with each editable node's fill as the document has it
-- (`df`, false for none): what the browser reports back as `was`.
local function with_fills(d: any, entries: { any }): { any }
	local nodes = doc_nodes(d)
	for _, entry in entries do
		for _, it in (entry.nodes or {}) do
			local n = nodes[it.id]
			if n then
				it.df = if n.fill == nil then false else n.fill
			end
		end
	end
	return entries
end

-- Scene pages of `ids` up to SCENE_BYTES: (roots, more).
local function scene_page(d: any, ids: { string }?): ({ any }, { string })
	local roots, more = {}, {}
	local bytes = 0
	for _, entry in with_fills(d, D.scene(d, ids)) do
		local size = #D.zeron.json.encode(entry)
		if bytes > 0 and bytes + size > M.SCENE_BYTES then
			table.insert(more, entry.id)
		else
			bytes += size
			table.insert(roots, entry)
		end
	end
	return roots, more
end

-- Runs a write: fresh grant inside the Design's exclusive, then the fence.
local function write(ctx: any, g: any, body: any, fn: (d: any, who: any, token: number) -> any): any
	local did = g.did
	return D.exclusive(did, function()
		local fresh = if D.Share and D.Share.recheck then D.Share.recheck(g, "edit") else (if allowed(g, "edit") then g else nil)
		if not fresh or fresh.did ~= did then
			return fail(ctx, 403, "no_edit", "Editing is no longer allowed with this link")
		end
		local who = M.who(fresh, body.tab)
		local ok, token = pcall(D.Ws.fence, did, who, token_of(body.token))
		if not ok then
			local msg = string.gsub(tostring(token), "^edit_locked: ", "")
			return fail(ctx, 409, "edit_locked", msg, { lease = lease_view(D.Ws.status(did, who)) })
		end
		local d = D.held(did)
		return fn(d, who, token)
	end)
end

local api = {}

-- Everything the editor starts from: no scene (asked in pages).
function api.state(ctx: any, g: any, body: any): any
	local d = D.held(g.did)
	local who = M.who(g, body.tab)
	D.Ws.touch(d.did, who)
	local meta = D.Ws.meta(d.did)
	local id = type(g.identity) == "table" and g.identity or {}
	return reply(ctx, 200, {
		did = d.did, sid = g.sid, name = d.name, version = d.version,
		-- "You" is the Lab owner's own word for themselves: a guest sees no name.
		owner = if meta.owner ~= "You" then meta.owner else nil,
		role = if allowed(g, "edit") then "editor" else "viewer",
		rights = { edit = allowed(g, "edit"), comment = allowed(g, "comment") },
		identity = { label = id.label or "Browser", kind = id.kind, key = key_of(g.sid .. "|" .. who.identity) },
		lease = lease_view(D.Ws.status(d.did, who, token_of(body.token))),
		here = presence_view(d.did),
		feed = D.Ws.feed_head(),
		roots = D.index(d),
		snapshots = D.Ws.snapshots(d.did),
		pictures = (pictures_of(d)),
	})
end

-- Scene items for some roots, at most SCENE_BYTES (the rest in `more`).
function api.scene(ctx: any, g: any, body: any): any
	local d = D.held(g.did)
	local ids = {}
	if type(body.ids) == "table" then
		for _, id in body.ids do
			if type(id) == "string" and #id <= 96 and #ids < 64 then
				table.insert(ids, id)
			end
		end
	end
	local roots, more = scene_page(d, if #ids > 0 then ids else nil)
	return reply(ctx, 200, { version = d.version, roots = roots, more = more })
end

-- The heartbeat: lease (renewed when held), presence, changed roots, feed.
function api.sync(ctx: any, g: any, body: any): any
	local d = D.held(g.did)
	local who = M.who(g, body.tab)
	local s = D.Ws.beat(d.did, who, token_of(body.token))
	local changed, removed = {}, {}
	local have = if type(body.have) == "table" then body.have else {}
	local exists = {}
	for _, r in D.index(d) do
		exists[r.id] = true
		local v = have[r.id]
		if v == nil or v ~= r.v then
			table.insert(changed, r.id)
		end
	end
	for id in have do
		if not exists[id] then
			table.insert(removed, id)
		end
	end
	return reply(ctx, 200, {
		version = d.version, name = d.name, roots = D.index(d), changed = changed, removed = removed,
		lease = lease_view(s), here = presence_view(d.did), feed = feed_view(body.feed, d.did),
		rights = { edit = allowed(g, "edit") },
	})
end

function api.lease(ctx: any, g: any, body: any): any
	local action = body.action
	if action == "release" then
		local who = M.who(g, body.tab)
		D.Ws.release(g.did, who, token_of(body.token))
		D.Ws.leave(g.did, who)
		return reply(ctx, 200, { lease = lease_view(D.Ws.status(g.did, who)) })
	end
	if action ~= "claim" and action ~= "takeover" then
		return fail(ctx, 400, "bad_action", "action is claim, takeover or release")
	end
	return D.exclusive(g.did, function()
		local fresh = if D.Share and D.Share.recheck then D.Share.recheck(g, "edit") else (if allowed(g, "edit") then g else nil)
		if not fresh then
			return fail(ctx, 403, "no_edit", "Editing is no longer allowed with this link")
		end
		local who = M.who(fresh, body.tab)
		local s = D.Ws.claim(g.did, who, action == "takeover")
		return reply(ctx, if s.held then 200 else 409, { lease = lease_view(s) })
	end)
end

function api.edit(ctx: any, g: any, body: any): any
	if type(body.ops) ~= "table" or #body.ops == 0 then
		return fail(ctx, 400, "bad_ops", "Expected ops")
	end
	return write(ctx, g, body, function(d, who, token)
		local what = D.Ws.label(body.label) or "Browser edit"
		local before = table.clone(d.rootv or {})
		local _, urls = pictures_of(d)
		local ok, r = pcall(D.Ws.apply, d, who, body.ops, what, { urls = urls })
		if not ok then
			return fail(ctx, 400, "bad_ops", tostring(r))
		end
		D.Ws.tell(d, r.change, who, what, D.tell_changed)
		-- The service lays the changed screens out again (auto layout, hug,
		-- fill, text wrap): the browser draws these instead of its preview.
		local touched = {}
		for id, v in (d.rootv or {}) do
			if before[id] ~= v then
				table.insert(touched, id)
			end
		end
		local scene, more = nil, nil
		if #touched > 0 then
			local okS, roots, rest = pcall(scene_page, d, touched)
			if okS then
				scene, more = roots, rest
			end
		end
		return reply(ctx, 200, {
			version = d.version, applied = r.applied, conflicts = r.conflicts, scene = scene, more = more,
			lease = lease_view(D.Ws.status(d.did, who, token)),
		})
	end)
end

function api.snapshot(ctx: any, g: any, body: any): any
	return write(ctx, g, body, function(d, who)
		local ok, row = pcall(D.Ws.snapshot, d, who, body.label)
		if not ok then
			return fail(ctx, 400, "snapshot", tostring(row))
		end
		D.Ws.record({ did = d.did, name = d.name, version = d.version, by = "web", who = who.name, label = "Saved snapshot " .. row.label })
		return reply(ctx, 200, { snapshot = row, snapshots = D.Ws.snapshots(d.did) })
	end)
end

-- A picture for a fill: kept by content hash and linked to the Design as
-- "media:<key>". Needs the edit lease like any write.
function api.upload(ctx: any, g: any, body: any): any
	local data = body.data
	if type(data) ~= "string" or #data == 0 then
		return fail(ctx, 400, "bad_upload", "Expected a picture")
	end
	if #data > M.UPLOAD_CHARS then
		return fail(ctx, 413, "too_big", "Pictures up to 1.3 MB can be sent from the browser")
	end
	if not D.put_image or not D.link_image then
		return fail(ctx, 501, "no_upload", "Pictures can't be sent here")
	end
	return write(ctx, g, body, function(d, who)
		local ok, img = pcall(D.put_image, data)
		if not ok or type(img) ~= "table" or type(img.key) ~= "string" then
			local msg = string.gsub(tostring(img), "^bad_params: ", "")
			return fail(ctx, 400, "bad_upload", "Not saved: " .. msg)
		end
		local url = "media:" .. img.key
		D.link_image(d.did, url, img.key)
		D.Ws.record({ did = d.did, name = d.name, version = d.version, by = "web", who = who.name, label = "Added a picture" })
		return reply(ctx, 200, {
			picture = { url = url, key = img.key, w = img.w, h = img.h, mime = img.mime },
			pictures = (pictures_of(d)),
		})
	end)
end

-- Hands editing to the desktop Lab: the lease is released (the format's
-- handOverEditLock) and the Lab's windows are told.
function api.handoff(ctx: any, g: any, body: any): any
	return write(ctx, g, body, function(d, who, token)
		D.Ws.release(d.did, who, token)
		D.Designs.kv_set("ws:handoff:" .. d.did, { by = who.name, at = os.time(), version = d.version })
		D.Ws.record({ did = d.did, name = d.name, version = d.version, by = "web", who = who.name, label = "Handed editing to Design Lab" })
		if D.emit then
			pcall(D.emit, "ws_handoff", { did = d.did, name = d.name, by = who.name, version = d.version })
		end
		return reply(ctx, 200, { ok = true, version = d.version })
	end)
end

-- One picture the Design links, by key.
local function image(ctx: any, g: any): any
	local key = ctx.query and ctx.query.key
	if type(key) ~= "string" or not string.match(key, "^[%w_%-]+$") or #key > 96 then
		return fail(ctx, 400, "bad_key", "Bad picture key")
	end
	local d = D.held(g.did)
	local linked = false
	for _, v in D.links(d) do
		if v == "img:" .. key then
			linked = true
			break
		end
	end
	if not linked then
		return fail(ctx, 404, "not_found", "No such picture in this design")
	end
	local img = D.image(key)
	if not img or type(img.base64) ~= "string" then
		return fail(ctx, 404, "not_found", "Picture missing")
	end
	local mime = if img.mime == "image/png" or img.mime == "image/jpeg" or img.mime == "image/webp" or img.mime == "image/gif" then img.mime else "application/octet-stream"
	local r = reply(ctx, 200, img.base64, mime, { ["cache-control"] = "no-store" })
	r.encoding = "base64"
	return r
end

local READS = { state = true, scene = true, sync = true }
local WRITES = { lease = true, edit = true, snapshot = true, handoff = true, upload = true }

function M.handle(req: any, ctx: any): any
	local path = req.path
	if path == "/w/_/app.js" then
		return reply(ctx, 200, D.assets.js, "text/javascript; charset=utf-8", { ["cache-control"] = "no-store" })
	elseif path == "/w/_/app.css" then
		return reply(ctx, 200, D.assets.css, "text/css; charset=utf-8", { ["cache-control"] = "no-store" })
	end
	if path == "/w/" or path == "/w" then
		return reply(ctx, 200, M.page("Design Lab workspace"), "text/html; charset=utf-8", { ["content-security-policy"] = CSP })
	end
	local sid, rest = string.match(path, "^/w/(%x+)(.*)$")
	if not sid or #sid > 32 then
		return fail(ctx, 404, "not_found", "Not found")
	end
	if rest == "" or rest == "/" then
		if req.method ~= "GET" and req.method ~= "HEAD" then
			return fail(ctx, 405, "method", "Use GET")
		end
		return reply(ctx, 200, M.page("Design Lab"), "text/html; charset=utf-8", { ["content-security-policy"] = CSP })
	end
	local name = string.match(rest, "^/api/(%a+)$")
	if not name or not (READS[name] or WRITES[name] or name == "image") then
		return fail(ctx, 404, "not_found", "Not found")
	end
	local g = ctx.grant
	if not g then
		return fail(ctx, 401, "no_session", "Open the workspace link again")
	end
	if g.pending then
		return fail(ctx, 403, "pending", "Waiting for the owner to approve your request")
	end
	if g.sid ~= sid or (ctx.did and g.did ~= ctx.did) or type(g.did) ~= "string" then
		return fail(ctx, 403, "no_access", "Not allowed")
	end
	-- Explicit workspace access: a view-only review link reads nothing here.
	if not allowed(g, "live") then
		return fail(ctx, 403, "no_workspace", "This link opens the review only. Ask the owner for workspace access")
	end
	if not D.Designs.exists(g.did) then
		return fail(ctx, 404, "not_found", "This design was deleted")
	end
	if name == "image" then
		if req.method ~= "GET" then
			return fail(ctx, 405, "method", "Use GET")
		end
		return image(ctx, g)
	end
	if req.method ~= "POST" then
		return fail(ctx, 405, "method", "Use POST")
	end
	local okb, body = pcall(ctx.json)
	if not okb or type(body) ~= "table" then
		return fail(ctx, 400, "bad_json", "Expected a JSON object")
	end
	if WRITES[name] and not allowed(g, "edit") then
		return fail(ctx, 403, "no_edit", "This link can view the workspace but not edit")
	end
	return api[name](ctx, g, body)
end

-- Share.on: a session or link lost access, so its leases go now.
function M.on_share(ev: any)
	if type(ev) ~= "table" then
		return
	end
	local a = ev.action
	if a ~= "revoked" and a ~= "rights" and a ~= "rotated" and a ~= "ended" and a ~= "policy" and a ~= "request" then
		return
	end
	local did = if type(ev.did) == "string" then ev.did else nil
	if not did then
		return
	end
	-- Drop every browser lease and presence on this Design whose grant no
	-- longer allows editing: ask the Share module afresh for each.
	local l = D.Designs.kv_get("ws:lease:" .. did)
	if type(l) == "table" and type(l.session) == "string" and string.sub(l.session, 1, 4) == "web:" then
		local gs = string.match(l.session, "^web:([^:]+):")
		local still = false
		if D.Share and D.Share.recheck and gs and type(ev.sid) == "string" then
			still = D.Share.recheck({ sid = ev.sid, session = gs }, "edit") ~= nil
		end
		if not still then
			D.Ws.drop_identity(did, l.identity)
		end
	end
end

return M
