--!nonstrict
local SavedNames = require("./saved_names")
-- Web workspace (lane 29, audit 018/213/214): who may edit a Design right
-- now, who else is looking, what changed, named snapshots, and recovery of
-- changes a window or browser could not save. Local only: the service is the
-- one place that decides, windows and browser tabs ask.
--
-- Edit lease (the format's cloud-document-edit-lock, ported): one session edits a
-- Design, the others view it read-only until the lease is free. A lease has
-- a fencing token: every write names the token it holds, and once the lease
-- moves on (takeover, release, expiry, revoked access) that token never
-- works again. Only an explicit claim gets the lease back. A free lease is
-- claimed for a writer that has none yet, so a single desktop window edits
-- exactly as before.
--
--   who = { session, name, kind = "window"|"web", identity, owner }
--   Ws.bind{ zeron, Designs, Edit, Ops, emit, now? }
--   Ws.claim(did, who, takeOver?) / Ws.beat / Ws.release / Ws.status
--   Ws.fence(did, who, lease)       -- raises "edit_locked: ..." when refused
--   Ws.apply(d, who, ops, label, opts) -- per-field conflict check (`was`), one commit
--   Ws.snapshot / Ws.snapshots / Ws.restore
--   Ws.stash / Ws.recover(d, who, mode)
--   Ws.record(entry) / Ws.feed(since, did?)
--   Ws.touch(did, who) / Ws.presence(did)
--
-- Storage: Designs.kv_* only. Presence is memory (it is about now).

local M = {}
local U = require("./util")

M.LEASE_TTL = 45 -- seconds without a heartbeat: the lease is free to claim
M.IDLE = 60 -- seconds without an edit: the holder shows as idle
M.PRESENCE_TTL = 30
M.FEED_MAX = 300
M.SNAP_MAX = 30
M.SNAP_BYTES = 48 * 1024 * 1024 -- (the database takes 64 MB in one value)
M.STASH_OPS = 500
M.OPS_MAX = 500
M.LABEL = 80

-- Props a browser or handoff may change. The desktop editor writes through
-- the ordinary edit call and is not limited by this list.
M.WEB_PROPS = {
	name = true, content = true, x = true, y = true, width = true, height = true, opacity = true,
	enabled = true, rotation = true, fill = true, cornerRadius = true, fontSize = true, fontWeight = true,
	textAlign = true, locked = true,
}

local deps: any = nil
local presence: { [string]: { [string]: any } } = {}

local function now(): number
	return if deps and deps.now then deps.now() else os.time()
end

local function emit(name: string, data: any)
	if deps and deps.emit then
		pcall(deps.emit, name, data)
	end
end

local function kv_get(k: string): any
	return deps.Designs.kv_get(k)
end

local function kv_set(k: string, v: any)
	deps.Designs.kv_set(k, v)
end

local feed_cache: { any }? = nil

function M.bind(d: any)
	deps = d
	presence = {}
	feed_cache = nil
	return M
end

function M.bound(): boolean
	return deps ~= nil
end

-- ── values from callers: checked, never trusted ──────────────────────────

local function label(v: any, max: number?): string?
	if type(v) ~= "string" then
		return nil
	end
	v = string.gsub(v, "%c", " ")
	v = string.gsub(v, "^%s+", "")
	v = string.gsub(v, "%s+$", "")
	if v == "" or not utf8.len(v) then
		return nil
	end
	max = max or M.LABEL
	if #v > max then
		v = string.sub(v, 1, max)
		while #v > 0 and not utf8.len(v) do
			v = string.sub(v, 1, #v - 1)
		end
	end
	return v
end
M.label = label

local function ident(v: any): string?
	if type(v) ~= "string" or #v == 0 or #v > 160 or not string.match(v, "^[%w_%-%.:]+$") then
		return nil
	end
	return v
end
M.ident = ident

-- A caller as the service sees it. Windows are the owner's own; browser
-- sessions come from a grant (web_workspace.luau binds them server-side).
function M.who(v: any): any
	if type(v) ~= "table" then
		return nil
	end
	local session = ident(v.session)
	if not session then
		return nil
	end
	local kind = if v.kind == "web" then "web" else "window"
	return {
		session = session,
		name = label(v.name) or (if kind == "web" then "Browser" else "Design Lab"),
		kind = kind,
		identity = ident(v.identity) or (if kind == "window" then "owner" else session),
		owner = kind == "window" and v.owner ~= false,
	}
end

-- ── edit lease ───────────────────────────────────────────────────────────

-- A Design Lab window's session, handed out here once per window VM: a
-- persisted counter, so it is unique for every window whatever the
-- windows' clocks or random state, and a restart never hands out one a
-- stored lease or stash still names. "win:w-<n>": the "-" keeps it apart
-- from the older 12-letter random sessions (letters and digits only).
-- Reads, then writes, the counter: callers run it one at a time
-- (p29_workspace's ws_session holds a service-wide exclusive). A number is
-- handed out only once it is stored; a counter that can't be read is
-- refused, never started again from 1 (that would hand out a session a
-- stored lease or stash still names).
function M.window_session(): string
	local stored = kv_get("ws:windows")
	local last = if stored == nil then 0 else tonumber(stored)
	if last == nil or last < 0 or last ~= math.floor(last) or last >= 2 ^ 53 then
		error("workspace_unavailable: the window counter is unreadable", 0)
	end
	local n = last + 1
	kv_set("ws:windows", n)
	return "win:w-" .. string.format("%d", n)
end

local function lease_key(did: string): string
	return "ws:lease:" .. did
end

local function read_lease(did: string): any
	local l = kv_get(lease_key(did))
	return if type(l) == "table" and type(l.session) == "string" and type(l.token) == "number" then l else nil
end

local function expired(l: any): boolean
	return now() - (l.beat or 0) > M.LEASE_TTL
end

local function next_token(did: string): number
	local k = "ws:tok:" .. did
	local t = (tonumber(kv_get(k)) or 0) + 1
	kv_set(k, t)
	return t
end

local function version_of(did: string): number?
	local ok, d = pcall(deps.Designs.get, did)
	return if ok and d then d.version else nil
end

-- The lease as `viewer` sees it (the format's CloudDocumentEditLockStatus).
function M.status(did: string, viewer: any?, token: number?): any
	local l = read_lease(did)
	if l and expired(l) then
		l = nil
	end
	local s: any = { held = false, claimable = l == nil, canTakeOver = false, version = version_of(did) }
	if not l then
		return s
	end
	if viewer and l.session == viewer.session and (token == nil or token == l.token) then
		s.held = true
		s.token = l.token
		s.claimable = true
		return s
	end
	local same = viewer ~= nil and l.identity == viewer.identity
	s.holder = {
		name = l.name, kind = l.kind, sameUser = same,
		idle = now() - (l.active or l.since or 0) > M.IDLE, since = l.since,
	}
	-- the file format: the owner may take over, and so may the holder's own user elsewhere.
	s.canTakeOver = viewer ~= nil and (viewer.owner == true or same)
	-- A stale token in the same session: the lease moved on and came back.
	if viewer and l.session == viewer.session then
		s.stale = true
	end
	return s
end

local function lease_event(did: string, l: any?, lost: any?)
	emit("ws_lease", {
		did = did,
		holder = if l then { session = l.session, name = l.name, kind = l.kind, token = l.token } else nil,
		lost = lost,
	})
end

function M.claim(did: string, who: any, takeOver: boolean?): any
	assert(who and who.session, "claim needs a session")
	local l = read_lease(did)
	local free = l == nil or expired(l) or l.session == who.session
	local before = l
	if not free then
		local s = M.status(did, who)
		if not (takeOver and s.canTakeOver) then
			s.refused = if takeOver then "takeover_not_allowed" else "held"
			return s
		end
	end
	local t = now()
	local token = next_token(did)
	local fresh = { session = who.session, token = token, name = who.name, kind = who.kind, identity = who.identity, since = t, beat = t, active = t }
	kv_set(lease_key(did), fresh)
	local lost = nil
	if before and before.session ~= who.session then
		lost = { session = before.session, name = before.name, by = who.name, takeover = not expired(before) }
		-- The loser's next write is refused by its token: record why, for its window.
		kv_set("ws:lost:" .. did .. ":" .. before.session, { by = who.name, at = t, takeover = lost.takeover })
	end
	lease_event(did, fresh, lost)
	M.touch(did, who, true)
	local s = M.status(did, who, token)
	s.taken = lost ~= nil and lost.takeover or nil
	return s
end

function M.beat(did: string, who: any, token: number?): any
	local l = read_lease(did)
	M.touch(did, who)
	if l and l.session == who.session and l.token == token and not expired(l) then
		l.beat = now()
		kv_set(lease_key(did), l)
	end
	local s = M.status(did, who, token)
	local lost = kv_get("ws:lost:" .. did .. ":" .. who.session)
	if lost and not s.held then
		s.lost = lost
	end
	return s
end

function M.release(did: string, who: any, token: number?): boolean
	local l = read_lease(did)
	if l and l.session == who.session and l.token == token then
		kv_set(lease_key(did), nil)
		lease_event(did, nil, nil)
		return true
	end
	return false
end

-- Drops every lease and presence entry of a revoked browser identity
-- (Share.on: revoked, rights, rotated). Their next write is fenced anyway;
-- this frees the Design at once for others.
function M.drop_identity(did: string?, identity: string): number
	local n = 0
	local dids = {}
	if did then
		dids = { did }
	else
		for d in presence do
			table.insert(dids, d)
		end
		for _, r in (deps.Designs.list and deps.Designs.list() or {}) do
			if not table.find(dids, r.did) then
				table.insert(dids, r.did)
			end
		end
	end
	for _, d in dids do
		local l = read_lease(d)
		if l and l.identity == identity then
			kv_set(lease_key(d), nil)
			kv_set("ws:lost:" .. d .. ":" .. l.session, { by = "access change", at = now(), revoked = true })
			lease_event(d, nil, { session = l.session, name = l.name, revoked = true })
			n += 1
		end
		local here = presence[d]
		if here then
			for s, p in here do
				if p.identity == identity then
					here[s] = nil
				end
			end
			emit("ws_presence", { did = d, here = M.presence(d) })
		end
	end
	return n
end

-- A write from `who` holding `lease = {session, token}`. Raises
-- "edit_locked: ..." when refused; returns the token the write runs under.
-- Run it inside the Design's `exclusive` so nothing moves between the
-- check and the commit.
function M.fence(did: string, who: any, token: number?): number
	local l = read_lease(did)
	if l and not expired(l) then
		if l.session ~= who.session then
			error("edit_locked: " .. (l.name or "Someone") .. " is editing", 0)
		end
		-- (No token yet: this session's first write, before its claim answered.)
		if token ~= nil and l.token ~= token then
			error("edit_locked: editing moved to another session, claim it again", 0)
		end
		l.beat = now()
		l.active = l.beat
		kv_set(lease_key(did), l)
		return l.token
	end
	-- Free (or expired). A token from before means this session lost the lease:
	-- final for that token, as the reference editor. Without one, claim it for the writer.
	if token ~= nil then
		error("edit_locked: editing moved to another session, claim it again", 0)
	end
	local s = M.claim(did, who, false)
	if not s.held then
		error("edit_locked: " .. ((s.holder and s.holder.name) or "Someone") .. " is editing", 0)
	end
	return s.token
end

-- Window writes through service.luau's serve(): the calls that change a
-- Design. `copy` only with `cut`.
M.WRITE_CALLS = { edit = true, undo = true, redo = true, undo_to = true, copy = true }

-- From service.luau's serve(), inside the Design's exclusive, before the
-- call runs. A call without `lease` is not fenced (agents' tools and older
-- windows keep `expectedVersion`). Sets `M.writer` for the feed; the caller
-- clears it with `M.done_call()`.
function M.fence_call(name: string, args: any)
	if not deps or not M.WRITE_CALLS[name] or type(args) ~= "table" or type(args.did) ~= "string" then
		return
	end
	if name == "copy" and args.cut ~= true then
		return
	end
	local l = args.lease
	if type(l) ~= "table" then
		return
	end
	local session = ident(l.session)
	if not session or string.sub(session, 1, 4) ~= "win:" then
		error("bad_params: a window lease names a window session", 0)
	end
	local who = M.who({ session = session, name = l.name, kind = "window" })
	local token = if type(l.token) == "number" then l.token else nil
	M.fence(args.did, who, token)
	M.writer = who
end

function M.done_call()
	M.writer = nil
end

-- ── presence ─────────────────────────────────────────────────────────────

function M.touch(did: string, who: any, quiet: boolean?)
	if not who then
		return
	end
	local here = presence[did]
	if not here then
		here = {}
		presence[did] = here
	end
	local was = here[who.session]
	here[who.session] = { session = who.session, name = who.name, kind = who.kind, identity = who.identity, at = now() }
	if not was and not quiet then
		emit("ws_presence", { did = did, here = M.presence(did) })
	end
end

function M.leave(did: string, who: any)
	local here = presence[did]
	if here and who and here[who.session] then
		here[who.session] = nil
		emit("ws_presence", { did = did, here = M.presence(did) })
	end
end

function M.presence(did: string): { any }
	local here = presence[did]
	local out = {}
	if not here then
		return out
	end
	local t = now()
	local l = read_lease(did)
	for s, p in here do
		local ttl = if p.kind == "agent" then 120 else M.PRESENCE_TTL
		if t - p.at > ttl then
			here[s] = nil
		else
			table.insert(out, { session = s, name = p.name, kind = p.kind, at = p.at,
				editing = l ~= nil and l.session == s and not expired(l) })
		end
	end
	table.sort(out, function(a, b)
		if a.editing ~= b.editing then
			return a.editing
		end
		return a.at > b.at
	end)
	return out
end

-- ── activity feed (live change notifications) ────────────────────────────

local function feed_list(): { any }
	if feed_cache then
		return feed_cache
	end
	local f = kv_get("ws:feed")
	feed_cache = if type(f) == "table" then f else {}
	return feed_cache :: { any }
end

-- `e = { did, name, version, by, who, label, session? }`
function M.record(e: any): any
	local list = feed_list()
	local seq = (tonumber(kv_get("ws:feedseq")) or 0) + 1
	kv_set("ws:feedseq", seq)
	local entry = {
		seq = seq, did = e.did, name = label(e.name, 120) or "Design", version = e.version,
		by = label(e.by, 24) or "person", who = label(e.who) or "Someone", label = label(e.label) or "Edit",
		session = e.session, at = now(),
	}
	table.insert(list, entry)
	while #list > M.FEED_MAX do
		table.remove(list, 1)
	end
	kv_set("ws:feed", list)
	emit("ws_feed", entry)
	return entry
end

-- Entries after `since`, oldest first; only `did`'s when given.
function M.feed(since: number?, did: string?, limit: number?): { any }
	local out = {}
	for _, e in feed_list() do
		if e.seq > (since or 0) and (did == nil or e.did == did) then
			table.insert(out, e)
		end
	end
	local max = limit or 100
	while #out > max do
		table.remove(out, 1)
	end
	return out
end

function M.feed_head(): number
	return tonumber(kv_get("ws:feedseq")) or 0
end

-- The writer of the commit that is running now (set around a fenced write),
-- so the feed says who it was and skips the writer's own window.
M.writer = nil :: any

-- From service.luau's tell_changed.
function M.changed(d: any, c: any, by: string?, what: string?, chat: string?)
	if not deps or not c then
		return
	end
	local w = M.writer
	local who = if w then w.name elseif by == "agent" or chat then "Agent" else "Design Lab"
	M.record({ did = d.did, name = d.name, version = c.version, by = if w and w.kind == "web" then "web" else (by or "person"),
		who = who, label = what, session = if w then w.session else nil })
	if chat then
		M.touch(d.did, { session = "agent:" .. tostring(chat), name = "Agent", kind = "agent", identity = "owner" }, true)
	end
end

-- Tells windows about a change  made (outside a window's own edit
-- call): service's tell_changed when given, so the feed records .
function M.tell(d: any, change: any, who: any, what: string?, tell_changed: any?)
	if not change then
		return
	end
	local prev = M.writer
	M.writer = who
	local ok, e = pcall(function()
		if tell_changed then
			tell_changed(d, change, "person", what or "Edit")
		else
			M.changed(d, change, "person", what)
		end
	end)
	M.writer = prev
	if not ok then
		error(e, 0)
	end
end

-- ── ownership ────────────────────────────────────────────────────────────

-- `{ owner, role = "owner"|"editor"|"viewer", origin = "local"|"shared", sharedBy? }`
function M.meta(did: string): any
	local m = kv_get("ws:meta:" .. did)
	if type(m) ~= "table" then
		return { owner = "You", role = "owner", origin = "local" }
	end
	return m
end

function M.set_meta(did: string, m: any)
	kv_set("ws:meta:" .. did, {
		owner = label(m.owner) or "You",
		role = if m.role == "viewer" or m.role == "editor" then m.role else "owner",
		origin = if m.origin == "shared" then "shared" else "local",
		sharedBy = label(m.sharedBy),
		docId = ident(m.docId),
	})
end

-- Designs grouped as the workspace shows them.
function M.workspace(): any
	local mine, shared = {}, {}
	for _, r in deps.Designs.list() do
		local m = M.meta(r.did)
		local row = { did = r.did, name = r.name, version = r.version, updated = r.updated, owner = m.owner, role = m.role,
			here = #M.presence(r.did), editing = (function()
				local l = read_lease(r.did)
				return if l and not expired(l) then l.name else nil
			end)() }
		table.insert(if m.origin == "shared" then shared else mine, row)
	end
	-- (nothing on this machine marks a Design shared with it yet: the list is
	-- left out until something does, rather than shown empty)
	return { mine = mine, shared = if #shared > 0 then shared else nil, head = M.feed_head() }
end

-- ── snapshots ────────────────────────────────────────────────────────────

local function snaps(did: string): { any }
	local s = kv_get("ws:snaps:" .. did)
	return if type(s) == "table" then s else {}
end

function M.snapshots(did: string): { any }
	local out = table.clone(snaps(did))
	table.sort(out, function(a, b)
		return a.n > b.n
	end)
	return out
end

function M.snapshot(d: any, who: any?, name: any?): any
	local text = deps.zeron.json.encode(d.doc)
	if #text > M.SNAP_BYTES then
		error(string.format("too_big: this design is %.1f MB, a snapshot holds at most %d MB", #text / 1048576, M.SNAP_BYTES // 1048576), 0)
	end
	local list = snaps(d.did)
	local n = 0
	for _, s in list do
		n = math.max(n, s.n)
	end
	n += 1
	local row = { n = n, label = label(name) or ("Snapshot " .. n), version = d.version, at = now(),
		by = if who then who.name else "Design Lab", agent = if who and who.kind == "agent" then true else nil, bytes = #text }
	kv_set("ws:snap:" .. d.did .. ":" .. n, text)
	table.insert(list, row)
	while #list > M.SNAP_MAX do
		-- the oldest one an agent saved goes first, so a run of theirs never
		-- pushes out a person's (rows from before `agent` have only the name)
		local at = 1
		for i = 1, #list - 1 do
			if list[i].agent or list[i].by == "Agent" then
				at = i
				break
			end
		end
		local old = table.remove(list, at) :: any
		kv_set("ws:snap:" .. d.did .. ":" .. old.n, nil)
	end
	kv_set("ws:snaps:" .. d.did, list)
	emit("ws_snapshots", { did = d.did })
	return row
end

local function snap_doc(did: string, n: number): any
	local text = kv_get("ws:snap:" .. did .. ":" .. tostring(n))
	if type(text) ~= "string" then
		error("not_found: no snapshot " .. tostring(n), 0)
	end
	local doc = deps.zeron.json.decode(text)
	if type(doc) ~= "table" then
		error("bad_snapshot: snapshot " .. tostring(n) .. " cannot be read", 0)
	end
	return doc
end

-- Restores snapshot `n`: as one undoable step of `d` (the caller fenced the
-- write), or with `copy` as a new Design beside it.
function M.restore(d: any, n: number, copy: boolean?): any
	local doc = snap_doc(d.did, n)
	local row = nil
	for _, s in snaps(d.did) do
		if s.n == n then
			row = s
		end
	end
	if copy then
		local c = deps.Designs.create(d.name .. " (" .. (if row then row.label else "snapshot") .. ")", doc)
		M.set_meta(c.did, M.meta(d.did))
		emit("designs", {})
		return { did = c.did, name = c.name, version = c.version, copy = true }
	end
	doc.children = doc.children or {}
	d.doc = doc
	local c = deps.Designs.commit(d, "Restore " .. (if row then row.label else "snapshot"), "person")
	return { did = d.did, version = d.version, change = c }
end

-- ── conflict-checked ops (browser and handoff) ───────────────────────────

local function same(a: any, b: any): boolean
	if a == b then
		return true
	end
	if type(a) == "number" and type(b) == "number" then
		return math.abs(a - b) < 1e-6
	end
	if type(a) ~= "table" or type(b) ~= "table" then
		return false
	end
	for k, v in a do
		if not same(v, b[k]) then
			return false
		end
	end
	for k in b do
		if a[k] == nil then
			return false
		end
	end
	return true
end
M.same = same

-- ── fills a browser may write ───────────────────────────────────────────
--
-- A fill is a colour ("#RRGGBB[AA]" or a "$variable"), a { type = "color" },
-- { type = "gradient" } or { type = "image" } paint, or a list of those;
-- `false` takes the fill away. Image paints may name only pictures linked to
-- the Design (`urls`).

local MODES = { cover = true, contain = true, stretch = true }
local GRADIENTS = { linear = true, radial = true, angular = true }

local function hex(v: any): string?
	if type(v) == "string" and (string.match(v, "^#%x%x%x%x%x%x$") or string.match(v, "^#%x%x%x%x%x%x%x%x$")) then
		return string.upper(v)
	end
	return nil
end

local function variable(v: any): string?
	if type(v) == "string" and #v <= 120 and string.match(v, "^%$[%w%._/%-]+$") then
		return v
	end
	return nil
end

local function num(v: any, lo: number, hi: number): number?
	if type(v) == "number" and v == v and v >= lo and v <= hi then
		return v
	end
	return nil
end

local function clean_paint(v: any, urls: any?): (any?, string?)
	local c = hex(v) or variable(v)
	if c then
		return c
	end
	if type(v) ~= "table" then
		return nil, "fill must be a colour, gradient or picture"
	end
	local out: any = {}
	if v.opacity ~= nil then
		out.opacity = num(v.opacity, 0, 1)
		if out.opacity == nil then
			return nil, "fill opacity is between 0 and 1"
		end
	end
	if v.enabled ~= nil then
		if type(v.enabled) ~= "boolean" then
			return nil, "fill enabled is true or false"
		end
		out.enabled = v.enabled
	end
	if v.blendMode ~= nil then
		if type(v.blendMode) ~= "string" or not string.match(v.blendMode, "^%a+$") or #v.blendMode > 20 then
			return nil, "bad blend mode"
		end
		out.blendMode = v.blendMode
	end
	if v.type == "color" then
		out.type = "color"
		out.color = hex(v.color) or variable(v.color)
		if not out.color then
			return nil, "fill colour must be #RRGGBB or #RRGGBBAA"
		end
	elseif v.type == "gradient" then
		local kind = v.gradientType or "linear"
		if not GRADIENTS[kind] then
			return nil, "gradient is linear, radial or angular"
		end
		if type(v.colors) ~= "table" or #v.colors < 2 or #v.colors > 16 then
			return nil, "a gradient has 2 to 16 colour stops"
		end
		out.type, out.gradientType, out.colors = "gradient", kind, {}
		for i, stop in v.colors do
			local col = hex(stop) or variable(stop)
			if col then
				out.colors[i] = col
			elseif type(stop) == "table" then
				local sc = hex(stop.color) or variable(stop.color)
				if not sc then
					return nil, "gradient stop colours must be #RRGGBB or #RRGGBBAA"
				end
				local pos = if stop.position == nil then nil else num(stop.position, 0, 1)
				if stop.position ~= nil and pos == nil then
					return nil, "gradient stop positions are between 0 and 1"
				end
				out.colors[i] = { color = sc, position = pos }
			else
				return nil, "bad gradient stop"
			end
		end
		if v.rotation ~= nil then
			out.rotation = num(v.rotation, -3600, 3600)
			if out.rotation == nil then
				return nil, "gradient rotation must be a number of degrees"
			end
		end
		if v.center ~= nil then
			local x = type(v.center) == "table" and num(v.center.x, -10, 10)
			local y = type(v.center) == "table" and num(v.center.y, -10, 10)
			if not x or not y then
				return nil, "bad gradient centre"
			end
			out.center = { x = x, y = y }
		end
		if v.size ~= nil then
			local w = type(v.size) == "table" and num(v.size.width, 0, 100)
			local h = type(v.size) == "table" and num(v.size.height, 0, 100)
			if not w or not h then
				return nil, "bad gradient size"
			end
			out.size = { width = w, height = h }
		end
	elseif v.type == "image" then
		if type(v.url) ~= "string" or #v.url == 0 or #v.url > 2048 then
			return nil, "a picture fill needs a picture"
		end
		if not (type(urls) == "table" and urls[v.url]) then
			return nil, "that picture is not in this design"
		end
		out.type, out.url = "image", v.url
		if v.mode ~= nil then
			if not MODES[v.mode] then
				return nil, "picture fit is cover, contain or stretch"
			end
			out.mode = v.mode
		end
	else
		return nil, "fill must be a colour, gradient or picture"
	end
	return out
end

-- A fill from outside, cleaned: a value for the document, or nil and why.
-- `false` comes back as U.NULL (the fill is unset).
function M.clean_fill(v: any, urls: any?): (any?, string?)
	if v == false then
		return U.NULL
	end
	if type(v) == "table" and v[1] ~= nil then
		if #v > 8 then
			return nil, "at most 8 fills"
		end
		local out = {}
		for i, p in v do
			local c, why = clean_paint(p, urls)
			if c == nil then
				return nil, why
			end
			out[i] = c
		end
		return out
	end
	return clean_paint(v, urls)
end

-- One comparable form of a fill: what it paints, not how it is spelled
-- ("#abc123" and { type = "color", color = "#ABC123FF" } are the same; no
-- fill, `false` and an empty list are the same).
local function canon(v: any): any
	if v == nil or v == false or U.is_null(v) then
		return "none"
	end
	if type(v) == "string" then
		local h = hex(v)
		if h and #h == 7 then
			return h .. "FF"
		end
		return h or v
	end
	if type(v) ~= "table" then
		return v
	end
	if v[1] ~= nil or next(v) == nil then
		if #v == 0 then
			return "none"
		elseif #v == 1 then
			return canon(v[1])
		end
		local out = {}
		for i, p in v do
			out[i] = canon(p)
		end
		return out
	end
	if v.type == "color" and (v.opacity == nil or v.opacity == 1) and v.enabled ~= false and (v.blendMode == nil or v.blendMode == "normal") then
		return canon(v.color)
	end
	local out = {}
	for k, x in v do
		if k == "color" then
			out[k] = canon(x)
		elseif k == "colors" and type(x) == "table" then
			local stops = {}
			for i, stop in x do
				stops[i] = if type(stop) == "table" then { color = canon(stop.color), position = stop.position } else { color = canon(stop) }
			end
			out[k] = stops
		elseif k ~= SavedNames.KEY then
			out[k] = x
		end
	end
	if out.type == "gradient" and out.gradientType == nil then
		out.gradientType = "linear"
	end
	return out
end
M.canon = canon

-- Checks one op from outside; returns a clean op or nil and why. `urls`:
-- the picture urls the Design links (image fills may name only those).
function M.clean_op(op: any, urls: any?): (any?, string?)
	if type(op) ~= "table" then
		return nil, "not an op"
	end
	local id = ident(op.id)
	if not id then
		return nil, "bad layer id"
	end
	if op.op == "delete" then
		return { op = "delete", id = id, was = if type(op.was) == "table" then op.was else nil }
	elseif op.op == "update" then
		if type(op.props) ~= "table" then
			return nil, "update needs props"
		end
		local props, n = {}, 0
		for k, v in op.props do
			if not M.WEB_PROPS[k] then
				return nil, "cannot change " .. tostring(k) .. " here"
			end
			if k == "name" or k == "content" then
				if type(v) ~= "string" or #v > 20000 or not utf8.len(v) then
					return nil, tostring(k) .. " must be text"
				end
			elseif k == "fill" then
				local f, why = M.clean_fill(v, urls)
				if f == nil then
					return nil, why
				end
				v = f
			elseif k == "enabled" or k == "locked" then
				if type(v) ~= "boolean" then
					return nil, tostring(k) .. " must be true or false"
				end
			elseif k == "textAlign" then
				if v ~= "left" and v ~= "center" and v ~= "right" and v ~= "justify" then
					return nil, "bad text alignment"
				end
			else
				if type(v) ~= "number" or v ~= v or math.abs(v) > 1e6 then
					return nil, tostring(k) .. " must be a number"
				end
				if (k == "width" or k == "height" or k == "fontSize") and v < 0 then
					return nil, tostring(k) .. " cannot be negative"
				end
				if k == "opacity" and (v < 0 or v > 1) then
					return nil, "opacity is between 0 and 1"
				end
			end
			props[k] = v
			n += 1
		end
		if n == 0 then
			return nil, "update needs props"
		end
		return { op = "update", id = id, props = props, was = if type(op.was) == "table" then op.was else nil }
	end
	return nil, "unknown op " .. tostring(op.op)
end

-- A prop the document leaves out has its default.
local DEFAULTS = { x = 0, y = 0, opacity = 1, enabled = true, locked = false, rotation = 0 }

local function current(node: any, k: string): any
	local cur = node[k]
	if cur == nil or U.is_null(cur) then
		cur = DEFAULTS[k]
	end
	if cur == nil and k == "fill" then
		return false
	end
	return cur
end

local function differs(k: string, a: any, b: any): boolean
	if k == "fill" then
		return not same(canon(a), canon(b))
	end
	return not same(a, b)
end

-- Per field: the props of an update whose value the sender saw (`was`) is
-- no longer the value now, unless it already is the sender's new value. A
-- prop the sender didn't report is not checked. Returns the conflicting
-- field names (sorted) or nil; a delete conflicts when renamed since.
-- `ahead` holds what earlier ops of the same batch set on this node: a
-- second change to a field before the first was acknowledged carries the
-- first one's value as `was`, and is checked against it, not the document.
local function conflicts_of(node: any, op: any, ahead: any?): { string }?
	if op.op == "delete" then
		if op.was and op.was.name ~= nil and not same(node.name, op.was.name) then
			return { "name" }
		end
		return nil
	end
	local out = {}
	for k, v in op.props do
		local seen = if op.was then op.was[k] else nil
		if seen ~= nil then
			local cur = if ahead and ahead[k] ~= nil then ahead[k] else current(node, k)
			if differs(k, cur, seen) and differs(k, cur, if U.is_null(v) then false else v) then
				table.insert(out, k)
			end
		end
	end
	table.sort(out)
	return if #out > 0 then out else nil
end

-- Runs `runs` (each { i, op }) on one draft of `d`, retrying without any op
-- that fails (a failed op may have changed the draft half way). Leaves the
-- draft finished when something ran, rolled back otherwise. Returns the
-- `i`s that ran and the failures { i, why }.
local function run_all(d: any, runs: { any }): ({ number }, { any }, boolean)
	local good = table.clone(runs)
	local failed = {}
	while true do
		local draft = deps.Edit.draft(d)
		local bad = nil
		local why = nil
		for k, r in good do
			local ok, e = pcall(deps.Ops.run, draft, { r.op })
			if not ok then
				bad = k
				why = if type(e) == "table" and e.draft_error then e.draft_error else tostring(e)
				break
			end
		end
		if not bad then
			if #good > 0 then
				draft:finish()
			else
				deps.Designs.rollback(d)
			end
			break
		end
		deps.Designs.rollback(d)
		table.insert(failed, { i = good[bad].i, why = why })
		table.remove(good, bad)
	end
	local ran = {}
	for _, r in good do
		table.insert(ran, r.i)
	end
	return ran, failed, #good > 0
end

local function commit_as(d: any, who: any, what: string): any
	local prev = M.writer
	M.writer = who
	local ok, res = pcall(deps.Designs.commit, d, what, "person")
	M.writer = prev
	if not ok then
		deps.Designs.rollback(d)
		error(res, 0)
	end
	return res
end

-- Applies browser/handoff ops to `d` as one commit. The caller holds the
-- Design's exclusive and fenced the lease. Checked per field: the fields of
-- an update that nobody changed since apply, each changed one comes back as
-- a conflict with its value now. `opts.urls`: the Design's picture urls.
-- Returns { version, applied = {i}, conflicts = { {i, id, field?, why, now?,
-- rejected?} }, change }.
function M.apply(d: any, who: any, ops: any, what: string?, opts: any?): any
	if type(ops) ~= "table" then
		error("bad_params: ops is a list", 0)
	end
	if #ops > M.OPS_MAX then
		error("bad_params: at most " .. M.OPS_MAX .. " ops at once", 0)
	end
	local urls = if type(opts) == "table" then opts.urls else nil
	local check = deps.Edit.draft(d)
	local runs, conflicts = {}, {}
	local ahead: { [string]: { [string]: any } } = {}
	for i, raw in ops do
		local op, why = M.clean_op(raw, urls)
		if not op then
			table.insert(conflicts, { i = i, id = type(raw) == "table" and ident(raw.id) or nil, why = why or "bad op", rejected = true })
			continue
		end
		local f = check:find(op.id)
		if not f then
			table.insert(conflicts, { i = i, id = op.id, why = "deleted since" })
			continue
		end
		local fields = conflicts_of(f.node, op, ahead[op.id])
		if fields and op.op == "delete" then
			table.insert(conflicts, { i = i, id = op.id, field = "name", why = "renamed since", now = { name = f.node.name } })
			continue
		end
		local props = op.props
		if fields then
			props = table.clone(op.props)
			for _, k in fields do
				props[k] = nil
				table.insert(conflicts, { i = i, id = op.id, field = k, why = k .. " changed since", now = { [k] = current(f.node, k) } })
			end
			if next(props) == nil then
				continue
			end
		end
		if op.op ~= "delete" then
			local mine = ahead[op.id] or {}
			ahead[op.id] = mine
			for k, v in props do
				mine[k] = if U.is_null(v) then current({}, k) else v
			end
		end
		table.insert(runs, { i = i, op = if op.op == "delete" then { op = "delete", ids = { op.id } } else { op = "update", id = op.id, props = props } })
	end
	local ran, failed, any = run_all(d, runs)
	for _, fl in failed do
		table.insert(conflicts, { i = fl.i, id = type(ops[fl.i]) == "table" and ident(ops[fl.i].id) or nil, why = fl.why, rejected = true })
	end
	table.sort(conflicts, function(a, b)
		if a.i ~= b.i then
			return a.i < b.i
		end
		return tostring(a.field) < tostring(b.field)
	end)
	local change = if any then commit_as(d, who, label(what) or "Browser edit") else nil
	return { version = d.version, applied = ran, conflicts = conflicts, change = change }
end

-- ── recovery of refused writes ───────────────────────────────────────────

local function stash_key(did: string, session: string): string
	return "ws:stash:" .. did .. ":" .. session
end

-- Numbers every change of a window's stash (kept, also once the stash is
-- gone), so the window can tell a late reply from the newest.
function M.stash_rev(did: string, who: any): number
	return math.floor(tonumber(kv_get("ws:stashrev:" .. did .. ":" .. who.session)) or 0)
end

local function bump_rev(did: string, who: any): number
	local n = M.stash_rev(did, who) + 1
	kv_set("ws:stashrev:" .. did .. ":" .. who.session, n)
	return n
end

-- A stash row as stored: { ops, labels, ids, marks, base, at }. Each
-- refused write is one entry: labels[i], ids[i] (stable, never reused) and
-- marks[i] (where its ops end). Returns a checked copy, or nil when there is
-- nothing (or nothing usable) to recover. A row from before ids gets them
-- here, the same every time ("l1".."ln" in order); without its marks its
-- entries can be taken only together: -1 marks a boundary not known (kept
-- as a number: a stored list has no holes), the last is always known.
local function row(s: any): any?
	if type(s) ~= "table" or type(s.ops) ~= "table" or type(s.labels) ~= "table" then
		return nil
	end
	local n = #s.labels
	if n == 0 or #s.ops == 0 then
		return nil
	end
	local ids, marks = {}, {}
	local idsOk = type(s.ids) == "table" and #s.ids == n
	local seenId = {}
	for i = 1, n do
		local id = idsOk and s.ids[i] or nil
		if type(id) ~= "string" or seenId[id] then
			idsOk = false
			break
		end
		seenId[id] = true
		ids[i] = id
	end
	if not idsOk then
		for i = 1, n do
			ids[i] = "l" .. tostring(i)
		end
	end
	local marksOk = type(s.marks) == "table" and #s.marks == n
	local last = 0
	if marksOk then
		for i = 1, n do
			local m = s.marks[i]
			if m == -1 and i < n then
				marks[i] = -1
			elseif type(m) == "number" and m >= last and m <= #s.ops and m == math.floor(m) then
				marks[i] = m
				last = m
			else
				marksOk = false
				break
			end
		end
	end
	if not marksOk or marks[n] ~= #s.ops then
		marks = table.create(n, -1)
		marks[n] = #s.ops
	end
	return { ops = table.clone(s.ops), labels = table.clone(s.labels), ids = ids, marks = marks, base = s.base, at = s.at }
end

local function summary(r: any?): any?
	if not r then
		return nil
	end
	return { count = #r.labels, ops = #r.ops, labels = r.labels, ids = r.ids, at = r.at, base = r.base }
end

-- Keeps ops a window could not save (refused by the lease) for recovery:
-- one entry with its own id, all of the write's ops or none. Returns the
-- stash and its new number. Raises "stash_full" when the write's ops don't
-- fit under STASH_OPS (with what is kept, or alone): nothing changes then,
-- not the row, its ids nor its number.
function M.stash(did: string, who: any, ops: any, what: string?, base: number?): (any, number?)
	if type(ops) ~= "table" or #ops == 0 then
		return nil, nil
	end
	local key = stash_key(did, who.session)
	-- (a row that can't be read is replaced: nothing in it could be recovered)
	local s = row(kv_get(key)) or { ops = {}, labels = {}, ids = {}, marks = {}, base = base, at = now() }
	if #s.ops + #ops > M.STASH_OPS then
		if #s.ops == 0 then
			error("stash_full: this change is too large to keep for recovery", 0)
		end
		error("stash_full: too many unsaved changes are waiting; recover or discard them first", 0)
	end
	local rev = bump_rev(did, who)
	for _, op in ops do
		table.insert(s.ops, op)
	end
	local n = #s.labels + 1
	s.labels[n] = label(what) or "Edit"
	s.ids[n] = "c" .. tostring(rev)
	s.marks[n] = #s.ops
	s.at = now()
	kv_set(key, s)
	return summary(s), rev
end

function M.stashed(did: string, who: any): any
	return summary(row(kv_get(stash_key(did, who.session))))
end

-- mode: "discard", "retry" (on `d`, the caller fenced it), "copy" (a new
-- Design from `d` with the changes; ops that cannot apply are skipped).
-- `ids`: the entries the window showed, in order. They must be the stash's
-- first entries exactly; anything else (a second click, an answer that
-- came late, changes already recovered) removes nothing and returns
-- `stale` with what is kept now. Entries after them (refused while the
-- window's answer was on the way) stay. Without `ids` (a caller that shows
-- no list): every entry, and an empty stash raises "nothing".
-- Returns what stays (`stash`, nil when nothing) and `stash_rev`. Raises,
-- removing nothing, when it cannot be done.
function M.recover(d: any, who: any, mode: string, ids: any?): any
	if mode ~= "discard" and mode ~= "retry" and mode ~= "copy" then
		error("bad_params: mode is discard, retry or copy", 0)
	end
	if ids ~= nil then
		local okIds = type(ids) == "table" and #ids > 0 and #ids <= 10000
		if okIds then
			for _, id in ids do
				if type(id) ~= "string" or #id > 40 then
					okIds = false
					break
				end
			end
		end
		if not okIds then
			error("bad_params: ids is the list of shown changes", 0)
		end
	end
	local key = stash_key(d.did, who.session)
	local s = row(kv_get(key))
	local function stale(): any
		return { stale = true, stash = summary(s), stash_rev = M.stash_rev(d.did, who) }
	end
	if not s then
		if ids then
			return stale()
		end
		error("nothing: no unsaved changes", 0)
	end
	local n = #s.labels
	local k = n
	if ids then
		k = #ids
		if k > n then
			return stale()
		end
		for i = 1, k do
			if ids[i] ~= s.ids[i] then
				return stale()
			end
		end
		if s.marks[k] == -1 then
			-- inside a group from before marks: shown only part of it
			return stale()
		end
	end
	local upto = s.marks[k]
	local labels = table.move(s.labels, 1, k, 1, {})
	local runs = {}
	for i = 1, upto do
		table.insert(runs, { i = i, op = s.ops[i] })
	end
	-- Takes the recovered entries out, explicitly: the row goes when nothing
	-- stays, and with it why editing was lost.
	local function settle(r: any): any
		local rest = nil
		if k >= n then
			kv_set(key, nil)
			kv_set("ws:lost:" .. d.did .. ":" .. who.session, nil)
		else
			rest = { ops = {}, labels = {}, ids = {}, marks = {}, base = s.base, at = s.at }
			for i = upto + 1, #s.ops do
				table.insert(rest.ops, s.ops[i])
			end
			for i = k + 1, n do
				table.insert(rest.labels, s.labels[i])
				table.insert(rest.ids, s.ids[i])
				rest.marks[i - k] = if s.marks[i] == -1 then -1 else s.marks[i] - upto
			end
			kv_set(key, rest)
		end
		r.stash_rev = bump_rev(d.did, who)
		r.stash = summary(row(rest))
		return r
	end
	if mode == "discard" then
		return settle({ discarded = k })
	end
	local what = if #labels == 1 then labels[1] else "Recovered changes"
	if mode == "retry" then
		local ran, failed = run_all(d, runs)
		if #failed > 0 then
			if #ran > 0 then
				deps.Designs.rollback(d)
			end
			error("conflict: " .. failed[1].why .. ". Apply them to a copy instead", 0)
		end
		local c = commit_as(d, who, what)
		return settle({ version = d.version, change = c })
	end
	local doc = deps.zeron.json.decode(deps.zeron.json.encode(d.doc))
	local copy = deps.Designs.create(d.name .. " (your changes)", doc)
	M.set_meta(copy.did, M.meta(d.did))
	local ran, failed, any = run_all(copy, runs)
	if any then
		commit_as(copy, who, what)
	end
	emit("designs", {})
	return settle({ did = copy.did, name = copy.name, version = copy.version, applied = #ran, skipped = #failed })
end

-- ── handoff files (browser storage → desktop) ────────────────────────────

M.HANDOFF = "zeron-web-handoff/1"

-- Reads a handoff file's text: { did?, docId?, name, base, ops, owner? }.
-- Never carries credentials; anything that looks like one is refused.
function M.read_handoff(text: any): (any?, string?)
	if type(text) ~= "string" or #text == 0 then
		return nil, "empty file"
	end
	if #text > 4 * 1024 * 1024 then
		return nil, "the file is over 4 MB"
	end
	local ok, h = pcall(deps.zeron.json.decode, text)
	if not ok or type(h) ~= "table" or h.format ~= M.HANDOFF then
		return nil, "not a browser handoff file"
	end
	if h.token ~= nil or h.bearer ~= nil or h.auth ~= nil or h.session ~= nil then
		return nil, "the file carries credentials, refused"
	end
	if type(h.ops) ~= "table" then
		return nil, "the file has no changes"
	end
	return {
		did = ident(h.did), docId = ident(h.docId), name = label(h.name, 120) or "Browser changes",
		base = tonumber(h.base), ops = h.ops, owner = label(h.owner), identity = label(h.identity, 64),
	}, nil
end

return M
