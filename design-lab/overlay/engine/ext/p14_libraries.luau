--!nonstrict
local SavedNames = require("../saved_names")
-- Lane 14: linked libraries on the service side (parity 092-099).
-- Keeps every published revision (table lib_revs, the plugin database),
-- serves the Libraries panel and the paste dialog, and propagates a new
-- revision to watching Designs. Every change to a Design runs as engine ops
-- (engine/linked_ops.luau) inside one Designs.commit: one undo step each.

local Linked = require("../linked")
local Designs = require("../designs")
local Edit = require("../edit")
local Ops = require("../ops")
local Resolve = require("../resolve")
local Layout = require("../layout")
local Scene = require("../scene")
local U = require("../util")
local Files = require("../library_files")

local M = { id = "14-libraries" }

local SCHEMA = [[
CREATE TABLE IF NOT EXISTS lib_revs (lid TEXT, rev INTEGER, name TEXT, did TEXT, src TEXT, hash TEXT, snap TEXT, note TEXT, at INTEGER, PRIMARY KEY (lid, rev));
]]
-- Library files this device follows (094): one row per library, kept out
-- of Designs since a path only means something on this device.
local FILE_SCHEMA = "CREATE TABLE IF NOT EXISTS lib_files (lid TEXT PRIMARY KEY, path TEXT, name TEXT, size INTEGER, modified REAL, hash TEXT, rev INTEGER, state TEXT, note TEXT, at INTEGER)"
local MAX_FILE = 16 * 1048576
local MAX_SNAP = 8 * 1048576
local PREVIEWS = 12

local env, json
local ready = false
local files_ready = false

local function fail(code: string, words: string)
	error(code .. ": " .. words, 0)
end

local function exec(sql: string, params: any?): any
	if not ready then
		ready = true
		Designs.sql.exec(SCHEMA)
	end
	return Designs.sql.exec(sql, params)
end

local function query(sql: string, params: any?): { any }
	if not ready then
		ready = true
		Designs.sql.exec(SCHEMA)
	end
	return Designs.sql.query(sql, params)
end

local function files_sql(kind: string, sql: string, params: any?): any
	if not files_ready then
		files_ready = true
		Designs.sql.exec(FILE_SCHEMA)
	end
	return if kind == "query" then Designs.sql.query(sql, params) else Designs.sql.exec(sql, params)
end

-- ── library files ────────────────────────────────────────────────────────

local FILE_COLS = "lid, path, name, size, modified, hash, rev, state, note, at"

local function num(v: any): number
	return if type(v) == "number" then v else -1
end

local function file_row(lid: string): any
	local r = Files.row(files_sql("query", `SELECT {FILE_COLS} FROM lib_files WHERE lid = ?`, { lid })[1])
	if r then
		r.size = if r.size and r.size >= 0 then r.size else nil
		r.modified = if r.modified and r.modified >= 0 then r.modified else nil
	end
	return r
end
M.file_row = file_row

local function file_by_path(path: string): any
	local rows = files_sql("query", `SELECT {FILE_COLS} FROM lib_files WHERE path = ?`, { path })
	return if rows[1] then file_row(rows[1].lid) else nil
end

local function put_file(f: any)
	files_sql("exec", `INSERT OR REPLACE INTO lib_files ({FILE_COLS}) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?, ?)`, {
		f.lid, f.path, f.name or "", num(f.size), num(f.modified), f.hash or "", f.rev or 0, f.state or "ok", f.note or "", os.time(),
	})
end

local function drop_file(lid: string)
	files_sql("exec", "DELETE FROM lib_files WHERE lid = ?", { lid })
end

-- ── the registry ─────────────────────────────────────────────────────────

local function latest_row(lid: string): any
	local rows = query("SELECT lid, rev, name, did, src, hash, note, at FROM lib_revs WHERE lid = ? ORDER BY rev DESC LIMIT 1", { lid })
	return rows[1]
end
M.latest_row = latest_row

local function snap_of(lid: string, rev: number?): any
	local rows
	if rev then
		rows = query("SELECT snap FROM lib_revs WHERE lid = ? AND rev = ?", { lid, rev })
	else
		rows = query("SELECT snap FROM lib_revs WHERE lid = ? ORDER BY rev DESC LIMIT 1", { lid })
	end
	if not rows[1] then
		return nil
	end
	local ok, s = pcall(json.decode, rows[1].snap)
	if ok and type(s) == "table" then
		return s
	end
	return nil
end
M.snap_of = snap_of

local function store(snap: any, did: string?, src: string, note: string?)
	local text = json.encode(snap)
	if #text > MAX_SNAP then
		fail("too_big", `the library is {math.ceil(#text / 1048576)} MiB; libraries hold at most 8 MiB`)
	end
	exec("INSERT INTO lib_revs (lid, rev, name, did, src, hash, snap, note, at) VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)",
		{ snap.lid, snap.rev, snap.name, did or "", src, snap.hash, text, note or "", os.time() })
end
M.store = store

local function revisions(lid: string): { any }
	local out = {}
	for _, r in query("SELECT rev, name, hash, note, at FROM lib_revs WHERE lid = ? ORDER BY rev DESC", { lid }) do
		table.insert(out, { rev = r.rev, name = r.name, hash = r.hash, note = if r.note ~= "" then r.note else nil, at = r.at })
	end
	return out
end

local function all_libraries(): { any }
	local out = {}
	local rows = query("SELECT l.lid, l.rev, l.name, l.did, l.src, l.at FROM lib_revs l JOIN (SELECT lid, MAX(rev) AS rev FROM lib_revs GROUP BY lid) m ON l.lid = m.lid AND l.rev = m.rev ORDER BY l.name")
	for _, r in rows do
		table.insert(out, { lid = r.lid, latest = r.rev, name = r.name, did = if r.did ~= "" then r.did else nil, src = r.src, at = r.at })
	end
	return out
end

local function new_lid(): string
	local taken = {}
	for _, r in query("SELECT DISTINCT lid FROM lib_revs") do
		taken[r.lid] = true
	end
	return "L" .. U.new_id(taken)
end

-- ── built-in kits (092): linked as references, not copied ───────────────

local function kit_rows(): { any }
	local ok, entries = pcall(function()
		return require("../../catalog")
	end)
	if not ok or type(entries) ~= "table" then
		return {}
	end
	-- (kits that share components: a demo board is a reference, not a
	-- library). the file format ships a kit twice, as a starter file and as its
	-- `.lib file`: one row each, the library file when there is one.
	local by: { [string]: any } = {}
	for _, row in entries do
		if row.kind == "kit" and row.body and string.find(tostring(row.summary), "component", 1, true) then
			local name = string.gsub(tostring(row.title), "%s+Library$", "")
			local lib = string.find(tostring(row.path), "%.lib%design file$") ~= nil
			local have = by[name]
			if not have or (lib and not have.lib) then
				local r = table.clone(row)
				r.title = name
				r.lib = lib
				by[name] = r
			end
		end
	end
	local out = {}
	for _, r in by do
		table.insert(out, r)
	end
	table.sort(out, function(a, b)
		return tostring(a.title) < tostring(b.title)
	end)
	return out
end

local function kit_lid(row: any): string
	local base = string.gsub(tostring(row.id), "^kit/", "")
	return "kit-" .. string.lower((string.gsub(base, "[^%w]+", "-")))
end

-- The kit's newest revision in the registry; made (or advanced) from the
-- packed asset when its content changed.
local function kit_snapshot(row: any): any
	local lid = kit_lid(row)
	local ok, body = pcall(function()
		return require("../pack/" .. row.body)
	end)
	if not ok then
		fail("not_found", `the kit {tostring(row.title)} isn't packed in this build`)
	end
	local doc = require("../library").convert(json.decode(body))
	local last = latest_row(lid)
	local snap = Linked.snapshot(doc, { lid = lid, name = row.title, rev = if last then last.rev else 1 })
	if last and last.hash == snap.hash then
		return snap_of(lid, last.rev)
	end
	if last then
		snap.rev = last.rev + 1
	end
	store(snap, nil, "kit", "From the packed kit")
	return snap
end

local function find_kit(lid: string): any
	for _, row in kit_rows() do
		if kit_lid(row) == lid then
			return row
		end
	end
	return nil
end

-- ── committing to a Design ───────────────────────────────────────────────

local function run_ops(d: any, ops: { any }, label: string, by: string?): any
	local draft = Edit.draft(d)
	local ok, made = pcall(Ops.run, draft, ops)
	if not ok then
		Designs.rollback(d)
		local msg = if type(made) == "table" and made.draft_error then made.draft_error else tostring(made)
		fail("bad_params", msg)
	end
	draft:finish()
	local c = Designs.commit(d, label, by or "person", nil)
	env.tell_changed(d, c, by or "person", label, nil, nil, made)
	return { version = d.version, ids = made, reports = draft.library_reports, warnings = if #draft.warnings > 0 then draft.warnings else nil }
end
M.run_ops = run_ops

local function snapshot_for(lid: string, rev: number?): any
	local s = snap_of(lid, rev)
	if s then
		return s
	end
	local kit = find_kit(lid)
	if kit then
		local k = kit_snapshot(kit)
		if rev == nil or k.rev == rev then
			return k
		end
		return snap_of(lid, rev)
	end
	return nil
end

-- Libraries this snapshot depends on that `d` hasn't linked: link them first
-- (they must be in the registry). Returns ops.
local function dep_ops(d: any, snap: any, seen: { [string]: boolean }?): { any }
	local ops = {}
	local s = seen or {}
	for dlid in (snap.deps or {}) do
		if not s[dlid] and not (d.doc.libraries and d.doc.libraries[dlid]) then
			s[dlid] = true
			local dep = snapshot_for(dlid, nil)
			if dep then
				for _, o in dep_ops(d, dep, s) do
					table.insert(ops, o)
				end
				table.insert(ops, { op = "linkLibrary", snap = dep })
			end
		end
	end
	return ops
end

-- ── status for the panel ─────────────────────────────────────────────────

local function status_of(d: any): any
	local doc = d.doc
	local counts = Linked.instance_counts(doc)
	local linked = {}
	for lid, e in (doc.libraries or {}) do
		if type(e) == "table" then
			local last = latest_row(lid)
			local kit = if not last then find_kit(lid) else nil
			local latest = if last then last.rev elseif kit then e.rev else nil
			local missing = latest == nil
			local _, root = Linked.root_index(doc, lid)
			local comps, inst = 0, 0
			for _, c in U.list(root and root.children) do
				comps += 1
				inst += counts[c.id] or 0
			end
			local toks = 0
			for _, tok in (doc.tokens or {}) do
				if tok.lib == lid then
					toks += 1
				end
			end
			local file = file_row(lid)
			local review = false
			if file and last and last.rev > (e.rev or 0) and e.pin ~= true and e.watch ~= false then
				-- a file update held back: it brings variables this Design has with other values
				local snap = snap_of(lid, last.rev)
				review = snap ~= nil and #Linked.token_conflicts(doc, snap.tokens, lid) > 0
			end
			table.insert(linked, {
				lid = lid,
				name = e.name,
				prefix = e.prefix,
				rev = e.rev,
				latest = latest,
				pin = e.pin == true,
				watch = e.watch ~= false,
				src = e.src,
				uri = e.uri,
				missing = missing,
				update = latest ~= nil and latest > (e.rev or 0),
				components = comps,
				tokens = toks,
				instances = inst,
				file = if file then { path = file.path, name = file.name, state = file.state, rev = file.rev, note = file.note, size = file.size, modified = file.modified } else nil,
				review = review,
			})
		end
	end
	table.sort(linked, function(a, b)
		return tostring(a.name) < tostring(b.name)
	end)
	local available = {}
	for _, r in all_libraries() do
		if r.src ~= "kit" and r.did ~= d.did then
			table.insert(available, { lid = r.lid, name = r.name, latest = r.latest, at = r.at, linked = doc.libraries ~= nil and doc.libraries[r.lid] ~= nil })
		end
	end
	local kits = {}
	for _, row in kit_rows() do
		local lid = kit_lid(row)
		table.insert(kits, { lid = lid, name = row.title, linked = doc.libraries ~= nil and doc.libraries[lid] ~= nil })
	end
	local own = nil
	if type(doc.library) == "table" then
		local last = latest_row(doc.library.lid)
		own = {
			lid = doc.library.lid,
			name = doc.library.name,
			rev = doc.library.rev,
			latest = last and last.rev,
			revisions = revisions(doc.library.lid),
			components = #Linked.components_of(doc),
		}
		-- unpublished changes: the snapshot now differs from the newest one
		if last then
			local now = Linked.snapshot(doc, { lid = own.lid, name = own.name, rev = last.rev })
			own.dirty = now.hash ~= last.hash
		end
	end
	return { did = d.did, own = own, linked = linked, available = available, kits = kits, publishable = #Linked.components_of(doc) }
end

-- Draw items for component trees (the visual diff and thumbnails):
-- { [id] = { nodes, box } } for at most PREVIEWS components.
local function previews(d: any, snap: any, tokens: any, ids: { string }): any
	local out = {}
	local n = 0
	local want = {}
	for _, id in ids do
		want[id] = true
	end
	for _, c in U.list(snap.components) do
		if want[c.id] and n < PREVIEWS then
			n += 1
			local tree = U.deep_copy(c)
			tree.x, tree.y = 0, 0
			tree.reusable = nil
			tree.id = "pv"
			local function renumber(x, path)
				for i, k in U.list(x.children) do
					k.id = path .. "-" .. i
					renumber(k, k.id)
				end
			end
			renumber(tree, "pv")
			local doc = { children = {}, tokens = tokens, themes = d.doc.themes }
			-- the library's own components, so nested Instances draw
			for _, other in U.list(snap.components) do
				table.insert(doc.children, other)
			end
			table.insert(doc.children, tree)
			local ok, items = pcall(function()
				local r = Resolve.new(doc, d.view_theme)
				local roots = r:roots(doc, { "pv" })
				Layout.run(roots)
				for _, root in roots do
					if root.id == "pv" then
						return Scene.items(root, { images = {}, icons = nil })
					end
				end
				return nil
			end)
			if ok and items and items[1] then
				out[c.id] = { nodes = items, box = items[1].box }
			end
		end
	end
	return out
end

local function merged_tokens(d: any, snap: any): any
	local t = U.deep_copy(d.doc.tokens or {})
	for name, tok in (snap.tokens or {}) do
		t[name] = U.deep_copy(tok)
	end
	return t
end

-- The revision linked in `d` as a snapshot (from the registry), or one
-- rebuilt from the Design's own copy when the registry lacks it.
local function linked_snapshot(d: any, lid: string): any
	local e = d.doc.libraries[lid]
	local s = snap_of(lid, e.rev)
	if s then
		return s
	end
	local _, root = Linked.root_index(d.doc, lid)
	local comps = {}
	local pre = e.prefix .. Linked.SEP
	for _, c in U.list(root and root.children) do
		local t = U.deep_copy(c)
		local function unprefix(n)
			if type(n.id) == "string" and string.sub(n.id, 1, #pre) == pre then
				n.id = string.sub(n.id, #pre + 1)
			end
			if type(n.ref) == "string" and string.sub(n.ref, 1, #pre) == pre then
				n.ref = string.sub(n.ref, #pre + 1)
			end
			for _, k in U.list(n.children) do
				unprefix(k)
			end
		end
		unprefix(t)
		t.x, t.y, t.removedIn = nil, nil, nil
		table.insert(comps, t)
	end
	local toks = {}
	for name, tok in (d.doc.tokens or {}) do
		if tok.lib == lid then
			local t = U.deep_copy(tok)
			t.lib = nil
			toks[name] = t
		end
	end
	return { lid = lid, name = e.name, rev = e.rev or 0, components = comps, tokens = toks, themes = {} }
end

-- Libraries whose revisions mention `lid` and which watch it: their dids.
local function watchers(lid: string): { string }
	local out = {}
	local rows = query("SELECT did FROM designs WHERE doc LIKE ?", { "%\"" .. lid .. "\"%" })
	for _, r in rows do
		table.insert(out, r.did)
	end
	return out
end

-- Brings watching, unpinned Designs to `snap` (each its own undo step).
-- Conflicts already decided at link time keep their decision; new conflicts
-- default to a renamed copy (nothing of the Design's is overwritten).
-- `careful` (a file changed on disk): a Design whose variables would meet
-- conflicts keeps its revision and the panel asks (review = true).
local function propagate(snap: any, except: string?, careful: boolean?): { any }
	local done = {}
	for _, did in watchers(snap.lid) do
		if did ~= except and Designs.exists(did) then
			local ok, res = pcall(env.exclusive, did, function()
				local d = Designs.get(did)
				local e = d.doc.libraries and d.doc.libraries[snap.lid]
				if not e or e.pin == true or e.watch == false or (e.rev or 0) >= snap.rev then
					return nil
				end
				if careful and #Linked.token_conflicts(d.doc, snap.tokens, snap.lid) > 0 then
					return { did = did, review = true }
				end
				local r = run_ops(d, { { op = "updateLibrary", snap = snap } }, `Update {snap.name} to revision {snap.rev}`, "library")
				return { did = did, version = r.version }
			end)
			if ok and res then
				table.insert(done, res)
			elseif not ok then
				print(`Design Lab: updating {did} to {snap.name} r{snap.rev}: {tostring(res)}`)
			end
		end
	end
	return done
end

local function did_of(args: any): string
	if type(args) ~= "table" or type(args.did) ~= "string" then
		fail("bad_params", "needs a did")
	end
	return args.did
end

local function lid_of(args: any): string
	if type(args.lid) ~= "string" or args.lid == "" then
		fail("bad_params", "needs a lid")
	end
	return args.lid
end

local function entry_of(d: any, lid: string): any
	local e = d.doc.libraries and d.doc.libraries[lid]
	if not e then
		fail("not_found", "that library isn't linked in this design")
	end
	return e
end

-- A file's text as a library snapshot: an exported .zlib.json, or a file format
-- document (.lib file / design file) converted with the Lab's reader.
-- `lid`: the library a followed design file already is (its content hash
-- would otherwise make every edit a new library).
local function snapshot_from_text(text: string, name: string?, lid: string?): (any, string)
	local ok, data = pcall(json.decode, (string.gsub(text, "^\239\187\191", "")))
	if not ok or type(data) ~= "table" then
		fail("bad_params", "the file isn't JSON")
	end
	if data.format == "zeron-library/1" and type(data.snap) == "table" then
		local good, why = Linked.check(data.snap)
		if not good then
			fail("bad_params", why or "not a library")
		end
		return Linked.rehash(data.snap), "file"
	end
	if type(data.children) == "table" and string.match(tostring(data.version), "^2%.") then
		local Files = require("../files")
		local doc = Files.read(env.zeron, text)
		if type(doc) ~= "table" then
			fail("bad_params", "the design file couldn't be read")
		end
		local comps = Linked.components_of(doc)
		if #comps == 0 and next(doc.tokens or {}) == nil then
			fail("not_library", "the selected file has no components or variables to share")
		end
		local nm = name or "the file format library"
		local id = lid or ((SavedNames.KEY .. "-") .. Linked.hash(nm .. "\0" .. text):sub(1, 8))
		return Linked.snapshot(doc, { lid = id, name = nm, rev = 1 }), SavedNames.KEY
	end
	fail("not_library", "the selected file is not a Design Lab or the file format library")
	return nil, ""
end

-- ── the Components tab's document-wide list ─────────────────────────────

local LIST_DRAWN = 60
local LIST_BYTES = 700000
local function optional(path: string): any
	local ok, mod = pcall(function()
		return require(path)
	end)
	return if ok then mod else nil
end
local Images = optional("../images")
local Icons = optional("../icons")
local Pages = optional("../doc_pages")

local function page_names(doc: any): { [string]: string }
	local out = {}
	local list = if Pages and Pages.list then Pages.list(doc) else doc.pages
	for _, p in U.list(list) do
		if type(p) == "table" and type(p.id) == "string" then
			out[p.id] = if type(p.name) == "string" then p.name else p.id
		end
	end
	return out
end

local list_cache: { [string]: any } = {}

local function component_list(d: any, args: any): any
	local skip = {}
	for _, id in U.list(args.skip) do
		if type(id) == "string" then
			skip[id] = true
		end
	end
	local doc = d.doc
	local names = page_names(doc)
	local roots = Linked.local_roots(doc)
	-- (found in paint order, a nested Component after its root)
	local found, holders = {}, {}
	for _, root in roots do
		local function walk(n: any)
			if type(n) ~= "table" then
				return
			end
			if Linked.is_component(n) then
				local page = if type(root.page) == "string" then root.page else nil
				table.insert(found, { id = n.id, name = n.name, root = root.id, page = page, page_name = page and names[page] })
				holders[root.id] = true
			end
			if n.type ~= "instance" then
				for _, k in U.list(n.children) do
					walk(k)
				end
			end
		end
		walk(root)
	end
	-- Drawings: one resolve per root that holds a wanted Component, cached
	-- per Design version.
	local cache = list_cache[d.did]
	if not cache or cache.version ~= d.version or cache.theme ~= d.view_theme then
		cache = { version = d.version, theme = d.view_theme, items = {} }
		list_cache[d.did] = cache
	end
	local want = {}
	local drawn = 0
	for _, c in found do
		if not skip[c.id] and drawn < LIST_DRAWN then
			drawn += 1
			want[c.id] = true
		end
	end
	local need = {}
	for _, c in found do
		if want[c.id] and cache.items[c.id] == nil and not table.find(need, c.root) then
			table.insert(need, c.root)
		end
	end
	if #need > 0 then
		local images = if Images and Images.links then Images.links(d.did) else {}
		local icon = if Icons and Icons.get then function(name, weight)
			return Icons.get(name, weight)
		end else nil
		local ok, err = pcall(function()
			local r = Resolve.new(doc, d.view_theme)
			local resolved = r:roots(doc, need)
			Layout.run(resolved)
			for _, root in resolved do
				local items = Scene.items(root, { images = images, icons = icon })
				for i, it in items do
					if want[it.id] then
						local cut = table.move(items, i, i + (it.n or 0), 1, {})
						cut[1] = table.clone(cut[1])
						cut[1].p = nil
						cache.items[it.id] = cut
					end
				end
			end
		end)
		if not ok then
			print(`Design Lab components list: {tostring(err)}`)
		end
	end
	local bytes = 0
	for _, c in found do
		local items = want[c.id] and cache.items[c.id]
		if items and items[1] and items[1].box then
			local size = #json.encode(items)
			if bytes + size <= LIST_BYTES then
				bytes += size
				c.nodes = items
				c.box = items[1].box
			end
		end
	end
	return { did = d.did, version = d.version, components = found }
end

function M.install(e: any)
	env = e
	json = e.zeron.json
	local fns = {}
	local function serve(name: string, fn: (any) -> any, safe: boolean?)
		fns[name] = fn
		e.serve(name, fn, safe)
	end
	M.fns = fns
	local held = e.held

	serve("libraries", function(args)
		return status_of(held(did_of(args)))
	end, true)

	serve("library_revisions", function(args)
		return { lid = lid_of(args), revisions = revisions(args.lid) }
	end, true)

	-- Publish (093): this Design becomes (or advances) a library revision
	-- with stable component and token ids.
	serve("library_publish", function(args)
		local d = held(did_of(args))
		local doc = d.doc
		local comps = Linked.components_of(doc)
		if #comps == 0 and next(doc.tokens or {}) == nil then
			fail("nothing", "make at least one component or variable before publishing")
		end
		local meta = doc.library
		local lid = if type(meta) == "table" and type(meta.lid) == "string" then meta.lid else new_lid()
		local name = if type(args.name) == "string" and args.name ~= "" then args.name elseif type(meta) == "table" and meta.name then meta.name else d.name
		local last = latest_row(lid)
		local rev = if last then last.rev + 1 else 1
		local snap = Linked.snapshot(doc, { lid = lid, name = name, rev = rev, description = args.description })
		if last and last.hash == snap.hash and last.name == name then
			return { lid = lid, rev = last.rev, unchanged = true }
		end
		store(snap, d.did, "lab", if type(args.note) == "string" then string.sub(args.note, 1, 200) else nil)
		local draft = Edit.draft(d)
		doc.library = { lid = lid, name = name, rev = rev, at = os.time(), description = args.description }
		draft:finish()
		local c = Designs.commit(d, if rev == 1 then "Publish library" else `Publish revision {rev}`, "person", nil)
		e.tell_changed(d, c, "person", "Publish library", nil, nil, nil)
		local updated = propagate(snap, d.did)
		e.emit("library_changed", { lid = lid, rev = rev, name = name, updated = updated, by = d.did })
		return { lid = lid, rev = rev, updated = updated, version = d.version }
	end)

	-- Stop publishing (the revisions stay so linked Designs can still update
	-- to them; new links are refused).
	serve("library_unpublish", function(args)
		local d = held(did_of(args))
		if type(d.doc.library) ~= "table" then
			fail("nothing", "this design isn't a library")
		end
		local draft = Edit.draft(d)
		d.doc.library = nil
		draft:finish()
		local c = Designs.commit(d, "Stop publishing library", "person", nil)
		e.tell_changed(d, c, "person", "Stop publishing library", nil, nil, nil)
		return { version = d.version }
	end)

	-- Link (094): a library into this Design. Conflicting variables come back
	-- for a decision first (needs = "decisions").
	local function link_like(args: any, label: string, update: boolean): any
		local d = held(did_of(args))
		local lid = lid_of(args)
		local rev = if type(args.rev) == "number" then args.rev else nil
		local snap = snapshot_for(lid, rev)
		if not snap then
			fail("not_found", if rev then `revision {rev} isn't stored` else "that library isn't available")
		end
		if not update and d.doc.libraries and d.doc.libraries[lid] then
			fail("exists", "already imported")
		end
		if type(d.doc.library) == "table" and d.doc.library.lid == lid then
			fail("bad_params", "a library can't import itself")
		end
		if type(args.decisions) ~= "table" then
			local conflicts = Linked.token_conflicts(d.doc, snap.tokens, lid)
			if #conflicts > 0 then
				return { needs = "decisions", conflicts = conflicts, lid = lid, rev = snap.rev, name = snap.name }
			end
		end
		local ops = dep_ops(d, snap)
		local op = { op = if update then "updateLibrary" else "linkLibrary", snap = snap, decisions = args.decisions }
		if args.pin ~= nil then
			op.pin = args.pin == true
		end
		if args.watch ~= nil then
			op.watch = args.watch == true
		end
		if type(args.prefix) == "string" then
			op.prefix = args.prefix
		end
		table.insert(ops, op)
		local r = run_ops(d, ops, label)
		r.lid, r.rev = lid, snap.rev
		return r
	end

	serve("library_link", function(args)
		return link_like(args, "Import library", false)
	end)

	-- Update, pin to, or roll back to a revision.
	serve("library_update", function(args)
		local d = held(did_of(args))
		local e2 = entry_of(d, lid_of(args))
		local target = if type(args.rev) == "number" then args.rev else (latest_row(args.lid) or {}).rev
		local label = if target and e2.rev and target < e2.rev then `Roll back library to revision {target}` else `Update library to revision {target or "?"}`
		return link_like(args, label, true)
	end)

	serve("library_set", function(args)
		local d = held(did_of(args))
		entry_of(d, lid_of(args))
		local label = if args.pin == true then "Pin library revision" elseif args.pin == false then "Unpin library" elseif args.watch == true then "Watch library" else "Stop watching library"
		return run_ops(d, { { op = "setLibrary", lid = args.lid, pin = args.pin, watch = args.watch } }, label)
	end)

	-- The visual diff (094): components and variables changed, with the
	-- Instances and layers they touch here and before/after drawings.
	serve("library_diff", function(args)
		local d = held(did_of(args))
		local lid = lid_of(args)
		entry_of(d, lid)
		local to = snapshot_for(lid, if type(args.rev) == "number" then args.rev else nil)
		if not to then
			fail("not_found", "that revision isn't available")
		end
		local from = linked_snapshot(d, lid)
		local diff = Linked.diff(d.doc, from, to)
		if args.previews ~= false then
			local ids = {}
			for _, c in diff.components do
				if c.status == "changed" or c.status == "added" or c.status == "removed" then
					table.insert(ids, c.id)
				end
			end
			diff.before = previews(d, from, merged_tokens(d, from), ids)
			diff.after = previews(d, to, merged_tokens(d, to), ids)
		end
		diff.conflicts = Linked.token_conflicts(d.doc, to.tokens, lid)
		return diff
	end, true)

	serve("library_unlink", function(args)
		local d = held(did_of(args))
		local lid = lid_of(args)
		local e2 = entry_of(d, lid)
		return run_ops(d, { { op = "unlinkLibrary", lid = lid } }, `Remove {e2.name}`)
	end)

	serve("library_detach", function(args)
		local d = held(did_of(args))
		local lid = lid_of(args)
		local e2 = entry_of(d, lid)
		return run_ops(d, { { op = "detachLibrary", lid = lid } }, `Detach {e2.name}`)
	end)

	serve("library_substitute", function(args)
		local d = held(did_of(args))
		local lid = lid_of(args)
		local e2 = entry_of(d, lid)
		-- below the Design's content
		local maxy = 0
		local r0 = Resolve.new(d.doc, d.view_theme)
		local roots = r0:roots({ children = Linked.local_roots(d.doc) })
		Layout.run(roots)
		for _, r in roots do
			if r.__box then
				maxy = math.max(maxy, r.__box.y + r.__box.h)
			end
		end
		return run_ops(d, { { op = "substituteLibrary", lid = lid, at = { x = 0, y = maxy + 200 } } }, `Use local copy of {e2.name}`)
	end)

	-- Relink / locate (095): a linked (often missing) library's Instances
	-- move to another library in the registry.
	serve("library_relink", function(args)
		local d = held(did_of(args))
		local lid = lid_of(args)
		local e2 = entry_of(d, lid)
		if type(args.to) ~= "string" then
			fail("bad_params", "needs to (the library to use)")
		end
		local snap = snapshot_for(args.to, nil)
		if not snap then
			fail("not_found", "that library isn't available")
		end
		if args.to ~= lid and d.doc.libraries[args.to] then
			fail("exists", `{snap.name} is already imported; remove it or detach {e2.name} instead`)
		end
		if type(args.decisions) ~= "table" then
			local conflicts = Linked.token_conflicts(d.doc, snap.tokens, if args.to == lid then lid else nil)
			-- (tokens of the library being replaced don't conflict)
			local real = {}
			for _, c in conflicts do
				if c.from ~= lid then
					table.insert(real, c)
				end
			end
			if #real > 0 then
				return { needs = "decisions", conflicts = real, lid = args.to, rev = snap.rev, name = snap.name }
			end
		end
		local ops = dep_ops(d, snap)
		table.insert(ops, { op = "relinkLibrary", lid = lid, snap = snap, decisions = args.decisions })
		return run_ops(d, ops, `Relink {e2.name} to {snap.name}`)
	end)

	-- A library file chosen in the picker (.zlib.json or a design file):
	-- stored in the registry; with did + lid, the missing library it locates
	-- is relinked to it. With `file` ({ path, name, size?, modified? }, a
	-- file picked in this run) the registry follows the file from now on.
	serve("library_import_file", function(args)
		if type(args.text) ~= "string" or #args.text > MAX_FILE then
			fail("bad_params", "needs text (at most 16 MiB)")
		end
		local file = if type(args.file) == "table" and type(args.file.path) == "string" then args.file else nil
		local known = if file then file_by_path(file.path) else nil
		local snap, src = snapshot_from_text(args.text, if type(args.name) == "string" then args.name else nil, if known then known.lid else nil)
		local last = latest_row(snap.lid)
		if last and last.hash == snap.hash then
			snap.rev = last.rev
		else
			if last then
				snap.rev = math.max(snap.rev, last.rev + 1)
			end
			store(snap, nil, src, "From a file")
		end
		if file then
			if known and known.lid ~= snap.lid then
				drop_file(known.lid) -- the path now holds another library
			end
			put_file({ lid = snap.lid, path = file.path, name = file.name or Files.title_of(file.path), size = file.size, modified = file.modified, hash = snap.hash, rev = snap.rev, state = "ok" })
		end
		e.emit("library_changed", { lid = snap.lid, rev = snap.rev, name = snap.name, file = file ~= nil })
		local out = { lid = snap.lid, rev = snap.rev, name = snap.name, followed = file ~= nil }
		if type(args.did) == "string" and type(args.locate) == "string" then
			local r = M.relink_to(args.did, args.locate, snap.lid, args.decisions)
			out.relinked = r
		end
		return out
	end, true) -- (not exclusive: relink_to takes the Design itself)

	function M.relink_to(did: string, old: string, lid: string, decisions: any?): any
		return e.exclusive(did, function()
			local d = held(did)
			local e2 = entry_of(d, old)
			local snap = snapshot_for(lid, nil)
			if type(decisions) ~= "table" then
				local conflicts = Linked.token_conflicts(d.doc, snap.tokens, if lid == old then lid else nil)
				local real = {}
				for _, c in conflicts do
					if c.from ~= old then
						table.insert(real, c)
					end
				end
				if #real > 0 then
					return { needs = "decisions", conflicts = real, lid = lid, rev = snap.rev, name = snap.name, locate = old }
				end
			end
			-- the reference editor imports: the alias stays the prefix, so `alias:id` refs resolve
			local ops = {}
			if e2.src == SavedNames.KEY and lid ~= old then
				table.insert(ops, { op = "unlinkLibrary", lid = old })
				table.insert(ops, { op = "linkLibrary", snap = snap, prefix = e2.prefix, uri = e2.uri, src = SavedNames.KEY, decisions = decisions })
			else
				table.insert(ops, { op = "relinkLibrary", lid = old, snap = snap, decisions = decisions })
			end
			return run_ops(d, ops, `Locate {e2.name}`)
		end)
	end

	-- ── library files on disk (094) ──────────────────────────────────────
	-- The window reads a followed file only when it was picked in this run
	-- (the host's rule) and only when its size or time moved; it sends the
	-- text here. Nothing on disk is ever written by these calls.

	-- The files behind the libraries `did` links.
	serve("library_files", function(args)
		local d = held(did_of(args))
		local out = {}
		for lid in (d.doc.libraries or {}) do
			local f = file_row(lid)
			if f then
				table.insert(out, f)
			end
		end
		table.sort(out, function(a, b)
			return tostring(a.lid) < tostring(b.lid)
		end)
		return { files = out }
	end, true)

	-- What one Design does with revision `rev`: applied now (one undo step)
	-- or held for the panel (pinned, not watching, conflicts).
	local function take_file_rev(did: string, lid: string, rev: number): (string, number)
		return e.exclusive(did, function()
			local d = held(did)
			local entry = d.doc.libraries and d.doc.libraries[lid]
			if not entry then
				return "unlinked", 0
			end
			local snap = snap_of(lid, rev)
			if not snap then
				return "off", 0
			end
			local conflicts = #Linked.token_conflicts(d.doc, snap.tokens, lid)
			local plan = Files.plan(entry, rev, conflicts)
			if plan == "apply" then
				local ops = dep_ops(d, snap)
				table.insert(ops, { op = "updateLibrary", snap = snap })
				run_ops(d, ops, `Update {snap.name} from its file`, "library")
			end
			return plan, conflicts
		end)
	end
	M.take_file_rev = take_file_rev

	-- A followed file's text after its size or time changed. `path`/`name`:
	-- the file was picked again (reconnect or locate); they replace the
	-- followed ones unless the file holds another library.
	serve("library_file_changed", function(args)
		local lid = lid_of(args)
		local link = file_row(lid)
		if not link then
			fail("not_found", "that library doesn't follow a file")
		end
		if type(args.text) ~= "string" or #args.text > MAX_FILE then
			fail("bad_params", "needs text (at most 16 MiB)")
		end
		local moved = type(args.path) == "string" and args.path ~= link.path
		local last = latest_row(lid)
		local nm = if last then last.name else Files.title_of(link.name)
		local ok, snap = pcall(snapshot_from_text, args.text, nm, lid)
		local function stat()
			link.size = if type(args.size) == "number" then args.size else #args.text
			link.modified = if type(args.modified) == "number" then args.modified else link.modified
			if moved then
				link.path = args.path
				link.name = if type(args.name) == "string" then args.name else Files.title_of(args.path)
			end
		end
		if not ok then
			local why = string.gsub(tostring(snap), "^[%w_]+: ", "")
			if moved then
				return { result = "error", message = why }
			end
			stat()
			link.state, link.note = "error", why
			put_file(link)
			e.emit("library_changed", { lid = lid, file = true })
			return { result = "error", message = why }
		end
		local revs = revisions(lid)
		local kind, rev = Files.classify(link, snap, revs)
		if kind == "other" then
			if moved then
				return { result = "other", name = snap.name }
			end
			stat()
			link.state, link.note = "other", snap.name
			put_file(link)
			e.emit("library_changed", { lid = lid, file = true })
			return { result = "other", name = snap.name }
		end
		stat()
		if kind == "stale" then
			link.state, link.note, link.rev, link.hash = "stale", nil, rev, snap.hash
			put_file(link)
			e.emit("library_changed", { lid = lid, file = true })
			return { result = "stale", rev = rev, name = nm }
		end
		local updated = {}
		if kind == "new" then
			snap.rev = Files.next_rev(snap, revs)
			snap.name = nm
			store(snap, nil, "file", "From the followed file")
			rev = snap.rev
			updated = propagate(snap, if type(args.did) == "string" then args.did else nil, true)
		end
		link.state, link.note, link.rev, link.hash = "ok", nil, rev, snap.hash
		put_file(link)
		local out = { result = kind, rev = rev, name = nm, updated = updated }
		if type(args.did) == "string" and rev then
			out.plan, out.conflicts = take_file_rev(args.did, lid, rev)
		end
		e.emit("library_changed", { lid = lid, rev = rev, name = nm, updated = updated, file = true })
		return out
	end, true) -- (not exclusive: take_file_rev takes the Design itself)

	-- The followed file is gone (or can't be read): Designs keep their copy.
	serve("library_file_missing", function(args)
		local lid = lid_of(args)
		local link = file_row(lid)
		if not link then
			fail("not_found", "that library doesn't follow a file")
		end
		-- (several open windows may report it: only the first changes anything)
		local first = link.state ~= "missing"
		if first then
			link.state = "missing"
			link.note = nil -- (a host's reason may name the path)
			put_file(link)
			e.emit("library_changed", { lid = lid, file = true })
		end
		return { state = "missing", changed = first }
	end, true)

	-- Stop following the file (the stored revisions stay).
	serve("library_file_unlink", function(args)
		local lid = lid_of(args)
		drop_file(lid)
		e.emit("library_changed", { lid = lid, file = true })
		return { lid = lid }
	end, true)

	-- Export a revision to share as a file.
	serve("library_export", function(args)
		local lid = lid_of(args)
		local snap = snapshot_for(lid, if type(args.rev) == "number" then args.rev else nil)
		if not snap then
			fail("not_found", "that library isn't available")
		end
		return { text = json.encode({ format = "zeron-library/1", snap = snap }), name = `{snap.name} r{snap.rev}.zlib.json` }
	end, true)

	-- Paste (095, 099): what pasting the clipboard here needs decided.
	serve("paste_plan", function(args)
		local d = held(did_of(args))
		local clip = Ops.clipboard
		if type(clip) ~= "table" or clip.zeronDesignClip ~= 1 then
			return { empty = true }
		end
		if clip.source == d.did then
			return { same = true, conflicts = {}, libraries = {} }
		end
		local plan = Linked.paste_plan(d.doc, clip, function(lid)
			local r = latest_row(lid)
			return r and r.rev
		end)
		plan.same = false
		return plan
	end, true)

	serve("library_paste", function(args)
		local d = held(did_of(args))
		local clip = Ops.clipboard
		if type(clip) ~= "table" or clip.zeronDesignClip ~= 1 then
			fail("nothing", "nothing to paste")
		end
		local decisions = if type(args.decisions) == "table" then args.decisions else {}
		local ops = {}
		for lid, info in (clip.libraries or {}) do
			local choice = decisions.libraries and decisions.libraries[lid]
			if choice == "import" and not (d.doc.libraries and d.doc.libraries[lid]) then
				local snap = snapshot_for(lid, info.rev) or snapshot_for(lid, nil)
				if not snap then
					fail("not_found", `{tostring(info.name)} isn't available to import; paste verbatim copies instead`)
				end
				for _, o in dep_ops(d, snap) do
					table.insert(ops, o)
				end
				table.insert(ops, { op = "linkLibrary", snap = snap, decisions = decisions.library_tokens and decisions.library_tokens[lid] })
			end
		end
		table.insert(ops, { op = "pasteResolved", decisions = decisions, into = args.into, at = args.at, page = if type(args.page) == "string" then args.page else nil })
		return run_ops(d, ops, "Paste")
	end)

	-- A linked library's components (its root is hidden from the board).
	serve("library_components", function(args)
		local d = held(did_of(args))
		local lid = lid_of(args)
		local _, root = Linked.root_index(d.doc, lid)
		local counts = Linked.instance_counts(d.doc)
		local out = {}
		for _, c in U.list(root and root.children) do
			table.insert(out, { id = c.id, name = c.name, instances = counts[c.id] or 0, removed = c.removedIn })
		end
		table.sort(out, function(a, b)
			return tostring(a.name) < tostring(b.name)
		end)
		return { components = out }
	end, true)

	-- Every page's own Components for the Components tab (library roots are
	-- the Libraries tab's): id, name, page, page_name and, for the first
	-- LIST_DRAWN, the drawing. `skip` = ids the window already draws.
	serve("component_list", function(args)
		return component_list(held(did_of(args)), args)
	end, true)

	-- Token tools (098): usage counts, alias cycles, groups.
	serve("token_tools", function(args)
		local d = held(did_of(args))
		local usage = Linked.usage(d.doc)
		local out = {}
		for name, u in usage do
			out[name] = { layers = u.layers, tokens = u.tokens, ids = u.ids, lib = d.doc.tokens[name] and d.doc.tokens[name].lib }
		end
		local groups = {}
		local seen = {}
		for name in (d.doc.tokens or {}) do
			local g = Linked.group_of(name)
			while g ~= "" and not seen[g] do
				seen[g] = true
				table.insert(groups, g)
				g = Linked.group_of(g)
			end
		end
		table.sort(groups)
		return { usage = out, cycles = Linked.cycles(d.doc.tokens or {}), groups = groups }
	end, true)

	-- Agents: one tool for the whole surface.
	if e.zeron.tool then
		e.zeron.tool({ name = "design_libraries", run = function(args)
			local action = args.action or "status"
			local call = {
				status = "libraries", publish = "library_publish", link = "library_link", update = "library_update",
				set = "library_set", diff = "library_diff", remove = "library_unlink", detach = "library_detach",
				substitute = "library_substitute", relink = "library_relink", export = "library_export",
				revisions = "library_revisions", tokens = "token_tools",
			}
			local name = call[action]
			if not name then
				fail("bad_params", "action is status, publish, link, update, set, diff, remove, detach, substitute, relink, export, revisions or tokens")
			end
			if type(args.decisions) == "string" then
				local ok, dec = pcall(json.decode, args.decisions)
				args.decisions = if ok then dec else nil
			end
			if action == "diff" then
				args.previews = false
			end
			local fn = fns[name]
			if name == "libraries" then
				-- agents see a followed file by name and state, never its path
				local st = U.deep_copy(fn(args))
				for _, l in U.list(st.linked) do
					if type(l.file) == "table" then
						l.file = { name = l.file.name, state = l.file.state, rev = l.file.rev }
					end
				end
				return st
			end
			if type(args.did) == "string" and name ~= "library_diff" and name ~= "token_tools" and name ~= "library_export" and name ~= "library_revisions" then
				return e.exclusive(args.did, fn, args)
			end
			return fn(args)
		end })
	end
end

return M
