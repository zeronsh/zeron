--!nonstrict
-- Loss report for a rebuilt design file (audit 151): what changed between
-- the imported the file format data and the data an export would write, separated into
-- edits (properties the editor sets), structure (added, removed, moved,
-- reordered, page changes), lost metadata (keys the Lab doesn't model that
-- disappeared), new broken references, and visual drift of the laid-out
-- boxes in roots without a semantic change. Pure: the visual pass takes the
-- converter, resolver and layout as arguments.
local M = {}

-- the file format properties the editor can set or clear. A key outside this set that
-- disappears from a surviving node is metadata the export dropped.
local EDITABLE = {}
for _, k in {
	"name", "x", "y", "width", "height", "rotation", "opacity", "enabled", "locked", "flipX", "flipY", "fill", "stroke",
	"strokeWidth", "strokeAlignment", "strokeLinecap", "strokeLinejoin", "strokeDash", "strokeFill", "effect", "effects",
	"cornerRadius", "layout", "gap", "padding", "justifyContent", "alignItems", "clip", "content", "fontFamily",
	"fontSize", "fontWeight", "fontStyle", "letterSpacing", "lineHeight", "textAlign", "textAlignVertical", "textGrowth",
	"underline", "strikethrough", "href", "geometry", "viewBox", "fillRule", "reusable", "ref", "descendants", "theme",
	"children", "icon", "library", "iconFontName", "iconFontFamily", "url", "uniforms", "mode", "context", "slot",
	"polygonCount", "innerRadius", "startAngle", "sweepAngle", "model", "absolute", "layoutPosition", "minWidth",
	"maxWidth", "minHeight", "maxHeight", "wrap", "type", "id", "inProgress", "blendMode", "note", "description",
} do
	EDITABLE[k] = true
end
M.EDITABLE = EDITABLE

local function list(v: any): { any }
	return if type(v) == "table" then v else {}
end

local function equal(a: any, b: any): boolean
	if a == b then
		return true
	end
	-- An empty object or list says nothing: `descendants: {}` written as no
	-- key at all is the same document.
	if (a == nil and type(b) == "table" and next(b) == nil) or (b == nil and type(a) == "table" and next(a) == nil) then
		return true
	end
	if type(a) ~= "table" or type(b) ~= "table" then
		if type(a) == "number" and type(b) == "number" then
			return math.abs(a - b) < 1e-9
		end
		return false
	end
	for k, v in a do
		if not equal(v, b[k]) then
			return false
		end
	end
	for k, v in b do
		if a[k] == nil and not equal(nil, v) then
			return false
		end
	end
	return true
end
M.equal = equal

-- Nodes by id: { node, parent, page, root, index }. Pages come out as their
-- own entries; the list is in document order.
function M.index(data: any, by_path: boolean?): any
	local by, order, pages, dup = {}, {}, {}, {}
	-- Nodes without an id (the format's example lists) are named by their path.
	local function visit(nodes: any, parent: string?, page: string?, root: string?, path: string?)
		for i, n in list(nodes) do
			if type(n) == "table" then
				local here = (path or "~") .. tostring(i)
				local id = if type(n.id) == "string" and not by_path then n.id else here
				local here_root = root
				if n.type == "page" then
					if type(id) == "string" then
						table.insert(pages, { id = id, name = n.name })
					end
					visit(n.children, nil, id, nil, here .. "/")
				else
					if type(id) == "string" then
						if by[id] then
							dup[id] = true
						else
							here_root = root or id
							by[id] = { node = n, parent = parent, page = page, root = here_root, index = i }
							table.insert(order, id)
						end
					end
					visit(n.children, id, page, here_root, here .. "/")
				end
			end
		end
	end
	local nodes = if type(data) == "table" and data.children ~= nil then data.children else data
	visit(nodes, nil, nil, nil, nil)
	return { by = by, order = order, pages = pages, dup = dup }
end

local function aliases(data: any): { [string]: boolean }
	local out = {}
	if type(data) == "table" and type(data.imports) == "table" then
		for alias in data.imports do
			out[alias] = true
		end
	end
	return out
end

local function unresolved(ix: any, data: any): { [string]: string }
	local out, al = {}, aliases(data)
	for id, e in ix.by do
		local n = e.node
		if n.type == "ref" and type(n.ref) == "string" and not ix.by[n.ref] then
			local alias = n.ref:match("^([^:]+):")
			if not (alias and al[alias]) then
				out[id] = n.ref
			end
		end
	end
	return out
end

-- The semantic difference of two design files.
local function is_list(t: any): boolean
	return type(t) == "table" and t.children == nil and t[1] ~= nil
end

local function has_ids(data: any): boolean
	local found = false
	local function walk(nodes)
		for _, n in list(nodes) do
			if type(n) == "table" and not found then
				if type(n.id) == "string" and n.type ~= "page" then
					found = true
					return
				end
				walk(n.children)
			end
		end
	end
	walk(if type(data) == "table" and data.children ~= nil then data.children else data)
	return found
end

-- A rebuilt node list comes back as a document with one page: its nodes.
function M.nodes_of(doc: any): any
	local kids = list(if type(doc) == "table" then doc.children else nil)
	if #kids == 1 and type(kids[1]) == "table" and kids[1].type == "page" then
		return list(kids[1].children)
	end
	return kids
end

-- The semantic difference of two design files. An id-less node list (the format's
-- example form) is compared by position, and its export's new ids, version
-- and document wrapper are not counted as changes (`shape` says so).
function M.semantic(before: any, after: any): any
	local by_path = not has_ids(before)
	local shape = nil
	if is_list(before) and type(after) == "table" and after.children ~= nil then
		shape = "list to document"
		after = M.nodes_of(after)
	end
	local a, b = M.index(before, by_path), M.index(after, by_path)
	local r = { added = {}, removed = {}, moved = {}, reordered = {}, changed = {}, meta_lost = {}, refs_broken = {},
		refs_unresolved = {}, doc_changed = {}, pages = { before = #a.pages, after = #b.pages, changed = false }, shape = shape, by_path = by_path }
	for _, id in a.order do
		local x, y = a.by[id], b.by[id]
		if not y then
			if not (x.parent and not b.by[x.parent] and a.by[x.parent]) then
				table.insert(r.removed, id)
			end
		else
			if x.parent ~= y.parent or x.page ~= y.page then
				table.insert(r.moved, { id = id, from = x.parent or x.page, to = y.parent or y.page })
			elseif x.index ~= y.index then
				table.insert(r.reordered, id)
			end
			local keys, lost = {}, {}
			for k, v in x.node do
				if k ~= "children" and not (by_path and k == "id") and not equal(v, y.node[k]) then
					if y.node[k] == nil and not EDITABLE[k] then
						table.insert(lost, k)
					else
						table.insert(keys, k)
					end
				end
			end
			for k, v in y.node do
				if k ~= "children" and not (by_path and k == "id") and x.node[k] == nil and not equal(nil, v) then
					table.insert(keys, k)
				end
			end
			if #keys > 0 then
				table.sort(keys)
				table.insert(r.changed, { id = id, keys = keys })
			end
			for _, k in lost do
				table.insert(r.meta_lost, { id = id, key = k })
			end
		end
	end
	for _, id in b.order do
		local y = b.by[id]
		if not a.by[id] and not (y.parent and not a.by[y.parent] and b.by[y.parent]) then
			table.insert(r.added, id)
		end
	end
	-- pages: their order, names and any page-level metadata
	local pa, pb = {}, {}
	for i, p in a.pages do
		pa[p.id] = i
	end
	for i, p in b.pages do
		pb[p.id] = i
		if pa[p.id] ~= i then
			r.pages.changed = true
		end
	end
	for id in pa do
		if not pb[id] then
			r.pages.changed = true
		end
	end
	local function page_nodes(data)
		local out = {}
		for _, n in list(if type(data) == "table" then data.children else nil) do
			if type(n) == "table" and n.type == "page" and type(n.id) == "string" then
				out[n.id] = n
			end
		end
		return out
	end
	local na, nb = page_nodes(before), page_nodes(after)
	for id, p in na do
		local q = nb[id]
		if q then
			for k, v in p do
				if k ~= "children" and not equal(v, q[k]) then
					if q[k] == nil and k ~= "name" then
						table.insert(r.meta_lost, { id = id, key = k, page = true })
					else
						r.pages.changed = true
					end
				end
			end
		end
	end
	-- document keys
	if type(before) == "table" and before.children ~= nil and type(after) == "table" then
		for k, v in before do
			if k ~= "children" and not equal(v, after[k]) then
				if after[k] == nil and k ~= "variables" and k ~= "themes" then
					table.insert(r.meta_lost, { id = "document", key = k })
				else
					table.insert(r.doc_changed, k)
				end
			end
		end
		for k in after do
			if k ~= "children" and before[k] == nil then
				table.insert(r.doc_changed, k)
			end
		end
		table.sort(r.doc_changed)
	end
	-- references: report new breakage; keep earlier gaps apart
	local ua, ub = unresolved(a, before), unresolved(b, after)
	for id, ref in ub do
		if ua[id] == ref then
			table.insert(r.refs_unresolved, { id = id, ref = ref })
		else
			table.insert(r.refs_broken, { id = id, ref = ref })
		end
	end
	local function by_id(x, y)
		return x.id < y.id
	end
	table.sort(r.meta_lost, function(x, y)
		return if x.id == y.id then x.key < y.key else x.id < y.id
	end)
	table.sort(r.refs_broken, by_id)
	table.sort(r.refs_unresolved, by_id)
	table.sort(r.changed, by_id)
	table.sort(r.moved, by_id)
	table.sort(r.added)
	table.sort(r.removed)
	table.sort(r.reordered)
	return r
end

-- Number of edits in a semantic report (anything the person could have done).
function M.edits(sem: any): number
	return #sem.added + #sem.removed + #sem.moved + #sem.reordered + #sem.changed + #sem.doc_changed
		+ (if sem.pages.changed then 1 else 0)
end

-- Laid-out boxes by id of the file format data, through the Lab's own converter.
local function boxes(data: any, mods: any): { [string]: any }
	local design = mods.DesignFile.fromDesignFile(mods.copy(data), {})
	local out = {}
	if not design then
		return out
	end
	local res = mods.Resolve.new(design, {})
	local roots = res:roots(design)
	mods.Layout.run(roots)
	local function walk(nodes, root)
		for _, n in list(nodes) do
			if type(n) == "table" then
				local b = n.__box
				local r = root or n.id
				if type(n.id) == "string" and b and out[n.id] == nil then
					out[n.id] = { x = b.x, y = b.y, w = b.w, h = b.h, root = r }
				end
				walk(n.children, r)
			end
		end
	end
	walk(roots, nil)
	return out
end

-- Boxes that moved or resized by more than `tol` (0.5) document points, and
-- whether a semantic change in the same root explains each of them.
function M.visual(before: any, after: any, sem: any, mods: any, tol: number?): any
	tol = tol or 0.5
	local ok, ba = pcall(boxes, before, mods)
	local ok2, bb = pcall(boxes, after, mods)
	if not ok or not ok2 then
		return { checked = 0, drift = {}, explained = 0, error = tostring(if ok then bb else ba) }
	end
	local touched = {}
	local ia, ib = M.index(before), M.index(after)
	local function mark(ix, id)
		local e = ix.by[id]
		if e and e.root then
			touched[e.root] = true
		end
	end
	for _, list_ in { sem.added, sem.removed, sem.reordered } do
		for _, id in list_ do
			mark(ia, id)
			mark(ib, id)
		end
	end
	for _, list_ in { sem.changed, sem.moved, sem.meta_lost } do
		for _, e in list_ do
			mark(ia, e.id)
			mark(ib, e.id)
		end
	end
	-- Position-named nodes (id-less lists) can't be tied to boxes: any edit
	-- explains drift there.
	local all_touched = sem.by_path == true and M.edits(sem) > 0
	local out = { checked = 0, drift = {}, explained = 0 }
	for id, x in ba do
		local y = bb[id]
		if y then
			out.checked += 1
			local d = math.max(math.abs(x.x - y.x), math.abs(x.y - y.y), math.abs(x.w - y.w), math.abs(x.h - y.h))
			if d > tol then
				if all_touched or touched[x.root] or touched[y.root] then
					out.explained += 1
				else
					table.insert(out.drift, { id = id, root = x.root, delta = math.floor(d * 100 + 0.5) / 100 })
				end
			end
		end
	end
	table.sort(out.drift, function(p, q)
		return p.id < q.id
	end)
	return out
end

-- Status: passthrough (original bytes), clean (nothing changed), edited
-- (only edits), lossy (metadata lost, references broken or unexplained
-- drift). `losses` holds a line each, ready to show.
function M.report(sem: any?, vis: any?, opts: any?): any
	opts = opts or {}
	if opts.passthrough then
		return { status = "passthrough", edits = 0, losses = {}, lines = {}, tones = {} }
	end
	sem = sem or M.semantic({}, {})
	local losses = {}
	for _, e in sem.meta_lost do
		table.insert(losses, { kind = "metadata", id = e.id, key = e.key,
			text = if e.id == "document" then `Document field {e.key} dropped` else `Field {e.key} dropped from {e.id}` })
	end
	for _, e in sem.refs_broken do
		table.insert(losses, { kind = "reference", id = e.id, ref = e.ref, text = `{e.id} points to missing {e.ref}` })
	end
	for _, e in (vis and vis.drift or {}) do
		table.insert(losses, { kind = "visual", id = e.id, delta = e.delta, text = `{e.id} moved {e.delta} pt without an edit` })
	end
	local edits = M.edits(sem)
	local status = if #losses > 0 then "lossy" elseif edits > 0 then "edited" else "clean"
	local lines, tones = {}, {}
	local function line(text: string, tone: string)
		table.insert(lines, text)
		table.insert(tones, tone)
	end
	if edits > 0 then
		local parts = {}
		for _, part in { { #sem.changed, "changed" }, { #sem.added, "added" }, { #sem.removed, "removed" }, { #sem.moved + #sem.reordered, "moved" } } do
			if part[1] > 0 then
				table.insert(parts, `{part[1]} {part[2]}`)
			end
		end
		if #parts > 0 then
			line(table.concat(parts, ", "), "edit")
		end
	end
	if sem.shape then
		line("Node list saved as a design file", "edit")
	end
	for i, l in losses do
		if i > 12 then
			line(`{#losses - 12} more losses`, "loss")
			break
		end
		line(l.text, "loss")
	end
	return {
		status = status, edits = edits, losses = losses, lines = lines, tones = tones,
		changed = #sem.changed, added = #sem.added, removed = #sem.removed, moved = #sem.moved + #sem.reordered,
		pages = sem.pages, unresolved = #sem.refs_unresolved,
		visual = if vis then { checked = vis.checked, drift = #vis.drift, explained = vis.explained, error = vis.error } else nil,
	}
end

return M
