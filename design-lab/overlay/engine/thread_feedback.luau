--!nonstrict
-- Design Lab feedback service (audit 200–205), over zeron.db and the held
-- Designs. Pure rules: engine/thread_rules.luau. Calls are installed by
-- engine/ext/p27_feedback.luau; the window side is tab/thread_panel.luau.
--
-- Comment rows stay in engine/comments.luau (one source of truth, the one
-- lane 28 syncs guest pins through). This module never re-inserts or copies a
-- comment row: moving a pin rewrites its place under the same id, bulk
-- actions go through Comments.run one id at a time, and apply-on-copy copies
-- Screens, never pins (the copy shows the original pins mapped onto it).
--
-- Tables
--   comment_files      reference images (kind "reference", at most 8 per
--                      comment or reply) and the target's appearance when the
--                      pin was placed (kind "snapshot", one per pin); bytes
--                      in the shared `images` store, by key
--   comment_seen       the last time this device looked at each thread
--   comment_meta       the exact selection and target box at pin time, and
--                      when a thread was last sent to an agent
--   feedback_revisions apply-on-copy: original Screen, its copy, the id map
--                      (original → copy), the threads, open | closed

local R = require("./thread_rules")
local U = require("./util")

local M = {}

function M.bind(zeron: any, Designs: any, Edit: any, Comments: any, Images: any, Pages: any?): any
	local F: any = {}
	F.R = R

	local ready = false
	local function schema()
		if ready then
			return
		end
		ready = true
		zeron.db.exec([[
CREATE TABLE IF NOT EXISTS comment_files (id TEXT PRIMARY KEY, did TEXT, comment TEXT, thread TEXT, ord INTEGER, image TEXT, mime TEXT, w INTEGER, h INTEGER, size INTEGER, name TEXT, kind TEXT, at INTEGER);
CREATE INDEX IF NOT EXISTS comment_files_did ON comment_files (did);
CREATE TABLE IF NOT EXISTS comment_seen (key TEXT PRIMARY KEY, did TEXT, thread TEXT, at INTEGER);
CREATE TABLE IF NOT EXISTS comment_meta (id TEXT PRIMARY KEY, did TEXT, selection TEXT, rect TEXT, sent INTEGER, mode TEXT);
CREATE TABLE IF NOT EXISTS feedback_revisions (rid TEXT PRIMARY KEY, did TEXT, screen TEXT, copy TEXT, map TEXT, threads TEXT, status TEXT, at INTEGER);
CREATE TABLE IF NOT EXISTS feedback_bases (rid TEXT PRIMARY KEY, did TEXT, base TEXT);
CREATE TABLE IF NOT EXISTS comment_visibility (id TEXT PRIMARY KEY, did TEXT, internal INTEGER, at INTEGER);
]]):await()
	end
	local function exec(sql: string, p: any?): any
		schema()
		return zeron.db.exec(sql, p):await()
	end
	local function query(sql: string, p: any?): { any }
		schema()
		return zeron.db.query(sql, p):await()
	end
	local function enc(v: any): string
		return zeron.json.encode(v)
	end
	local function dec(s: any, default: any): any
		if type(s) ~= "string" or s == "" then
			return default
		end
		local ok, v = pcall(zeron.json.decode, s)
		return if ok and v ~= nil then v else default
	end
	local n_ids = 0
	local function new_id(prefix: string): string
		n_ids += 1
		return string.format("%s%08x%04x%04x", prefix, os.time() % 0x100000000, n_ids % 0x10000, math.random(0, 0xffff))
	end
	local function now(): number
		return os.time()
	end
	local function page_of_fn(doc: any): ((string) -> string?)?
		if not Pages or type(Pages.page_of) ~= "function" then
			return nil
		end
		return function(id: string): string?
			return Pages.page_of(doc, id)
		end
	end

	-- ── comment rows ─────────────────────────────────────────────────────

	local function rows_by(did: string): { [string]: any }
		local by = {}
		for _, r in Comments.rows(did) do
			by[r.id] = r
		end
		return by
	end

	-- ── attachments ──────────────────────────────────────────────────────

	local function clean_file(r: any): any
		return {
			id = r.id, comment = r.comment, thread = r.thread, ord = tonumber(r.ord) or 0, key = r.image,
			mime = r.mime, w = tonumber(r.w) or 0, h = tonumber(r.h) or 0, size = tonumber(r.size) or 0,
			name = r.name, kind = r.kind or "reference", at = tonumber(r.at) or 0,
		}
	end

	-- Every file of a Design whose comment is still there, in order; files of
	-- deleted comments go (a deleted pin takes its replies' files too).
	function F.files(did: string): { any }
		local alive = rows_by(did)
		local out = {}
		for _, r in query("SELECT * FROM comment_files WHERE did = ?", { did }) do
			if alive[r.comment] then
				table.insert(out, clean_file(r))
			else
				exec("DELETE FROM comment_files WHERE id = ?", { r.id })
			end
		end
		table.sort(out, function(a, b)
			if a.comment ~= b.comment then
				return a.comment < b.comment
			end
			if a.ord ~= b.ord then
				return a.ord < b.ord
			end
			return a.id < b.id
		end)
		return out
	end

	-- comment id → its reference files; thread id → its snapshot
	function F.files_by(did: string): ({ [string]: { any } }, { [string]: any })
		local refs, snaps = {}, {}
		for _, f in F.files(did) do
			if f.kind == "snapshot" then
				snaps[f.comment] = f
			else
				refs[f.comment] = refs[f.comment] or {}
				table.insert(refs[f.comment], f)
			end
		end
		return refs, snaps
	end

	-- Keeps a picture on a comment or reply. kind "reference" (default, at
	-- most MAX_FILES) or "snapshot" (one per pin, replaced).
	function F.attach(did: string, comment: any, base64: any, name: any, kind: any): any
		if type(comment) ~= "string" then
			R.fail("which comment? (comment id)")
		end
		if type(base64) ~= "string" or base64 == "" then
			R.fail("That image is empty")
		end
		kind = if kind == "snapshot" then "snapshot" else "reference"
		local row = rows_by(did)[comment]
		if not row then
			R.fail(`no comment "{comment}"`)
		end
		local thread = row.thread or row.id
		if kind == "snapshot" and row.thread then
			R.fail("a snapshot belongs to the pin, not a reply")
		end
		local mine = {}
		for _, f in F.files(did) do
			if f.comment == comment and f.kind == kind then
				table.insert(mine, f)
			end
		end
		if kind == "reference" and #mine >= R.MAX_FILES then
			R.fail(`A comment keeps {R.MAX_FILES} images at most`)
		end
		-- checked from its head before anything is stored: a refused picture
		-- leaves no image row behind (Images.put keeps whatever it's given)
		local text = Images.canonical64(base64)
		local head = if #text % 4 ~= 1 then Images.decode64(string.sub(text, 1, 4096)) else nil
		local mime, w, h = nil, nil, nil
		if head then
			mime, w, h = Images.sniff(head)
		end
		if not mime then
			R.fail("That isn't a PNG, JPEG, WebP or GIF image")
		end
		R.check_image({ mime = mime, w = w, h = h, size = (#text * 3) // 4 })
		local img = Images.put(text)
		R.check_image(img)
		if kind == "snapshot" then
			for _, f in mine do
				exec("DELETE FROM comment_files WHERE id = ?", { f.id })
			end
		end
		local top = 0
		for _, f in mine do
			top = math.max(top, f.ord)
		end
		local id = new_id("f")
		local label = R.clean_name(name, if kind == "snapshot" then "snapshot.png" else R.default_name(img.mime, top + 1))
		exec("INSERT INTO comment_files (id, did, comment, thread, ord, image, mime, w, h, size, name, kind, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
			{ id, did, comment, thread, top + 1, img.key, img.mime, img.w or 0, img.h or 0, img.size or 0, label, kind, now() })
		return { id = id, comment = comment, thread = thread, key = img.key, mime = img.mime, w = img.w, h = img.h, size = img.size, name = label, kind = kind, ord = top + 1 }
	end

	function F.detach(did: string, id: any): boolean
		for _, f in F.files(did) do
			if f.id == id then
				exec("DELETE FROM comment_files WHERE id = ?", { id })
				return true
			end
		end
		R.fail(`no attachment "{tostring(id)}"`)
		return false
	end

	-- ── visibility (feedback.md "Visibility", with lane 28) ─────────────
	-- A thread is `internal` (team and agents only: never on review links or
	-- in .zreview bundles) or shared (no row or internal = 0: every pin made
	-- before this, and the default). Replies follow their thread.
	--
	-- Crash safety: every change of the flag is one statement (INSERT OR
	-- REPLACE), so a failed or interrupted write leaves the old value. A
	-- thread born internal is marked before its row exists (`premark`), so
	-- there is no moment where it exists unmarked; a mark whose thread was
	-- never written hides nothing and is left in place.

	-- → { [thread id] = true }: every thread id marked internal, whichever
	-- Design it was marked in. Comment ids are unique across Designs (the
	-- comments table's key), so the flag follows its id: a row rewritten or
	-- imported under another Design with the same id never sheds it. Callers
	-- test their own threads' ids. Raises on a db error, and on any row that
	-- isn't a nonempty string id with `internal` exactly 0 or 1 (a corrupt
	-- flag must never read as shared): callers that share fail closed. No row
	-- = shared. (`did` is kept for callers; it doesn't narrow the set.)
	function F.internal_ids(did: string): { [string]: boolean }
		local out = {}
		for _, r in query("SELECT id, internal FROM comment_visibility") do
			local v = r.internal
			if type(r.id) ~= "string" or r.id == "" or type(v) ~= "number" or (v ~= 0 and v ~= 1) then
				error("comment visibility is unreadable (a malformed flag row): nothing is shared", 0)
			end
			if v == 1 then
				out[r.id] = true
			end
		end
		return out
	end

	-- For views on this device (the Lab, agents): the flags, or, when they
	-- can't be read, every thread treated as internal. → set, unreadable?
	local ALL_INTERNAL = setmetatable({}, { __index = function()
		return true
	end })
	local function local_flags(did: string): ({ [string]: boolean }, boolean?)
		local ok, set = pcall(F.internal_ids, did)
		if ok then
			return set, nil
		end
		return ALL_INTERNAL, true
	end

	-- Marks thread `id` (a reply: its thread) internal or shared. `by`:
	-- "person" (the Lab: either way), "agent" or "bundle" (only to internal:
	-- untrusted text can never un-hide a thread). → { id, internal }
	function F.set_internal(did: string, id: any, internal: any, by: string?): any
		if type(id) ~= "string" then
			R.fail("which thread? (threadId)")
		end
		if type(internal) ~= "boolean" then
			R.fail("internal is true or false")
		end
		local row = rows_by(did)[id]
		if not row then
			R.fail(`no comment "{id}"`)
		end
		local thread = row.thread or row.id
		if not internal and by ~= "person" then
			R.fail("Only you can share an internal thread, from the Comments tab")
		end
		exec("INSERT OR REPLACE INTO comment_visibility (id, did, internal, at) VALUES (?, ?, ?, ?)", { thread, did, if internal then 1 else 0, now() })
		return { id = thread, internal = internal }
	end

	-- Marks `id` internal before its comment row is written (import, agent).
	-- Raises when the mark isn't stored: the caller then writes nothing.
	function F.premark(did: string, id: string)
		if type(id) ~= "string" or id == "" then
			R.fail("which thread? (id)")
		end
		exec("INSERT OR REPLACE INTO comment_visibility (id, did, internal, at) VALUES (?, ?, ?, ?)", { id, did, 1, now() })
	end

	-- Comments.run for a new pin that is internal from birth: the pin's id
	-- is known before anything is written (Comments.act is pure), marked
	-- first, then the rows are written. A failed write takes back the rows
	-- it may have left; the mark stays (it hides nothing). → Comments.run's
	-- result
	function F.run_internal(did: string, args: any, who: any): any
		if type(Comments.act) ~= "function" or type(Comments.write_row) ~= "function" then
			R.fail("Internal threads can't be created in this build")
		end
		local a = table.clone(args)
		a.did = did
		local changed, deleted, result = Comments.act(Comments.rows(did), a, who, os.time())
		if type(result) ~= "table" or type(result.id) ~= "string" or #deleted > 0 then
			R.fail("Only a new thread can be created internal")
		end
		F.premark(did, result.id)
		local ok, err = pcall(function()
			for _, row in changed do
				Comments.write_row(row)
			end
		end)
		if not ok then
			for _, row in changed do
				pcall(exec, "DELETE FROM comments WHERE id = ?", { row.id })
			end
			error(err, 0)
		end
		return result
	end

	-- ── pictures in .zreview bundles (engine/review.luau calls these) ────
	-- A bundle's comment or reply carries `files = { { key, name, kind } }`;
	-- the bytes sit once in `bundle.commentAssets` (or in `bundle.assets`
	-- when the Design shows the same picture). They are kept only through
	-- F.attach, which checks a picture before storing it: a refused one
	-- leaves nothing behind.

	F.review = {}

	-- A bundle's `files`, checked: at most MAX_FILES references and one
	-- snapshot, keys and names only.
	function F.review.clean(v: any): { any }?
		if type(v) ~= "table" then
			return nil
		end
		local out, refs, snap = {}, 0, false
		for _, f in v do
			if type(f) == "table" and type(f.key) == "string" and #f.key <= 80 and string.match(f.key, "^[%w%-_.:]+$") then
				local kind = if f.kind == "snapshot" then "snapshot" else "reference"
				if (kind == "snapshot" and not snap) or (kind == "reference" and refs < R.MAX_FILES) then
					if kind == "snapshot" then
						snap = true
					else
						refs += 1
					end
					table.insert(out, { key = f.key, name = R.clean_name(f.name, if kind == "snapshot" then "snapshot.png" else "image"), kind = kind })
				end
			end
		end
		return if #out > 0 then out else nil
	end

	-- A bundle's `commentAssets`, checked: { key, base64 } with safe keys,
	-- at most 400 and `room` bytes of base64 together. Bytes are checked
	-- again (type, size, sides) by F.attach before anything is stored.
	function F.review.clean_assets(v: any, room: number, warn: (string) -> ()): { any }?
		if v == nil then
			return nil
		end
		if type(v) ~= "table" then
			warn("the bundle's comment pictures aren't a list: left out")
			return nil
		end
		local out, seen, total = {}, {}, 0
		for i, a in v do
			if #out >= 400 then
				warn("the bundle has more than 400 comment pictures: the rest are left out")
				break
			end
			local key = type(a) == "table" and type(a.key) == "string" and #a.key <= 80 and string.match(a.key, "^[%w%-_.:]+$") and a.key
			local data = type(a) == "table" and type(a.base64) == "string" and #a.base64 > 0 and a.base64
			if not key or not data then
				warn(`comment picture {i} in the bundle can't be read: left out`)
			elseif not seen[key] then
				if total + #data > room then
					warn(`the bundle's pictures are past their limit: comment picture {key} is left out`)
				else
					total += #data
					seen[key] = true
					table.insert(out, { key = key, base64 = data })
				end
			end
		end
		return if #out > 0 then out else nil
	end

	-- Pack: `out` = the bundle's comments, each (and each reply) with `_id`,
	-- its id here. Adds `files`, and the bytes not already in the Design's
	-- `assets` to `pics`, within `budget` bytes of base64 for both; what
	-- doesn't fit is noted.
	function F.review.pack(did: string, out: { any }, assets: { any }, notes: { string }, budget: number, pics: { any }?)
		local into: { any } = pics or assets
		local refs, snaps = F.files_by(did)
		local have, total = {}, 0
		for _, a in assets do
			have[a.key] = true
			total += #(a.base64 or "")
		end
		local over = 0
		local function files_of(id: string?, pin: boolean): { any }?
			if type(id) ~= "string" then
				return nil
			end
			local list = {}
			if pin and snaps[id] then
				table.insert(list, snaps[id])
			end
			for _, f in refs[id] or {} do
				table.insert(list, f)
			end
			local got = {}
			for _, f in list do
				local ok = have[f.key]
				if not ok then
					local gok, img = pcall(Images.get, f.key)
					if gok and type(img) == "table" and type(img.base64) == "string" then
						if total + #img.base64 <= budget then
							total += #img.base64
							have[f.key] = true
							table.insert(into, { key = f.key, base64 = img.base64 })
							ok = true
						else
							over += 1
						end
					end
				end
				if ok then
					table.insert(got, { key = f.key, name = f.name, kind = f.kind })
				end
			end
			return if #got > 0 then got else nil
		end
		for _, c in out do
			c.files = files_of(c._id, true)
			for _, r in c.replies or {} do
				r.files = files_of(r._id, false)
			end
		end
		if over > 0 then
			table.insert(notes, `{over} comment picture{if over == 1 then " is" else "s are"} left out: the bundle's pictures are past {budget // 1048576} MB`)
		end
	end

	-- One bundle file onto comment `id` here, unless that comment already
	-- has a picture with the same bytes. → true when attached.
	local function attach_from(did: string, id: string, f: any, base64_of: (string) -> string?, warn: (string) -> ()): boolean
		for _, g in F.files(did) do
			if g.comment == id and g.key == f.key and g.kind == f.kind then
				return false
			end
			-- a bundle never replaces the pin's own snapshot (a snapshot is
			-- one per pin and attaching one replaces it)
			if f.kind == "snapshot" and g.comment == id and g.kind == "snapshot" then
				return false
			end
		end
		local b64 = base64_of(f.key)
		if not b64 then
			warn(`the picture "{f.name}" on a comment isn't in the bundle: left out`)
			return false
		end
		local ok, err = pcall(F.attach, did, id, b64, f.name, f.kind)
		if not ok then
			warn(`the picture "{f.name}" on a comment couldn't be kept: {(string.gsub(tostring(err), "^[%w_]+: ", ""))}`)
			return false
		end
		return true
	end

	local function base64_in(assets: { any }, extra: { any }?): (string) -> string?
		local by = {}
		for _, list in { assets or {}, extra or {} } do
			for _, a in list do
				if type(a) == "table" and type(a.key) == "string" and by[a.key] == nil then
					by[a.key] = a.base64
				end
			end
		end
		return function(key: string): string?
			local b = by[key]
			if type(b) == "string" then
				return b
			end
			local ok, img = pcall(Images.get, key)
			return if ok and type(img) == "table" and type(img.base64) == "string" then img.base64 else nil
		end
	end

	-- Threads a bundle made here that it marks internal stay internal (a
	-- bundle can make a thread more private, never less). → how many.
	function F.review.keep_internal(did: string, ids: { string }): number
		local n = 0
		for _, id in ids do
			local ok = pcall(F.set_internal, did, id, true, "bundle")
			if ok then
				n += 1
			end
		end
		return n
	end

	-- A bundle thread marked internal, before its row is written (unpack,
	-- merge). Raises when the mark isn't stored.
	F.review.premark = F.premark

	-- Unpack or merge: each bundle comment's (and reply's) files onto the row
	-- here that `row_of(uid)` names. → how many pictures were kept.
	function F.review.place(did: string, comments: { any }, row_of: (string) -> string?, assets: { any }, warnings: { string }, pics: { any }?): number
		local b64 = base64_in(pics or {}, assets)
		local function warn(s: string)
			if #warnings < 400 then
				table.insert(warnings, s)
			end
		end
		local n = 0
		for _, c in comments or {} do
			local id = row_of(c.uid)
			if id then
				for _, f in c.files or {} do
					if attach_from(did, id, f, b64, warn) then
						n += 1
					end
				end
			end
			for _, r in c.replies or {} do
				local rid = row_of(r.uid)
				if rid then
					for _, f in r.files or {} do
						if f.kind ~= "snapshot" and attach_from(did, rid, f, b64, warn) then
							n += 1
						end
					end
				end
			end
		end
		return n
	end

	-- ── seen / unread ────────────────────────────────────────────────────

	function F.seen_map(did: string): { [string]: number }
		local out = {}
		for _, r in query("SELECT * FROM comment_seen WHERE did = ?", { did }) do
			out[r.thread] = tonumber(r.at) or 0
		end
		return out
	end

	-- Marks threads (all, when `ids` is nil) seen now.
	function F.mark_seen(did: string, ids: any): number
		local list = R.list_of(ids)
		if ids == nil then
			for _, t in Comments.list(did) do
				table.insert(list, t.id)
			end
		end
		local t0 = now()
		for _, id in list do
			local key = did .. "/" .. id
			exec("DELETE FROM comment_seen WHERE key = ?", { key })
			exec("INSERT INTO comment_seen (key, did, thread, at) VALUES (?, ?, ?, ?)", { key, did, id, t0 })
		end
		return #list
	end

	-- ── metadata ─────────────────────────────────────────────────────────

	function F.meta_map(did: string): { [string]: any }
		local out = {}
		for _, r in query("SELECT * FROM comment_meta WHERE did = ?", { did }) do
			out[r.id] = { selection = dec(r.selection, nil), rect = dec(r.rect, nil), sent = tonumber(r.sent), mode = r.mode }
		end
		return out
	end
	local function meta_write(did: string, id: string, m: any)
		exec("DELETE FROM comment_meta WHERE id = ?", { id })
		exec("INSERT INTO comment_meta (id, did, selection, rect, sent, mode) VALUES (?, ?, ?, ?, ?, ?)",
			{ id, did, if m.selection then enc(m.selection) else "", if m.rect then enc(m.rect) else "", m.sent or 0, m.mode or "" })
	end
	-- The exact selection (ids) and target box when the pin was placed.
	function F.set_context(did: string, id: any, selection: any, rect: any)
		local row = rows_by(did)[id]
		if not row or row.thread then
			R.fail(`no pin "{tostring(id)}"`)
		end
		local m = F.meta_map(did)[id] or {}
		local sel = R.list_of(selection)
		while #sel > 64 do
			table.remove(sel)
		end
		m.selection = sel
		if type(rect) == "table" and type(rect.x) == "number" and type(rect.y) == "number" and type(rect.w) == "number" and type(rect.h) == "number" then
			m.rect = { x = rect.x, y = rect.y, w = rect.w, h = rect.h }
		end
		meta_write(did, id, m)
	end
	local function mark_sent(did: string, ids: { string }, mode: string)
		local all = F.meta_map(did)
		for _, id in ids do
			local m = all[id] or {}
			m.sent = now()
			m.mode = mode
			meta_write(did, id, m)
		end
	end

	-- ── moving a pin ─────────────────────────────────────────────────────

	local function finite(v: any): number?
		return if type(v) == "number" and v == v and math.abs(v) < 1e7 then v else nil
	end

	-- { id, screen, x, y, node?, nx?, ny? }: the pin goes there, same id,
	-- same thread. Its zone follows on the same Screen, goes on another.
	function F.move(d: any, args: any): any
		local did = d.did
		local row = rows_by(did)[args.id]
		if type(args.id) ~= "string" or not row then
			R.fail(`no comment "{tostring(args.id)}"`)
		end
		if row.thread then
			R.fail("a reply moves with its pin")
		end
		local idx = R.index(d.doc)
		local screen = args.screen
		if type(screen) ~= "string" or not idx[screen] or idx[screen].root.id ~= screen then
			R.fail("a pin goes on a Screen of this Design")
		end
		local x, y = finite(args.x), finite(args.y)
		if not x or not y then
			R.fail("a pin needs x and y (points on its Screen)")
		end
		local node = if type(args.node) == "string" and args.node ~= "" then args.node else nil
		if node and (not idx[node] or idx[node].root.id ~= screen) then
			R.fail(`no layer "{node}" on that Screen`)
		end
		local same = row.screen == screen
		if row.zone and same then
			row.zone = { x = row.zone.x + (x - row.x), y = row.zone.y + (y - row.y), w = row.zone.w, h = row.zone.h }
		elseif not same then
			row.zone = nil
		end
		row.screen, row.x, row.y = screen, x, y
		row.node = node
		row.nx = if node then finite(args.nx) else nil
		row.ny = if node then finite(args.ny) else nil
		Comments.write_row(row)
		return { id = row.id, n = row.n, screen = screen, x = x, y = y, node = node }
	end

	-- ── bulk ─────────────────────────────────────────────────────────────

	-- resolve | reopen | delete on several threads; each one alone (a
	-- failure leaves the others done). → { done, skipped, failed = { id: why } }
	function F.bulk(did: string, action: any, ids: any, who: any): any
		if action ~= "resolve" and action ~= "reopen" and action ~= "delete" then
			R.fail(`bulk action is resolve, reopen or delete, not "{tostring(action)}"`)
		end
		local list = R.list_of(ids)
		local by = {}
		for _, t in Comments.list(did) do
			by[t.id] = t
		end
		if ids == nil then
			for _, t in Comments.list(did) do
				if (action == "resolve" and not t.resolved) or (action == "reopen" and t.resolved) then
					table.insert(list, t.id)
				end
			end
		end
		local done, skipped, failed = {}, 0, {}
		for _, id in list do
			local t = by[id]
			if not t then
				failed[id] = "no such thread"
			elseif (action == "resolve" and t.resolved) or (action == "reopen" and not t.resolved) then
				skipped += 1
			else
				local ok, e = pcall(Comments.run, did, { action = action, id = id }, who or { author = "You" })
				if ok then
					table.insert(done, id)
				else
					failed[id] = tostring(e)
				end
			end
		end
		return { done = done, count = #done, skipped = skipped, failed = if next(failed) then failed else nil }
	end

	-- ── revisions (apply on copies) ──────────────────────────────────────

	local function rev_rows(did: string): { any }
		local out = {}
		for _, r in query("SELECT * FROM feedback_revisions WHERE did = ?", { did }) do
			table.insert(out, { rid = r.rid, did = r.did, screen = r.screen, copy = r.copy, map = dec(r.map, {}), threads = dec(r.threads, {}), status = r.status, at = tonumber(r.at) or 0 })
		end
		table.sort(out, function(a, b)
			if a.at ~= b.at then
				return a.at < b.at
			end
			return a.rid < b.rid
		end)
		return out
	end
	local function rev_write(r: any)
		exec("DELETE FROM feedback_revisions WHERE rid = ?", { r.rid })
		exec("INSERT INTO feedback_revisions (rid, did, screen, copy, map, threads, status, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
			{ r.rid, r.did, r.screen, r.copy, enc(r.map), enc(r.threads), r.status, r.at })
	end
	-- The original Screen as it was when its copy was made: changes are
	-- what the copy changed since, so the person's later edits to the
	-- original are never taken back.
	local function base_write(r: any, node: any)
		exec("DELETE FROM feedback_bases WHERE rid = ?", { r.rid })
		exec("INSERT INTO feedback_bases (rid, did, base) VALUES (?, ?, ?)", { r.rid, r.did, enc(node) })
	end
	local function base_of(r: any): any?
		for _, row in query("SELECT base FROM feedback_bases WHERE rid = ?", { r.rid }) do
			local b = dec(row.base, nil)
			if type(b) == "table" then
				return b
			end
		end
		return nil
	end

	-- A revision's changes: what the copy changed since its copy was made,
	-- against the original now. A property the person changed in the
	-- original since then and the copy changed differently is a conflict:
	-- `ch.kept` names it, and accepting never overwrites it. Without a
	-- stored base (older revisions), the copy against the original now.
	local function changes_of(r: any, idx: any): { any }
		local o, c = idx[r.screen], idx[r.copy]
		local base = base_of(r)
		if not base then
			return R.diff(o.node, c.node, r.map)
		end
		local out = {}
		local bidx = R.index({ children = { base } })
		local back = {}
		for oid, cid in r.map or {} do
			back[cid] = oid
		end
		for _, ch in R.diff(base, c.node, r.map) do
			local cur = ch.orig and idx[ch.orig]
			if ch.kind == "added" then
				-- accepted already (its original is mapped): what differs now
				local o2 = ch.copy and back[ch.copy] and idx[back[ch.copy]]
				local c2 = ch.copy and idx[ch.copy]
				if o2 and c2 then
					-- (in a stand-in root each, so the layer's own x, y and name count)
					local m = table.clone(r.map)
					m["~accepted"] = "~accepted"
					for _, ch2 in R.diff({ id = "~accepted", children = { o2.node } }, { id = "~accepted", children = { c2.node } }, m) do
						if ch2.orig ~= "~accepted" then
							table.insert(out, ch2)
						end
					end
				else
					table.insert(out, ch)
				end
			elseif ch.kind == "removed" then
				-- (already gone from the original: nothing to do)
				if cur then
					table.insert(out, ch)
				end
			elseif cur then
				local props, kept = {}, {}
				local was = bidx[ch.orig]
				for _, p in ch.props do
					local now_v = if p.key == "@order" then nil else cur.node[p.key]
					local base_v = if p.key == "@order" then nil else (was and was.node[p.key])
					if p.key ~= "@order" and R.same(now_v, p.after) then
						continue -- the original already says so
					end
					if p.key ~= "@order" and not R.same(now_v, base_v) then
						table.insert(kept, p.key) -- the person's newer edit wins
						continue
					end
					if p.key ~= "@order" then
						p.before = now_v
						p.text = `{p.key}: {R.show(now_v)} → {R.show(p.after)}`
					end
					table.insert(props, p)
				end
				if #props > 0 or #kept > 0 then
					ch.props = props
					ch.kept = if #kept > 0 then kept else nil
					table.insert(out, ch)
				end
			end
		end
		return out
	end

	local function rev_get(did: string, rid: any): any
		for _, r in rev_rows(did) do
			if r.rid == rid then
				return r
			end
		end
		R.fail(`no revision "{tostring(rid)}"`)
		return nil
	end

	-- One revision as listed: its Screens' names, whether the copy is there,
	-- and its changes against the original now.
	function F.revision_view(d: any, r: any, idx: any?): any
		idx = idx or R.index(d.doc)
		local o, c = idx[r.screen], idx[r.copy]
		local v = {
			rid = r.rid, screen = r.screen, copy = r.copy, threads = r.threads, status = r.status, at = r.at,
			screenName = o and o.node.name, copyName = c and c.node.name,
		}
		if r.status ~= "open" then
			v.changes = {}
		elseif not o then
			v.problem = "The original Screen is gone"
			v.changes = {}
		elseif not c then
			v.problem = "The copy is gone"
			v.changes = {}
		else
			v.changes = changes_of(r, idx)
			-- original id → copy id, for pins mirrored on the copy's layers
			local nodes, n = {}, 0
			for oid, cid in r.map or {} do
				if type(cid) == "string" and idx[cid] and n < 4000 then
					nodes[oid] = cid
					n += 1
				end
			end
			v.nodes = nodes
			for _, ch in v.changes do
				ch.summary = R.summary(ch)
				-- (wire: props as text, values only when simple)
				for _, p in ch.props or {} do
					if type(p.before) == "table" then
						p.before = nil
					end
					if type(p.after) == "table" then
						p.after = nil
					end
				end
			end
		end
		return v
	end

	function F.revisions(d: any, all: boolean?): { any }
		local idx = R.index(d.doc)
		local out = {}
		for _, r in rev_rows(d.did) do
			if all or r.status == "open" then
				table.insert(out, F.revision_view(d, r, idx))
			end
		end
		return out
	end

	-- Copies of `screens` beside their originals, one undo step. An open
	-- revision whose copy is still there is reused. Links inside a copy that
	-- point inside its Screen go to the copy; others stay. The copy keeps
	-- the original's page (root.page). → { [screen] = revision }, notes, commit
	function F.make_copies(d: any, screens: { string }, threads_of: { [string]: { string } }): ({ [string]: any }, { string }, any, any)
		local idx = R.index(d.doc)
		local got, notes = {}, {}
		local todo = {}
		for _, s in screens do
			local reuse = nil
			for _, r in rev_rows(d.did) do
				if r.status == "open" and r.screen == s and idx[r.copy] then
					reuse = r
				end
			end
			if reuse then
				local seen = {}
				for _, t in reuse.threads do
					seen[t] = true
				end
				for _, t in threads_of[s] or {} do
					if not seen[t] then
						table.insert(reuse.threads, t)
					end
				end
				rev_write(reuse)
				got[s] = reuse
			elseif not idx[s] or idx[s].root.id ~= s then
				table.insert(notes, `Screen {s} is gone: its threads are applied directly`)
			elseif idx[s].node.reusable == true then
				table.insert(notes, `{tostring(idx[s].node.name or s)} is a Component: its threads are applied directly`)
			else
				table.insert(todo, s)
			end
		end
		if #todo == 0 then
			return got, notes, nil, nil
		end
		local draft = Edit.draft(d)
		local made = {}
		local ok, e = pcall(function()
			local boxes = {}
			for _, r in draft:laid_out(nil) do
				boxes[r.id] = r.__box
			end
			for _, s in todo do
				local b = boxes[s] or { x = 0, y = 0, w = 390, h = 844 }
				local at = draft:empty_space({ from = s, width = b.w, height = b.h, direction = "right", padding = 80 })
				local src = idx[s].node
				local dx, dy = (at.x - b.x), (at.y - b.y)
				local props = { name = `{tostring(src.name or "Screen")} revision`, x = (tonumber(src.x) or 0) + dx, y = (tonumber(src.y) or 0) + dy }
				local cid, renamed = draft:copy(s, nil, props)
				local f = draft:find(cid)
				if f then
					R.remap_links(f.node, renamed)
					-- (beside its original in paint order, so its page and
					-- layer order read naturally)
					local oi = draft:find(s)
					if oi and f.list == oi.list and f.index ~= oi.index + 1 then
						local node = table.remove(f.list, f.index)
						draft:stale()
						local o2 = draft:find(s)
						table.insert(o2.list, o2.index + 1, node)
						draft:stale()
					end
				end
				-- (later copies avoid this one)
				boxes[cid] = { x = at.x, y = at.y, w = b.w, h = b.h }
				local rev = { rid = new_id("r"), did = d.did, screen = s, copy = cid, map = renamed, threads = threads_of[s] or {}, status = "open", at = now() }
				rev.base = U.deep_copy(src)
				got[s] = rev
				table.insert(made, cid)
			end
			draft:finish()
		end)
		if not ok then
			Designs.rollback(d)
			error(if type(e) == "table" and e.draft_error then "bad_params: " .. e.draft_error else e, 0)
		end
		local c = Designs.commit(d, "Copy Screens for feedback", "person", nil)
		for _, s in todo do
			rev_write(got[s])
			base_write(got[s], got[s].base)
			got[s].base = nil
		end
		return got, notes, c, made
	end

	-- Accepts changes `keys` of revision `rid` into the original, one undo
	-- step. → { accepted, failed = { key: why }, commit }
	function F.accept(d: any, rid: any, keys: any): any
		local r = rev_get(d.did, rid)
		if r.status ~= "open" then
			R.fail("that revision is closed")
		end
		local view = F.revision_view(d, r)
		if view.problem then
			R.fail(view.problem)
		end
		local want = {}
		local all = keys == nil or keys == "all"
		for _, k in R.list_of(keys) do
			want[k] = true
		end
		local idx = R.index(d.doc)
		local changes = changes_of(r, idx)
		local picked, kept = {}, {}
		for _, ch in changes do
			if all or want[ch.key] then
				want[ch.key] = nil
				if ch.kept then
					kept[ch.key] = ch.kept
				end
				-- (only kept properties left: the person's edits stay)
				if ch.kind ~= "changed" or #(ch.props or {}) > 0 then
					table.insert(picked, ch)
				end
			end
		end
		local failed = {}
		for k in want do
			failed[k] = "no such change now (already accepted or the copy changed back)"
		end
		if #picked == 0 then
			return { accepted = 0, failed = if next(failed) then failed else nil, kept = if next(kept) then kept else nil }
		end
		local back = {}
		for o, cid in r.map do
			back[cid] = o
		end
		local draft = Edit.draft(d)
		local done = 0
		local ok, e = pcall(function()
			-- removals last (a change inside a removed layer is moot)
			table.sort(picked, function(a, b)
				local ra, rb = if a.kind == "removed" then 1 else 0, if b.kind == "removed" then 1 else 0
				return ra < rb
			end)
			for _, ch in picked do
				if ch.kind == "changed" then
					local f = draft:find(ch.orig)
					if not f then
						failed[ch.key] = "the layer is gone"
						continue
					end
					for _, p in ch.props do
						if p.key == "@order" then
							local kids = f.node.children or {}
							local slots, keep = {}, {}
							for i, k in kids do
								if table.find(p.after, k.id) then
									table.insert(slots, i)
									keep[k.id] = k
								end
							end
							local i = 0
							for _, id in p.after do
								if keep[id] then
									i += 1
									kids[slots[i]] = keep[id]
								end
							end
						else
							f.node[p.key] = U.deep_copy(p.after)
						end
					end
					draft:stale()
					draft:changed_id(ch.orig)
					done += 1
				elseif ch.kind == "added" then
					local pf = draft:find(ch.parent)
					local cf = draft:find(ch.copy)
					if not pf or not cf then
						failed[ch.key] = "its parent is gone"
						continue
					end
					local node = U.deep_copy(cf.node)
					local rn = {}
					local function renew(n: any)
						local nid = draft:new_id()
						rn[n.id] = nid
						n.id = nid
						for _, ch2 in (if type(n.children) == "table" then n.children else {}) do
							renew(ch2)
						end
					end
					renew(node)
					-- links inside the new layer to itself, then copy ids to
					-- the original's
					R.remap_links(node, rn)
					R.remap_links(node, back)
					pf.node.children = pf.node.children or {}
					local at = math.clamp(tonumber(ch.index) or (#pf.node.children + 1), 1, #pf.node.children + 1)
					table.insert(pf.node.children, at, node)
					draft:stale()
					draft:changed_id(ch.parent)
					for cid, nid in rn do
						r.map[nid] = cid
						draft.ids[nid] = true
					end
					done += 1
				elseif ch.kind == "removed" then
					if draft:find(ch.orig) then
						draft:delete({ ch.orig })
						done += 1
					else
						failed[ch.key] = "already gone"
					end
				end
			end
			draft:finish()
		end)
		if not ok then
			Designs.rollback(d)
			error(if type(e) == "table" and e.draft_error then "bad_params: " .. e.draft_error else e, 0)
		end
		local c = Designs.commit(d, if done == 1 then "Accept feedback change" else "Accept feedback changes", "person", nil)
		rev_write(r)
		return { accepted = done, failed = if next(failed) then failed else nil, kept = if next(kept) then kept else nil, commit = c }
	end

	-- Closes a revision; `remove` also deletes its copy (one undo step).
	function F.close(d: any, rid: any, remove: boolean?): any
		local r = rev_get(d.did, rid)
		local c = nil
		if remove then
			local draft = Edit.draft(d)
			if draft:find(r.copy) then
				local ok, e = pcall(function()
					draft:delete({ r.copy })
					draft:finish()
				end)
				if not ok then
					Designs.rollback(d)
					error(if type(e) == "table" and e.draft_error then "bad_params: " .. e.draft_error else e, 0)
				end
				c = Designs.commit(d, "Discard feedback copy", "person", nil)
			end
		end
		r.status = "closed"
		rev_write(r)
		return { rid = r.rid, removed = c ~= nil, commit = c }
	end

	-- Which open revision a Screen is the copy of (copy id → revision).
	function F.copies(did: string): { [string]: any }
		local out = {}
		for _, r in rev_rows(did) do
			if r.status == "open" then
				out[r.copy] = r
			end
		end
		return out
	end

	-- ── the window's view ────────────────────────────────────────────────

	-- Threads with what the panel shows beside the comment rules' fields:
	-- unread, missing, page, files per comment, the pin's snapshot, the
	-- selection at pin time, when it was last sent to an agent.
	function F.state(d: any, me: string?): any
		local did = d.did
		local list = Comments.list(did)
		local idx = R.index(d.doc)
		local unread = R.unread(list, F.seen_map(did), me)
		local refs, snaps = F.files_by(did)
		local meta = F.meta_map(did)
		local hidden, unreadable = local_flags(did)
		local page_of = page_of_fn(d.doc)
		local out = {}
		for _, t in list do
			local st = R.status(idx, t, page_of)
			local files = {}
			for _, f in refs[t.id] or {} do
				table.insert(files, f)
			end
			local reply_files = {}
			for _, rp in t.replies or {} do
				if refs[rp.id] then
					reply_files[rp.id] = refs[rp.id]
				end
			end
			local m = meta[t.id] or {}
			table.insert(out, {
				id = t.id, unread = unread[t.id] == true, missing = st.missing, page = st.page,
				files = files, replyFiles = reply_files, snapshot = snaps[t.id], selection = m.selection,
				rect = m.rect, sent = if m.sent and m.sent > 0 then m.sent else nil, mode = if m.mode ~= "" then m.mode else nil,
				internal = hidden[t.id] or nil,
			})
		end
		local revs = F.revisions(d)
		return { did = did, threads = out, unread = (function()
			local n = 0
			for _ in unread do
				n += 1
			end
			return n
		end)(), revisions = revs, visibility_unreadable = unreadable }
	end

	-- ── the agent brief ──────────────────────────────────────────────────

	-- The brief for `ids` (nil: every open thread), mode "direct" | "copies".
	-- Copies first (one undo step). Marks the threads sent; never resolves.
	-- → { prompt, images, threads, revisions, notes, commit, made }
	function F.brief(d: any, ids: any, mode: any): any
		mode = if mode == "copies" then "copies" else "direct"
		local did = d.did
		local list = Comments.list(did)
		local want = R.list_of(ids)
		local chosen = {}
		if ids == nil or #want == 0 then
			for _, t in list do
				if not t.resolved then
					table.insert(chosen, t)
				end
			end
		else
			local by = {}
			for _, t in list do
				by[t.id] = t
			end
			for _, id in want do
				local t = by[id]
				if not t then
					R.fail(`no thread "{id}"`)
				end
				if not t.resolved then
					table.insert(chosen, t)
				end
			end
		end
		if #chosen == 0 then
			R.fail("no open threads to apply")
		end
		local idx = R.index(d.doc)
		local copies, notes, commit, made = {}, {}, nil, nil
		if mode == "copies" then
			local screens, threads_of = {}, {}
			for _, t in chosen do
				if idx[t.screen] and idx[t.screen].root.id == t.screen then
					if not threads_of[t.screen] then
						threads_of[t.screen] = {}
						table.insert(screens, t.screen)
					end
					table.insert(threads_of[t.screen], t.id)
				end
			end
			if #screens == 0 then
				R.fail("No nodes to copy")
			end
			copies, notes, commit, made = F.make_copies(d, screens, threads_of)
			idx = R.index(d.doc)
		end
		local refs, snaps = F.files_by(did)
		local entries = {}
		for _, t in chosen do
			local files = {}
			files[t.id] = refs[t.id]
			for _, rp in t.replies or {} do
				files[rp.id] = refs[rp.id]
			end
			table.insert(entries, { t = t, files = files, snapshot = snaps[t.id], copy = copies[t.screen] })
		end
		local b = R.prompt(entries, mode, idx, { did = did, version = d.version })
		local sent = {}
		for _, t in chosen do
			table.insert(sent, t.id)
		end
		mark_sent(did, sent, mode)
		local revs = {}
		for _, r in copies do
			table.insert(revs, { rid = r.rid, screen = r.screen, copy = r.copy })
		end
		return { prompt = b.prompt, images = b.images, left_out = b.left_out, threads = sent, revisions = revs, notes = if #notes > 0 then notes else nil, commit = commit, made = made, mode = mode }
	end

	-- ── agents ───────────────────────────────────────────────────────────

	local function fence_all(threads: { any }): (string, (any) -> string)
		local texts = {}
		for _, t in threads do
			table.insert(texts, tostring(t.text or ""))
			table.insert(texts, tostring(t.target or ""))
			for _, r in t.replies or {} do
				table.insert(texts, tostring(r.text or ""))
			end
		end
		local tag = Comments.fence_tag(texts)
		return tag, function(s: any): string
			return Comments.fence(s, tag)
		end
	end

	-- A new pin from an agent: on `node` (its centre, or nx, ny inside it),
	-- or on `screen` at x, y. Needs the laid-out boxes.
	function F.agent_create(d: any, args: any, chat: string?, internal: boolean?): any
		local text = args.body or args.text
		local idx = R.index(d.doc)
		local node = if type(args.nodeId) == "string" and args.nodeId ~= "" then args.nodeId else nil
		local screen = if type(args.screen) == "string" and args.screen ~= "" then args.screen else nil
		if node then
			if not idx[node] then
				R.fail(`No node with id \`{node}\`.`)
			end
			screen = idx[node].root.id
		end
		if not screen or not idx[screen] or idx[screen].root.id ~= screen then
			R.fail("Pass nodeId to flag a layer, or screen with x and y for a thread on a Screen.")
		end
		local draft = Edit.draft(d)
		local boxes = {}
		local roots = draft:laid_out(screen)
		local function walk(n: any)
			if type(n) == "table" and n.id then
				boxes[n.id] = n.__box
				for _, c in (if type(n.children) == "table" then n.children else {}) do
					walk(c)
				end
			end
		end
		for _, r0 in roots do
			walk(r0)
		end
		local sb = boxes[screen] or { x = 0, y = 0, w = 0, h = 0 }
		local add: any = { action = "add", screen = screen, text = text }
		if node and node ~= screen then
			local nb = boxes[node] or sb
			local nx = finite(args.x) or nb.w / 2
			local ny = finite(args.y) or nb.h / 2
			add.node, add.nx, add.ny = node, nx, ny
			add.x, add.y = nb.x - sb.x + nx, nb.y - sb.y + ny
		else
			add.x, add.y = finite(args.x), finite(args.y)
			if not add.x or not add.y then
				R.fail("Pass x and y (points on the Screen) with screen, or a nodeId.")
			end
		end
		local who = { author = "Agent", chat = chat }
		local r = if internal then F.run_internal(d.did, add, who) else Comments.run(d.did, add, who)
		return r, add
	end

	-- The `design_comments` tool. → result table (message, threads, imageContent?)
	function F.agent(d: any, args: any, chat: string?): any
		local action = args.action or "list"
		local did = d.did
		local who = { author = "Agent", chat = chat }
		if action == "list" then
			local list = Comments.list(did)
			local idx = R.index(d.doc)
			local opts = { status = args.status or (if args.threadId then "all" else "open"), node = args.nodeId, screen = args.screen, thread = args.threadId }
			if args.unread then
				opts.only_unread = true
				opts.unread = R.unread(list, F.seen_map(did), "You")
			end
			local shown, hidden = R.filter(list, opts, idx)
			if args.threadId and #shown == 0 then
				R.fail(`No thread with id \`{tostring(args.threadId)}\`. Call design_comments with action list first.`)
			end
			local _, fence = fence_all(shown)
			local refs, snaps = F.files_by(did)
			local images, labels, left = {}, {}, 0
			for _, t in shown do
				-- (the order R.prompt numbers them in: snapshot, pin, replies)
				local function one_file(f: any)
					if #images >= R.MAX_PROMPT_IMAGES then
						left += 1
						labels[f.id] = `[image left out: list thread \`{t.id}\` to see it]`
					else
						local img = Images.get(f.key)
						if img then
							table.insert(images, { type = "image", data = img.base64, mimeType = img.mime })
							labels[f.id] = `[image {#images}]`
						else
							labels[f.id] = "[image that could not be loaded]"
						end
					end
				end
				local function files_of(id: string)
					for _, f in refs[id] or {} do
						one_file(f)
					end
				end
				if snaps[t.id] then
					one_file(snaps[t.id])
				end
				files_of(t.id)
				for _, rp in t.replies or {} do
					files_of(rp.id)
				end
			end
			local lines = { "# Comments", "", `{#shown} {if opts.status == "all" then "" else opts.status .. " "}thread{if #shown == 1 then "" else "s"}{if hidden > 0 then `, {hidden} {if opts.status == "open" then "resolved" else "open"} not shown` else ""}. You can reply, create, resolve and reopen.`, R.TRUST }
			local out = {}
			local page_of = page_of_fn(d.doc)
			local private, unreadable = local_flags(did)
			if unreadable then
				table.insert(lines, "Visibility flags can't be read: treat every thread as internal (team only).")
			end
			for _, t in shown do
				local st = R.status(idx, t, page_of)
				table.insert(lines, "")
				local where = if idx[t.screen] then `Screen \`{t.screen}\` "{tostring(idx[t.screen].node.name or "")}"` else `Screen \`{t.screen}\` (gone)`
				table.insert(lines, `## Thread \`{t.id}\` (pin #{t.n}) — {if t.resolved then "resolved" else "open"}{if private[t.id] then ", internal (team only)" else ""} — {where}{if t.node then `, layer \`{t.node}\`{if st.missing == "node" then " (gone)" else ""}` else ""}`)
				if snaps[t.id] then
					table.insert(lines, `Target when pinned: {labels[snaps[t.id].id]}`)
				end
				local function one(c: any, reply: boolean)
					local tags = {}
					for _, f in refs[c.id] or {} do
						table.insert(tags, labels[f.id])
					end
					table.insert(lines, `- {tostring(c.author or "Reviewer")}{if reply then " (reply)" else ""}: {fence(c.text)}{if #tags > 0 then " " .. table.concat(tags, " ") else ""}`)
				end
				one(t, false)
				for _, rp in t.replies or {} do
					one(rp, true)
				end
				local files = {}
				if snaps[t.id] then
					local f = snaps[t.id]
					table.insert(files, { id = f.id, name = f.name, mime = f.mime, w = f.w, h = f.h, label = labels[f.id], kind = "snapshot" })
				end
				for _, f in refs[t.id] or {} do
					table.insert(files, { id = f.id, name = f.name, mime = f.mime, w = f.w, h = f.h, label = labels[f.id] })
				end
				table.insert(out, {
					id = t.id, n = t.n, number = t.n, status = if t.resolved then "resolved" else "open", screen = t.screen, node = t.node,
					internal = private[t.id] or nil,
					missing = st.missing, page = st.page, x = math.floor((t.x or 0) + 0.5), y = math.floor((t.y or 0) + 0.5),
					author = t.author, text = fence(t.text), target = if t.target then fence(t.target) else nil,
					replies = (function()
						local rs = {}
						for _, rp in t.replies or {} do
							table.insert(rs, { id = rp.id, author = rp.author, text = fence(rp.text) })
						end
						return if #rs > 0 then rs else nil
					end)(),
					files = if #files > 0 then files else nil,
				})
			end
			if #images > 0 then
				table.insert(lines, "")
				table.insert(lines, `The images follow in the order of their labels, at most {R.MAX_PROMPT_IMAGES} per call.`)
			end
			return { message = table.concat(lines, "\n"), threads = out, imageContent = if #images > 0 then images else nil, left_out = if left > 0 then left else nil }
		elseif action == "create" then
			if args.internal ~= nil and type(args.internal) ~= "boolean" then
				R.fail("internal is true or false")
			end
			local r, add = F.agent_create(d, args, chat, args.internal == true)
			return { message = `Started {if args.internal == true then "internal " else ""}thread \`{r.id}\` (pin #{r.n}) on Screen \`{add.screen}\`{if add.node then `, layer \`{add.node}\`` else ""}.`, id = r.id, n = r.n, number = r.n, internal = args.internal == true or nil }
		elseif action == "visibility" then
			if type(args.threadId) ~= "string" then
				R.fail("`threadId` is required. Call design_comments with action list first.")
			end
			if args.internal ~= true then
				R.fail("Agents can only make a thread internal (internal: true). Only the person can share a thread again.")
			end
			local v = F.set_internal(did, args.threadId, true, "agent")
			return { message = `Thread \`{v.id}\` is internal: it stays out of review links and .zreview bundles.`, id = v.id, internal = true }
		elseif action == "reply" then
			if type(args.threadId) ~= "string" then
				R.fail("`threadId` is required. Call design_comments with action list first.")
			end
			local r = Comments.run(did, { action = "reply", id = args.threadId, text = args.body or args.text }, who)
			return { message = `Replied to thread \`{args.threadId}\`.`, id = r.id }
		elseif action == "resolve" or action == "reopen" then
			if type(args.threadId) ~= "string" then
				R.fail("`threadId` is required. Call design_comments with action list first.")
			end
			local t = nil
			for _, x in Comments.list(did) do
				if x.id == args.threadId or tostring(x.n) == args.threadId then
					t = x
				end
			end
			if not t then
				R.fail(`No thread with id \`{args.threadId}\`. Call design_comments with action list first.`)
			end
			if action == "resolve" and t.resolved then
				return { message = `Thread \`{t.id}\` is already resolved.` }
			elseif action == "reopen" and not t.resolved then
				return { message = `Thread \`{t.id}\` is already open.` }
			end
			Comments.run(did, { action = action, id = t.id, note = if action == "resolve" then (args.body or args.text) else nil }, who)
			return { message = `{if action == "resolve" then "Resolved" else "Reopened"} thread \`{t.id}\`.` }
		elseif action == "attach" then
			local target = args.commentId or args.threadId
			local f = F.attach(did, target, args.base64, args.name, "reference")
			return { message = `Attached {f.name} to \`{target}\`.`, id = f.id }
		end
		R.fail(`Unknown action "{tostring(action)}". Use one of: list, create, reply, resolve, reopen, attach, visibility.`)
		return nil
	end

	return F
end

return M
