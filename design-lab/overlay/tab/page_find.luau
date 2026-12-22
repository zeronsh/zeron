--!nonstrict
-- (lane 02, audit 014–015) Find over the layer tree the window already has:
-- names and text, `#id` / an exact id, `type:text` (unnamed layers match by
-- their type), `page:Name`, `in:page` / `in:document`, or a pasted
-- design:<did>/<page>/<id> link. The current page or the whole document
-- (every page, linked libraries too). Same matching and order as the
-- service's `find` and the design_search tool (engine/doc_pages.luau).
local Pages = require("../engine/doc_pages")

local M = {}

M.SHOWN = 200

-- Search rows from the tree ({ id, p, d, t, name, txt }, depth-first).
function M.rows(source: any): { any }
	local tree = if source.tree_all then source.tree_all() else (source.tree and source.tree:get() or {})
	local ps = source.page_source
	local paged = ps and ps.paged()
	local first = source.pages and source.pages:get()[1]
	local fallback = if first then first.id else Pages.IMPLICIT
	local out = {}
	local root, page = nil, nil
	for _, n in tree do
		if (n.d or 0) == 0 then
			root = n.id
			page = if paged then ps.page_of(n.id) else fallback
		end
		-- (an Instance's inner layers are listed with ids "inst/child": skip
		-- them, they are found through their Component)
		if (n.d or 0) > 0 and string.find(tostring(n.id), "/", 1, true) then
			continue
		end
		table.insert(out, { id = n.id, type = n.t, name = n.name, text = n.txt, page = page, root = root, p = n.p })
	end
	return out
end

-- { hits, total, error } for the query; each hit as doc_pages gives it plus
-- `t` (Layers.type_icon) and `ctx` (the parent's name, or the page's when
-- the hit is on another page).
function M.hits(source: any, query: string, scope: string): any
	local q = string.gsub(query or "", "^%s*(.-)%s*$", "%1")
	if q == "" then
		return { hits = {}, total = 0 }
	end
	local rows = M.rows(source)
	local pages = if source.pages then source.pages:get() else {}
	local cur = if source.page then source.page:get() else nil
	local r = Pages.search_rows(rows, pages, q, { scope = scope, page = if scope == "page" then cur else nil, limit = M.SHOWN, did = source.did })
	local names = {}
	for _, row in rows do
		names[row.id] = row.name
	end
	for _, h in r.hits do
		h.t = h.type
		h.comp = nil
		local other = h.page ~= nil and h.page ~= cur
		h.other = other or nil
		if other or (scope ~= "page" and #pages > 1) then
			h.ctx = h.page_name or (if h.linked then "Library" else nil)
		elseif h.p then
			h.ctx = names[h.p] or Pages.type_label(nil)
		end
		h.name = h.name or h.label
	end
	return r
end

return M
