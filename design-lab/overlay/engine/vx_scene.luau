--!nonstrict
-- What an export holds (lane 22): frames from a document by scope, laid
-- out and turned into scene items, each with a unique file name.
--   scope "selection": the given ids (any layer), in the order given;
--   scope "page":      the page's top-level layers (lane 02 Pages.roots_of);
--   scope "document":  every page in order, its top-level layers in paint order.
-- Linked library roots (lane 14, `linked ~= nil`), hidden roots and
-- component sources outside the selection are left out of page and document
-- exports. A frame name repeated across pages gets its page:
-- "<page>/<frame>" in folders (ZIP), "<frame> (<page>)" for single files.

local U = require("./util")
local Resolve = require("./resolve")
local Layout = require("./layout")
local Scene = require("./scene")
local Geom = require("./vx_geom")

local M = {}

local function pages_mod(): any
	local ok, P = pcall(function() return require("./doc_pages") end)
	if ok and type(P) == "table" and type(P.list) == "function" then
		return P
	end
	return nil
end

-- Pages as { {id, name} } and the page of each root (implicit single page).
function M.pages(doc: any): ({ any }, { [string]: string })
	local P = pages_mod()
	if P then
		local ok, list = pcall(P.list, doc)
		local ok2, of = pcall(P.root_pages, doc)
		if ok and ok2 and type(list) == "table" and type(of) == "table" then
			return list, of
		end
	end
	local list = if type(doc.pages) == "table" and #doc.pages > 0 then doc.pages else { { id = "vx-page", name = "Page 1" } }
	local first = list[1].id
	local known = {}
	for _, p in list do
		known[p.id] = true
	end
	local of = {}
	for _, n in U.list(doc.children) do
		if type(n) == "table" and n.id then
			of[n.id] = if n.page and known[n.page] then n.page else first
		end
	end
	return list, of
end

function M.safe_name(s: any): string
	local base = string.gsub(tostring(s or "Frame"), "[\\/:%*%?\"<>|%c]", "_")
	base = string.gsub(base, "^[%s%.]+", "")
	base = string.gsub(base, "[%s%.]+$", "")
	if base == "" then
		base = "Frame"
	end
	if #base > 120 then
		base = string.sub(base, 1, 120)
	end
	return base
end

-- Fills `file` (single-file name without extension) and `path` (inside a
-- ZIP, without extension) for each frame, unique.
function M.name_files(frames: { any })
	local by_name: { [string]: { [string]: boolean } } = {}
	for _, f in frames do
		local key = string.lower(M.safe_name(f.name))
		by_name[key] = by_name[key] or {}
		by_name[key][f.page or ""] = true
	end
	local taken_file, taken_path = {}, {}
	local function unique(taken: any, s: string): string
		local k = string.lower(s)
		if not taken[k] then
			taken[k] = 1
			return s
		end
		local n = taken[k] + 1
		while taken[string.lower(`{s}-{n}`)] do
			n += 1
		end
		taken[k] = n
		taken[string.lower(`{s}-{n}`)] = 1
		return `{s}-{n}`
	end
	for _, f in frames do
		local base = M.safe_name(f.name)
		local pages = 0
		for _ in by_name[string.lower(base)] do
			pages += 1
		end
		if pages > 1 and f.page_name then
			f.file = unique(taken_file, `{base} ({M.safe_name(f.page_name)})`)
			f.path = unique(taken_path, `{M.safe_name(f.page_name)}/{base}`)
		else
			f.file = unique(taken_file, base)
			f.path = unique(taken_path, base)
		end
	end
end

-- A layer's items out of its root's: its subtree, plus the output item of
-- its own shader effect (lane 15 puts that synthetic `<id>~fx` item, which
-- has no document node, right after the subtree; inner effects' outputs are
-- inside it already). Nil when the layer draws nothing.
function M.cut(items: { any }, id: string): { any }?
	for i, it in items do
		if it.id == id then
			local last = i + (it.n or 0)
			local cut = table.move(items, i, last, 1, {})
			local out = items[last + 1]
			if out and out.fxo == id then
				table.insert(cut, out)
			end
			return cut
		end
	end
	return nil
end

-- Frames for an export: { id, name, page, page_name, x, y, w, h, items, file, path }.
-- opts: { ids, scope, page, theme, images (url -> src), icons, current_page }
-- Errors: "bad_params: ..." strings.
function M.frames(doc: any, opts: any): { any }
	opts = opts or {}
	local scope = opts.scope or (if opts.ids and #opts.ids > 0 then "selection" else "page")
	local pages, page_of = M.pages(doc)
	local page_name = {}
	for _, p in pages do
		page_name[p.id] = p.name
	end
	local function find_page(want: any): string?
		if want == nil then
			return nil
		end
		for i, p in pages do
			if p.id == want or p.name == want or (type(want) == "number" and i == want) then
				return p.id
			end
		end
		return nil
	end
	-- which roots, and which node of each
	local wanted: { any } = {}
	local raw_by = {}
	for _, n in U.list(doc.children) do
		if type(n) == "table" and n.id then
			raw_by[n.id] = n
		end
	end
	local function exportable(n: any): boolean
		return n.linked == nil and n.enabled ~= false and n.reusable ~= true
	end
	if scope == "selection" then
		if type(opts.ids) ~= "table" or #opts.ids == 0 then
			error("bad_params: nothing selected to export", 0)
		end
		for _, id in opts.ids do
			table.insert(wanted, { id = id })
		end
	elseif scope == "page" then
		local pid = find_page(opts.page) or find_page(opts.current_page) or pages[1].id
		if opts.page ~= nil and not find_page(opts.page) then
			error(`bad_params: no page "{tostring(opts.page)}"`, 0)
		end
		for _, n in U.list(doc.children) do
			if type(n) == "table" and n.id and page_of[n.id] == pid and exportable(n) then
				table.insert(wanted, { id = n.id })
			end
		end
	elseif scope == "document" then
		for _, p in pages do
			for _, n in U.list(doc.children) do
				if type(n) == "table" and n.id and page_of[n.id] == p.id and exportable(n) then
					table.insert(wanted, { id = n.id })
				end
			end
		end
	else
		error(`bad_params: scope is selection, page or document, not "{tostring(scope)}"`, 0)
	end
	if #wanted == 0 then
		error("bad_params: no frames to export here", 0)
	end
	-- resolve and lay out every root once
	local r = Resolve.new(doc, opts.theme)
	local roots = r:roots(doc)
	Layout.run(roots)
	if opts.prepare then
		opts.prepare(roots)
	end
	local root_of, node_by = {}, {}
	for _, root in roots do
		Resolve.walk({ root }, function(n)
			node_by[n.id] = n
			root_of[n.id] = root
			return true
		end)
	end
	local items_of = {}
	local frames = {}
	for _, w in wanted do
		local node = node_by[w.id]
		if not node then
			error(`bad_params: no layer has the id "{tostring(w.id)}"`, 0)
		end
		local root = root_of[w.id]
		local items = items_of[root.id]
		if not items then
			items = Scene.items(root, { images = opts.images, icons = opts.icons })
			items_of[root.id] = items
		end
		local cut = M.cut(items, w.id)
		if not cut then
			error(`bad_params: "{tostring(w.id)}" draws nothing to export`, 0)
		end
		-- (a selected layer's own place: its upright box, its parents' clips dropped)
		cut[1] = table.clone(cut[1])
		cut[1].p = nil
		local x, y, fw, fh = Geom.box(cut[1])
		local pid = page_of[root.id]
		table.insert(frames, {
			id = w.id, name = node.name or (raw_by[w.id] and raw_by[w.id].name) or node.type or "Layer",
			page = pid, page_name = page_name[pid], root = root.id,
			x = x, y = y, w = math.max(fw, 0.01), h = math.max(fh, 0.01), items = cut,
		})
	end
	M.name_files(frames)
	return frames
end

return M
