--!nonstrict
local SavedNames = require("./saved_names")
-- Browser review links (audit 208–212): explicitly published, read-only
-- snapshots of a Design served by the loopback review server
-- (`zeron plugin design-review`), which forwards every HTTP request here as
-- `review_http`. Every authorization decision is made in this module, on
-- every request, from the stored share: a downgrade, revocation, rotation or
-- withdrawn revision applies to existing sessions at their next request.
--
-- Contract: reports/review.md (swarm root). In short
--   * a link carries its token in the URL fragment; the page swaps it for a
--     session token (POST /api/exchange) kept in sessionStorage["zr:"..sid]
--     and sent as a bearer token; no cookies (ports don't isolate cookies);
--   * only sha256 of link and session tokens is kept; a link token is shown
--     once, at creation or rotation;
--   * rights view/comment/download/live/edit, view = published snapshots only;
--     live/edit never on "anyone" links;
--   * guest identities are self-declared and always labelled unverified;
--     an invite link proves only that its holder has the invite;
--   * guest threads are real Design pins (Comments.run), so replies and
--     resolutions made in the Lab return to the web and the other way round;
--   * publishing is a resumable job over content-addressed blobs.
--
-- Pure apart from what `M.bind(deps)` supplies, so the tests run it with an
-- in-memory store. Other lanes extend it with M.route / M.on (see contract).

local M = {}

M.RIGHTS = { "view", "comment", "download", "live", "edit" }
M.LIMITS = {
	links = 64,
	requests = 200,
	pending = 50,
	sessions = 2000,
	revisions = 200,
	body = 2 * 1024 * 1024,
	name = 80,
	email = 254,
	text = 4000,
	download = 16 * 1024 * 1024,
	undo = 50,
	rules = 32,
}
M.SESSION_TTL = 30 * 86400
M.SERVER_FRESH = 20 -- seconds since the server's last request or ping

-- ── wiring ───────────────────────────────────────────────────────────────

local D: any = nil -- bound dependencies
local routes: { { prefix: string, fn: any } } = {}
local listeners: { any } = {}
local pool = ""
local seeded = false
local minted = 0

-- deps = {
--   store = {get, set, del, blob_has, blob_put, blob_get}   (M.db_store(z) for zeron.db)
--   json = {encode, decode}, sha256 = fn(s, yield?) -> hex, sleep = fn() (yield)
--   now = fn() -> seconds, held = fn(did) -> d, exclusive = fn(did, fn, ...),
--   comments = {list(did), run(did, args, who)}, write = fn(doc) -> text,
--   read = fn(text) -> doc, html = fn(doc, ids) -> text, links = fn(d) -> {url -> "img:key"},
--   image = fn(key) -> {mime, base64}?, decode64 = fn(s, yield?) -> bytes?,
--   font_known = fn(family) -> bool?, shader_source = fn(url) -> text?,
--   project_sources = fn(did) -> {url -> text}?, emit = fn(name, event)?,
--   shell = {page = fn(sid) -> html, js = text, css = text}
-- }
function M.bind(deps: any)
	D = deps
	D.now = D.now or os.time
	D.sleep = D.sleep or function() end
	return M
end

function M.route(prefix: string, fn: any)
	assert(type(prefix) == "string" and string.match(prefix, "^/[%w_%-]+/$"), "route prefix like /w/")
	assert(prefix ~= "/r/", "/r/ is the review link's own prefix")
	for _, r in routes do
		assert(r.prefix ~= prefix, "route " .. prefix .. " is already registered")
	end
	table.insert(routes, { prefix = prefix, fn = fn })
end

function M.on(fn: any): () -> ()
	table.insert(listeners, fn)
	return function()
		for i, f in listeners do
			if f == fn then
				table.remove(listeners, i)
				return
			end
		end
	end
end

local function fire(ev: any)
	for _, fn in table.clone(listeners) do
		local ok, err = pcall(fn, ev)
		if not ok then
			print("review share listener: " .. tostring(err))
		end
	end
	if D and D.emit then
		pcall(D.emit, "review_share", ev)
	end
end

-- Tests start over.
function M._reset()
	routes, listeners, pool, seeded, minted = {}, {}, "", false, 0
end

-- ── storage over zeron.db ────────────────────────────────────────────────

function M.db_store(z: any): any
	local ready = false
	local function schema()
		if ready then
			return
		end
		ready = true
		z.db.exec("CREATE TABLE IF NOT EXISTS review_kv (k TEXT PRIMARY KEY, v TEXT)"):await()
		z.db.exec("CREATE TABLE IF NOT EXISTS review_blobs (h TEXT PRIMARY KEY, mime TEXT, size INTEGER, data TEXT, at INTEGER)"):await()
	end
	local s = {}
	function s.get(k: string): any
		schema()
		local r = z.db.query("SELECT v FROM review_kv WHERE k = ?", { k }):await()[1]
		return if r and type(r.v) == "string" then z.json.decode(r.v) else nil
	end
	function s.set(k: string, v: any)
		schema()
		z.db.exec("INSERT INTO review_kv (k, v) VALUES (?, ?) ON CONFLICT(k) DO UPDATE SET v = excluded.v", { k, z.json.encode(v) }):await()
	end
	function s.del(k: string)
		schema()
		z.db.exec("DELETE FROM review_kv WHERE k = ?", { k }):await()
	end
	function s.blob_has(h: string): boolean
		schema()
		return z.db.query("SELECT h FROM review_blobs WHERE h = ?", { h }):await()[1] ~= nil
	end
	function s.blob_put(h: string, mime: string, data: string, size: number)
		schema()
		z.db.exec("INSERT INTO review_blobs (h, mime, size, data, at) VALUES (?, ?, ?, ?, ?) ON CONFLICT(h) DO NOTHING", { h, mime, size, data, os.time() }):await()
	end
	function s.blob_get(h: string): any
		schema()
		return z.db.query("SELECT mime, size, data FROM review_blobs WHERE h = ?", { h }):await()[1]
	end
	return s
end

-- ── small helpers ────────────────────────────────────────────────────────

local function now(): number
	return D.now()
end

local function clean_line(v: any, max: number): string?
	if type(v) ~= "string" then
		return nil
	end
	v = string.gsub(v, "%c", " ")
	v = string.gsub(v, "^%s+", "")
	v = string.gsub(v, "%s+$", "")
	if v == "" or not utf8.len(v) then
		return nil
	end
	if #v > max then
		v = string.sub(v, 1, max)
		while #v > 0 and not utf8.len(v) do
			v = string.sub(v, 1, #v - 1)
		end
	end
	return v
end
M.clean_line = clean_line

local function clean_email(v: any): string?
	local e = clean_line(v, M.LIMITS.email)
	if not e then
		return nil
	end
	e = string.lower(e)
	if not string.match(e, "^[%w%._%%%+%-]+@[%w%-]+%.[%w%.%-]+$") or string.find(e, "..", 1, true) then
		return nil
	end
	return e
end
M.clean_email = clean_email

local function clean_domain(v: any): string?
	local d = clean_line(v, 253)
	if not d then
		return nil
	end
	d = string.lower((string.gsub(d, "^@", "")))
	if not string.match(d, "^[%w%-]+%.[%w%.%-]+$") or string.find(d, "..", 1, true) then
		return nil
	end
	return d
end

local function clean_text(v: any): string?
	if type(v) ~= "string" then
		return nil
	end
	v = string.gsub(v, "[\0-\8\11\12\14-\31\127]", "")
	v = string.gsub(v, "^%s+", "")
	v = string.gsub(v, "%s+$", "")
	if v == "" or not utf8.len(v) or #v > M.LIMITS.text then
		return nil
	end
	return v
end

local function hash(token: string): string
	return D.sha256("zr1:" .. token)
end

local function session_id(h: string): string
	return "s" .. string.sub(D.sha256("sess:" .. h), 1, 16)
end

function M.clean_rights(r: any, kind: string?): any
	r = if type(r) == "table" then r else {}
	local out = {
		view = true,
		comment = r.comment == true,
		download = r.download == true,
		edit = r.edit == true,
		live = r.live == true or r.edit == true,
	}
	if kind == "anyone" then
		out.live, out.edit = false, false
	end
	return out
end

function M.allowed(grant: any, right: string): boolean
	if type(grant) ~= "table" or grant.pending or type(grant.rights) ~= "table" then
		return false
	end
	if right == "live" then
		return grant.rights.live == true or grant.rights.edit == true
	end
	return grant.rights[right] == true
end

local function lower_rights(before: any, after: any): boolean
	for _, k in M.RIGHTS do
		if before[k] and not after[k] then
			return true
		end
	end
	return false
end

-- ── entropy (the plugin has no CSPRNG: the server sends 32 OS bytes) ─────

function M.stir(entropy: any)
	if type(entropy) ~= "string" or #entropy < 32 or not string.match(entropy, "^%x+$") then
		return
	end
	pool = D.sha256("pool:" .. pool .. ":" .. entropy .. ":" .. tostring(now()) .. ":" .. tostring(os.clock()))
	seeded = true
end

function M.seeded(): boolean
	return seeded
end

local function mint(nbytes: number?): string
	assert(seeded, "Start the review server first: zeron plugin design-review")
	minted += 1
	local out = D.sha256("mint:" .. pool .. ":" .. minted .. ":" .. tostring(os.clock()))
	pool = D.sha256("next:" .. pool .. ":" .. minted)
	return string.sub(out, 1, (nbytes or 16) * 2)
end

-- ── locks: one change to a share at a time ───────────────────────────────

local busy: { [string]: boolean } = {}
local function locked(key: string, fn: any, ...): ...any
	local waited = 0
	while busy[key] do
		D.sleep()
		waited += 1
		assert(waited < 100000, "review share is busy")
	end
	busy[key] = true
	local r = table.pack(pcall(fn, ...))
	busy[key] = nil
	if not r[1] then
		error(r[2], 0)
	end
	return table.unpack(r, 2, r.n)
end

-- ── records ──────────────────────────────────────────────────────────────

local function K(...: string): string
	return "rs:" .. table.concat({ ... }, ":")
end

local function load(sid: string): any
	if type(sid) ~= "string" or not string.match(sid, "^%x+$") or #sid > 32 then
		return nil
	end
	return D.store.get(K("share", sid))
end

local function save(share: any)
	D.store.set(K("share", share.sid), share)
end

function M.did_of(sid: string): string?
	local s = load(sid)
	return if s and not s.ended then s.did else nil
end

function M.sid_of(did: string): string?
	return D.store.get(K("did", did))
end

local function server(): any
	return D.store.get(K("server")) or {}
end

local function origin(): string?
	local s = server()
	return if type(s.origin) == "string" then s.origin else nil
end

local function share_for(did: string, create: boolean?): any
	local sid = M.sid_of(did)
	local share = sid and load(sid)
	if share or not create then
		return share
	end
	sid = if seeded then mint(6) else string.sub(D.sha256("sid:" .. did .. ":" .. now() .. ":" .. math.random()), 1, 12)
	share = {
		sid = sid, did = did, created = now(), policy = "link", rules = {}, latest = 0,
		revs = {}, links = {}, requests = {}, order = {}, undo = {},
	}
	save(share)
	D.store.set(K("did", did), sid)
	return share
end

local function sessions_of(sid: string): any
	return D.store.get(K("sessidx", sid)) or {}
end

local function affected(sid: string, filter: any): { string }
	local out = {}
	for id, s in sessions_of(sid) do
		if filter(s) then
			table.insert(out, id)
		end
	end
	table.sort(out)
	return out
end

local function drop_sessions(sid: string, filter: any): { string }
	local idx = sessions_of(sid)
	local gone = {}
	for id, s in idx do
		if filter(s) then
			D.store.del(K("sess", s.h))
			idx[id] = nil
			table.insert(gone, id)
		end
	end
	D.store.set(K("sessidx", sid), idx)
	table.sort(gone)
	return gone
end

local function remember(share: any, entry: any)
	table.insert(share.undo, entry)
	while #share.undo > M.LIMITS.undo do
		table.remove(share.undo, 1)
	end
end

-- ── grants: the one authorization check ──────────────────────────────────

local function expired(link: any): boolean
	return type(link.expires) == "number" and link.expires > 0 and now() >= link.expires
end

-- `tag`: an opaque per-share label, minted at random (never from a token or
-- an email) for the person behind it: the invite link, the access request,
-- or else the session. Two guests with one name stay apart in authors.
-- `author` is what others see: name, tag and "unverified", never an email.
-- Every guest author ends with the "unverified)" mark the audience rule reads
-- (`guest_author`). The name part is cut so the whole label fits the shortest
-- limit downstream (a .zreview label: 120 bytes), so no copy can lose the mark.
local AUTHOR_MAX = 120
local function author_label(name: string, suffix: string): string
	local room = math.min(M.LIMITS.name, AUTHOR_MAX - #suffix)
	return (clean_line(name, room) or "Guest") .. suffix
end
M._author_max = AUTHOR_MAX

local function identity_of(s: any, link: any?, tag: string?): any
	tag = tag or "000000"
	if link and link.kind == "invite" and link.email then
		local name = s.identity and s.identity.name
		return { kind = "invited", email = link.email, name = name, tag = tag,
			label = (if name then name .. ", " else "") .. "invited as " .. link.email,
			author = author_label(name or "Invited guest", " (invited " .. tag .. ", unverified)") }
	end
	local who = s.identity or {}
	if who.name then
		return { kind = "guest", name = who.name, email = who.email, tag = tag,
			label = who.name .. (if who.email then " <" .. who.email .. ">" else "") .. " (guest, unverified)",
			author = author_label(who.name, " (guest " .. tag .. ", unverified)") }
	end
	return { kind = "anonymous", label = "Guest", tag = tag, author = "Guest " .. tag .. " (unverified)" }
end

local function tag_of(s: any, link: any?): string
	if link and link.kind == "invite" and type(link.tag) == "string" then
		return link.tag
	end
	return s.tag
end

local function grant_from_hash(sid: string, h: string): any
	local s = D.store.get(K("sess", h))
	if type(s) ~= "table" or s.sid ~= sid then
		return nil
	end
	if type(s.at) == "number" and now() - s.at > M.SESSION_TTL then
		return nil
	end
	local share = load(sid)
	if not share or share.ended then
		return nil
	end
	local g: any = { did = share.did, sid = sid, session = s.id }
	-- sessions from before tags get one now, kept with the session
	if type(s.tag) ~= "string" then
		s.tag = mint(3)
		D.store.set(K("sess", h), s)
	end
	if s.link then
		local link = share.links[s.link]
		if not link or link.revoked or expired(link) or link.gen ~= s.gen then
			return nil
		end
		if share.policy == "restricted" and link.kind == "anyone" then
			return nil
		end
		g.link = link.id
		-- the audience a guest's comments belong to: this link, this generation
		g.aud = { kind = "link", id = link.id, gen = link.gen, invite = link.kind == "invite" }
		g.rights = M.clean_rights(link.rights, link.kind)
		g.identity = identity_of(s, link, tag_of(s, link))
	elseif s.request then
		local req = share.requests[s.request]
		if not req or req.status == "denied" then
			return nil
		end
		g.request = req.id
		g.aud = { kind = "request", id = req.id }
		g.identity = identity_of({ identity = { name = req.name, email = req.email } }, nil, if type(req.tag) == "string" then req.tag else s.tag)
		if req.status ~= "approved" then
			g.pending = true
			g.rights = { view = false, comment = false, download = false, live = false, edit = false }
		else
			g.rights = M.clean_rights(req.rights, "invite")
		end
	else
		return nil
	end
	return g
end

function M.grant(sid: string, bearer: any): any
	if type(bearer) ~= "string" or #bearer ~= 32 or not string.match(bearer, "^%x+$") then
		return nil
	end
	return grant_from_hash(sid, hash(bearer))
end

-- Read everything again (inside a write's `exclusive`), then check `right`.
function M.recheck(grant: any, right: string?): any
	if type(grant) ~= "table" or type(grant.sid) ~= "string" or type(grant.session) ~= "string" then
		return nil
	end
	local entry = sessions_of(grant.sid)[grant.session]
	if not entry then
		return nil
	end
	local g = grant_from_hash(grant.sid, entry.h)
	if not g or (right and not M.allowed(g, right)) then
		return nil
	end
	return g
end

local function new_session(share: any, fields: any): (string, string)
	local idx = sessions_of(share.sid)
	local n = 0
	for _ in idx do
		n += 1
	end
	if n >= M.LIMITS.sessions then
		-- the oldest go first
		local list = {}
		for id, s in idx do
			table.insert(list, { id = id, at = s.at or 0, h = s.h })
		end
		table.sort(list, function(a, b)
			return a.at < b.at
		end)
		for i = 1, n - M.LIMITS.sessions + 1 do
			D.store.del(K("sess", list[i].h))
			idx[list[i].id] = nil
		end
	end
	local token = mint(16)
	local h = hash(token)
	local id = session_id(h)
	local rec = { sid = share.sid, id = id, at = now(), link = fields.link, gen = fields.gen, request = fields.request, identity = fields.identity, tag = mint(3) }
	D.store.set(K("sess", h), rec)
	idx[id] = { h = h, link = fields.link, request = fields.request, at = rec.at }
	D.store.set(K("sessidx", share.sid), idx)
	return token, id
end

-- ── dependencies (212) ───────────────────────────────────────────────────

local GENERIC = { ["sans-serif"] = true, serif = true, monospace = true, ["system-ui"] = true, cursive = true, fantasy = true }

local function walk(v: any, fn: any, seen: any?)
	if type(v) ~= "table" then
		return
	end
	seen = seen or {}
	if seen[v] then
		return
	end
	seen[v] = true
	fn(v)
	for _, x in v do
		if type(x) == "table" then
			walk(x, fn, seen)
		end
	end
end

-- The checklist for a Design: every picture, font, shader, script and
-- library it depends on, with what a snapshot will do about it. Images get
-- a sha256 over their bytes (cached by image key).
function M.deps(d: any, opts: any?): any
	opts = opts or {}
	local doc = opts.doc or d.doc
	local links = D.links(d) or {}
	local items, by = {}, {}
	local function add(kind: string, ref: string, fields: any)
		local key = kind .. "\0" .. ref
		if by[key] then
			return by[key]
		end
		local row = { kind = kind, ref = ref }
		for k, v in fields do
			row[k] = v
		end
		by[key] = row
		table.insert(items, row)
		return row
	end
	local components = {}
	walk(doc, function(n)
		if n.reusable == true and type(n.id) == "string" then
			components[n.id] = true
		end
	end)
	local sources = (D.project_sources and D.project_sources(d.did)) or {}
	walk(doc, function(n)
		if n.type == "image" and type(n.url) == "string" and n.url ~= "" then
			local url = n.url
			if string.sub(url, 1, 5) == "data:" then
				return
			end
			if string.match(string.lower(url), "^https?://") then
				add("image", url, { status = "remote", note = "Remote picture is not included" })
				return
			end
			local key = string.match(links[url] or "", "^img:(.+)$") or string.match(url, "^media:([%w%-]+)$")
			local shader = string.match(url, "^lab:shader/(.+)$")
			if shader then
				local src = n[SavedNames.KEY] and n[SavedNames.KEY].shader and n[SavedNames.KEY].shader.url
				local text = (type(src) == "string" and ((D.shader_source and D.shader_source(src)) or sources[src])) or nil
				add("shader", shader, {
					status = if text then "ok" else "still",
					sha256 = if text then D.sha256(text) else nil,
					bytes = if text then #text else nil,
					note = "Shown as its still image",
				})
			end
			if key then
				add("image", url, { status = "pending", key = key })
			elseif not shader then
				add("image", url, { status = "missing", note = "Picture is not in this design" })
			end
		end
		if type(n.fontFamily) == "string" and n.fontFamily ~= "" then
			local fam = n.fontFamily
			local known = GENERIC[string.lower(fam)] or (D.font_known and D.font_known(fam))
			add("font", fam, {
				status = if known then "ok" else "fallback",
				note = if known then nil else "Browsers draw a fallback font",
			})
		end
		if n.type == "script" or type(n.scriptUri) == "string" then
			local uri = if type(n.scriptUri) == "string" then n.scriptUri else (n.id or "script")
			local text = sources[uri]
			add("script", uri, {
				status = "inert",
				sha256 = if type(text) == "string" then D.sha256(text) else nil,
				bytes = if type(text) == "string" then #text else nil,
				note = "Never runs in a snapshot",
			})
		end
		if n.type == "icon" and type(n.icon) == "string" then
			local set = string.match(n.icon, "^([^:]+):") or "icons"
			add("library", "icons:" .. set, { status = "ok", note = "Drawn as vectors" })
		end
		if n.type == "ref" and type(n.ref) == "string" and not components[n.ref] then
			add("library", "component:" .. n.ref, { status = "missing", note = "Component is not in this design" })
		end
	end)
	-- content hashes for pictures, cached per key
	local total = 0
	for _, row in items do
		if row.kind == "image" and row.status == "pending" then
			local cached = D.store.get(K("h", row.key))
			local img = D.image(row.key)
			if not img then
				row.status = "missing"
				row.note = "Picture bytes are missing"
			elseif type(cached) == "table" and cached.sha256 then
				row.status, row.sha256, row.bytes, row.mime = "ok", cached.sha256, cached.bytes, img.mime
			elseif opts.hash == false then
				row.status, row.mime, row.bytes = "unhashed", img.mime, (#img.base64 * 3) // 4
			else
				local bytes = D.decode64(img.base64, D.sleep)
				if not bytes then
					row.status = "missing"
					row.note = "Picture bytes are unreadable"
				else
					local h = D.sha256(bytes, D.sleep)
					D.store.set(K("h", row.key), { sha256 = h, bytes = #bytes })
					row.status, row.sha256, row.bytes, row.mime = "ok", h, #bytes, img.mime
				end
			end
		end
		total += row.bytes or 0
	end
	table.sort(items, function(a, b)
		if a.kind ~= b.kind then
			return a.kind < b.kind
		end
		return a.ref < b.ref
	end)
	local missing = 0
	for _, row in items do
		if row.status == "missing" or row.status == "remote" then
			missing += 1
		end
	end
	return { items = items, missing = missing, bytes = total }
end

-- ── publishing (208, 212) ────────────────────────────────────────────────

local function quote(s: string): string
	return '"' .. string.gsub(s, '["\\]', "\\%0") .. '"'
end
local function escape_html(s: string): string
	return (string.gsub(s, "[<>&\"']", { ["<"] = "&lt;", [">"] = "&gt;", ["&"] = "&amp;", ['"'] = "&quot;", ["'"] = "&#39;" }))
end
M.escape_html = escape_html

local function replace_plain(text: string, from: string, to: string): string
	local parts, at = {}, 1
	while true do
		local i, j = string.find(text, from, at, true)
		if not i then
			break
		end
		table.insert(parts, string.sub(text, at, i - 1))
		table.insert(parts, to)
		at = j + 1
	end
	if at == 1 then
		return text
	end
	table.insert(parts, string.sub(text, at))
	return table.concat(parts)
end

local function strip_scripts(html: string): string
	html = string.gsub(html, "<[sS][cC][rR][iI][pP][tT].-</[sS][cC][rR][iI][pP][tT]%s*>", "")
	html = string.gsub(html, "<[sS][cC][rR][iI][pP][tT][^>]*>", "")
	return html
end

-- Font bytes never leave in a snapshot: no @font-face in a frame's styles
-- (frames also load under `font-src 'none'`). Embedding a custom font in a
-- review link waits for lane 09's licence gate and a right of its own.
local function strip_font_faces(html: string): string
	return (string.gsub(html, "(<[sS][tT][yY][lL][eE][^>]*>)(.-)(</[sS][tT][yY][lL][eE]%s*>)", function(open, css, close)
		return open .. string.gsub(css, "@[fF][oO][nN][tT]%-[fF][aA][cC][eE]%s*%b{}", "") .. close
	end))
end

-- The same for the snapshot document (downloads): a font source with bytes
-- in it (a `data:` url, as an imported file may carry) is dropped; family
-- names and `font:` / file references stay. Whether anything was dropped.
local function strip_font_bytes(doc: any): boolean
	local dropped = false
	for _, fam in (if type(doc) == "table" and type(doc.fonts) == "table" then doc.fonts else {}) do
		for _, st in (if type(fam) == "table" and type(fam.styles) == "table" then fam.styles else {}) do
			if type(st) == "table" then
				for k, v in st do
					if type(v) == "string" and string.match(string.lower(string.sub(v, 1, 8)), "^%s*data:") then
						st[k] = nil
						dropped = true
					end
				end
			end
		end
	end
	return dropped
end
M.strip_font_faces = strip_font_faces

local FRAME_RESET = "<style>html,body{margin:0;padding:0;background:transparent;overflow:hidden}"
	.. "body>div{padding:0!important;gap:0!important}</style>\n"

local function screens_of(doc: any): { any }
	local out = {}
	for _, n in doc.children or {} do
		if type(n) == "table" and n.type == "frame" and n.reusable ~= true and n.enabled ~= false and type(n.id) == "string" then
			table.insert(out, {
				id = n.id,
				name = clean_line(n.name, 120) or n.id,
				w = if type(n.width) == "number" and n.width > 0 then math.floor(n.width + 0.5) else 1440,
				h = if type(n.height) == "number" and n.height > 0 then math.floor(n.height + 0.5) else 900,
			})
		end
	end
	return out
end
M.screens_of = screens_of

function M.job(did: string): any
	local sid = M.sid_of(did)
	return sid and D.store.get(K("job", sid))
end

local function progress(share: any, job: any)
	D.store.set(K("job", share.sid), job)
	fire({ action = "progress", did = share.did, sid = share.sid, done = job.done, total = job.total, stage = job.stage, state = job.state })
end

-- Publish the Design as the next revision. Explicit only. Resumes a failed
-- job of the same design version from its first missing blob.
-- opts = { force = bool (publish with missing resources), note = string? }
function M.publish(did: string, opts: any?): any
	opts = opts or {}
	local share = share_for(did, true)
	return locked("pub:" .. share.sid, function()
		local d = D.held(did)
		local job = D.store.get(K("job", share.sid))
		if not (job and job.state ~= "done" and job.version == d.version) then
			-- a new snapshot: the document text is frozen here
			local text = D.write(d.doc)
			local doc = D.read(text)
			if strip_font_bytes(doc) then
				text = D.write(doc)
				doc = D.read(text)
			end
			local deps = M.deps(d, { doc = doc })
			if deps.missing > 0 and not opts.force then
				return { needsConfirm = true, deps = deps }
			end
			local items = {}
			for _, row in deps.items do
				if row.kind == "image" and row.status == "ok" then
					table.insert(items, { sha256 = row.sha256, key = row.key, url = row.ref, mime = row.mime, bytes = row.bytes })
				end
			end
			job = {
				version = d.version, name = d.name, state = "running", stage = "upload", done = 0, total = #items,
				items = items, deps = deps.items, text = text, note = clean_line(opts.note, 200), started = now(), attempts = 0,
			}
		end
		job.state, job.error = "running", nil
		job.attempts += 1
		progress(share, job)
		local ok, err = pcall(function()
			job.done = 0
			for _, item in job.items do
				if not D.store.blob_has(item.sha256) then
					local img = D.image(item.key)
					assert(img, "Picture " .. item.url .. " disappeared while publishing")
					D.store.blob_put(item.sha256, item.mime or img.mime, img.base64, item.bytes or 0)
				end
				job.done += 1
				progress(share, job)
				D.sleep()
			end
			job.stage = "frames"
			progress(share, job)
			local doc = D.read(job.text)
			local screens = screens_of(doc)
			assert(#screens > 0, "Add a screen (a top-level frame) before publishing")
			local frames = {}
			for _, s in screens do
				local html = strip_font_faces(strip_scripts(D.html(doc, { s.id }, did)))
				-- one screen at its own origin: no gallery padding around it
				html = replace_plain(html, "</head>", FRAME_RESET .. "</head>")
				for _, item in job.items do
					local to = quote("zr-asset:" .. item.sha256)
					html = replace_plain(html, quote(item.url), to)
					html = replace_plain(html, escape_html(quote(item.url)), escape_html(to))
					html = replace_plain(html, "url(" .. item.url .. ")", "url(" .. to .. ")")
				end
				frames[s.id] = html
				D.sleep()
			end
			local n = share.latest + 1
			D.store.set(K("rev", share.sid, tostring(n)), { text = job.text, frames = frames })
			job.n = n
			job.screens = screens
		end)
		if not ok then
			job.state = "failed"
			job.error = tostring(err)
			progress(share, job)
			return { error = job.error, job = { state = job.state, done = job.done, total = job.total } }
		end
		-- the revision becomes visible only now, in one write
		return locked("share:" .. share.sid, function()
			share = load(share.sid)
			local hashes = {}
			for _, item in job.items do
				table.insert(hashes, item.sha256)
			end
			local rev = {
				n = job.n, at = now(), version = job.version, name = job.name, screens = job.screens,
				deps = job.deps, hashes = hashes, note = job.note, withdrawn = false,
			}
			table.insert(share.revs, rev)
			while #share.revs > M.LIMITS.revisions do
				local old = table.remove(share.revs, 1)
				D.store.del(K("rev", share.sid, tostring(old.n)))
			end
			share.latest = job.n
			save(share)
			job.state, job.stage = "done", "done"
			job.text = nil
			progress(share, job)
			fire({ action = "published", did = did, sid = share.sid, rev = rev.n, sessions = {} })
			return { n = rev.n, sid = share.sid, url = M.url(share.sid), deps = job.deps }
		end)
	end)
end

function M.url(sid: string, token: string?): string?
	local o = origin()
	if not o then
		return nil
	end
	return o .. "/r/" .. sid .. (if token then "#k=" .. token else "")
end

-- ── owner actions ────────────────────────────────────────────────────────

local function change(did: string, fn: any): any
	local share = share_for(did, true)
	return locked("share:" .. share.sid, function()
		local fresh = load(share.sid)
		local result, ev = fn(fresh)
		save(fresh)
		if ev then
			ev.did, ev.sid = did, fresh.sid
			ev.sessions = ev.sessions or {}
			fire(ev)
		end
		return result
	end)
end

local function link_view(link: any): any
	return {
		id = link.id, kind = link.kind, email = link.email, label = link.label, rights = M.clean_rights(link.rights, link.kind),
		created = link.created, revoked = link.revoked, expires = link.expires, rotated = link.rotated,
	}
end

-- o = {kind = "anyone"|"invite", email?, rights?, label?, expires?}
function M.link_create(did: string, o: any): any
	o = o or {}
	local kind = if o.kind == "invite" then "invite" else "anyone"
	local email = nil
	if kind == "invite" then
		email = clean_email(o.email)
		assert(email, "Enter the invitee's email address")
	end
	return change(did, function(share)
		if kind == "anyone" and share.policy == "restricted" then
			error("This share is restricted: use an invite link", 0)
		end
		local count = 0
		for _ in share.links do
			count += 1
		end
		assert(count < M.LIMITS.links, "This share has too many links: revoke unused ones")
		local token = mint(16)
		local id = "l" .. mint(4)
		local link = {
			id = id, kind = kind, email = email, label = clean_line(o.label, 60), rights = M.clean_rights(o.rights, kind),
			hash = hash(token), gen = 1, created = now(), tag = if kind == "invite" then mint(3) else nil,
			expires = if type(o.expires) == "number" and o.expires > now() then math.floor(o.expires) else nil,
		}
		share.links[id] = link
		table.insert(share.order, id)
		return { link = link_view(link), token = token, url = M.url(share.sid, token) }, { action = "link", link = id }
	end)
end

function M.link_update(did: string, id: string, o: any): any
	return change(did, function(share)
		local link = share.links[id]
		assert(link and not link.revoked, "That link is gone")
		local before = table.clone(link)
		before.rights = table.clone(link.rights)
		if o.rights ~= nil then
			local was = M.clean_rights(link.rights, link.kind)
			link.rights = M.clean_rights(o.rights, link.kind)
			remember(share, { kind = "link", id = id, before = before, label = "Change rights" })
			local who = affected(share.sid, function(s)
				return s.link == id
			end)
			return link_view(link), { action = "rights", link = id, sessions = who, lower = lower_rights(was, link.rights) }
		end
		if o.label ~= nil then
			link.label = clean_line(o.label, 60)
		end
		return link_view(link), nil
	end)
end

function M.link_rotate(did: string, id: string): any
	return change(did, function(share)
		local link = share.links[id]
		assert(link and not link.revoked, "That link is gone")
		local token = mint(16)
		link.hash = hash(token)
		link.gen = (link.gen or 1) + 1
		link.rotated = now()
		local gone = drop_sessions(share.sid, function(s)
			return s.link == id
		end)
		return { link = link_view(link), token = token, url = M.url(share.sid, token) }, { action = "rotated", link = id, sessions = gone }
	end)
end

function M.link_revoke(did: string, id: string): any
	return change(did, function(share)
		local link = share.links[id]
		assert(link, "That link is gone")
		if link.revoked then
			return link_view(link), nil
		end
		remember(share, { kind = "link", id = id, before = table.clone(link), label = "Revoke link" })
		link.revoked = now()
		local gone = drop_sessions(share.sid, function(s)
			return s.link == id
		end)
		return link_view(link), { action = "revoked", link = id, sessions = gone }
	end)
end

-- policy "link" | "restricted"; rules = {{kind = "email"|"domain", value}}
function M.policy(did: string, policy: string?, rules: any?): any
	return change(did, function(share)
		remember(share, { kind = "policy", before = { policy = share.policy, rules = table.clone(share.rules) }, label = "Change access" })
		if policy ~= nil then
			assert(policy == "link" or policy == "restricted", "Access is link or restricted")
			share.policy = policy
		end
		if rules ~= nil then
			local out = {}
			for _, r in rules do
				if #out >= M.LIMITS.rules then
					break
				end
				if type(r) == "table" and r.kind == "email" and clean_email(r.value) then
					table.insert(out, { kind = "email", value = clean_email(r.value) })
				elseif type(r) == "table" and r.kind == "domain" and clean_domain(r.value) then
					table.insert(out, { kind = "domain", value = clean_domain(r.value) })
				end
			end
			share.rules = out
		end
		local who = {}
		if share.policy == "restricted" then
			who = affected(share.sid, function(s)
				local l = s.link and share.links[s.link]
				return l ~= nil and l.kind == "anyone"
			end)
		end
		return { policy = share.policy, rules = share.rules }, { action = "policy", sessions = who }
	end)
end

local function rule_match(share: any, email: string): boolean
	if #share.rules == 0 then
		return true
	end
	local domain = string.match(email, "@(.+)$")
	for _, r in share.rules do
		if r.kind == "email" and r.value == email then
			return true
		end
		if r.kind == "domain" and domain and (domain == r.value or string.sub(domain, -(#r.value + 1)) == "." .. r.value) then
			return true
		end
	end
	return false
end

function M.decide(did: string, id: string, decision: string, rights: any?): any
	return change(did, function(share)
		local req = share.requests[id]
		assert(req, "That request is gone")
		assert(decision == "approve" or decision == "deny" or decision == "remove", "Approve, deny or remove")
		remember(share, { kind = "request", id = id, before = table.clone(req), label = "Access request" })
		local who = affected(share.sid, function(s)
			return s.request == id
		end)
		if decision == "approve" then
			local was = if req.status == "approved" then M.clean_rights(req.rights, "invite") else nil
			req.status = "approved"
			req.rights = M.clean_rights(rights or req.rights, "invite")
			req.decided = now()
			return { id = id, status = req.status, rights = req.rights },
				{ action = if was then "rights" else "request", request = id, sessions = who, lower = was ~= nil and lower_rights(was, req.rights) }
		end
		req.status = "denied"
		req.decided = now()
		local gone = drop_sessions(share.sid, function(s)
			return s.request == id
		end)
		if decision == "remove" then
			share.requests[id] = nil
		end
		return { id = id, status = req.status }, { action = "revoked", request = id, sessions = gone }
	end)
end

function M.withdraw(did: string, n: number, withdrawn: boolean?): any
	return change(did, function(share)
		local rev = nil
		for _, r in share.revs do
			if r.n == n then
				rev = r
			end
		end
		assert(rev, "No revision " .. tostring(n))
		local on = withdrawn ~= false
		if rev.withdrawn == on then
			return { n = n, withdrawn = on }, nil
		end
		remember(share, { kind = "rev", n = n, before = rev.withdrawn, label = if on then "Withdraw revision" else "Restore revision" })
		rev.withdrawn = on
		return { n = n, withdrawn = on }, { action = "withdrawn", rev = n, sessions = affected(share.sid, function()
			return true
		end) }
	end)
end

-- Stop sharing: every link and session ends; revisions stay for the owner.
function M.stop(did: string): any
	return change(did, function(share)
		for _, link in share.links do
			if not link.revoked then
				link.revoked = now()
			end
		end
		for _, req in share.requests do
			if req.status ~= "denied" then
				req.status = "denied"
			end
		end
		share.undo = {}
		local gone = drop_sessions(share.sid, function()
			return true
		end)
		return { stopped = true }, { action = "ended", sessions = gone }
	end)
end

-- Undo the last access change (rights, revoke, policy, request decision,
-- withdraw). Rotation and publishing are not undone: rotation exists to
-- retire a token, and a revision is withdrawn rather than unpublished.
function M.undo(did: string): any
	return change(did, function(share)
		local e = table.remove(share.undo)
		if not e then
			return { undone = false }, nil
		end
		local ev: any = nil
		if e.kind == "link" then
			local cur = share.links[e.id]
			if cur and cur.gen ~= e.before.gen then
				-- rotated since: keep the new token, restore rights and state
				e.before.hash, e.before.gen, e.before.rotated = cur.hash, cur.gen, cur.rotated
			end
			share.links[e.id] = e.before
			ev = { action = "rights", link = e.id, sessions = affected(share.sid, function(s)
				return s.link == e.id
			end) }
		elseif e.kind == "policy" then
			share.policy, share.rules = e.before.policy, e.before.rules
			ev = { action = "policy", sessions = {} }
		elseif e.kind == "request" then
			share.requests[e.id] = e.before
			ev = { action = "request", request = e.id, sessions = affected(share.sid, function(s)
				return s.request == e.id
			end) }
		elseif e.kind == "rev" then
			for _, r in share.revs do
				if r.n == e.n then
					r.withdrawn = e.before
				end
			end
			ev = { action = "withdrawn", rev = e.n, sessions = {} }
		end
		return { undone = true, label = e.label }, ev
	end)
end

-- What the Lab shows. No token or token hash leaves this function.
function M.state(did: string): any
	local share = share_for(did, false)
	local srv = server()
	local fresh = type(srv.seen) == "number" and now() - srv.seen <= M.SERVER_FRESH
	local out: any = {
		server = { running = fresh, origin = srv.origin, seen = srv.seen, seeded = seeded },
		job = nil,
	}
	if not share then
		return out
	end
	local links = {}
	for _, id in share.order do
		local l = share.links[id]
		if l then
			local v = link_view(l)
			v.sessions = #affected(share.sid, function(s)
				return s.link == id
			end)
			table.insert(links, v)
		end
	end
	local reqs = {}
	for _, r in share.requests do
		table.insert(reqs, { id = r.id, name = r.name, email = r.email, status = r.status, at = r.at,
			rights = r.rights, matches = rule_match(share, r.email) })
	end
	table.sort(reqs, function(a, b)
		return (a.at or 0) > (b.at or 0)
	end)
	local revs = {}
	for i = #share.revs, 1, -1 do
		local r = share.revs[i]
		table.insert(revs, { n = r.n, at = r.at, version = r.version, screens = #r.screens, withdrawn = r.withdrawn,
			note = r.note, missing = (function()
				local m = 0
				for _, x in r.deps or {} do
					if x.status == "missing" or x.status == "remote" then
						m += 1
					end
				end
				return m
			end)() })
	end
	local job = D.store.get(K("job", share.sid))
	out.share = {
		sid = share.sid, policy = share.policy, rules = share.rules, latest = share.latest, links = links,
		requests = reqs, revisions = revs, address = M.url(share.sid), undo = if #share.undo > 0 then share.undo[#share.undo].label else nil,
	}
	if job then
		out.job = { state = job.state, stage = job.stage, done = job.done, total = job.total, error = job.error, n = job.n }
	end
	return out
end

-- ── HTTP (called by the loopback server via `review_http`) ───────────────

local JSON_TYPE = "application/json; charset=utf-8"

local function reply(status: number, body: any, ctype: string?, headers: any?): any
	local h = headers or {}
	if type(body) == "table" then
		body = D.json.encode(body)
		ctype = ctype or JSON_TYPE
	end
	h["content-type"] = ctype or "text/plain; charset=utf-8"
	return { status = status, headers = h, body = body or "" }
end

local function fail(status: number, code: string, message: string): any
	return reply(status, { error = code, message = message })
end

local function parse_query(q: any): any
	local out = {}
	if type(q) ~= "string" then
		return out
	end
	for pair in string.gmatch(q, "[^&]+") do
		local k, v = string.match(pair, "^([^=]*)=?(.*)$")
		if k and #k <= 32 and #v <= 256 then
			v = string.gsub(v, "+", " ")
			v = string.gsub(v, "%%(%x%x)", function(x)
				return string.char(tonumber(x, 16))
			end)
			out[k] = v
		end
	end
	return out
end

local function body_json(req: any): any
	if type(req.body) ~= "string" or req.body == "" then
		return {}
	end
	if #req.body > M.LIMITS.body then
		error({ status = 413, code = "too_large", message = "Request too large" })
	end
	local ok, v = pcall(D.json.decode, req.body)
	if not ok or type(v) ~= "table" then
		error({ status = 400, code = "bad_json", message = "Expected a JSON object" })
	end
	return v
end

local function live_rev(share: any, n: any): any
	n = tonumber(n)
	if not n then
		n = share.latest
	end
	for _, r in share.revs do
		if r.n == n then
			return r
		end
	end
	return nil
end

local function newest_live(share: any): number?
	for i = #share.revs, 1, -1 do
		if not share.revs[i].withdrawn then
			return share.revs[i].n
		end
	end
	return nil
end

-- Threads the Lab keeps internal (lane 27's flag), never shown to a review
-- link. nil when the flag can't be read: no hook (27 missing or failed to
-- load), an error, or a malformed answer. Then no thread is shown (closed).
local function internal_of(did: string): { [string]: boolean }?
	-- Comments.internal_ids is set by lane 27's extension; nil without it.
	local fn = D.internal or (D.comments and D.comments.internal_ids)
	if type(fn) ~= "function" then
		return nil
	end
	local ok, set = pcall(fn, did)
	if not ok or type(set) ~= "table" then
		return nil
	end
	-- { [id] = true } (internal); false means shared; anything else is malformed
	for k, v in set do
		if type(k) ~= "string" or type(v) ~= "boolean" then
			return nil
		end
	end
	return set
end
M.internal_of = internal_of

local function public_author(a: any): string
	if a == "You" then
		return "Owner"
	end
	local s = if type(a) == "string" then a else "Guest"
	s = string.gsub(s, "%s*<[^>]*>", "")
	s = string.gsub(s, "[%w%.%%%+%-_]+@[%w%.%-]+", "")
	return s
end

-- ── guest audiences ──────────────────────────────────────────────────────
-- A guest's pin or reply belongs to where it was written: the link (its id
-- and generation) or the approved access request. Each is recorded per share
-- in rs:origin:<sid> = { [row id] = { rev, kind, id, gen } }, never with an
-- email or a token. A guest sees such a row only through that same audience
-- and only while its revision is live (not withdrawn, not dropped); the owner
-- sees every row in the Lab. Lab rows (the owner's, the team's) follow the
-- screen: shown on a revision that has their screen, unless internal.
-- Fail closed: a row whose author reads as a guest's (every guest author ends
-- "unverified)") without a valid record, a legacy rs:pins entry (a revision
-- number, no audience), or a record that can't be read is never shown to any
-- link. So a write cut off between the comment and its record stays hidden.

local GUEST_MARK = "unverified)"

-- Older guest authors read "<name> (guest, unverified)" or "<email> (invited)";
-- any of these marks, in any case, counts as a guest's.
local function guest_author(a: any): boolean
	if type(a) ~= "string" then
		return true
	end
	local l = string.lower(a)
	return string.find(l, "unverified", 1, true) ~= nil or string.find(l, "(invited", 1, true) ~= nil
		or string.find(l, "(guest", 1, true) ~= nil
end

-- A stored map, {} when absent, nil when it can't be read.
local function read_map(key: string): any
	local ok, m = pcall(D.store.get, key)
	if not ok then
		return nil
	end
	if m == nil then
		return {}
	end
	return if type(m) == "table" then m else nil
end

-- What grant `g` may see of `share`; nil when that can't be told (then no
-- thread at all is shown and no comment written).
local function view_of(share: any, g: any): any
	local origin = read_map(K("origin", share.sid))
	local legacy = read_map(K("pins", share.sid))
	local hidden = internal_of(share.did)
	if not origin or not legacy or not hidden then
		return nil
	end
	local live = {}
	for _, r in share.revs do
		if not r.withdrawn then
			live[r.n] = r
		end
	end
	return { origin = origin, legacy = legacy, hidden = hidden, live = live, aud = g and g.aud }
end

local function same_audience(o: any, aud: any): boolean
	if type(o) ~= "table" or type(aud) ~= "table" or type(o.id) ~= "string" or o.id ~= aud.id or o.kind ~= aud.kind then
		return false
	end
	if o.kind == "link" then
		return type(o.gen) == "number" and o.gen == aud.gen
	end
	return o.kind == "request"
end

-- May the viewer see this row (a thread or a reply) at all?
local function row_seen(view: any, row: any): boolean
	if type(row) ~= "table" or type(row.id) ~= "string" then
		return false
	end
	local o = view.origin[row.id]
	if o ~= nil then
		return type(o) == "table" and type(o.rev) == "number" and view.live[o.rev] ~= nil and same_audience(o, view.aud)
	end
	if view.legacy[row.id] ~= nil then
		return false
	end
	return not guest_author(row.author)
end

local function on_live_screen(view: any, screen: any): any
	for _, r in view.live do
		for _, s in r.screens do
			if s.id == screen then
				return r
			end
		end
	end
	return nil
end

-- The one rule for reads and writes by id: the thread, if this viewer may see it.
local function thread_seen(view: any, did: string, id: any): any
	if type(id) ~= "string" or view.hidden[id] then
		return nil
	end
	for _, t in D.comments.list(did) do
		if t.id == id then
			if row_seen(view, t) and on_live_screen(view, t.screen) then
				return t
			end
			return nil
		end
	end
	return nil
end

local function threads_for(view: any, share: any, rev: any): { any }
	local on = {}
	for _, s in rev.screens do
		on[s.id] = s
	end
	local out = {}
	for _, t in D.comments.list(share.did) do
		local s = on[t.screen]
		if s and not view.hidden[t.id] and row_seen(view, t) then
			local replies = {}
			for _, r in t.replies or {} do
				if row_seen(view, r) then
					table.insert(replies, { id = r.id, text = r.text, author = public_author(r.author), at = r.at })
				end
			end
			local o = view.origin[t.id]
			table.insert(out, {
				id = t.id, n = t.n, screen = t.screen, x = (t.x or 0) / s.w, y = (t.y or 0) / s.h,
				text = t.text, author = public_author(t.author), at = t.at, resolved = t.resolved == true,
				rev = if type(o) == "table" then o.rev else nil, replies = replies,
				-- this audience's own thread: it may resolve and reopen it (a Lab thread is the owner's)
				own = if o ~= nil then true else nil,
			})
		end
	end
	return out
end

-- Record where a guest row came from. Written after the row (its id comes
-- from Comments); until it lands the row reads as a guest's and stays hidden.
local function record_origin(sid: string, id: string, rev: number, aud: any)
	local map = read_map(K("origin", sid))
	assert(map, "review origins unreadable")
	map[id] = { rev = rev, kind = aud.kind, id = aud.id, gen = if aud.kind == "link" then aud.gen else nil }
	D.store.set(K("origin", sid), map)
end

local function author_of(g: any): string
	local a = (g.identity or {}).author
	if type(a) ~= "string" or a == "" then
		return "Guest (unverified)"
	end
	-- every guest author carries the mark the fail-closed rule reads
	return if string.find(a, GUEST_MARK, 1, true) then a else a .. " (unverified)"
end

local api: { [string]: any } = {}

function api.exchange(req, share)
	if req.method ~= "POST" then
		return fail(405, "method", "Use POST")
	end
	local b = body_json(req)
	if type(b.k) ~= "string" or #b.k ~= 32 or not string.match(b.k, "^%x+$") then
		return fail(403, "no_access", "This link is not valid")
	end
	local h = hash(b.k)
	return locked("share:" .. share.sid, function()
		share = load(share.sid)
		for _, link in share.links do
			if link.hash == h then
				if link.revoked or expired(link) then
					return fail(403, "no_access", "This link was turned off")
				end
				if share.policy == "restricted" and link.kind == "anyone" then
					return fail(403, "restricted", "This design is restricted to invited people")
				end
				local token, id = new_session(share, { link = link.id, gen = link.gen })
				return reply(200, { session = token, id = id })
			end
		end
		return fail(403, "no_access", "This link is not valid")
	end)
end

function api.request(req, share)
	if req.method ~= "POST" then
		return fail(405, "method", "Use POST")
	end
	if share.policy ~= "restricted" then
		return fail(400, "not_restricted", "Ask the owner for a link")
	end
	local b = body_json(req)
	local name = clean_line(b.name, M.LIMITS.name)
	local email = clean_email(b.email)
	if not name or not email then
		return fail(400, "identity", "Enter your name and email")
	end
	return locked("share:" .. share.sid, function()
		share = load(share.sid)
		if not rule_match(share, email) then
			return fail(403, "outside_rules", "This address cannot request access to this design")
		end
		local pending, total = 0, 0
		for _, r in share.requests do
			total += 1
			if r.status == "pending" then
				pending += 1
			end
		end
		if pending >= M.LIMITS.pending or total >= M.LIMITS.requests then
			return fail(429, "busy", "Too many open requests. Try again later")
		end
		local id = "q" .. mint(4)
		-- never approved here, whatever the rules say: the owner decides
		share.requests[id] = { id = id, name = name, email = email, status = "pending", at = now(), rights = M.clean_rights({}, "invite"), tag = mint(3) }
		save(share)
		local token, sess = new_session(share, { request = id })
		fire({ action = "request", did = share.did, sid = share.sid, request = id, sessions = { sess } })
		return reply(200, { session = token, id = sess, pending = true })
	end)
end

function api.state(req, share, g)
	if g.pending then
		return reply(200, { pending = true, identity = g.identity, title = "Access requested" })
	end
	local q = parse_query(req.query)
	local list = {}
	for i = #share.revs, 1, -1 do
		local r = share.revs[i]
		if not r.withdrawn then
			table.insert(list, { n = r.n, at = r.at, note = r.note })
		end
	end
	local latest = newest_live(share)
	if not latest then
		return reply(200, { empty = true, rights = g.rights, identity = g.identity, title = "Not published yet", revisions = {} })
	end
	local rev = live_rev(share, q.rev or latest)
	if not rev or rev.withdrawn then
		return fail(410, "withdrawn", "This revision was withdrawn")
	end
	-- Under the Design's lock: a pin and its internal flag are written there
	-- together, so the list never sees one without the other.
	-- Read under the Design's lock with a fresh grant and share, like a write:
	-- one rule (view_of, row_seen) decides both.
	local seen = D.exclusive(share.did, function()
		local fresh = M.recheck(g, "view")
		local cur = load(share.sid)
		if not fresh or not cur then
			return { gone = true }
		end
		local view = view_of(cur, fresh)
		return { threads = if view then threads_for(view, cur, rev) else {}, off = view == nil }
	end)
	if seen.gone then
		return reply(401, { error = "no_session", message = "Open the review link again" })
	end
	return reply(200, {
		title = rev.name, rev = rev.n, latest = latest, revisions = list, at = rev.at, screens = rev.screens,
		rights = g.rights, identity = g.identity, session = g.session, threads = seen.threads,
		readOnly = true, stale = rev.n ~= latest, commentsOff = if seen.off then true else nil,
		audience = if g.aud then (if g.aud.kind == "request" then "request" elseif g.aud.invite then "invite" else "link") else nil,
	})
end

function api.frame(req, share, g)
	local q = parse_query(req.query)
	local rev = live_rev(share, q.rev)
	if not rev or rev.withdrawn then
		return fail(410, "withdrawn", "This revision is not available")
	end
	local data = D.store.get(K("rev", share.sid, tostring(rev.n)))
	local html = data and data.frames and data.frames[q.screen or ""]
	if not html then
		return fail(404, "not_found", "No such screen")
	end
	return reply(200, { html = html, assets = rev.hashes })
end

function api.asset(req, share, g)
	local q = parse_query(req.query)
	local h = q.h
	if type(h) ~= "string" or not string.match(h, "^%x+$") or #h ~= 64 then
		return fail(400, "bad_hash", "Expected a sha256")
	end
	local found = false
	for _, r in share.revs do
		if not r.withdrawn then
			for _, x in r.hashes do
				if x == h then
					found = true
				end
			end
		end
	end
	if not found then
		return fail(404, "not_found", "No such asset")
	end
	local blob = D.store.blob_get(h)
	if not blob then
		return fail(404, "not_found", "No such asset")
	end
	local data = blob.data .. string.rep("=", (4 - #blob.data % 4) % 4)
	local r = reply(200, data, blob.mime, { ["cache-control"] = "private, no-store", etag = '"' .. h .. '"' })
	r.encoding = "base64"
	return r
end

function api.download(req, share, g)
	if not M.allowed(g, "download") then
		return fail(403, "no_download", "Downloading is not allowed for this link")
	end
	local q = parse_query(req.query)
	local rev = live_rev(share, q.rev)
	if not rev or rev.withdrawn then
		return fail(410, "withdrawn", "This revision is not available")
	end
	local data = D.store.get(K("rev", share.sid, tostring(rev.n)))
	assert(data and data.text, "revision data missing")
	if #data.text > M.LIMITS.download then
		return fail(413, "too_large", "This revision is too large to download here")
	end
	local name = string.gsub(rev.name or "Design", "[^%w%-_ ]", "")
	name = (if name == "" then "Design" else name) .. " r" .. rev.n .. ".zdesign"
	return reply(200, data.text, "application/json; charset=utf-8", {
		["content-disposition"] = 'attachment; filename="' .. name .. '"',
	})
end

function api.identity(req, share, g)
	if req.method ~= "POST" then
		return fail(405, "method", "Use POST")
	end
	if g.pending or g.request then
		return fail(400, "fixed", "Your name was sent with the request")
	end
	local b = body_json(req)
	local name = clean_line(b.name, M.LIMITS.name)
	if not name then
		return fail(400, "identity", "Enter a name")
	end
	local email = nil
	if b.email ~= nil and b.email ~= "" then
		email = clean_email(b.email)
		if not email then
			return fail(400, "identity", "That email address looks wrong")
		end
	end
	local entry = sessions_of(share.sid)[g.session]
	local s = entry and D.store.get(K("sess", entry.h))
	if not s then
		return fail(401, "no_session", "Open the link again")
	end
	s.identity = { name = name, email = email }
	D.store.set(K("sess", entry.h), s)
	local link = share.links[s.link or ""]
	return reply(200, { identity = identity_of(s, link, tag_of(s, link)) })
end

function api.comment(req, share, g)
	if req.method ~= "POST" then
		return fail(405, "method", "Use POST")
	end
	if not M.allowed(g, "comment") then
		return fail(403, "no_comment", "Commenting is not allowed for this link")
	end
	if not (g.identity and (g.identity.name or g.identity.kind == "invited")) then
		return fail(428, "identity", "Add your name before commenting")
	end
	local b = body_json(req)
	local did = share.did
	return D.exclusive(did, function()
		-- fresh check under the design's write lock
		local fresh = M.recheck(g, "comment")
		if not fresh then
			return fail(403, "no_comment", "Commenting is no longer allowed")
		end
		local cur = load(share.sid)
		local who = { author = author_of(fresh) }
		local view = view_of(cur, fresh)
		if type(b.thread) == "string" then
			-- the same rule as the list: a thread this grant can't see is missing
			local mine = view and fresh.aud and thread_seen(view, did, b.thread)
			if not mine then
				return fail(404, "not_found", "No such thread")
			end
			-- Bound to the revision the page shows, never guessed. A page from
			-- before this rule sends none: it is asked to reload, nothing written.
			local n = tonumber(b.rev)
			if b.rev == nil or not n then
				return fail(409, "reload", "This page is out of date. Reload it and try again")
			end
			local at = view.live[n]
			if not at then
				return fail(410, "withdrawn", "This revision was withdrawn. Nothing was sent")
			end
			local shown = false
			for _, s in at.screens do
				if s.id == mine.screen then
					shown = true
				end
			end
			if not shown then
				return fail(404, "not_found", "No such thread on this revision")
			end
			if b.action == "resolve" or b.action == "reopen" then
				-- a thread started in the Lab is the Lab's to resolve: guests may
				-- only resolve or reopen their own audience's threads
				if view.origin[mine.id] == nil then
					return fail(403, "lab_thread", "Only the owner can resolve or reopen this thread")
				end
				D.comments.run(did, { action = b.action, id = mine.id }, who)
			else
				local text = clean_text(b.text)
				if not text then
					return fail(400, "text", "Write a reply")
				end
				local r = D.comments.run(did, { action = "reply", id = mine.id, text = text }, who)
				record_origin(cur.sid, r.id, at.n, fresh.aud)
			end
			fire({ action = "comment", did = did, sid = cur.sid, thread = mine.id, sessions = { fresh.session } })
			return reply(200, { ok = true, thread = mine.id })
		end
		if not view or not fresh.aud then
			return fail(503, "comments_off", "Comments are unavailable right now")
		end
		local latest = newest_live(cur)
		local n = tonumber(b.rev)
		if not latest or n ~= latest then
			return fail(409, "stale", "A newer revision exists. Comment on the latest revision")
		end
		local rev = live_rev(cur, n)
		local screen = nil
		for _, s in rev.screens do
			if s.id == b.screen then
				screen = s
			end
		end
		local x, y = tonumber(b.x), tonumber(b.y)
		if not screen or not x or not y or x < 0 or x > 1 or y < 0 or y > 1 then
			return fail(400, "place", "Place the comment on a screen")
		end
		local text = clean_text(b.text)
		if not text then
			return fail(400, "text", "Write a comment")
		end
		local r = D.comments.run(did, { action = "add", screen = screen.id, x = x * screen.w, y = y * screen.h, text = text }, who)
		record_origin(cur.sid, r.id, n, fresh.aud)
		fire({ action = "comment", did = did, sid = cur.sid, thread = r.id, rev = n, sessions = { fresh.session } })
		return reply(200, { ok = true, thread = r.id, n = r.n })
	end)
end

local NEEDS = { state = "view", frame = "view", asset = "view", download = "view", identity = "view", comment = "view" }

local function shell(path: string): any
	local csp = "default-src 'none'; script-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; font-src 'none'; "
		.. "connect-src 'self'; frame-src 'self'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'"
	if path == "/r/_/review.js" then
		return reply(200, D.shell.js, "text/javascript; charset=utf-8", { ["cache-control"] = "no-cache" })
	elseif path == "/r/_/review.css" then
		return reply(200, D.shell.css, "text/css; charset=utf-8", { ["cache-control"] = "no-cache" })
	end
	return reply(200, D.shell.page(), "text/html; charset=utf-8", { ["content-security-policy"] = csp })
end

local function handle(req: any): any
	local path = req.path
	if type(path) ~= "string" or #path > 512 then
		return fail(400, "bad_path", "Bad path")
	end
	if path == "/__ping" then
		return reply(200, { ok = true, seeded = seeded })
	end
	for _, r in routes do
		if string.sub(path, 1, #r.prefix) == r.prefix then
			local sid = string.match(path, "^" .. string.gsub(r.prefix, "%-", "%%-") .. "([%x]+)")
			local ctx = {
				sid = sid, did = sid and M.did_of(sid),
				grant = sid and M.grant(sid, req.auth),
				reply = reply, fail = fail, query = parse_query(req.query), json = function()
					return body_json(req)
				end,
			}
			return r.fn(req, ctx)
		end
	end
	if path == "/r/_/review.js" or path == "/r/_/review.css" then
		return shell(path)
	end
	local sid, rest = string.match(path, "^/r/(%x+)(.*)$")
	if not sid or #sid > 32 then
		return fail(404, "not_found", "Not found")
	end
	if rest == "" or rest == "/" or string.match(rest, "^/v/%d+$") then
		if req.method ~= "GET" and req.method ~= "HEAD" then
			return fail(405, "method", "Use GET")
		end
		return shell(path)
	end
	local name = string.match(rest, "^/api/(%a+)$")
	if not name or not (api[name]) then
		return fail(404, "not_found", "Not found")
	end
	local share = load(sid)
	if not share or share.ended then
		return fail(404, "not_found", "This review link does not exist")
	end
	if name == "exchange" or name == "request" then
		return api[name](req, share)
	end
	local g = M.grant(sid, req.auth)
	if not g then
		return reply(401, { error = "no_session", message = "Open the review link again", restricted = share.policy == "restricted" })
	end
	if g.pending and name ~= "state" then
		return fail(403, "pending", "Waiting for the owner to approve your request")
	end
	if not g.pending and not M.allowed(g, NEEDS[name]) then
		return fail(403, "no_access", "Not allowed")
	end
	return api[name](req, share, g)
end

function M.http(req: any): any
	if type(req) ~= "table" then
		return fail(400, "bad_request", "Bad request")
	end
	M.stir(req.entropy)
	if type(req.origin) == "string" and string.match(req.origin, "^http://127%.0%.0%.1:%d+$") then
		local s = server()
		if s.origin ~= req.origin or not s.seen or now() - s.seen > 5 then
			D.store.set(K("server"), { origin = req.origin, seen = now() })
		end
	end
	local ok, res = pcall(handle, req)
	if ok then
		return res
	end
	if type(res) == "table" and res.status then
		return fail(res.status, res.code, res.message)
	end
	print("review_http: " .. tostring(res))
	return fail(500, "internal", "Something went wrong")
end

return M
