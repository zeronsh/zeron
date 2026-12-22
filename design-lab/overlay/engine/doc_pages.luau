--!nonstrict
-- Pages of a Design (lane 02, audit 013–015; contract reports/pages.md).
--
-- The document keeps ONE flat list of roots (`doc.children`, paint order);
-- `doc.pages` = { { id, name } } orders the pages and each root names its
-- page in `root.page`. A root without a known page lives on the first page.
-- A doc without `doc.pages` has one implicit page, so old Designs read
-- unchanged. Everything here is pure: no zeron, no I/O. Undo comes for free:
-- `doc.pages` is part of a step's `rest`, `root.page` of the root's JSON.

local M = {}

M.IMPLICIT = "page"
M.NAME_MAX = 120
M.SEARCH_MAX = 500
M.REF_PREFIX = "design:"

local function fail(words: string)
	error("bad_params: " .. words, 0)
end

local function list(v: any): { any }
	if type(v) ~= "table" then
		return {}
	end
	if next(v) == nil or v[1] ~= nil then
		return v
	end
	return { v }
end

local function copy(v: any): any
	if type(v) ~= "table" then
		return v
	end
	local out = {}
	for k, x in v do
		out[k] = copy(x)
	end
	return out
end

-- Linked library roots (lane 14: `root.linked`, ids "lib~<prefix>" and
-- "<prefix>:<id>") are document-wide: on no page, never moved, copied or
-- deleted with one, and not part of a page's roots.
local function is_linked(n: any): boolean
	return type(n) == "table" and n.linked ~= nil
end
M.is_linked = is_linked

local function valid_id(id: any): boolean
	return type(id) == "string" and #id > 0 and #id <= 64 and string.match(id, "^[%w_%-]+$") ~= nil
end
M.valid_id = valid_id

local function clean_name(name: any): string?
	if type(name) ~= "string" then
		return nil
	end
	local s = string.gsub(string.gsub(name, "[%c]", " "), "^%s*(.-)%s*$", "%1")
	if s == "" then
		return nil
	end
	if utf8.len(s) and (utf8.len(s) :: number) > M.NAME_MAX then
		s = string.sub(s, 1, (utf8.offset(s, M.NAME_MAX + 1) or (#s + 1)) - 1)
	end
	return s
end
M.clean_name = clean_name

-- Every node id in the doc (any depth), for fresh page ids.
local function node_ids(doc: any): { [string]: boolean }
	local out = {}
	local function walk(l)
		for _, n in list(l) do
			if type(n) == "table" then
				if type(n.id) == "string" then
					out[n.id] = true
				end
				walk(n.children)
			end
		end
	end
	walk(doc.children)
	return out
end

local function fresh_page_id(doc: any, taken: { [string]: boolean }?): string
	local used = taken or node_ids(doc)
	for _, p in list(doc.pages) do
		if type(p) == "table" and type(p.id) == "string" then
			used[p.id] = true
		end
	end
	local k = #list(doc.pages) + 1
	while used["p" .. k] do
		k += 1
	end
	return "p" .. k
end

-- ── reading ─────────────────────────────────────────────────────────────

function M.list(doc: any): { any }
	local out = {}
	if type(doc) == "table" then
		for _, p in list(doc.pages) do
			if type(p) == "table" and valid_id(p.id) then
				table.insert(out, { id = p.id, name = clean_name(p.name) or p.id })
			end
		end
	end
	if #out == 0 then
		out[1] = { id = M.IMPLICIT, name = "Page 1" }
	end
	return out
end

function M.first(doc: any): string
	return M.list(doc)[1].id
end

-- Page entry by id, then exact name (case-insensitive), then 1-based index.
function M.get(doc: any, key: any): any
	local pages = M.list(doc)
	if type(key) == "string" then
		for _, p in pages do
			if p.id == key then
				return p
			end
		end
		local low = string.lower(key)
		for _, p in pages do
			if string.lower(p.name) == low then
				return p
			end
		end
		local n = tonumber(key)
		if n then
			key = n
		end
	end
	if type(key) == "number" then
		return pages[math.floor(key)]
	end
	return nil
end

local function known(doc: any): { [string]: boolean }
	local set = {}
	for _, p in M.list(doc) do
		set[p.id] = true
	end
	return set
end

function M.root_pages(doc: any): { [string]: string }
	local out = {}
	local set = known(doc)
	local first = M.first(doc)
	for _, n in list(doc.children) do
		if type(n) == "table" and type(n.id) == "string" and not is_linked(n) then
			out[n.id] = if type(n.page) == "string" and set[n.page] then n.page else first
		end
	end
	return out
end

function M.roots_of(doc: any, page: string): { string }
	local out = {}
	local pg = M.root_pages(doc)
	for _, n in list(doc.children) do
		if type(n) == "table" and pg[n.id] == page then
			table.insert(out, n.id)
		end
	end
	return out
end

function M.counts(doc: any): { [string]: number }
	local out = {}
	for _, p in M.root_pages(doc) do
		out[p] = (out[p] or 0) + 1
	end
	return out
end

-- Where a node is: its page, root and the ids from the root down to it.
function M.locate(doc: any, id: string): any
	if type(doc) ~= "table" or type(id) ~= "string" then
		return nil
	end
	local pg = M.root_pages(doc)
	local path = {}
	local function walk(n, depth): boolean
		if type(n) ~= "table" or depth > 256 then
			return false
		end
		table.insert(path, n.id)
		if n.id == id then
			return true
		end
		for _, c in list(n.children) do
			if walk(c, depth + 1) then
				return true
			end
		end
		table.remove(path)
		return false
	end
	for _, r in list(doc.children) do
		if walk(r, 0) then
			return { page = pg[r.id], root = r.id, path = path, depth = #path - 1, linked = is_linked(r) or nil }
		end
	end
	return nil
end

function M.page_of(doc: any, id: string): string?
	local l = M.locate(doc, id)
	return l and l.page
end

-- ── writing ─────────────────────────────────────────────────────────────

-- Before a commit: give every root a page. `is_new(id)` tells roots this
-- change made (they go to `hint`, the window's current page, when it is a
-- page); older roots without one stay on the first page. A root's `page`
-- written as a page name or 1-based index becomes its id; an unknown name
-- makes that page (Insert{..., page = "Icons"}). A doc with no pages and no
-- root asking for one is left alone. Returns true when it wrote anything.
function M.adopt(doc: any, hint: string?, is_new: ((string) -> boolean)?): boolean
	if type(doc) ~= "table" or type(doc.children) ~= "table" then
		return false
	end
	local wants = false
	for _, n in doc.children do
		if type(n) == "table" and not is_linked(n) and n.page ~= nil then
			wants = true
			break
		end
	end
	if doc.pages == nil and not wants then
		return false
	end
	local before = doc.pages
	if doc.pages == nil then
		doc.pages = { { id = M.IMPLICIT, name = "Page 1" } }
		if node_ids(doc)[M.IMPLICIT] then
			doc.pages[1].id = fresh_page_id({ children = doc.children, pages = {} })
		end
	end
	local set = known(doc)
	local first = M.list(doc)[1].id
	local target = if hint and set[hint] then hint else first
	local wrote = before == nil
	for _, n in doc.children do
		if type(n) ~= "table" or type(n.id) ~= "string" then
			continue
		end
		if is_linked(n) then
			if n.page ~= nil then
				n.page = nil
				wrote = true
			end
			continue
		end
		local p = n.page
		if p == nil then
			n.page = if is_new and is_new(n.id) then target else first
			wrote = true
		elseif not (type(p) == "string" and set[p]) then
			local e = M.get(doc, p)
			if not e and type(p) == "string" and clean_name(p) then
				e = M.add(doc, p)
				set[e.id] = true
			end
			n.page = if e then e.id else first
			wrote = true
		end
	end
	if wrote then
		M.normalize(doc)
	end
	return wrote
end

-- Fix what an import or an old build left: invalid or duplicate page ids,
-- missing names, roots on unknown pages. Returns doc.pages (or nil when the
-- doc has no pages and needs none).
function M.normalize(doc: any): { any }?
	if type(doc) ~= "table" then
		return nil
	end
	doc.children = list(doc.children)
	if doc.pages == nil then
		-- Roots naming pages without a page list: make the list from them.
		local seen, order = {}, {}
		for _, n in doc.children do
			if type(n) == "table" and not is_linked(n) and valid_id(n.page) and not seen[n.page] then
				seen[n.page] = true
				table.insert(order, { id = n.page, name = n.page })
			end
		end
		if #order == 0 then
			for _, n in doc.children do
				if type(n) == "table" then
					n.page = nil
				end
			end
			return nil
		end
		doc.pages = order
	end
	local ids = node_ids(doc)
	local out, seen = {}, {}
	for i, p in list(doc.pages) do
		if type(p) == "table" then
			local id = p.id
			if not valid_id(id) or seen[id] or ids[id] then
				id = nil
			end
			local entry = { id = id, name = clean_name(p.name) or (if id then id else `Page {#out + 1}`) }
			table.insert(out, entry)
			if id then
				seen[id] = true
			end
		end
	end
	for _, e in out do
		if not e.id then
			local taken = table.clone(ids)
			for k in seen do
				taken[k] = true
			end
			local k = 1
			while taken["p" .. k] do
				k += 1
			end
			e.id = "p" .. k
			seen[e.id] = true
		end
	end
	if #out == 0 then
		out[1] = { id = fresh_page_id({ children = doc.children }, ids), name = "Page 1" }
		seen[out[1].id] = true
	end
	doc.pages = out
	for _, n in doc.children do
		if is_linked(n) then
			n.page = nil
		elseif type(n) == "table" and not (type(n.page) == "string" and seen[n.page]) then
			n.page = out[1].id
		end
	end
	return out
end

-- Materialize doc.pages and every root's page (before any page write).
function M.ensure(doc: any): { any }
	if doc.pages == nil then
		doc.pages = { { id = M.IMPLICIT, name = "Page 1" } }
		if node_ids(doc)[M.IMPLICIT] then
			doc.pages[1].id = fresh_page_id({ children = doc.children, pages = {} })
		end
	end
	return M.normalize(doc) :: { any }
end

local function index_of(doc: any, id: string): number
	for i, p in doc.pages do
		if p.id == id then
			return i
		end
	end
	fail(`no page has the id "{tostring(id)}"`)
	return 0
end

local function unique_name(doc: any, base: string): string
	local taken = {}
	for _, p in list(doc.pages) do
		taken[string.lower(tostring(p.name))] = true
	end
	if not taken[string.lower(base)] then
		return base
	end
	local stem = string.gsub(base, "%s+%d+$", "")
	local k = 2
	while taken[string.lower(`{stem} {k}`)] do
		k += 1
	end
	return `{stem} {k}`
end

function M.add(doc: any, name: any, at: any): any
	M.ensure(doc)
	if name ~= nil and not clean_name(name) then
		fail("a page name is nonempty text")
	end
	local entry = { id = fresh_page_id(doc), name = clean_name(name) or unique_name(doc, `Page {#doc.pages + 1}`) }
	local pos = #doc.pages + 1
	if type(at) == "number" then
		pos = math.clamp(math.floor(at), 1, #doc.pages + 1)
	end
	table.insert(doc.pages, pos, entry)
	return entry
end

function M.rename(doc: any, id: string, name: any): any
	M.ensure(doc)
	local i = index_of(doc, id)
	local s = clean_name(name)
	if not s then
		fail("a page name is nonempty text")
	end
	doc.pages[i].name = s
	return doc.pages[i]
end

function M.move(doc: any, id: string, to: any): any
	M.ensure(doc)
	local i = index_of(doc, id)
	if type(to) ~= "number" then
		fail("move needs to = the new 1-based position")
	end
	local j = math.clamp(math.floor(to), 1, #doc.pages)
	local entry = table.remove(doc.pages, i)
	table.insert(doc.pages, j, entry)
	return entry
end

function M.assign(doc: any, ids: any, page: string): { string }
	M.ensure(doc)
	index_of(doc, page)
	if type(ids) ~= "table" or #ids == 0 then
		fail("assign needs ids = root ids")
	end
	local by = {}
	for _, n in doc.children do
		by[n.id] = n
	end
	local moved = {}
	for _, id in ids do
		local n = by[id]
		if is_linked(n) then
			fail(`"{id}" is a linked library and belongs to every page`)
		end
		if not n then
			local l = M.locate(doc, id)
			fail(if l then `"{id}" is not a top-level layer (move its Screen "{l.root}")` else `no layer has the id "{tostring(id)}"`)
		end
		if n.page ~= page then
			n.page = page
			table.insert(moved, id)
		end
	end
	return moved
end

-- Removes a page and its roots. Returns the removed root ids.
function M.delete(doc: any, id: string): { string }
	M.ensure(doc)
	local i = index_of(doc, id)
	if #doc.pages <= 1 then
		fail("a Design keeps at least one page")
	end
	table.remove(doc.pages, i)
	local keep, gone = {}, {}
	for _, n in doc.children do
		if n.page == id and not is_linked(n) then
			table.insert(gone, n.id)
		else
			table.insert(keep, n)
		end
	end
	doc.children = keep
	return gone
end

-- Remaps ids inside copied data: `to`/`start` (prototype targets), `ref`
-- (instance → component) and instance override keys (`descendants`,
-- "a/b" paths too).
local function remap(v: any, map: { [string]: string }, depth: number)
	if type(v) ~= "table" or depth > 64 then
		return
	end
	for k, x in v do
		if (k == "to" or k == "start" or k == "ref") and type(x) == "string" and map[x] then
			if not (k == "to" and v.action == "set") then
				v[k] = map[x]
			end
		elseif k == "descendants" and type(x) == "table" then
			local out = {}
			for key, val in x do
				local nk = key
				if type(key) == "string" then
					nk = string.gsub(key, "[^/]+", function(seg)
						return map[seg] or seg
					end)
				end
				remap(val, map, depth + 1)
				out[nk] = val
			end
			v[k] = out
		elseif type(x) == "table" then
			remap(x, map, depth + 1)
		end
	end
end

-- Copies a page with its roots (fresh ids from new_id(old) -> id). The copy
-- goes right after the original. Returns the entry and the new root ids.
function M.duplicate(doc: any, id: string, new_id: (string) -> string): (any, { string })
	M.ensure(doc)
	local i = index_of(doc, id)
	local src = doc.pages[i]
	local entry = { id = fresh_page_id(doc), name = unique_name(doc, `{src.name} copy`) }
	table.insert(doc.pages, i + 1, entry)
	local map: { [string]: string } = {}
	local copies = {}
	local function renew(n)
		if type(n) ~= "table" then
			return
		end
		if type(n.id) == "string" then
			local fresh = new_id(n.id)
			map[n.id] = fresh
			n.id = fresh
		end
		for _, c in list(n.children) do
			renew(c)
		end
	end
	for _, n in doc.children do
		if n.page == id and not is_linked(n) then
			local c = copy(n)
			renew(c)
			c.page = entry.id
			table.insert(copies, c)
		end
	end
	local made = {}
	for _, c in copies do
		remap(c, map, 0)
		table.insert(doc.children, c)
		table.insert(made, c.id)
	end
	-- Flows starting on the copied page get a copy of their own.
	if type(doc.flows) == "table" then
		local extra = {}
		for _, f in doc.flows do
			if type(f) == "table" and type(f.start) == "string" and map[f.start] then
				local fc = copy(f)
				fc.start = map[f.start]
				fc.name = `{tostring(f.name or "Flow")} ({entry.name})`
				table.insert(extra, fc)
			end
		end
		for _, f in extra do
			table.insert(doc.flows, f)
		end
	end
	return entry, made
end

-- ── cross-page references ───────────────────────────────────────────────

-- { from, from_page, to, to_page, kind } for every instance ref, prototype
-- target and flow start that crosses a page (only those leaving `page`
-- when given).
function M.refs(doc: any, page: string?): { any }
	local owner: { [string]: string } = {}
	local pg = M.root_pages(doc)
	local function own(n, p)
		if type(n) ~= "table" then
			return
		end
		if type(n.id) == "string" then
			owner[n.id] = p
		end
		for _, c in list(n.children) do
			own(c, p)
		end
	end
	for _, r in list(doc.children) do
		own(r, pg[r.id])
	end
	local out = {}
	local function add(from, to, kind)
		local fp, tp = owner[from], owner[to]
		if fp and tp and fp ~= tp and (page == nil or fp == page) then
			table.insert(out, { from = from, from_page = fp, to = to, to_page = tp, kind = kind })
		end
	end
	local function targets(v, from, depth)
		if type(v) ~= "table" or depth > 64 or v.action == "set" then
			return
		end
		for k, x in v do
			if k == "to" and type(x) == "string" then
				add(from, x, "link")
			elseif type(x) == "table" then
				targets(x, from, depth + 1)
			end
		end
	end
	local function walk(n, depth)
		if type(n) ~= "table" or depth > 256 then
			return
		end
		if n.type == "instance" and type(n.ref) == "string" then
			add(n.id, n.ref, "instance")
		end
		if type(n.interactions) == "table" then
			targets(n.interactions, n.id, 0)
		end
		for _, c in list(n.children) do
			walk(c, depth + 1)
		end
	end
	for _, r in list(doc.children) do
		walk(r, 0)
	end
	return out
end

-- ── links agents can paste ──────────────────────────────────────────────

-- `page` nil with an id (a linked library node) is written "*".
function M.ref(did: string, page: string?, id: string?): string
	local s = M.REF_PREFIX .. did
	if page or id then
		s ..= "/" .. (page or "*")
		if id then
			s ..= "/" .. id
		end
	end
	return s
end

function M.parse_ref(s: any): any
	if type(s) ~= "string" then
		return nil
	end
	-- Node ids may be namespaced ("lib~ui", "ui:button"): any text but
	-- "/" and spaces. Did and page are plain ids ("*" = no page).
	local body = string.match(s, "^%s*" .. M.REF_PREFIX .. "(%S+)%s*$")
	if not body then
		return nil
	end
	local parts = string.split(body, "/")
	if #parts < 1 or #parts > 3 or not valid_id(parts[1]) then
		return nil
	end
	local page, id = parts[2], parts[3]
	if page ~= nil and page ~= "*" and not valid_id(page) then
		return nil
	end
	if id ~= nil and id == "" then
		return nil
	end
	return { did = parts[1], page = if page ~= "*" and page ~= "" then page else nil, id = id }
end

-- ── search ──────────────────────────────────────────────────────────────

local TYPE_LABEL = {
	frame = "Frame", text = "Text", rectangle = "Rectangle", ellipse = "Ellipse", group = "Group",
	instance = "Instance", path = "Path", line = "Line", polygon = "Polygon", icon_font = "Icon",
	icon = "Icon", note = "Note", prompt = "Prompt", image = "Image", star = "Star",
}

function M.type_label(t: any): string
	if type(t) ~= "string" or t == "" then
		return "Layer"
	end
	return TYPE_LABEL[t] or (string.upper(string.sub(t, 1, 1)) .. string.gsub(string.sub(t, 2), "_", " "))
end

local function words(s: string): { string }
	local out = {}
	for w in string.gmatch(string.lower(s), "%S+") do
		table.insert(out, w)
	end
	return out
end

-- Splits a query into filters (#id, id:x, type:x, page:x, in:page|document)
-- and free words.
function M.parse_query(q: any): any
	local out = { words = {}, types = {}, ids = {} }
	if type(q) ~= "string" then
		return out
	end
	local r = M.parse_ref(q)
	if r and r.id then
		out.ref = r
		out.scope = "document" -- (a link names one layer, on whatever page)
		table.insert(out.ids, r.id)
		return out
	end
	for _, w in words(q) do
		local key, val = string.match(w, "^(%a+):(.+)$")
		if key and key ~= "type" and key ~= "is" and key ~= "id" and key ~= "page" and key ~= "in" then
			key = nil -- ("ui:button" is a namespaced id or a word, not a filter)
		end
		if key == "type" or key == "is" then
			for t in string.gmatch(val, "[^,]+") do
				out.types[t] = true
			end
		elseif key == "id" then
			table.insert(out.ids, val)
		elseif key == "page" then
			out.page = val
		elseif key == "in" and (val == "page" or val == "document" or val == "doc" or val == "all") then
			out.scope = if val == "page" then "page" else "document"
		elseif string.sub(w, 1, 1) == "#" and #w > 1 then
			table.insert(out.ids, string.sub(w, 2))
		else
			table.insert(out.words, w)
		end
	end
	return out
end

local function plain_find(hay: string?, needle: string): boolean
	return hay ~= nil and string.find(hay, needle, 1, true) ~= nil
end

-- Rows a search reads: { id, type, name, text, page (nil: linked library),
-- root, p (parent id) } in page-then-paint order. The window builds the
-- same rows from its layer tree (tab/page_find.luau).
function M.rows(doc: any): { any }
	local out = {}
	local pg = M.root_pages(doc)
	local function walk(n, root, pid, parent, depth)
		if type(n) ~= "table" or depth > 256 then
			return
		end
		local text = if type(n.content) == "string" then n.content elseif type(n.text) == "string" then n.text else nil
		table.insert(out, { id = tostring(n.id), type = n.type, name = n.name, text = text, page = pid, root = root, p = parent })
		for _, c in list(n.children) do
			walk(c, root, pid, n.id, depth + 1)
		end
	end
	for _, r in list(doc.children) do
		if type(r) == "table" then
			walk(r, r.id, pg[r.id], nil, 0)
		end
	end
	return out
end

-- Every Component (reusable node) of the document, whatever page it is on,
-- in document order: { id, name, type, page, page_name, root, parent, depth,
-- linked, ref, instances, w, h, set }. `linked` = a library root's component
-- (no page, id namespaced "<prefix>:<id>"). `instances` counts instance nodes
-- whose ref is this id anywhere in the document. `set` = its variant set.
function M.components(doc: any, did: string?): { any }
	local out, by, uses = {}, {}, {}
	local pg = M.root_pages(doc)
	local names = {}
	for _, p in M.list(doc) do
		names[p.id] = p.name
	end
	local function walk(n, root, pid, linked, parent, depth)
		if type(n) ~= "table" or depth > 256 then
			return
		end
		if n.type == "instance" and type(n.ref) == "string" then
			uses[n.ref] = (uses[n.ref] or 0) + 1
		end
		if n.reusable == true and type(n.id) == "string" and not by[n.id] then
			local e = {
				id = n.id, name = if type(n.name) == "string" then n.name else nil, type = n.type,
				page = pid, page_name = pid and names[pid], root = root, parent = parent, depth = depth,
				linked = linked or nil,
				ref = if did then M.ref(did, pid, n.id) else nil,
				w = if type(n.width) == "number" then n.width else nil,
				h = if type(n.height) == "number" then n.height else nil,
				set = if type(n.variant) == "table" and type(n.variant.set) == "string" then n.variant.set else nil,
			}
			by[n.id] = e
			table.insert(out, e)
		end
		for _, c in list(n.children) do
			walk(c, root, pid, linked, n.id, depth + 1)
		end
	end
	for _, r in list(doc.children) do
		if type(r) == "table" then
			walk(r, r.id, pg[r.id], is_linked(r), nil, 0)
		end
	end
	for _, e in out do
		e.instances = uses[e.id] or 0
	end
	return out
end

-- opts: scope ("page"|"document", default document), page (id/name/index,
-- the "page" scope's page; default the first), types ({string} or set),
-- limit (default 50, max SEARCH_MAX), offset, did (for refs), linked
-- (false: leave library roots out of document scope).
-- Returns { total, hits, truncated, scope, page }.
function M.search(doc: any, query: any, opts: any?): any
	return M.search_rows(M.rows(doc), M.list(doc), query, opts)
end

function M.search_rows(rows: { any }, pages: { any }, query: any, opts: any?): any
	opts = opts or {}
	local doc = { pages = pages, children = {} }
	local q = M.parse_query(query)
	local scope = q.scope or (if opts.scope == "page" then "page" else "document")
	local page_key = q.page or opts.page
	local page = nil
	if page_key ~= nil then
		local p = M.get(doc, page_key)
		if not p then
			return { total = 0, hits = {}, scope = scope, error = `no page "{tostring(page_key)}"` }
		end
		page = p.id
		if q.page then
			scope = "page"
		end
	elseif scope == "page" then
		page = M.first(doc)
	end
	local types = table.clone(q.types)
	for k, v in (if type(opts.types) == "table" then opts.types else {}) do
		if type(k) == "number" and type(v) == "string" then
			types[string.lower(v)] = true
		elseif type(k) == "string" and v then
			types[string.lower(k)] = true
		end
	end
	local want_types = next(types) ~= nil
	local ids = {}
	for _, id in q.ids do
		ids[string.lower(id)] = true
	end
	local free = q.words
	local whole = table.concat(free, " ")
	if #free == 0 and not want_types and next(ids) == nil then
		return { total = 0, hits = {}, scope = scope, page = page }
	end
	local limit = math.clamp(math.floor(tonumber(opts.limit) or 50), 1, M.SEARCH_MAX)
	local offset = math.max(0, math.floor(tonumber(opts.offset) or 0))
	local order, names = {}, {}
	for i, p in M.list(doc) do
		order[p.id] = i
		names[p.id] = p.name
	end
	local scored = {}
	for seq, row in rows do
		local pid = row.page
		if scope == "page" then
			if pid == nil or pid ~= page then
				continue
			end
		elseif pid == nil and opts.linked == false then
			continue
		end
		local id = tostring(row.id)
		local t = tostring(row.type or "")
		local name = if type(row.name) == "string" and row.name ~= "" then row.name else nil
		local label = name or M.type_label(row.type)
		local lname = string.lower(label)
		local text = if type(row.text) == "string" then row.text else nil
		local ltext = if text then string.lower(text) else nil
		if want_types and not (types[string.lower(t)] or types[string.lower(M.type_label(t))]) then
			continue
		end
		local score, match = 0, nil
		if next(ids) ~= nil then
			if not ids[string.lower(id)] then
				continue
			end
			score, match = 10000, "id"
		end
		if #free > 0 then
			if string.lower(id) == whole then
				score, match = math.max(score, 10000), "id"
			else
				local all_name, all_any = true, true
				for _, w in free do
					local in_name = plain_find(lname, w)
					if not in_name then
						all_name = false
					end
					if not (in_name or plain_find(ltext, w)) then
						all_any = false
					end
				end
				if not all_any then
					continue
				end
				if lname == whole then
					score, match = score + 900, match or "name"
				elseif all_name and string.sub(lname, 1, #whole) == whole then
					score, match = score + 200, match or "name"
				elseif all_name then
					score, match = score + 80, match or "name"
				else
					score, match = score + 2, match or "text"
				end
			end
		elseif want_types and not match then
			score, match = 1, "type"
		end
		local hit: any = {
			id = id, page = pid, page_name = if pid then names[pid] else nil, root = row.root, p = row.p,
			name = name, label = label, type = t, match = match, linked = if pid == nil then true else nil,
			score = score, po = (if pid then order[pid] else nil) or math.huge, seq = seq,
		}
		if text then
			hit.text = string.sub(text, 1, 120)
		end
		if opts.did then
			hit.ref = M.ref(opts.did, pid, id)
		end
		table.insert(scored, hit)
	end
	table.sort(scored, function(a, b)
		if a.score ~= b.score then
			return a.score > b.score
		end
		if a.po ~= b.po then
			return a.po < b.po
		end
		return a.seq < b.seq
	end)
	local hits = {}
	for k = offset + 1, math.min(#scored, offset + limit) do
		local h = scored[k]
		h.score, h.po, h.seq = nil, nil, nil
		table.insert(hits, h)
	end
	return { total = #scored, hits = hits, truncated = offset + limit < #scored, scope = scope, page = page, offset = offset }
end

return M
