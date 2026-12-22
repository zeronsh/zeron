--!nonstrict
-- (lane 02, audit 013–015) Pages, document search and stable links over the
-- service: calls `pages`, `page`, `page_view`, `find`, `locate`, `reveal`;
-- events `pages` and `page_reveal`; agent tools `design_pages` and
-- `design_search`. Contract: reports/pages.md.
local Pages = require("../doc_pages")
local PageState = require("../page_state")
local Designs = require("../designs")
local Edit = require("../edit")

local M = { id = "02-pages" }

local function fail(code: string, words: string)
	error(code .. ": " .. words, 0)
end

local function view_of(did: string): any
	local v = Designs.kv_get(PageState.key(did))
	if type(v) ~= "table" then
		v = {}
	end
	if type(v.views) ~= "table" then
		v.views = {}
	end
	return v
end

-- The current page: the stored one while it is still a page, else the first.
function M.current(d: any): string
	local cur = PageState.current[d.did]
	if cur == nil then
		cur = view_of(d.did).current
	end
	if not (type(cur) == "string" and Pages.get(d.doc, cur) and Pages.get(d.doc, cur).id == cur) then
		cur = Pages.first(d.doc)
	end
	PageState.current[d.did] = cur
	return cur
end

function M.summary(d: any): any
	local counts = Pages.counts(d.doc)
	local list = {}
	for _, p in Pages.list(d.doc) do
		table.insert(list, { id = p.id, name = p.name, count = counts[p.id] or 0 })
	end
	return list
end

-- One page change = one undo step. `fn(doc, d)` returns the answer's extras.
local function mutate(env: any, d: any, args: any, by: string, chat: string?): any
	if args.expectedVersion ~= nil and args.expectedVersion ~= d.version then
		return { error = "Design changed. Read pages again and retry.", version = d.version, did = d.did }
	end
	local action = args.action
	local out: any = {}
	local label
	local ok, err = pcall(function()
		local doc = d.doc
		if action == "add" then
			local e = Pages.add(doc, args.name, args.at)
			out.page = e
			label = "Add page"
		elseif action == "rename" then
			local p = Pages.get(doc, args.id)
			if not p then
				fail("bad_params", `no page "{tostring(args.id)}"`)
			end
			out.page = Pages.rename(doc, p.id, args.name)
			label = "Rename page"
		elseif action == "duplicate" then
			local p = Pages.get(doc, args.id)
			if not p then
				fail("bad_params", `no page "{tostring(args.id)}"`)
			end
			local draft = Edit.draft(d)
			local e, made = Pages.duplicate(doc, p.id, function(_old: string): string
				return draft:new_id()
			end)
			out.page, out.ids = e, made
			label = "Duplicate page"
		elseif action == "delete" then
			local p = Pages.get(doc, args.id)
			if not p then
				fail("bad_params", `no page "{tostring(args.id)}"`)
			end
			out.removed = Pages.delete(doc, p.id)
			out.deleted = p.id
			label = "Delete page"
		elseif action == "move" then
			local p = Pages.get(doc, args.id)
			if not p then
				fail("bad_params", `no page "{tostring(args.id)}"`)
			end
			out.page = Pages.move(doc, p.id, tonumber(args.to))
			label = "Move page"
		elseif action == "assign" then
			local p = Pages.get(doc, args.page or args.to)
			if not p then
				fail("bad_params", `no page "{tostring(args.page or args.to)}"`)
			end
			out.moved = Pages.assign(doc, args.ids, p.id)
			out.page = p
			label = if #out.moved == 1 then "Move to page" else `Move {#out.moved} to page`
		else
			fail("bad_params", "action is add, rename, duplicate, delete, move or assign")
		end
	end)
	if not ok then
		Designs.rollback(d)
		local msg = tostring(err)
		if string.sub(msg, 1, 11) ~= "bad_params:" then
			msg = "bad_params: " .. msg
		end
		error(msg, 0)
	end
	local c = Designs.commit(d, label, by, chat)
	env.tell_changed(d, c, by, label, chat)
	-- A deleted current page: the next one in order becomes current.
	if out.deleted and PageState.current[d.did] == out.deleted then
		PageState.current[d.did] = nil
	end
	out.version = d.version
	out.pages = M.summary(d)
	out.current = M.current(d)
	env.emit("pages", { did = d.did, version = d.version, action = action, page = out.page and out.page.id, by = by })
	return out
end
M.mutate = mutate

local function find(d: any, args: any): any
	local scope = if args.scope == "page" then "page" else "document"
	local page = args.page
	if scope == "page" and page == nil then
		page = M.current(d)
	end
	local types = args.types
	if type(types) == "string" then
		types = string.split(types, ",")
	end
	local r = Pages.search(d.doc, args.query, { scope = scope, page = page, types = types, limit = args.limit, offset = args.offset, did = d.did })
	r.did = d.did
	r.version = d.version
	r.current = M.current(d)
	return r
end
M.find = find

local function locate(env: any, args: any): any
	local did, id = args.did, args.id
	if type(args.ref) == "string" then
		local r = Pages.parse_ref(args.ref)
		if not r then
			fail("bad_params", "a ref looks like design:<did>/<page>/<id>")
		end
		did, id = r.did, r.id
		if not id then
			local d = env.held(did)
			local p = r.page and Pages.get(d.doc, r.page)
			return { did = did, page = if p then p.id else nil, ref = args.ref }
		end
	end
	if type(did) ~= "string" or type(id) ~= "string" then
		fail("bad_params", "locate needs did and id, or ref")
	end
	local d = env.held(did)
	local l = Pages.locate(d.doc, id)
	if not l then
		fail("not_found", `no layer "{id}" in {did}`)
	end
	l.did = did
	l.id = id
	l.ref = Pages.ref(did, l.page, id)
	if l.page then
		local p = Pages.get(d.doc, l.page)
		l.page_name = p and p.name
	end
	return l
end
M.locate = locate

local function set_view(d: any, args: any): any
	local v = view_of(d.did)
	local changed = false
	if type(args.page) == "string" then
		local p = Pages.get(d.doc, args.page)
		if not p then
			fail("bad_params", `no page "{args.page}"`)
		end
		local was = v.current
		v.current = p.id
		PageState.current[d.did] = p.id
		changed = was ~= p.id
	end
	local key = if type(args.for_page) == "string" then args.for_page else nil
	if key and (type(args.camera) == "table" or type(args.selection) == "table") then
		local entry = v.views[key] or {}
		local cam = args.camera
		if type(cam) == "table" and type(cam.x) == "number" and type(cam.y) == "number" and type(cam.zoom) == "number"
			and cam.zoom > 0 and math.abs(cam.x) < 1e9 and math.abs(cam.y) < 1e9 then
			entry.camera = { x = cam.x, y = cam.y, zoom = cam.zoom }
		end
		if type(args.selection) == "table" then
			local ids = {}
			for i, id in args.selection do
				if i > 500 then
					break
				end
				if type(id) == "string" then
					table.insert(ids, id)
				end
			end
			entry.selection = ids
		end
		v.views[key] = entry
	end
	-- Views of pages that no longer exist go.
	for pid in v.views do
		local p = Pages.get(d.doc, pid)
		if not p or p.id ~= pid then
			v.views[pid] = nil
		end
	end
	Designs.kv_set(PageState.key(d.did), v)
	return v, changed
end

-- What scene and tree answers carry: the page list, and once the Design
-- has pages each root's page.
function M.fields(d: any): any
	return { pages = M.summary(d), page_of = if d.doc.pages ~= nil then Pages.root_pages(d.doc) else nil }
end

-- service.luau's `scene`, wrapped: its answer gains `pages`, `page_of` and,
-- for an opening load, the page it showed (`page`). The roots of one page
-- are picked inside `scene` itself (p02_pages.py).
function M.scene(scene0: (any) -> any, args: any): any
	local r = scene0(args)
	if type(r) ~= "table" or type(args) ~= "table" or type(args.did) ~= "string" or type(args.node) == "string" then
		return r
	end
	local ok, d = pcall(Designs.get, args.did)
	if not ok then
		return r
	end
	local f = M.fields(d)
	r.pages, r.page_of = f.pages, f.page_of
	if args.page_current == true or type(args.page) == "string" then
		local p = if type(args.page) == "string" then Pages.get(d.doc, args.page) else nil
		r.page = if p and p.id == args.page then p.id else M.current(d)
	end
	return r
end

-- The roots an opening load of `page` shows (and linked ones), in order.
function M.page_ids(d: any, ids: { string }, page: string): ({ string }, { any })
	local of = Pages.root_pages(d.doc)
	local keep = {}
	for _, id in ids do
		if of[id] == nil or of[id] == page then
			table.insert(keep, id)
		end
	end
	local children = {}
	for _, n in d.doc.children do
		if of[n.id] == nil or of[n.id] == page then
			table.insert(children, n)
		end
	end
	return keep, children
end

function M.tree(d: any, r: any): any
	local f = M.fields(d)
	r.pages, r.page_of = f.pages, f.page_of
	-- the window's page too: the tree can answer before the scene does
	if f.pages ~= nil then
		local ok, cur = pcall(M.current, d)
		r.page = if ok then cur else nil
	end
	return r
end

-- FindEmptySpace's room: is root `id` on the page of root `from` (else the
-- window's current page)? Library roots take no room on any page. A Design
-- without pages has one page, so every root counts.
function M.same_page(d: any, id: string, from: string?): boolean
	if d.doc.pages == nil then
		return true
	end
	local pg = Pages.root_pages(d.doc)
	if pg[id] == nil then
		return false
	end
	-- (runs inside zeron.eval: the page agent_env preloaded, never a kv read)
	local want = from and pg[from]
	if not want then
		local cur = PageState.current[d.did]
		local p = cur and Pages.get(d.doc, cur)
		want = if p and p.id == cur then cur else Pages.first(d.doc)
	end
	return pg[id] == want
end

-- design_execute: Pages(), PageOf(id), PageRef(id), AddPage(name),
-- RenamePage(page, name), MoveToPage(ids, page). Changes go into the same
-- undo step as the rest of the snippet.
function M.agent_env(env: any, api: any, draft: any)
	local function doc(): any
		return draft.d.doc
	end
	local function id_of(v: any): string
		if type(v) == "table" and type(v.id) == "string" then
			return v.id
		end
		return tostring(v)
	end
	local function page(key: any): any
		local p = Pages.get(doc(), if type(key) == "table" then key.id else key)
		if not p then
			error(`no page "{tostring(if type(key) == "table" then key.id else key)}" (Pages() lists them)`, 0)
		end
		return p
	end
	-- The window's page, read now (outside zeron.eval): a headless agent
	-- gets the page last shown even when no window has opened it since the
	-- service started, and its new top-level layers land there.
	pcall(M.current, draft.d)
	env.Pages = api("Pages", function(): { any }
		local cur = PageState.current[draft.d.did]
		local cp = cur and Pages.get(doc(), cur)
		if not (cp and cp.id == cur) then
			cur = Pages.first(doc())
		end
		local counts = Pages.counts(doc())
		local out = {}
		for _, p in Pages.list(doc()) do
			table.insert(out, { id = p.id, name = p.name, isActive = p.id == cur, count = counts[p.id] or 0 })
		end
		return out
	end)
	env.PageOf = api("PageOf", function(id: any): string?
		local l = Pages.locate(doc(), id_of(id))
		return l and l.page
	end)
	env.PageRef = api("PageRef", function(id: any): string
		local l = Pages.locate(doc(), id_of(id))
		if not l then
			error(`no node has the id "{id_of(id)}"`, 0)
		end
		return Pages.ref(draft.d.did, l.page, id_of(id))
	end)
	env.AddPage = api("AddPage", function(name: any): string
		return Pages.add(doc(), name).id
	end)
	env.RenamePage = api("RenamePage", function(key: any, name: any)
		Pages.rename(doc(), page(key).id, name)
	end)
	env.MoveToPage = api("MoveToPage", function(ids: any, key: any)
		local list = {}
		for _, v in (if type(ids) == "table" and ids.id == nil then ids else { ids }) do
			table.insert(list, id_of(v))
		end
		return Pages.assign(doc(), list, page(key).id)
	end)
end

function M.install(env: any)
	local serve, held, emit, zeron = env.serve, env.held, env.emit, env.zeron
	local function did_of(args: any): string
		if type(args.did) ~= "string" then
			fail("bad_params", "needs a did")
		end
		return args.did
	end

	serve("pages", function(args)
		local d = held(did_of(args))
		return { did = d.did, version = d.version, pages = M.summary(d), current = M.current(d), refs = Pages.refs(d.doc) }
	end, true)

	serve("page", function(args)
		local d = held(did_of(args))
		return mutate(env, d, args, "person", args.chat)
	end)

	serve("page_view", function(args)
		local d = held(did_of(args))
		if args.page == nil and args.camera == nil and args.selection == nil then
			local v = view_of(d.did)
			return { current = M.current(d), views = v.views }
		end
		local v, changed = set_view(d, args)
		if changed then
			emit("page_view", { did = d.did, current = v.current, chat = args.chat })
		end
		return { current = M.current(d), views = v.views }
	end, true)

	-- Every Component of the document, on any page (lane 14's Components
	-- list): { did, version, components = Pages.components }, optionally
	-- narrowed by query (name words), page (id/name) or linked = false.
	serve("components_doc", function(args)
		local d = held(did_of(args))
		local all = Pages.components(d.doc, d.did)
		local q = if type(args.query) == "string" then string.lower(args.query) else ""
		local page = nil
		if args.page ~= nil then
			local p = Pages.get(d.doc, args.page)
			if not p then
				fail("bad_params", `no page "{tostring(args.page)}"`)
			end
			page = p.id
		end
		local out = {}
		for _, c in all do
			local name = string.lower(c.name or "")
			if (q == "" or string.find(name, q, 1, true) or string.lower(c.id) == q)
				and (page == nil or c.page == page)
				and not (args.linked == false and c.linked) then
				table.insert(out, c)
			end
		end
		return { did = d.did, version = d.version, current = M.current(d), total = #all, components = out }
	end, true)

	serve("find", function(args)
		return find(held(did_of(args)), args)
	end, true)

	serve("locate", function(args)
		return locate(env, args)
	end, true)

	serve("reveal", function(args)
		local l = locate(env, args)
		emit("page_reveal", { did = l.did, page = l.page, id = l.id, chat = args.chat })
		return l
	end, true)

	-- ── agents ──────────────────────────────────────────────────────────
	local function front(chat: string?): string?
		local tabs = if chat then Designs.kv_get("tabs:" .. chat) else nil
		if type(tabs) == "table" and type(tabs[1]) == "string" then
			return tabs[1]
		end
		local list = Designs.list()
		return list[1] and list[1].did
	end
	local function design_for(args: any, chat: string?): any
		local did = args.did
		if did == nil then
			-- a design: link names its Design
			local r = Pages.parse_ref(args.ref) or Pages.parse_ref(args.query)
			did = r and r.did
		end
		did = did or front(chat)
		if type(did) ~= "string" or not Designs.exists(did) then
			return nil
		end
		return held(did)
	end

	zeron.tool({
		name = "design_pages",
		run = function(args: any, call: any): any
			args = if type(args) == "table" then args else {}
			local chat = call and call.chat
			local d = design_for(args, chat)
			if not d then
				return { error = "Design not found: pass did (see design_state)" }
			end
			if args.action == nil or args.action == "list" then
				return { did = d.did, version = d.version, pages = M.summary(d), current = M.current(d),
					crossPageRefs = Pages.refs(d.doc), ref = Pages.ref(d.did, M.current(d)) }
			end
			if args.action == "switch" or args.action == "reveal" then
				local p = Pages.get(d.doc, args.id or args.page)
				if not p then
					return { error = `no page "{tostring(args.id or args.page)}"` }
				end
				set_view(d, { page = p.id })
				emit("page_view", { did = d.did, current = p.id, chat = chat })
				return { did = d.did, current = p.id, pages = M.summary(d) }
			end
			local ok, res = pcall(env.exclusive, d.did, function()
				return mutate(env, d, args, "agent", chat)
			end)
			if not ok then
				return { error = (string.gsub(tostring(res), "^bad_params: ", "")), version = d.version }
			end
			return res
		end,
	})

	zeron.tool({
		name = "design_search",
		run = function(args: any, call: any): any
			args = if type(args) == "table" then args else {}
			local d = design_for(args, call and call.chat)
			if not d then
				return { error = "Design not found: pass did (see design_state)" }
			end
			if type(args.query) ~= "string" and type(args.ref) == "string" then
				args.query = args.ref
			end
			if type(args.query) ~= "string" then
				return { error = "design_search needs a query" }
			end
			local r = find(d, args)
			if args.reveal == true and r.hits[1] then
				local h = r.hits[1]
				if h.page then
					set_view(d, { page = h.page })
				end
				emit("page_reveal", { did = d.did, page = h.page, id = h.id, chat = call and call.chat })
				r.revealed = h.id
			end
			return r
		end,
	})
end

return M
