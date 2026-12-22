--!nonstrict
-- Design Lab document fonts (lane 09: audit 066-069), the service's half.
--
-- A Design's custom fonts live in `doc.fonts` in version 2.0.2's shape:
--   { { name = "Family", styles = { { url, weight, italic, axes = { { tag, start, end } } } } } }
-- with Lab-only extras per style (`key`, axis `default`, `instances`,
-- `license`, `embedding`, `bundle`, `file`, `face`).
--
-- Scope: a style's own bytes (one face each) are in `type_font_files` under
-- `key` (a hash of the bytes). What the engine and the windows load is a
-- copy renamed to a family of its own, `zlf<hash>` (`fonts` table,
-- `<key>-s`, so engine/webfonts.luau loads it and serves it to windows).
-- Text in a Design draws its family through that Design's `doc.fonts`
-- (`M.scope`, `M.pick`): two Designs whose "Brand" are different files each
-- draw their own, and a Design without "Brand" in its fonts never draws
-- another's. Exports name the Design's family and carry its own bytes.
-- `url` is `font:<key>` for bytes the Lab holds, or the design file's own
-- relative path (`fonts/Brand.ttf`): those resolve through `font_links`
-- (did, url, key), filled when a file is located or a project brings it.
--
-- Nothing reaches the network. Families that are neither custom, bundled,
-- installed nor built in are reported missing with the layers using them.

local Sfnt = require("./type_sfnt")
local Text = require("./text")

local M = {}

local zeron: any = nil
local ready = false
local loaded: { [string]: boolean } = {}
M.hash = nil :: ((string) -> string)?
M.webfonts = nil :: any -- engine/webfonts (its loaded_keys reach the windows)
M.catalog = nil :: any -- engine/font_catalog
M.meta = nil :: any -- engine/type_font_meta (axes and licences found at build time)

M.MAX_FILES = 64
M.MAX_FONT = 32 * 1024 * 1024
M.SYSTEM = { -- names measure_text knows without a file (engine/text.luau)
	"Geist", "Geist Mono", "Instrument Serif",
}

-- In memory (no database wait while text lays out): the faces held, their
-- scoped families, and the located files of each Design.
local known: { [string]: any } = {} -- key → { font, lh, family, weight, italic }
local scoped_names: { [string]: string } = {} -- lower(scoped family) → key
local link_mem: { [string]: { [string]: string } } = {} -- did → url → key
local doc_did = setmetatable({}, { __mode = "k" }) :: { [any]: string }
local scopes = setmetatable({}, { __mode = "k" }) :: { [any]: any }
local generation = 0

function M.init(z: any, opts: any?)
	zeron = z
	local o = opts or {}
	M.hash = o.hash or M.hash
	M.webfonts = o.webfonts or M.webfonts
	M.catalog = o.catalog or M.catalog
	M.meta = o.meta or M.meta
end

local function exec(sql: string, args: any?)
	return zeron.db.exec(sql, args or {}):await()
end
local function query(sql: string, args: any?): { any }
	return zeron.db.query(sql, args or {}):await()
end

local function lower(s: any): string
	return if type(s) == "string" then string.lower(s) else ""
end

-- A service call has 2 s of work at a time: long steps (a 10 MB font's
-- decode, hash, rename and encode) await between them, and the hash
-- inside itself (Images.key yields every MB).
local function pause()
	if zeron and type(zeron.sleep) == "function" then
		zeron.sleep(0):await()
	end
end
M.pause = pause

local function key_of(bytes: string): string
	local h = if M.hash then M.hash(bytes, pause) else string.format("%x", #bytes)
	return "doc-" .. string.gsub(h, "^p1%-", "")
end

-- The family a face's copy is loaded under, and that copy's row key.
function M.scoped_name(key: string): string
	return "zlf" .. string.sub(string.gsub(string.gsub(key, "^doc%-", ""), "[^%w]", ""), 1, 20)
end
function M.scoped_key(key: string): string
	return key .. "-s"
end
-- Whether `family` is one of those copies (never offered to people).
function M.is_scoped(family: any): boolean
	return type(family) == "string" and scoped_names[string.lower(family)] ~= nil
end

local function index(key: string, family: string, weight: any, italic: any, lh: any)
	local s = M.scoped_name(key)
	known[key] = { font = s, family = family, weight = tonumber(weight) or 400, italic = italic == true or italic == 1, lh = if type(lh) == "number" then lh else nil }
	scoped_names[string.lower(s)] = key
	generation += 1
end

-- The renamed copy of `bytes` (one face) into the shared table.
local function put_scoped(key: string, bytes: string, weight: any, italic: any, lh: number): (boolean, string?)
	local s = M.scoped_name(key)
	local copy, why = Sfnt.renamed(bytes, s, "Regular", s)
	if not copy then
		return false, why
	end
	pause()
	local data = Sfnt.b64(copy, pause)
	pause()
	exec(
		"INSERT INTO fonts (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(key) DO NOTHING",
		{ M.scoped_key(key), s, tonumber(weight) or 400, if italic == true or italic == 1 then 1 else 0, data, lh, os.time() }
	)
	return true, nil
end

local function schema()
	if ready then
		return
	end
	ready = true
	exec("CREATE TABLE IF NOT EXISTS fonts (key TEXT PRIMARY KEY, family TEXT, weight INTEGER, italic INTEGER, data TEXT, lh REAL, at INTEGER)")
	exec("CREATE TABLE IF NOT EXISTS font_links (did TEXT, url TEXT, key TEXT, PRIMARY KEY (did, url))")
	exec("CREATE TABLE IF NOT EXISTS type_font_files (key TEXT PRIMARY KEY, family TEXT, weight INTEGER, italic INTEGER, data TEXT, lh REAL, at INTEGER)")
	-- Faces stored by earlier builds under their own names in the shared
	-- table (which loads every row globally) move to this lane's table.
	for _, r in query("SELECT key, family, weight, italic, data, lh, at FROM fonts WHERE key LIKE 'doc-%' AND key NOT LIKE '%-s'") do
		local raw = if type(r.data) == "string" then Sfnt.unb64(r.data, pause) else nil
		if raw and Sfnt.kind(raw) == "collection" then
			raw = Sfnt.extract(raw, 0) -- (its first face; new imports split collections)
		end
		if raw and Sfnt.kind(raw) == "sfnt" then
			local lh = if type(r.lh) == "number" then r.lh else 1.2
			exec(
				"INSERT INTO type_font_files (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(key) DO NOTHING",
				{ r.key, tostring(r.family or ""), tonumber(r.weight) or 400, tonumber(r.italic) or 0, Sfnt.b64(raw, pause), lh, tonumber(r.at) or os.time() }
			)
		end
		exec("DELETE FROM fonts WHERE key = ?", { r.key })
	end
	local copies = {}
	for _, r in query("SELECT key FROM fonts WHERE key LIKE 'doc-%-s'") do
		copies[r.key] = true
	end
	for _, r in query("SELECT key, family, weight, italic, lh FROM type_font_files") do
		if not copies[M.scoped_key(r.key)] then
			local row = query("SELECT data FROM type_font_files WHERE key = ?", { r.key })[1]
			local raw = row and Sfnt.unb64(row.data, pause)
			if not (raw and put_scoped(r.key, raw, r.weight, r.italic, if type(r.lh) == "number" then r.lh else 1.2)) then
				continue
			end
		end
		index(r.key, r.family, r.weight, r.italic, r.lh)
	end
	for _, r in query("SELECT did, url, key FROM font_links") do
		link_mem[r.did] = link_mem[r.did] or {}
		link_mem[r.did][r.url] = r.key
	end
end
M.schema = schema

-- ── the store ───────────────────────────────────────────────────────────

-- Loads a stored face's scoped copy into this VM (measure_text) and lists it
-- for the windows, once. True when usable.
function M.load(key: string, _family: string?, lh: number?): boolean
	if loaded[key] then
		return true
	end
	schema()
	local k = known[key]
	if not k then
		return false
	end
	local skey = M.scoped_key(key)
	local wf = M.webfonts
	local listed = false
	if wf and type(wf.loaded_keys) == "table" then
		for _, e in wf.loaded_keys do
			if e.key == skey then
				listed = true
				break
			end
		end
	end
	if not listed then
		local r = query("SELECT data FROM fonts WHERE key = ?", { skey })[1]
		if not r then
			return false
		end
		local ok, err = pcall(zeron.load_font, { base64 = r.data })
		if not ok then
			print("custom font " .. key .. ": " .. tostring(err))
			return false
		end
		if wf and type(wf.loaded_keys) == "table" then
			table.insert(wf.loaded_keys, { key = skey, family = k.font, weight = k.weight })
		end
	end
	loaded[key] = true
	Text.known(k.font, lh or k.lh)
	return true
end

-- Stores one face (a plain SFNT): its own bytes and its scoped copy.
local function put(bytes: string, face: any): (string?, string?)
	schema()
	local key = key_of(bytes)
	-- (no nil in the arguments: the engine binds a list with a hole as all NULL)
	local lh = face.lh
	if type(lh) ~= "number" then
		local faces = Sfnt.faces(bytes)
		lh = faces and faces[1].lh or 1.2
	end
	if not known[key] then
		pause()
		local ok, why = put_scoped(key, bytes, face.weight, face.italic, lh)
		if not ok then
			return nil, why
		end
		local data = Sfnt.b64(bytes, pause)
		pause()
		exec(
			"INSERT INTO type_font_files (key, family, weight, italic, data, lh, at) VALUES (?, ?, ?, ?, ?, ?, ?) ON CONFLICT(key) DO NOTHING",
			{ key, tostring(face.family or ""), tonumber(face.weight) or 400, if face.italic then 1 else 0, data, lh, os.time() }
		)
		index(key, tostring(face.family or ""), face.weight, face.italic == true, lh)
	end
	return key, nil
end

local function bytes_of(key: string): string?
	schema()
	local r = query("SELECT data FROM type_font_files WHERE key = ?", { key })[1]
	return r and Sfnt.unb64(r.data, pause)
end

-- The one decision on whether a face's bytes may leave the Lab, read from
-- the stored file's own OS/2 fsType, never from doc.fonts: a style from an
-- opened design file carries no `bundle`, or a forged one, and a doc style can only
-- restrict further. `output`: "project" (a saved copy or project archive,
-- editable: fsType 0 or 8) or "view" (HTML, read-only: 4 as well).
-- A stored file is one face (collections are split on import); one that is
-- still a collection passes only when every face does. Missing or unreadable
-- bytes do not pass. (why, allowed); cached per key, keys being content hashes.
local embed_cache: { [string]: { any } } = {}
local function embeddable(key: string, output: string?): (string?, boolean)
	local c = embed_cache[key]
	if not c then
		local b = bytes_of(key)
		local faces = b and Sfnt.faces(b)
		if not b then
			c = { "missing", false, "missing", false }
		elseif not faces or #faces == 0 then
			c = { "Unreadable font file", false, "Unreadable font file", false }
		else
			c = { faces[1].embedding, true, faces[1].embedding, true }
			for _, f in faces do
				if f.bundle == false and c[2] then
					c[1], c[2] = f.embedding or "Restricted licence: not bundled", false
				end
				if f.view == false and c[4] then
					c[3], c[4] = f.embedding or "Restricted licence: not bundled", false
				end
			end
		end
		embed_cache[key] = c
	end
	if output == "view" then
		return c[3], c[4]
	end
	return c[1], c[2]
end
M.embeddable = embeddable

-- A face's own bytes for what is written out (`font_get` for project
-- archives, 03's companion files, 26's manifest): { key, family, weight,
-- base64 } or nil, and nil for a face its file doesn't let travel in an
-- editable copy. (The window draws scoped copies, `<key>-s`, never these.)
function M.get(key: string): any?
	if type(key) ~= "string" or string.sub(key, 1, 4) ~= "doc-" or string.sub(key, -2) == "-s" then
		return nil
	end
	schema()
	if not select(2, embeddable(key)) then
		return nil
	end
	local r = query("SELECT key, family, weight, data FROM type_font_files WHERE key = ?", { key })[1]
	return r and { key = r.key, family = r.family, weight = r.weight, base64 = r.data }
end

local function style_of(face: any, key: string, file: string?): any
	local axes = {}
	for _, a in face.axes or {} do
		table.insert(axes, { tag = a.tag, start = a.start, ["end"] = a["end"], default = a.default, name = a.name })
	end
	return {
		url = "font:" .. key,
		key = key,
		weight = face.weight,
		italic = face.italic == true,
		axes = if #axes > 0 then axes else nil,
		instances = if face.instances and #face.instances > 0 then face.instances else nil,
		license = face.license,
		license_url = face.license_url,
		copyright = face.copyright,
		-- (what the file allows, for display only: never kept in doc.fonts,
		-- where `bundle = false` is the document's own opt-out)
		embedding = face.embedding,
		project = face.bundle ~= false,
		view = face.view ~= false,
		face = face.family,
		file = file,
	}
end

-- Reads font files ({ { name, base64 } }) into the store, a collection as
-- one entry per face. Nothing in a Design changes.
-- Returns { entries = { { family, style } }, errors = { { name, message } } }.
function M.import(files: { any }): any
	local entries, errors = {}, {}
	if type(files) ~= "table" then
		return { entries = entries, errors = { { name = "", message = "No files" } } }
	end
	if #files > M.MAX_FILES then
		table.insert(errors, { name = "", message = `At most {M.MAX_FILES} files at a time` })
	end
	for i = 1, math.min(#files, M.MAX_FILES) do
		local f = files[i]
		local name = if type(f) == "table" and type(f.name) == "string" then f.name else "font"
		local bytes = if type(f) == "table" and type(f.base64) == "string" then Sfnt.unb64(f.base64, pause) else nil
		pause()
		if not bytes then
			table.insert(errors, { name = name, message = "Could not read the file" })
			continue
		end
		if #bytes > M.MAX_FONT then
			table.insert(errors, { name = name, message = "Font files are 32 MiB at most" })
			continue
		end
		if Sfnt.kind(bytes) == "woff" then
			local plain, why = Sfnt.unwrap(bytes, pause)
			if not plain then
				table.insert(errors, { name = name, message = why or "Could not decompress the WOFF file" })
				continue
			end
			bytes = plain
			pause()
		end
		local faces, why = Sfnt.faces(bytes)
		if not faces then
			table.insert(errors, { name = name, message = why or "File is not a valid font" })
			continue
		end
		for _, face in faces do
			pause()
			local one, xwhy = Sfnt.extract(bytes, face.index or 0)
			local key, pwhy = nil, xwhy
			if one then
				key, pwhy = put(one, face)
			end
			if not key then
				table.insert(errors, { name = name, message = pwhy or "This font could not be stored" })
				continue
			end
			table.insert(entries, { family = face.family, style = style_of(face, key, name) })
			M.load(key, face.family, face.lh)
		end
	end
	return { entries = entries, errors = errors }
end

-- ── the document's fonts ───────────────────────────────────────────────

local function links(did: string): { [string]: string }
	schema()
	return table.clone(link_mem[did] or {})
end
M.links = links

function M.link(did: string, url: string, key: string)
	schema()
	exec("INSERT INTO font_links (did, url, key) VALUES (?, ?, ?) ON CONFLICT(did, url) DO UPDATE SET key = excluded.key", { did, url, key })
	link_mem[did] = link_mem[did] or {}
	link_mem[did][url] = key
	generation += 1
end

-- The Design a doc table belongs to (relative font urls resolve per Design).
function M.bind(d: any)
	if type(d) == "table" and type(d.doc) == "table" and type(d.did) == "string" then
		doc_did[d.doc] = d.did
	end
end

-- The key a style's bytes are under, if the Lab has them (memory only).
local function key_in(did: string?, st: any, doc: any?): string?
	if type(st) ~= "table" then
		return nil
	end
	local k = if type(st.key) == "string" then st.key else nil
	if (not k or not known[k]) and type(st.url) == "string" then
		k = string.match(st.url, "^font:(.+)$")
		if not k then
			local d = did or (doc and doc_did[doc])
			if d then
				k = link_mem[d] and link_mem[d][st.url]
			else
				-- (a doc not bound yet: a url only one Design has located)
				for _, m in link_mem do
					local x = m[st.url]
					if x and k and x ~= k then
						return nil
					end
					k = x or k
				end
			end
		end
	end
	return if k and known[k] then k else nil
end

function M.key_for(did: string?, st: any, _linked: { [string]: string }?): string?
	schema()
	return key_in(did, st, nil)
end

-- `doc`'s fonts as the faces text draws: { [lower family] = { { font,
-- weight, italic, lo, hi } } }, or nil without custom fonts. Kept per
-- doc.fonts table until the store changes.
function M.scope(doc: any): any?
	local fonts = type(doc) == "table" and doc.fonts
	if type(fonts) ~= "table" or #fonts == 0 then
		return nil
	end
	local c = scopes[fonts]
	if c and c.gen == generation and c.did == doc_did[doc] then
		return c.map
	end
	local map, any = {}, false
	for _, fam in fonts do
		if type(fam) ~= "table" or type(fam.name) ~= "string" then
			continue
		end
		local list = {}
		for _, st in (if type(fam.styles) == "table" then fam.styles else {}) do
			local k = key_in(nil, st, doc)
			if k then
				local lo, hi = nil, nil
				for _, a in (if type(st.axes) == "table" then st.axes else {}) do
					if type(a) == "table" and a.tag == "wght" and type(a.start) == "number" and type(a["end"]) == "number" then
						lo, hi = math.min(a.start, a["end"]), math.max(a.start, a["end"])
					end
				end
				table.insert(list, { font = known[k].font, key = k, weight = if type(st.weight) == "number" then st.weight else known[k].weight, italic = st.italic == true, lo = lo, hi = hi })
			end
		end
		if #list > 0 then
			map[string.lower(fam.name)] = list
			any = true
		end
	end
	local out = if any then map else nil
	scopes[fonts] = { gen = generation, did = doc_did[doc], map = out }
	return out
end

-- The face of `map[family]` text of `weight`/`italic` draws in, CSS-like:
-- the style asked for, else the other style; a variable range holding the
-- weight, else the nearest weight (below first up to 500, above first past it).
function M.pick(map: any, family: any, weight: number, italic: boolean): any?
	local list = type(map) == "table" and type(family) == "string" and map[string.lower(family)]
	if not list then
		return nil
	end
	local same = {}
	for _, f in list do
		if f.italic == italic then
			table.insert(same, f)
		end
	end
	if #same == 0 then
		same = list
	end
	local best, score = nil, math.huge
	for _, f in same do
		local s
		if f.lo and weight >= f.lo and weight <= f.hi then
			s = 0
		else
			local w = if f.lo then (if weight < f.lo then f.lo else f.hi) else f.weight
			local tier
			if weight >= 400 and weight <= 500 then
				tier = if w >= weight and w <= 500 then 1 elseif w < weight then 2 else 3
			elseif weight < 400 then
				tier = if w <= weight then 1 else 2
			else
				tier = if w >= weight then 1 else 2
			end
			s = tier * 10000 + math.abs(w - weight)
		end
		if s < score then
			best, score = f, s
		end
	end
	return best
end

-- Resolved text nodes name their doc by a short id (`__fontscope`), so
-- copies and serialised nodes stay small; the scope is found when text is
-- styled, after the store is read.
local scope_ids = setmetatable({}, { __mode = "k" }) :: { [any]: string }
local scope_docs = setmetatable({}, { __mode = "v" }) :: { [string]: any }
local next_scope = 0
function M.scope_id(doc: any): string?
	if type(doc) ~= "table" or type(doc.fonts) ~= "table" or #doc.fonts == 0 then
		return nil
	end
	local id = scope_ids[doc]
	if not id then
		next_scope += 1
		id = "s" .. next_scope
		scope_ids[doc] = id
		scope_docs[id] = doc
	end
	return id
end

-- The scoped face for a resolved text node, or nil.
function M.face_of(node: any): any?
	local id = type(node) == "table" and node.__fontscope
	local doc = id and scope_docs[id]
	if not doc then
		return nil
	end
	local w = node.fontWeight
	w = if type(w) == "number" then w elseif w == "bold" then 700 elseif type(w) == "string" then (tonumber(w) or 400) else 400
	return M.pick(M.scope(doc), node.fontFamily, w, node.fontStyle == "italic")
end

-- Text measures and draws a Design's custom family in that Design's own
-- face: resolved text nodes carry their doc's scope, and `Text.style` reads
-- it. Installed once by the lane's extension.
local installed = false
local ResolveMod: any = nil
function M.install(TextMod: any, Resolve: any)
	if installed then
		return
	end
	installed = true
	ResolveMod = Resolve
	local style = TextMod.style
	TextMod.style = function(node: any): any
		local f = M.face_of(node)
		if f then
			return style(setmetatable({ fontFamily = f.font }, { __index = node }))
		end
		return style(node)
	end
	local new = Resolve.new
	Resolve.new = function(doc: any, ...)
		local r = new(doc, ...)
		r.__fontscope = M.scope_id(doc)
		return r
	end
	local R = getmetatable(new({ children = {} }))
	local node = R.node
	R.node = function(self: any, ...)
		local n = node(self, ...)
		if n and self.__fontscope and n.type == "text" then
			n.__fontscope = self.__fontscope
		end
		return n
	end
end

-- doc.fonts with each style's status ("ready" or "missing") and key.
function M.document(d: any): { any }
	local out = {}
	M.bind(d)
	local linked = links(d.did)
	for _, fam in (if type(d.doc.fonts) == "table" then d.doc.fonts else {}) do
		if type(fam) ~= "table" or type(fam.name) ~= "string" then
			continue
		end
		local styles = {}
		for _, st in (if type(fam.styles) == "table" then fam.styles else {}) do
			if type(st) == "table" then
				local c = table.clone(st)
				local k = M.key_for(d.did, st, linked)
				c.status = if k then "ready" else "missing"
				c.key = k or c.key
				-- (what the file allows, from its bytes; `bundle` stays the
				-- document's own opt-out, never a copy of the file's flags)
				c.embedding, c.project, c.view = nil, nil, nil
				if k then
					local why, ok = embeddable(k)
					c.embedding, c.project, c.view = why, ok, select(2, embeddable(k, "view"))
				end
				table.insert(styles, c)
			end
		end
		table.insert(out, { name = fam.name, styles = styles })
	end
	return out
end

-- Loads every ready style of a Design's fonts (on open, before layout).
-- Returns the families that became available.
function M.ensure(d: any): { string }
	local fresh = {}
	M.bind(d)
	if type(d.doc.fonts) ~= "table" then
		return fresh
	end
	schema()
	for _, fam in d.doc.fonts do
		for _, st in (if type(fam) == "table" and type(fam.styles) == "table" then fam.styles else {}) do
			local k = key_in(d.did, st, d.doc)
			if k and not loaded[k] and M.load(k, fam.name) then
				table.insert(fresh, fam.name)
			end
		end
	end
	return fresh
end

local function clean_axes(axes: any): { any }?
	if type(axes) ~= "table" then
		return nil
	end
	local out = {}
	for _, a in axes do
		if type(a) == "table" and type(a.tag) == "string" and #a.tag == 4 and type(a.start) == "number" and type(a["end"]) == "number" then
			table.insert(out, { tag = a.tag, start = a.start, ["end"] = a["end"], default = if type(a.default) == "number" then a.default else nil, name = if type(a.name) == "string" then a.name else nil })
		end
	end
	return if #out > 0 then out else nil
end

-- The fonts a dialog saves, checked: family names trimmed and unique, a
-- style needs a url, renamed families get renamed bytes (so the new name
-- shapes). Returns the new doc.fonts (or nil for none) and warnings.
function M.normalise(did: string, fonts: any): ({ any }?, { string })
	local warnings = {}
	if type(fonts) ~= "table" then
		return nil, warnings
	end
	local out, by = {}, {}
	for _, fam in fonts do
		if type(fam) ~= "table" then
			continue
		end
		local name = if type(fam.name) == "string" then string.gsub(string.gsub(fam.name, "^%s+", ""), "%s+$", "") else ""
		if name == "" or #name > 120 then
			table.insert(warnings, "A family needs a name of 1 to 120 characters")
			continue
		end
		local entry = by[string.lower(name)]
		if not entry then
			entry = { name = name, styles = {} }
			by[string.lower(name)] = entry
			table.insert(out, entry)
		end
		local seen = {}
		for _, s in entry.styles do
			seen[s.url] = true
		end
		for _, st in (if type(fam.styles) == "table" then fam.styles else {}) do
			if type(st) ~= "table" or type(st.url) ~= "string" or st.url == "" then
				continue
			end
			local c = {
				url = st.url,
				weight = if type(st.weight) == "number" then math.clamp(math.floor(st.weight + 0.5), 1, 1000) else 400,
				italic = st.italic == true,
				axes = clean_axes(st.axes),
			}
			for _, k in { "key", "license", "license_url", "copyright", "file", "face" } do
				if type(st[k]) == "string" then
					c[k] = st[k]
				end
			end
			if st.bundle == false then -- (the document's opt-out; `true` grants nothing)
				c.bundle = false
			end
			if type(st.instances) == "table" then
				c.instances = st.instances
			end
			-- A renamed family: bytes filed under the new name.
			local k = M.key_for(did, c)
			if k and c.face and string.lower(c.face) ~= string.lower(name) then
				local raw = bytes_of(k)
				local nb, why = nil, nil
				if raw then
					nb, why = Sfnt.renamed(raw, name, Sfnt.subfamily(c.weight, c.italic))
				end
				if nb then
					local nk, pwhy = put(nb, { family = name, weight = c.weight, italic = c.italic, lh = nil })
					if nk then
						c.key, c.url, c.face = nk, "font:" .. nk, name
						M.load(nk, name)
					else
						c.key = k
						table.insert(warnings, `{name}: {pwhy or "the font could not be renamed"}; it keeps its own name`)
					end
				else
					table.insert(warnings, `{name}: {why or "the font could not be renamed"}; it keeps its own name`)
				end
			elseif k then
				c.key = k
			end
			if not seen[c.url] then
				seen[c.url] = true
				table.insert(entry.styles, c)
			end
		end
		if #entry.styles == 0 then
			table.remove(out, table.find(out, entry))
			by[string.lower(name)] = nil
		end
	end
	table.sort(out, function(a, b)
		return string.lower(a.name) < string.lower(b.name)
	end)
	for _, fam in out do
		table.sort(fam.styles, function(a, b)
			if a.weight ~= b.weight then
				return a.weight < b.weight
			end
			return (if a.italic then 1 else 0) < (if b.italic then 1 else 0)
		end)
	end
	return if #out > 0 then out else nil, warnings
end

-- ── what text uses ─────────────────────────────────────────────────────

local function custom_names(doc: any): { [string]: string }
	local out = {}
	for _, fam in (if type(doc.fonts) == "table" then doc.fonts else {}) do
		if type(fam) == "table" and type(fam.name) == "string" then
			out[string.lower(fam.name)] = fam.name
		end
	end
	return out
end

-- Where a family comes from: "document", "bundled", "installed", "app",
-- "system" or "missing".
function M.source(doc: any, family: string): string
	local l = lower(family)
	if custom_names(doc)[l] then
		return "document"
	end
	local c = M.catalog and M.catalog.families and M.catalog.families[l]
	if c then
		if c.faces and #c.faces > 0 and (not c.native or #c.native == 0) then
			return "bundled"
		end
		for _, s in M.SYSTEM do
			if lower(s) == l then
				return "app"
			end
		end
		return "installed"
	end
	for _, s in M.SYSTEM do
		if lower(s) == l then
			return "app"
		end
	end
	if Text.families[l] then
		return "system"
	end
	return "missing"
end

local function walk(nodes: any, fn: (n: any, path: { any }) -> (), path: { any }?)
	for _, n in (if type(nodes) == "table" then nodes else {}) do
		if type(n) == "table" then
			local p = path or {}
			fn(n, p)
			if type(n.children) == "table" then
				table.insert(p, n)
				walk(n.children, fn, p)
				table.remove(p)
			end
		end
	end
end

-- Every text layer's font: { id, name, root, family, drawn, fell, weight,
-- italic, source }. `resolved` are laid-out roots (Resolve), so tokens and
-- component overrides count.
function M.usage(doc: any, resolved: { any }): { any }
	local out = {}
	walk(resolved, function(n, path)
		if n.type ~= "text" then
			return
		end
		local fam = if type(n.fontFamily) == "string" and n.fontFamily ~= "" then n.fontFamily else Text.DEFAULT_FAMILY
		local drawn, fell = Text.family(fam)
		local src = M.source(doc, fam)
		if src == "document" then
			-- (a custom family draws only in this Design's own face)
			local face = M.pick(M.scope(doc), fam, Text.weight(n.fontWeight), n.fontStyle == "italic")
			if face then
				drawn, fell = fam, not Text.families[string.lower(face.font)]
			end
		end
		if src == "missing" and not fell then
			src = "system"
		end
		table.insert(out, {
			id = n.id,
			name = n.name,
			root = if path[1] then path[1].id else n.id,
			family = fam,
			drawn = drawn,
			fell = fell or src == "missing",
			weight = Text.weight(n.fontWeight),
			italic = n.fontStyle == "italic",
			source = src,
		})
	end)
	return out
end

-- Families text asks for that nothing here can draw:
-- { { family, layers = { id }, weights = { w } } }, most used first.
function M.missing(doc: any, resolved: { any }): { any }
	local by, out = {}, {}
	for _, u in M.usage(doc, resolved) do
		if u.fell then
			local e = by[lower(u.family)]
			if not e then
				e = { family = u.family, layers = {}, weights = {}, seen = {} }
				by[lower(u.family)] = e
				table.insert(out, e)
			end
			table.insert(e.layers, u.id)
			if not e.seen[u.weight] then
				e.seen[u.weight] = true
				table.insert(e.weights, u.weight)
			end
		end
	end
	for _, e in out do
		e.seen = nil
		table.sort(e.weights)
	end
	table.sort(out, function(a, b)
		if #a.layers ~= #b.layers then
			return #a.layers > #b.layers
		end
		return lower(a.family) < lower(b.family)
	end)
	return out
end

-- Every family the picker offers: { family, source, label, license, weights,
-- italic, variable, axes, instances }.
local SOURCE_LABEL = {
	document = "This document",
	bundled = "Bundled with Design Lab",
	installed = "Installed on this computer",
	app = "Built into Zeron",
	system = "Installed on this computer",
}
function M.families(doc: any): { any }
	local out, seen = {}, {}
	local meta = (M.meta and M.meta.families) or {}
	local function add(e: any)
		local l = lower(e.family)
		if seen[l] or e.family == "" or string.sub(e.family, 1, 1) == "." or M.is_scoped(e.family) then
			return
		end
		seen[l] = true
		local m = meta[l]
		e.label = SOURCE_LABEL[e.source] or e.source
		if m then
			e.license = e.license or m.license
			e.license_url = e.license_url or m.license_url
			e.axes = e.axes or m.axes
			e.instances = e.instances or m.instances
			e.variable = e.variable or m.axes ~= nil
		end
		table.insert(out, e)
	end
	for _, fam in (if type(doc.fonts) == "table" then doc.fonts else {}) do
		if type(fam) == "table" and type(fam.name) == "string" then
			local weights, italic, axes, instances, license, license_url = {}, false, nil, nil, nil, nil
			for _, st in (if type(fam.styles) == "table" then fam.styles else {}) do
				table.insert(weights, st.weight or 400)
				italic = italic or st.italic == true
				axes = axes or st.axes
				instances = instances or st.instances
				license = license or st.license
				license_url = license_url or st.license_url
			end
			table.sort(weights)
			add({ family = fam.name, source = "document", weights = weights, italic = italic, axes = axes, instances = instances, variable = axes ~= nil, license = license, license_url = license_url })
		end
	end
	local cat = (M.catalog and M.catalog.families) or {}
	local names = {}
	for l in cat do
		table.insert(names, l)
	end
	table.sort(names)
	for _, l in names do
		local c = cat[l]
		local weights, ws = {}, {}
		for _, w in c.native or {} do
			ws[w] = true
		end
		for _, f in c.faces or {} do
			if not f.italic then
				ws[f.w] = true
			end
		end
		for w in ws do
			table.insert(weights, w)
		end
		table.sort(weights)
		add({ family = c.family, source = M.source(doc, c.family), weights = weights, italic = #(c.native_italic or {}) > 0 })
	end
	local rest = {}
	for l, fam in Text.families do
		if not seen[l] then
			table.insert(rest, fam)
		end
	end
	table.sort(rest)
	for _, fam in rest do
		add({ family = fam, source = M.source(doc, fam), weights = { 400, 700 } })
	end
	return out
end

-- Replaces `from` with `to` on every text layer, override and string
-- token of `doc` (in place). Returns how many places changed.
function M.replace(doc: any, from: string, to: string): number
	local lf = lower(from)
	local count = 0
	local function fix(n: any)
		if type(n) ~= "table" then
			return
		end
		if type(n.fontFamily) == "string" and lower(n.fontFamily) == lf then
			n.fontFamily = to
			count += 1
		end
		for k, v in n do
			if type(v) == "table" and k ~= "fonts" then
				fix(v)
			end
		end
	end
	fix(doc.children)
	for _, tok in (if type(doc.tokens) == "table" then doc.tokens else {}) do
		if type(tok) == "table" then
			if type(tok.value) == "string" and lower(tok.value) == lf then
				tok.value = to
				count += 1
			elseif type(tok.value) == "table" then
				for _, v in tok.value do
					if type(v) == "table" and type(v.value) == "string" and lower(v.value) == lf then
						v.value = to
						count += 1
					end
				end
			end
		end
	end
	return count
end

-- ── packaging (contract for lanes 03, 22, 23, 26) ───────────────────────

local function file_name(fam: string, st: any, used: { [string]: boolean }): string
	local base = string.gsub(string.lower(fam), "[^%w]+", "-")
	base = string.gsub(string.gsub(base, "^%-+", ""), "%-+$", "")
	if base == "" then
		base = "font"
	end
	local name = `{base}-{st.weight or 400}{if st.italic then "i" else ""}`
	local final, k = name, 1
	while used[`fonts/{final}.ttf`] do
		k += 1
		final = name .. "-" .. k
	end
	used[`fonts/{final}.ttf`] = true
	return `fonts/{final}.ttf`
end

-- Whether a style's url names a font file beside the design file that the native
-- reader (03's design_companions companion rule) opens: fonts/<file> or
-- ./fonts/<file>, one name of at most 255 bytes, not hidden, no / \ : or
-- control characters, a font suffix. Such a url is kept as written in a
-- standalone copy; nothing else is ever newly written as one.
local FONT_SUFFIX = { ttf = true, otf = true, ttc = true, otc = true, woff = true }
function M.companion_url(url: any): boolean
	if type(url) ~= "string" then
		return false
	end
	local file = string.match(url, "^%./fonts/(.+)$") or string.match(url, "^fonts/(.+)$")
	if not file or #file > 255 or utf8.len(file) == nil or string.sub(file, 1, 1) == "." or string.find(file, "[/\\:%c]") or string.find(file, "\194[\128-\159]") then
		return false
	end
	local ext = string.match(file, "%.([^%.]+)$")
	return ext ~= nil and FONT_SUFFIX[string.lower(ext)] == true
end

-- The files a saved copy can carry: { { path, key, base64, family, weight,
-- italic, license, url } } (base64: the face's own bytes) for styles the Lab
-- holds and whose embedding permission allows it, and the styles left out
-- with why. Styles with one url share its file; a store url shares a file
-- already holding its face (one per written url otherwise). A file (url)
-- any style opts out of travels for none of the styles using it. A path keeps a style's
-- plain `fonts/<name>` url when no other face or left-out style claims that
-- name (in any letter case); otherwise it is generated, never onto a name
-- another style's url uses.
function M.bundle(did: string, doc: any): ({ any }, { any })
	local files, skipped = {}, {}
	local linked = links(did)
	local faces, withheld = {}, {}
	local function file_of(st: any): string?
		return if type(st.url) == "string" then (string.gsub(st.url, "^%./", "")) else nil
	end
	for _, fam in (if type(doc.fonts) == "table" then doc.fonts else {}) do
		for _, st in (if type(fam) == "table" and type(fam.styles) == "table" then fam.styles else {}) do
			if type(st) == "table" then
				local k = M.key_for(did, st, linked)
				table.insert(faces, { fam = fam, st = st, key = k })
				if k and st.bundle == false and file_of(st) then
					withheld[file_of(st)] = true
				end
			end
		end
	end
	-- names claimed: every url a style is written with, by the face it holds
	-- (false: a style left out, or two faces on one name)
	local claim = {}
	local function plain(url: any): string?
		return if type(url) == "string" and string.match(url, "^fonts/[%w%._%-]+$") then string.lower(url) else nil
	end
	for _, f in faces do
		local ok = f.key and f.st.bundle ~= false and not withheld[file_of(f.st) or ""] and select(2, embeddable(f.key))
		f.carry = ok
		for _, u in { plain(f.st.url), (if type(f.st.url) == "string" then string.lower((string.gsub(f.st.url, "^%./", ""))) else nil) } do
			if u then
				local want = if ok then f.key else false
				if claim[u] == nil then
					claim[u] = want
				elseif claim[u] ~= want then
					claim[u] = false
				end
			end
		end
	end
	local used, path_of = {}, {}
	for u in claim do
		used[u] = true
	end
	-- A url the native reader opens gets a file of its own (a copy written
	-- without files keeps it, and a loose copy moves each such url to its
	-- file); a store url (font:) shares a file already holding its face.
	local function slot(f: any): string
		return if M.companion_url(f.st.url) then f.key .. "\0" .. f.st.url else f.key
	end
	for _, f in faces do -- (a face keeps its own plain name, whichever style comes first)
		local u = plain(f.st.url)
		if f.carry and u and claim[u] == f.key and not path_of[slot(f)] then
			path_of[slot(f)] = f.st.url
			path_of[f.key] = path_of[f.key] or f.st.url
		end
	end
	for _, f in faces do
		local fam, st, k = f.fam, f.st, f.key
		if not k then
			table.insert(skipped, { family = fam.name, weight = st.weight, why = "missing" })
		elseif not f.carry then
			local why = embeddable(k)
			local shared = st.bundle ~= false and withheld[file_of(st) or ""] == true
			local opted = st.bundle == false or shared
			table.insert(skipped, {
				family = fam.name, weight = st.weight,
				why = if st.bundle == false then "Not bundled: this document opts out"
					elseif shared then "Not bundled: this document opts out of a style using the same file"
					else why,
				opt_out = opted or nil,
			})
		else
			local path = path_of[slot(f)]
			if not path then
				path = file_name(fam.name, st, used)
				path_of[slot(f)] = path
				path_of[k] = path_of[k] or path
			end
			local row = query("SELECT data FROM type_font_files WHERE key = ?", { k })[1]
			table.insert(files, { path = path, key = k, base64 = row and row.data, family = fam.name, weight = st.weight, italic = st.italic == true, license = st.license, url = st.url })
		end
	end
	return files, skipped
end

-- A JSON array as decoded: numbered keys 1..n and nothing else.
local function is_array(t: any): boolean
	if type(t) ~= "table" then
		return false
	end
	local n = 0
	for k in t do
		if type(k) ~= "number" then
			return false
		end
		n += 1
	end
	return n == #t
end
M.is_array = is_array

-- A style's `wght` range (the first such axis, as the format's writer takes it), or nil.
local function wght_range(st: any): (number?, number?)
	if type(st) == "table" and is_array(st.axes) then
		for _, a in st.axes do
			if type(a) == "table" and a.tag == "wght" and type(a.start) == "number" and type(a["end"]) == "number" then
				return a.start, a["end"]
			end
		end
	end
	return nil, nil
end

M.FILE_FONTS = 4096 -- (faces read from one design file, and opt-outs applied to them)

-- version 2.0.2's own `fonts` in a design file file is flat, one entry per face:
-- { name, url, style = "italic"?, weight = n | { lo, hi }?, axes = { { tag,
-- start, end } }? } (its validator allows only these keys; its reader groups
-- them by name, a weight pair giving its first value). In memory, as the format's
-- own editor does, the Lab keeps { name, styles = { { url, weight, italic,
-- axes } } }. from_design_file_fonts reads the file form, and the grouped form an
-- earlier Lab build wrote; it returns the grouped list (or nil) and the
-- entries it skipped, as the format's reader skips them.
M.SKIP_SAID = 4 -- (skipped entries named one by one; the rest only counted)

function M.from_design_file_fonts(list: any): ({ any }?, { string })
	local warnings, skips = {}, 0
	-- (a skipped entry is named only while few are: a list of millions of
	-- them costs a count, not millions of messages)
	local function skip(what: () -> string)
		skips += 1
		if skips <= M.SKIP_SAID then
			table.insert(warnings, what())
		end
	end
	if list == nil then
		return nil, warnings
	end
	if not is_array(list) then
		table.insert(warnings, "fonts: must be an array, none read")
		return nil, warnings
	end
	local out, by = {}, {}
	local function group(name: string): any
		local g = by[name]
		if not g then
			g = { name = name, styles = {} }
			by[name] = g
			table.insert(out, g)
		end
		return g
	end
	local function axes_of(raw: any, at: string): { any }?
		if raw == nil then
			return nil
		end
		if not is_array(raw) then
			skip(function()
				return at .. ": 'axes' must be an array"
			end)
			return nil
		end
		local axes = {}
		for j, a in raw do
			if type(a) == "table" and type(a.tag) == "string" and #a.tag == 4 and (a.start == nil or type(a.start) == "number") and (a["end"] == nil or type(a["end"]) == "number") then
				table.insert(axes, { tag = a.tag, start = a.start, ["end"] = a["end"] })
			else
				skip(function()
					return `{at}.axes[{j - 1}]: skipped`
				end)
			end
		end
		return if #axes > 0 then axes else nil
	end
	local faces = 0
	for i, a in list do
		local function at(): string
			return `fonts[{i - 1}]`
		end
		if faces >= M.FILE_FONTS then
			table.insert(warnings, `fonts: only the first {M.FILE_FONTS} faces read, {#list - i + 1} entries skipped`)
			break
		end
		if type(a) ~= "table" or type(a.name) ~= "string" then
			skip(function()
				return at() .. ": 'name' must be a string"
			end)
		elseif type(a.url) == "string" then
			local w, pair = 400, nil
			if type(a.weight) == "number" then
				w = a.weight
			elseif is_array(a.weight) and #a.weight == 2 and type(a.weight[1]) == "number" and type(a.weight[2]) == "number" then
				w, pair = a.weight[1], a.weight
			elseif a.weight ~= nil then
				skip(function()
					return at() .. ": 'weight' must be a number or [number, number]"
				end)
			end
			if a.url ~= "" then
				local st = { url = a.url, weight = w, italic = a.style == "italic", axes = axes_of(a.axes, at()) }
				if pair and not wght_range(st) then
					-- (the format's writer gives a wght axis as this pair; written without
					-- the axis, the pair is still the face's range)
					st.axes = st.axes or {}
					table.insert(st.axes, { tag = "wght", start = pair[1], ["end"] = pair[2] })
				end
				table.insert(group(a.name).styles, st)
				faces += 1
			end
		elseif is_array(a.styles) then
			-- (the grouped form an earlier Lab build wrote into design file files,
			-- with a document's opt-out as bundle = false on the style)
			for j, st in a.styles do
				if faces >= M.FILE_FONTS then
					table.insert(warnings, `{at()}: only the first {M.FILE_FONTS} faces read, {#a.styles - j + 1} styles skipped`)
					break
				end
				if type(st) == "table" and type(st.url) == "string" and st.url ~= "" then
					table.insert(group(a.name).styles, {
						url = st.url,
						weight = if type(st.weight) == "number" then st.weight else 400,
						italic = st.italic == true,
						axes = axes_of(st.axes, `{at()}.styles[{j - 1}]`),
						bundle = if st.bundle == false then false else nil,
					})
					faces += 1
				else
					skip(function()
						return `{at()}.styles[{j - 1}]: skipped`
					end)
				end
			end
		else
			skip(function()
				return at() .. ": 'url' must be a string"
			end)
		end
	end
	if skips > M.SKIP_SAID then
		table.insert(warnings, `fonts: {skips} entries skipped in all`)
	end
	return if #out > 0 then out else nil, warnings
end

-- The grouped list (as design_file_fonts gives it) in version 2.0.2's file form, as
-- the format's own writer makes it: families by name, a `wght` axis as the weight
-- pair, weight 400 and upright left out, axes only when there are some.
function M.design_file_listed_fonts(grouped: any): { any }?
	if not is_array(grouped) then
		return nil
	end
	local fams = {}
	for i, fam in grouped do
		if type(fam) == "table" and type(fam.name) == "string" then
			table.insert(fams, { i = i, fam = fam })
		end
	end
	table.sort(fams, function(a, b) -- (by name, then as written: one family's faces keep their order)
		if a.fam.name ~= b.fam.name then
			return a.fam.name < b.fam.name
		end
		return a.i < b.i
	end)
	local out = {}
	for _, f in fams do
		local fam = f.fam
		for _, st in (if is_array(fam.styles) then fam.styles else {}) do
			if type(st) == "table" and type(st.url) == "string" then
				local lo, hi = wght_range(st)
				local w: any = if lo then { lo, hi } else st.weight
				local axes = nil
				for _, a in (if is_array(st.axes) then st.axes else {}) do
					if type(a) == "table" and type(a.tag) == "string" then
						axes = axes or {}
						table.insert(axes, { tag = a.tag, start = a.start, ["end"] = a["end"] })
					end
				end
				table.insert(out, {
					name = fam.name,
					url = st.url,
					style = if st.italic == true then "italic" else nil,
					weight = if w == 400 or w == nil or w == 0 then nil else w,
					axes = axes,
				})
			end
		end
	end
	return if #out > 0 then out else nil
end

-- Whether design file files get the format's flat `fonts` (design_file_listed_fonts): on. Every lane
-- that reads written font data reads the flat form as well as the grouped one
-- (03's companions.rs and file_link, 26's design_file_check and design_file_deps, and this
-- module's opt-outs, older variable-face entries included), so files from
-- earlier Lab builds still open. Tests run both writers whatever this says.
M.FLAT_FONTS = true

-- Faces and opt-outs are found by family name, then url, then a short
-- `place` (italic and range or weight), each a table level of its own: a name
-- or url is never joined into a longer string, so any byte in it (a
-- separator's too) stays its own, and a long name shared by many styles is
-- held once, not once per style.
local function place(italic: boolean, lo: number?, hi: number?, w: any): string
	return `{italic}|{if lo then `r{lo}-{hi}` else `w{w}`}`
end
local function level(t: any, a: string, b: string, make: boolean): any
	local x = t[a]
	if not x then
		if not make then
			return nil
		end
		x = {}
		t[a] = x
	end
	local y = x[b]
	if not y and make then
		y = {}
		x[b] = y
	end
	return y
end

-- A face's weight as it reads back from either form: the format's writer leaves
-- weight 0 out as it does 400, so its reader (and from_design_file_fonts) gives 400.
local function face_weight(w: any): number
	return if type(w) == "number" and w ~= 0 then w else 400
end

-- One opt-out entry for the document's "zeron" block. Besides { url, weight,
-- italic } (what earlier Lab builds wrote and read) it names the face as it
-- reads back from either form: its family, its `wght` range when it has one
-- (the format's flat form keeps the range and loses the nominal weight), and which
-- of the faces under that family name with that url, italic and range or
-- weight it is (`count` spans the whole list: the reader joins families
-- written under one name).
local function optout_entry(name: string, st: any, url: string, count: any): any
	local lo, hi = wght_range(st)
	local w = if type(st.weight) == "number" then st.weight else 400
	local at = level(count, name, url, true)
	local sig = place(st.italic == true, lo, hi, face_weight(w))
	at[sig] = (at[sig] or 0) + 1
	return { name = name, url = url, weight = w, italic = st.italic == true, range = if lo then { lo, hi } else nil, nth = at[sig] }
end
M.optout_entry = optout_entry

-- Marks the styles a document's opt-out list names with bundle = false.
-- An entry with `nth` (written since the flat form) matches the nth face of
-- its family with that url, italic and range (or weight, for a face without
-- one); an older entry matches its url, weight and italic (and family, when it
-- names one) exactly, or, when no face does, every variable face on that same
-- url with that italic (and family) whose wght range holds the weight: the format's
-- flat form reads a variable face back at its range's start, and the faces it
-- can no longer tell apart share the one file, which stays home whichever of
-- them is marked (a file one style opts out of travels for none). An entry
-- with any part malformed matches nothing, so no entry reaches more faces than
-- it names. Every well-formed entry applies wherever it sits: past any count,
-- after malformed entries, in a list with holes or other keys (fail closed: an
-- opt-out is never dropped for its place). Faces are indexed once, so the work
-- stays linear in entries plus faces. Returns warnings for what was not applied.
function M.apply_optout(fonts: any, list: any): { string }
	local warnings = {}
	if list == nil then
		return warnings
	end
	if type(list) ~= "table" then
		table.insert(warnings, "Font opt-outs: not a list, none applied")
		return warnings
	end
	local count = 0
	for _ in list do
		count += 1
	end
	if not is_array(fonts) then
		if count > 0 then
			table.insert(warnings, `Font opt-outs: {count} dropped, the document has no custom fonts`)
		end
		return warnings
	end
	if not is_array(list) then
		table.insert(warnings, "Font opt-outs: not a plain list; each entry in it still applies")
	end
	-- faces by what an entry can name: `nth` entries by family, url, italic and
	-- range or weight, in order; older entries by url, italic and weight
	local by_place, by_exact, by_named = {}, {}, {}
	local function add(t: any, name: string, url: string, k: string, st: any)
		local at = level(t, name, url, true)
		local g = at[k]
		if not g then
			g = {}
			at[k] = g
		end
		table.insert(g, st)
	end
	local function find(t: any, name: string, url: string, k: string): any
		local at = level(t, name, url, false)
		return at and at[k]
	end
	-- variable faces by family (and "" for any), url and italic, for an older
	-- entry nothing matches exactly: the format's flat form reads a variable face
	-- back at its range's start, so the weight such an entry states (its
	-- nominal one) is found in the range instead
	local ranged_any, ranged_named = {}, {}
	local function add_ranged(t: any, name: string, url: string, it: boolean, lo: number, hi: number, st: any)
		local at = level(t, name, url, true)
		local k = tostring(it)
		local b = at[k]
		if not b then
			b = { faces = {} }
			at[k] = b
		end
		table.insert(b.faces, { lo = math.min(lo, hi), hi = math.max(lo, hi), st = st })
	end
	-- marks every face in a bucket whose range holds w; true when any does.
	-- (sorted by range start once, a prefix maximum of range ends answers
	-- "does any hold w", and a tree of maximum ends over the faces not yet
	-- marked visits only faces that hold w: each face is marked once, so the
	-- work stays near linear in entries plus faces)
	local function mark_ranged(b: any, w: number): boolean
		local fs = b.faces
		local k = #fs
		if not b.pre then
			table.sort(fs, function(x, y)
				return x.lo < y.lo
			end)
			b.pre = table.create(k)
			local m = -math.huge
			for i, f in fs do
				m = math.max(m, f.hi)
				b.pre[i] = m
			end
			local size = 1
			while size < k do
				size *= 2
			end
			b.size = size
			b.tree = table.create(2 * size, -math.huge)
			for i, f in fs do
				b.tree[size + i - 1] = f.hi
			end
			for i = size - 1, 1, -1 do
				b.tree[i] = math.max(b.tree[2 * i], b.tree[2 * i + 1])
			end
		end
		local lo, hi = 1, k -- (the last face starting at or below w)
		local last = 0
		while lo <= hi do
			local mid = (lo + hi) // 2
			if fs[mid].lo <= w then
				last, lo = mid, mid + 1
			else
				hi = mid - 1
			end
		end
		if last == 0 or not (b.pre[last] >= w) then
			return false
		end
		local tree, size = b.tree, b.size
		local function visit(node: number, l: number, r: number)
			if l > last or not (tree[node] >= w) then
				return
			end
			if node >= size then
				fs[node - size + 1].st.bundle = false
				tree[node] = -math.huge
				return
			end
			local m = (l + r) // 2
			visit(2 * node, l, m)
			visit(2 * node + 1, m + 1, r)
			tree[node] = math.max(tree[2 * node], tree[2 * node + 1])
		end
		visit(1, 1, size)
		return true
	end
	for _, fam in fonts do
		if type(fam) == "table" and is_array(fam.styles) then
			for _, st in fam.styles do
				if type(st) == "table" and type(st.url) == "string" then
					local lo, hi = wght_range(st)
					local it, w = st.italic == true, face_weight(st.weight)
					if type(fam.name) == "string" then
						add(by_place, fam.name, st.url, place(it, lo, hi, w), st)
					end
					if lo then
						add_ranged(ranged_any, "", st.url, it, lo, hi :: number, st)
						if type(fam.name) == "string" then
							add_ranged(ranged_named, fam.name, st.url, it, lo, hi :: number, st)
						end
					end
					if type(st.weight) == "number" then
						add(by_exact, "", st.url, place(it, nil, nil, w), st)
						if type(fam.name) == "string" then
							add(by_named, fam.name, st.url, place(it, nil, nil, w), st)
						end
					end
				end
			end
		end
	end
	local done, unmatched = {}, 0
	for _, e in list do
		local group, nth, older_ranged = nil, nil, false
		if type(e) == "table" and type(e.url) == "string" and type(e.weight) == "number" and type(e.italic) == "boolean" then
			local it, w = e.italic, face_weight(e.weight)
			if e.nth ~= nil then
				-- (written since the flat form: all of it valid, or the entry names nothing)
				local lo, hi = nil, nil
				if is_array(e.range) and #e.range == 2 and type(e.range[1]) == "number" and type(e.range[2]) == "number" then
					lo, hi = e.range[1], e.range[2]
				end
				if type(e.nth) == "number" and e.nth >= 1 and e.nth % 1 == 0 and type(e.name) == "string" and (e.range == nil or lo ~= nil) then
					nth = e.nth
					group = find(by_place, e.name, e.url, place(it, lo, hi, w))
				end
			elseif e.name == nil or type(e.name) == "string" then
				local fam = if e.name == nil then "" else e.name
				group = find(if e.name == nil then by_exact else by_named, fam, e.url, place(it, nil, nil, w))
				if not group then
					local at = level(if e.name == nil then ranged_any else ranged_named, fam, e.url, false)
					local b = at and at[tostring(it)]
					older_ranged = b ~= nil and mark_ranged(b, w)
				end
			end
		end
		local hit = older_ranged
		if group and nth then
			local st = group[nth]
			if st then
				st.bundle = false
				hit = true
			end
		elseif group then
			if not done[group] then
				done[group] = true
				for _, st in group do
					st.bundle = false
				end
			end
			hit = true
		end
		if not hit then
			unmatched += 1
		end
	end
	if unmatched > 0 then
		table.insert(warnings, `Font opt-outs: {unmatched} matched no font and were dropped`)
	end
	return warnings
end

-- Every style of `fonts` opted out of bundling: what an import does when its
-- opt-out list could not be applied (fail closed: no custom font of that
-- document travels until someone opts a style back in).
function M.withhold_all(fonts: any)
	for _, fam in (if is_array(fonts) then fonts else {}) do
		for _, st in (if type(fam) == "table" and is_array(fam.styles) then fam.styles else {}) do
			if type(st) == "table" then
				st.bundle = false
			end
		end
	end
end

-- doc.fonts as version 2.0.2 writes it: only url, weight, italic and axes
-- { tag, start, end }, with `url` from `paths` ({ [old url] = path }).
-- Second: the styles the document opted out of bundling (optout_entry),
-- Lab data for the document's "zeron" block, or nil.
function M.design_file_fonts(fonts: any, paths: { [string]: string }?): ({ any }?, { any }?)
	if not is_array(fonts) then
		return nil, nil
	end
	local out, optout, count = {}, nil, {}
	for _, fam in fonts do
		if type(fam) == "table" and type(fam.name) == "string" then
			local styles = {}
			for _, st in (if is_array(fam.styles) then fam.styles else {}) do
				if type(st) == "table" then
					local axes = nil
					for _, a in (if is_array(st.axes) then st.axes else {}) do
						if type(a) == "table" then
							axes = axes or {}
							table.insert(axes, { tag = a.tag, start = a.start, ["end"] = a["end"] })
						end
					end
					local url = (paths and paths[st.url]) or st.url
					if type(url) == "string" and string.sub(url, 1, 5) == "font:" then
						url = "fonts/" .. string.gsub(string.sub(url, 6), "[^%w%-]", "") .. ".ttf"
					end
					table.insert(styles, { url = url, weight = st.weight or 400, italic = st.italic == true, axes = axes })
					if type(url) == "string" then
						local entry = optout_entry(fam.name, st, url, count)
						if st.bundle == false then
							optout = optout or {}
							table.insert(optout, entry)
						end
					end
				end
			end
			if #styles > 0 then
				table.insert(out, { name = fam.name, styles = styles })
			end
		end
	end
	return if #out > 0 then out else nil, optout
end

-- For design_project.export: points the file format copy's fonts at `fonts/…` and, in
-- a project archive, adds the files ({ name, font = key, base64 }). True when the
-- document text changed.
function M.export_design_file(d: any, data: any, archive: boolean, files: { any }, seen: { [string]: boolean }, warnings: { string }): boolean
	if type(d.doc.fonts) ~= "table" or #d.doc.fonts == 0 or type(data) ~= "table" or data[1] ~= nil then
		return false
	end
	local list, skipped = M.bundle(d.did, d.doc)
	local paths = {}
	for _, f in list do
		-- (a standalone copy writes no files: a url the native reader opens stays
		-- as written; a store url points at the file holding the same face)
		if archive or not M.companion_url(f.url) then
			paths[f.url] = f.path
		end
		if archive and not seen[f.path] then
			seen[f.path] = true
			table.insert(files, { name = f.path, font = f.key, base64 = f.base64 })
		end
	end
	local optout
	data.fonts, optout = M.design_file_fonts(d.doc.fonts, paths)
	if M.FLAT_FONTS then
		data.fonts = M.design_file_listed_fonts(data.fonts)
	end
	-- (the opt-out as the urls are written here; none written for a
	-- document without one)
	if optout then
		if type(data.zeron) == "table" then
			data.zeron.typeFontOptOut = optout
		elseif data.zeron == nil then
			data.zeron = { typeFontOptOut = optout }
		end
	elseif type(data.zeron) == "table" then
		data.zeron.typeFontOptOut = nil
		if next(data.zeron) == nil then
			data.zeron = nil
		end
	end
	if #skipped > 0 then
		local restricted, opted, missing = 0, 0, 0
		for _, s in skipped do
			if s.why == "missing" then
				missing += 1
			elseif s.opt_out then
				opted += 1
			else
				restricted += 1
			end
		end
		if restricted > 0 then
			table.insert(warnings, `{restricted} font styles not bundled: their licence restricts embedding`)
		end
		if opted > 0 then
			table.insert(warnings, `{opted} font styles not bundled: this document opts out`)
		end
		if missing > 0 then
			table.insert(warnings, `{missing} font styles missing from this copy`)
		end
	end
	return true
end

-- A Design's located files go to another (a reload imports into a
-- temporary Design first), and a deleted Design's are forgotten.
-- (the table is read, not only memory: rows another build or lane wrote
-- since this engine started count too)
function M.move_links(from: string, to: string): number
	schema()
	local all = table.clone(link_mem[from] or {})
	for _, r in query("SELECT url, key FROM font_links WHERE did = ?", { from }) do
		if type(r.url) == "string" and type(r.key) == "string" then
			all[r.url] = r.key
		end
	end
	local n = 0
	for url, key in all do
		M.link(to, url, key)
		n += 1
	end
	return n
end
function M.forget(did: string)
	schema()
	exec("DELETE FROM font_links WHERE did = ?", { did })
	link_mem[did] = nil
	generation += 1
end

-- Font files a design project brought ({ url, data = base64 }) for doc.fonts urls.
function M.link_assets(d: any, assets: any): number
	local count = 0
	if type(assets) ~= "table" or type(d.doc.fonts) ~= "table" then
		return 0
	end
	local wanted = {}
	for _, fam in d.doc.fonts do
		for _, st in (if type(fam) == "table" and type(fam.styles) == "table" then fam.styles else {}) do
			if type(st.url) == "string" then
				wanted[st.url] = fam.name
			end
		end
	end
	for _, item in assets do
		if type(item) == "table" and type(item.url) == "string" and wanted[item.url] and type(item.data) == "string" then
			local r = M.import({ { name = item.url, base64 = item.data } })
			local e = r.entries[1]
			if e then
				M.link(d.did, item.url, e.style.key)
				count += 1
			end
		end
	end
	return count
end

-- `@font-face` rules with data: URLs for standalone HTML (its CSP allows
-- `font-src data:`), only for the faces the exported text draws and only
-- where both the document (no `bundle = false`) and the file allow it.
-- opts.use: "view" only for a destination opened read-only (preview-and-
-- print fonts allowed); anything else, Code, handoff, a saved page or an
-- unknown caller, is treated as editable. opts.used: { [engine family] =
-- true } of the exported text (Export.html's `families`); without it, the
-- faces the Design's text draws.
-- (as Text.weight: a number, "bold", "normal" or a numeric string)
local function weight_of(w: any): number
	if type(w) == "number" then
		return math.clamp(math.floor(w + 0.5), 1, 1000)
	elseif w == "bold" then
		return 700
	elseif type(w) == "string" then
		return tonumber(w) or 400
	end
	return 400
end
M.weight_of = weight_of

local function used_faces(doc: any): { [string]: boolean }?
	if not ResolveMod then
		return nil
	end
	local ok, roots = pcall(function()
		return ResolveMod.new(doc):roots(doc)
	end)
	if not ok or type(roots) ~= "table" then
		return nil
	end
	local map = M.scope(doc)
	local out = {}
	local function walk(n: any)
		if type(n) ~= "table" then
			return
		end
		if n.type == "text" and map and type(n.fontFamily) == "string" then
			local f = M.pick(map, n.fontFamily, weight_of(n.fontWeight), n.fontStyle == "italic")
			if f then
				out[f.font] = true
			end
		end
		for _, c in (if type(n.children) == "table" then n.children else {}) do
			walk(c)
		end
	end
	for _, r in roots do
		walk(r)
	end
	return out
end

function M.font_face_css(did: string?, doc: any, opts: any?): string
	if type(doc.fonts) ~= "table" or not zeron then
		return ""
	end
	opts = if type(opts) == "table" then opts else {}
	local rules = {}
	schema()
	if type(did) == "string" then
		M.bind({ did = did, doc = doc })
	end
	local output = if opts.use == "view" then "view" else "project"
	local used = if type(opts.used) == "table" then opts.used else used_faces(doc)
	-- (as bundle: a file one style opts out of is embedded for none using it)
	local withheld = {}
	for _, fam in doc.fonts do
		for _, st in (if type(fam) == "table" and type(fam.styles) == "table" then fam.styles else {}) do
			if type(st) == "table" and st.bundle == false and type(st.url) == "string" then
				withheld[(string.gsub(st.url, "^%./", ""))] = true
			end
		end
	end
	for _, fam in doc.fonts do
		for _, st in (if type(fam) == "table" and type(fam.styles) == "table" then fam.styles else {}) do
			local k = type(st) == "table" and key_in(did, st, doc)
			local file = k and type(st.url) == "string" and (string.gsub(st.url, "^%./", ""))
			if k and st.bundle ~= false and not (file and withheld[file]) and select(2, embeddable(k, output)) and (used == nil or used[M.scoped_name(k)] or (not installed and used[fam.name])) then
				local r = query("SELECT data FROM type_font_files WHERE key = ?", { k })[1]
				-- (only numbers, a cleaned name and stored base64 reach the CSS:
				-- doc.fonts may come from an imported design file)
				local data = r and type(r.data) == "string" and string.match(r.data, "^[%w%+/=]+$")
				if data then
					local function weight(v: any): number?
						return if type(v) == "number" and v == v then math.clamp(math.floor(v), 1, 1000) else nil
					end
					local wght = tostring(weight(st.weight) or 400)
					for _, a in (if type(st.axes) == "table" then st.axes else {}) do
						local lo, hi = weight(type(a) == "table" and a.start), weight(type(a) == "table" and a["end"])
						if type(a) == "table" and a.tag == "wght" and lo and hi then
							wght = `{math.min(lo, hi)} {math.max(lo, hi)}`
						end
					end
					local fam_css = string.gsub(fam.name, "[%c\"\\<>;{}]", "")
					table.insert(rules, "@font-face { font-family: \"" .. fam_css .. "\"; src: url(data:font/ttf;base64," .. data .. ") format(\"truetype\"); font-weight: " .. wght .. "; font-style: " .. (if st.italic == true then "italic" else "normal") .. "; font-display: block; }")
				end
			end
		end
	end
	return table.concat(rules, "\n")
end

return M
