--!nonstrict
local SavedNames = require("./saved_names")
-- Dependencies of a design file (audit 150): every font, image, shader,
-- script, font file, icon set, linked library, component reference and
-- remote texture it names, where each one is used, and whether a project
-- export can carry it. Pure: the caller supplies what the Lab holds.
local M = {}

-- ── SHA-256 (hex) for companion hashes ──────────────────────────────────
local K = {
	0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
	0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
	0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
	0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
	0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
	0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
	0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
	0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
}
local band, bxor, bnot, rrot, rshift = bit32.band, bit32.bxor, bit32.bnot, bit32.rrotate, bit32.rshift

function M.sha256(s: string): string
	local h0, h1, h2, h3 = 0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a
	local h4, h5, h6, h7 = 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19
	local len = #s
	local pad = s .. "\128" .. string.rep("\0", (55 - len) % 64) .. string.pack(">I4I4", math.floor(len / 0x20000000), (len * 8) % 0x100000000)
	local w = table.create(64, 0)
	for chunk = 1, #pad, 64 do
		for i = 0, 15 do
			w[i + 1] = string.unpack(">I4", pad, chunk + i * 4)
		end
		for i = 17, 64 do
			local a, b = w[i - 15], w[i - 2]
			local s0 = bxor(rrot(a, 7), rrot(a, 18), rshift(a, 3))
			local s1 = bxor(rrot(b, 17), rrot(b, 19), rshift(b, 10))
			w[i] = (w[i - 16] + s0 + w[i - 7] + s1) % 0x100000000
		end
		local a, b, c, d, e, f, g, h = h0, h1, h2, h3, h4, h5, h6, h7
		for i = 1, 64 do
			local S1 = bxor(rrot(e, 6), rrot(e, 11), rrot(e, 25))
			local ch = bxor(band(e, f), band(bnot(e), g))
			local t1 = (h + S1 + ch + K[i] + w[i]) % 0x100000000
			local S0 = bxor(rrot(a, 2), rrot(a, 13), rrot(a, 22))
			local maj = bxor(band(a, b), band(a, c), band(b, c))
			local t2 = (S0 + maj) % 0x100000000
			h, g, f, e, d, c, b, a = g, f, e, (d + t1) % 0x100000000, c, b, a, (t1 + t2) % 0x100000000
		end
		h0, h1, h2, h3 = (h0 + a) % 0x100000000, (h1 + b) % 0x100000000, (h2 + c) % 0x100000000, (h3 + d) % 0x100000000
		h4, h5, h6, h7 = (h4 + e) % 0x100000000, (h5 + f) % 0x100000000, (h6 + g) % 0x100000000, (h7 + h) % 0x100000000
	end
	return string.format("%08x%08x%08x%08x%08x%08x%08x%08x", h0, h1, h2, h3, h4, h5, h6, h7)
end

-- ── references ──────────────────────────────────────────────────────────

-- A relative companion path, or nil for anything that could leave the
-- project folder (absolute, parent, scheme, backslash, hidden segment).
function M.safe(url: any): string?
	if type(url) ~= "string" then
		return nil
	end
	local name = url:gsub("^%./", "")
	if
		name == ""
		or #name > 512
		or name:find("[:\\%c]")
		or name:find("//", 1, true)
		or name:sub(1, 1) == "/"
		or name:sub(-1) == "/"
		or ("/" .. name):find("/.", 1, true)
	then
		return nil
	end
	return name
end

local function remote(url: string): boolean
	return url:lower():match("^https?://") ~= nil
end

M.KINDS = { "library", "component", "image", "shader", "script", "font-file", "font", "icon-library", "texture" }
local ORDER = {}
for i, k in M.KINDS do
	ORDER[k] = i
end

-- The faces of a serialized design file `fonts` list, in either form it comes in:
-- version 2.0.2's flat entries { name, url, style = "italic"?, weight = n |
-- { lo, hi }?, axes = { { tag, start, end } }? }, and the grouped form
-- earlier Lab builds wrote, { name, styles = { { url, weight, italic, axes,
-- bundle? } } } (a Design's own doc.fonts stays grouped; this is file data
-- only). Each face: { name, url (as written), weight (the format's reader: a pair
-- gives its first value; 400 when absent or malformed), range ({ lo, hi } or
-- nil), italic, axes, entry (the table holding `url`, to rewrite it in a
-- copy), form = "flat" | "grouped" }. Entries without a name, and faces
-- without a url or with an empty one, are skipped, as the format's reader skips
-- them.
-- Bounded as lane 09's reader and lane 03's scan (310865098) are: every slot
-- of the list is visited (a hole left by a JSON null does not end it), at
-- most FONTS_MAX entry slots and FONTS_MAX style slots across all families,
-- malformed and empty ones included, and at most FONTS_MAX faces in all.
-- Returns (faces, complete, why): complete is false when a bound cut the
-- list short or a list has a key that is not an index; why names which:
-- "entries", "styles", "faces" (FONTS_MAX faces read and more slots left,
-- which need not hold any face: an empty family after them counts the same)
-- or "shape". Exactly FONTS_MAX of each, with nothing after, is complete.
-- Every key visited counts against its bound, so the work stays bounded.
M.FONTS_MAX = 4096
function M.font_faces(list: any): ({ any }, boolean, string?)
	local out = {}
	if type(list) ~= "table" then
		return out, true, nil
	end
	local function index(k: any): boolean
		return type(k) == "number" and k >= 1 and k % 1 == 0
	end
	local entries, style_slots = 0, 0
	for k, a in list do
		entries += 1
		if entries > M.FONTS_MAX then
			return out, false, "entries"
		end
		if #out >= M.FONTS_MAX then
			return out, false, "faces"
		end
		if not index(k) then
			return out, false, "shape"
		end
		if type(a) ~= "table" or type(a.name) ~= "string" then
			continue
		end
		if type(a.url) == "string" then
			if a.url ~= "" then
				local w, range = 400, nil
				if type(a.weight) == "number" then
					w = a.weight
				elseif type(a.weight) == "table" and #a.weight == 2 and type(a.weight[1]) == "number" and type(a.weight[2]) == "number" then
					w, range = a.weight[1], { a.weight[1], a.weight[2] }
				end
				table.insert(out, { name = a.name, url = a.url, weight = w, range = range, italic = a.style == "italic",
					axes = if type(a.axes) == "table" then a.axes else nil, entry = a, form = "flat" })
			end
		elseif type(a.styles) == "table" then
			for j, st in a.styles do
				style_slots += 1
				if style_slots > M.FONTS_MAX then
					return out, false, "styles"
				end
				if #out >= M.FONTS_MAX then
					return out, false, "faces"
				end
				if not index(j) then
					return out, false, "shape"
				end
				if type(st) == "table" and type(st.url) == "string" and st.url ~= "" then
					table.insert(out, { name = a.name, url = st.url, weight = if type(st.weight) == "number" then st.weight else 400,
						italic = st.italic == true, axes = if type(st.axes) == "table" then st.axes else nil, entry = st, form = "grouped" })
				end
			end
		end
	end
	return out, true, nil
end

-- Why a scan stopped short, for the check's line.
M.FONTS_CUT_WHY = {
	entries = "the font list has more than 4096 entries (any entry counts, malformed or empty); only the first 4096 were read",
	styles = "the font list's families have more than 4096 styles in all (any style counts, malformed or empty); only the first 4096 were read",
	faces = "only the first 4096 font faces were checked; the font list goes on after them and the rest was not read (it may name more faces or none)",
	shape = "the font list is not a plain list, so it was not read in full",
}

-- The dependency an incomplete font scan adds (font_faces gave up at
-- FONTS_MAX): it holds the copy back until the person accepts it, so a
-- list too long to check never passes as checked.
M.FONTS_CUT = "fonts beyond the first 4096 faces"

-- Every dependency of the file format data (a document, a page list or an example
-- list): { key, kind, ref, uses = { node ids }, count }. Sorted by kind,
-- then reference. Variables used as font families are followed.
function M.scan(data: any): { any }
	local by: { [string]: any } = {}
	local ids: { [string]: boolean } = {}
	local imports = if type(data) == "table" and type(data.imports) == "table" then data.imports else {}
	local vars = if type(data) == "table" and type(data.variables) == "table" then data.variables else {}
	local function add(kind: string, ref: string, node: string?, name: string?)
		local key = kind .. ":" .. ref
		local e = by[key]
		if not e then
			e = { key = key, kind = kind, ref = ref, uses = {}, count = 0, seen = {} }
			by[key] = e
		end
		e.count += 1
		if name then
			e.names = e.names or {}
			if not e.names[name] then
				e.names[name] = true
			end
		end
		if node and not e.seen[node] and #e.uses < 24 then
			e.seen[node] = true
			table.insert(e.uses, node)
		end
	end
	local function families(v: any, out: { string }, depth: number)
		if depth > 8 then
			return
		end
		if type(v) == "string" then
			local name = v:match("^%$(.+)$")
			if name then
				local var = vars[name]
				if type(var) == "table" then
					families(var.value, out, depth + 1)
				end
			elseif v:find("%S") then
				table.insert(out, v)
			end
		elseif type(v) == "table" then
			for _, x in v do
				families(if type(x) == "table" and x.value ~= nil then x.value else x, out, depth + 1)
			end
		end
	end
	local refs: { any } = {}
	local function walk(v: any, owner: string?)
		if type(v) ~= "table" then
			return
		end
		local id = if type(v.id) == "string" and type(v.type) == "string" then v.id else owner
		if type(v.id) == "string" and type(v.type) == "string" then
			ids[v.id] = true
		end
		local t = v.type
		if (t == "image" or t == "shader") and type(v.url) == "string" and v.url ~= "" then
			add(if remote(v.url) then "texture" else t, v.url, id)
		elseif t == "script" and type(v.scriptUri) == "string" and v.scriptUri ~= "" then
			add(if remote(v.scriptUri) then "texture" else "script", v.scriptUri, id)
		elseif t == "ref" and type(v.ref) == "string" then
			table.insert(refs, { ref = v.ref, id = id })
		elseif t == "icon_font" and type(v.iconFontFamily) == "string" then
			add("icon-library", v.iconFontFamily, id, if type(v.iconFontName) == "string" then v.iconFontName else nil)
		elseif t == "icon" and type(v.library) == "string" then
			add("icon-library", v.library, id, if type(v.icon) == "string" then v.icon else nil)
		end
		if type(v.fontFamily) == "string" then
			local out = {}
			families(v.fontFamily, out, 0)
			for _, fam in out do
				add("font", fam, id)
			end
		end
		if type(v.uniforms) == "table" then
			for _, u in v.uniforms do
				if type(u) == "string" and remote(u) then
					add("texture", u, id)
				end
			end
		end
		for k, child in v do
			if type(child) == "table" and k ~= "uniforms" then
				walk(child, id)
			end
		end
	end
	if type(data) == "table" then
		local faces, complete, why = M.font_faces(data.fonts)
		for _, face in faces do
			add("font-file", face.url, nil)
		end
		if not complete then
			add("font-file", M.FONTS_CUT, nil)
			by["font-file:" .. M.FONTS_CUT].incomplete = why
		end
		walk(if data.children ~= nil then data.children else data, nil)
	end
	for alias, uri in imports do
		if type(alias) == "string" and type(uri) == "string" then
			add("library", alias, nil)
			by["library:" .. alias].uri = uri
		end
	end
	for _, r in refs do
		local alias = r.ref:match("^([^:]+):.+$")
		if alias and imports[alias] then
			add("library", alias, r.id)
			by["library:" .. alias].uri = imports[alias]
		elseif not ids[r.ref] then
			add("component", r.ref, r.id)
		end
	end
	local out = {}
	for _, e in by do
		e.seen = nil
		if e.names then
			local names = {}
			for name in e.names do
				table.insert(names, name)
			end
			table.sort(names)
			e.names = names
		end
		table.insert(out, e)
	end
	table.sort(out, function(a, b)
		if a.kind ~= b.kind then
			return ORDER[a.kind] < ORDER[b.kind]
		end
		return a.ref < b.ref
	end)
	return out
end

-- Status and severity for each scanned dependency, from what the Lab holds:
--   env.sources   [url] = companion text kept from the import or a repair
--   env.links     [url] = "img:<key>" for linked pictures
--   env.packed(url)      true when the Lab library can supply this shader
--   env.fonts(family)    true when the family draws without substitution
--   env.icons(lib, names) false when the Lab can't draw some of these icons
--   env.font_files[url]  true when a font file can be bundled
--   env.font_restricted[url] why a font file's licence keeps its bytes in the Lab
--   env.font_excluded[url]   why a font file was left out of copies by choice
--   env.libraries        doc.libraries (lane 14): linked libraries by lid
--   env.materialized[lid] true when that library's components are present
--   env.accepted[key]    true once the person accepted a gap
--   env.archive          the target is a project ZIP
-- Status: bundled, linked, library, zip, available, remote, substitute, missing,
-- restricted or excluded (with `reason`), unloaded, broken. Severity: ok, warn, error. `fixes` lists repair actions.
function M.classify(items: { any }, env: any): { any }
	env = env or {}
	local sources = env.sources or {}
	local links = env.links or {}
	local accepted = env.accepted or {}
	local font_files = env.font_files or {}
	local libraries = env.libraries or {}
	local function call(f: any, ...): any
		if type(f) ~= "function" then
			return nil
		end
		local ok, res = pcall(f, ...)
		return if ok then res else nil
	end
	local function linked_library(alias: string, uri: string?): any
		for lid, lib in libraries do
			if type(lib) == "table" and (lib.prefix == alias or (uri and lib.uri == uri)) then
				return lib, lid
			end
		end
		return nil
	end
	for _, e in items do
		local status, severity, fixes = "available", "ok", {}
		local safe = M.safe(e.ref)
		if e.kind == "image" then
			if links[e.ref] then
				status = "linked"
			elseif safe then
				status, severity, fixes = "missing", "error", { "relink", "accept" }
			else
				status, severity, fixes = "broken", "error", { "relink", "accept" }
			end
		elseif e.kind == "shader" then
			if sources[e.ref] then
				status = "bundled"
			elseif call(env.packed, e.ref) then
				status = "library"
				if not env.archive then
					severity = "warn"
				end
			else
				status, severity, fixes = "missing", "error", { "relink", "accept" }
			end
		elseif e.kind == "script" then
			if sources[e.ref] then
				status = "bundled"
			else
				status, severity, fixes = "missing", "error", { "relink", "accept" }
			end
		elseif e.kind == "font-file" and e.incomplete ~= nil then
			-- more faces than one scan reads: those past the limit were never
			-- checked, so the copy can't pass as checked
			status, severity, fixes = "incomplete", "error", { "accept" }
			e.reason = M.FONTS_CUT_WHY[e.incomplete] or "the font list was not read in full"
		elseif e.kind == "font-file" then
			local held = (env.font_restricted or {})[e.ref]
			local excluded = (env.font_excluded or {})[e.ref]
			if type(held) == "string" then
				-- lane 09: the stored file's licence keeps its bytes in the Lab;
				-- the copy keeps the reference and says why
				status, severity, fixes = "restricted", "error", { "accept" }
				e.reason = held
			elseif type(excluded) == "string" then
				-- the person left this face out of copies: the reference stays
				status, severity = "excluded", "warn"
				e.reason = excluded
			elseif font_files[e.ref] and env.archive then
				status = "bundled"
			elseif font_files[e.ref] then
				status, severity = "zip", "warn"
			else
				status, severity, fixes = "missing", "error", { "accept" }
			end
		elseif e.kind == "font" then
			if call(env.fonts, e.ref) == false then
				status, severity, fixes = "substitute", "warn", { "accept" }
			end
		elseif e.kind == "icon-library" then
			if call(env.icons, e.ref, e.names or {}) == false then
				status, severity, fixes = "substitute", "warn", { "accept" }
			end
		elseif e.kind == "library" then
			local lib, lid = linked_library(e.ref, e.uri)
			local here = lib ~= nil and not lib.missing and (env.materialized == nil or env.materialized[lid])
			e.lid, e.available = lid, here == true
			local uri = e.uri or (lib and lib.uri)
			local path = if type(uri) == "string" then M.safe(uri) else nil
			if env.archive and path and (env.files or {})[path] then
				-- the project ZIP itself carries the library file
				status = "bundled"
			elseif here and env.archive then
				-- drawn here from the Lab's copy, but the ZIP holds no library file:
				-- opened anywhere else its instances have nothing to draw from
				status, severity, fixes = "local", "error", { "accept" }
			elseif here then
				status = "linked"
			else
				status, severity, fixes = "unloaded", "error", { "locate", "accept" }
			end
		elseif e.kind == "component" then
			status, severity, fixes = "broken", "error", { "accept" }
		elseif e.kind == "texture" then
			status, severity = "remote", "warn"
			fixes = { "accept" }
		end
		e.status, e.severity, e.fixes = status, severity, fixes
		if severity ~= "ok" and accepted[e.key] then
			e.accepted = true
			e.severity = "ok"
		end
	end
	return items
end

-- Counts and the dependencies that hold an export back.
function M.summary(items: { any }): any
	local s = { total = #items, ok = 0, warn = 0, error = 0, blocking = {}, by_kind = {} }
	for _, e in items do
		s[e.severity] += 1
		s.by_kind[e.kind] = (s.by_kind[e.kind] or 0) + 1
		if e.severity == "error" then
			table.insert(s.blocking, e.key)
		end
	end
	return s
end

local NOUN = {
	image = "image", shader = "shader", script = "script", ["font-file"] = "font file", font = "font",
	["icon-library"] = "icon set", library = "library", component = "component", texture = "remote file",
	motion = "motion",
}
M.NOUN = NOUN

-- One line for a dependency that needs attention.
function M.describe(e: any): string
	local noun = NOUN[e.kind] or e.kind
	local what = if e.kind == "library" and e.uri then `{e.ref} ({e.uri})` else e.ref
	local status = ({
		missing = "missing", broken = "not found", unloaded = "not loaded", substitute = "drawn with a substitute",
		remote = "remote, not packaged", library = "supplied from the Lab library", zip = "included in a project ZIP only",
		restricted = "not bundled" .. (if type(e.reason) == "string" then ": " .. e.reason else ""),
		excluded = "left out of copies by choice",
		incomplete = "not checked" .. (if type(e.reason) == "string" then ": " .. e.reason else ""),
		["local"] = "available in this Lab only, not in the project ZIP",
		bundled = "included in the copy",
		omitted = "not saved in this copy" .. (if type(e.reason) == "string" then ": " .. e.reason else ""),
		unreadable = "unreadable" .. (if type(e.reason) == "string" then ": " .. e.reason else ""),
	})[e.status] or e.status
	return `{noun:sub(1, 1):upper()}{noun:sub(2)} {what} {status}`
end

-- The `zeron-dependencies.json` record placed in a project ZIP.
function M.manifest(items: { any }, files: { any }, extra: any?): any
	local deps = {}
	for _, e in items do
		table.insert(deps, { kind = e.kind, ref = e.ref, uri = e.uri, status = e.status, accepted = e.accepted, uses = e.uses, count = e.count,
			available = e.available })
	end
	local hashes = {}
	for _, f in files do
		table.insert(hashes, { path = f.name, sha256 = f.sha256, sha256_base64 = f.sha256_base64, key = f.key, font = f.font, size = f.size })
	end
	table.sort(hashes, function(a, b)
		return a.path < b.path
	end)
	local out = { format = SavedNames.DEPS_FORMAT, dependencies = deps, files = hashes }
	for k, v in extra or {} do
		out[k] = v
	end
	return out
end

return M
