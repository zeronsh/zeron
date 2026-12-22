--!nonstrict
-- (lane 02) A Design tab's pages, inside its service source
-- (service_source.luau): the page list, the current page, and the filter
-- that keeps only the current page's roots in the Canvas and the layer
-- tree. Scene answers carry `pages` and, once the Design has pages,
-- `page_of` ({ [root] = page }); a root missing from page_of (a linked
-- library) belongs to every page. A Design without pages is never filtered.
local ui = require("./pointer").ui

local M = {}

local function same_pages(a: { any }, b: { any }): boolean
	if #a ~= #b then
		return false
	end
	for i, p in a do
		local q = b[i]
		if p.id ~= q.id or p.name ~= q.name or (p.count or 0) ~= (q.count or 0) then
			return false
		end
	end
	return true
end

function M.new(did: string): any
	local self: any = {}
	local pages = ui.state(`design.{did}.pages`, {} :: { any })
	pages:set({})
	local page = ui.state(`design.{did}.page`, nil :: string?)
	page:set(nil)
	-- { page, id, n }: a reveal asked for by the service (agent, Find link)
	local reveal = ui.state(`design.{did}.page_reveal`, nil :: any)
	reveal:set(nil)
	local page_of: { [string]: string }? = nil
	local full_order: { string } = {}
	local tree_all: { any } = {}
	local tree_rev = ui.state(`design.{did}.tree_all_rev`, 0)
	tree_rev:set(0)
	local tree_state: any = nil
	self.pages, self.page, self.reveal = pages, page, reveal
	-- Every Component of the document, on any page (components_doc); fetched
	-- once someone asks, then again whenever the Design's version moves.
	local comps = ui.state(`design.{did}.components_all`, nil :: { any }?)
	comps:set(nil)
	local comps_wanted, comps_version, comps_busy, comps_again = false, nil :: number?, false, false
	local svc: any = nil
	local function fetch_components()
		if not svc then
			return
		end
		if comps_busy then
			comps_again = true
			return
		end
		comps_busy = true
		svc:call("components_doc", { did = did }):after(function(r: any)
			comps_busy = false
			if type(r) == "table" and type(r.components) == "table" then
				comps_version = r.version
				comps:set(r.components)
			end
			if comps_again then
				comps_again = false
				fetch_components()
			end
		end, function(err: any)
			comps_busy = false
			print("components_doc: " .. tostring(err))
		end)
	end
	local function components_moved(version: any)
		if comps_wanted and (version == nil or version ~= comps_version) then
			fetch_components()
		end
	end
	function self.components(): { any }
		if not comps_wanted then
			comps_wanted = true
			fetch_components()
		end
		return comps:get() or {}
	end
	function self.components_loaded(): boolean
		return comps:get() ~= nil
	end

	local function on_page(id: string): boolean
		if not page_of then
			return true
		end
		local p = page_of[id]
		return p == nil or p == page:peek()
	end
	self.on_page = on_page

	function self.page_of(id: string): string?
		return page_of and page_of[id]
	end
	function self.paged(): boolean
		return page_of ~= nil
	end
	function self.full_order(): { string }
		return full_order
	end

	-- `guessed`: the page shown is the first one only because no answer has
	-- named the window's page yet (the layer tree can answer before the scene).
	local guessed = false
	local function adopt(list: any, current: string?)
		if type(list) ~= "table" or #list == 0 then
			list = { { id = "page", name = "Page 1", count = 0 } }
		end
		if not same_pages(pages:peek(), list) then
			pages:set(list)
		end
		local cur = current or page:peek()
		local ok = false
		for _, p in list do
			if p.id == cur then
				ok = true
				break
			end
		end
		if ok and current then
			guessed = false
		elseif not ok then
			guessed = page:peek() == nil or guessed
			cur = list[1].id
		end
		if page:peek() ~= cur then
			page:set(cur)
		end
	end

	local function filter_list(ids: any): any
		if type(ids) ~= "table" or not page_of then
			return ids
		end
		local out = {}
		for _, id in ids do
			if on_page(id) then
				table.insert(out, id)
			end
		end
		return out
	end

	local function filter_tree(): { any }
		if not page_of then
			return tree_all
		end
		local out, keep = {}, true
		for _, n in tree_all do
			if (n.d or 0) == 0 then
				keep = on_page(n.id)
			end
			if keep then
				table.insert(out, n)
			end
		end
		return out
	end

	-- A scene answer, with only the current page's roots in its order.
	function self.filter(reply: any, initial: boolean?): any
		if type(reply) ~= "table" then
			return reply
		end
		if reply.pages ~= nil then
			local was, before = page_of, page:peek()
			page_of = if type(reply.page_of) == "table" then reply.page_of else nil
			local named = type(reply.page) == "string" and (before == nil or (initial and guessed))
			adopt(reply.pages, if named then reply.page else nil)
			local moved = not initial and before ~= nil and page:peek() ~= before
			if ((was == nil) ~= (page_of == nil) or page:peek() ~= before) and tree_state then
				tree_state:set(filter_tree())
			end
			if moved and self.reload then
				-- (the page shown went away: load the one that replaced it)
				ui.after(0, self.reload)
			end
		end
		if type(reply.order) == "table" then
			full_order = reply.order
		end
		if type(reply.version) == "number" then
			components_moved(reply.version)
		end
		if not page_of then
			return reply
		end
		local r = table.clone(reply)
		r.order = filter_list(reply.order)
		r.more = filter_list(reply.more)
		if type(r.more) == "table" and #r.more == 0 then
			r.more = nil
		end
		if type(reply.overview) == "table" then
			local ov = {}
			for _, p in reply.overview do
				if on_page(p[1]) then
					table.insert(ov, p)
				end
			end
			r.overview = ov
		end
		return r
	end

	-- What a `scene` opening load asks for.
	function self.args(args: any): any
		local cur = page:peek()
		if cur then
			args.page = cur
		else
			args.page_current = true
		end
		return args
	end

	-- The layer tree: kept whole for Find over the document; the Layers panel
	-- gets the current page's part.
	function self.tree(r: any): { any }
		tree_all = if type(r) == "table" and type(r.nodes) == "table" then r.nodes else {}
		if type(r) == "table" and r.pages ~= nil then
			page_of = if type(r.page_of) == "table" then r.page_of else nil
			adopt(r.pages, if type(r.page) == "string" and (page:peek() == nil or guessed) then r.page else nil)
		end
		tree_rev:set(tree_rev:peek() + 1)
		return filter_tree()
	end
	function self.tree_all(): { any }
		local _ = tree_rev:get()
		return tree_all
	end
	function self.attach_tree(t: any)
		tree_state = t
	end

	-- Another page: the roots and the layer tree follow; the caller (page_nav)
	-- keeps the camera and selection per page.
	function self.set(id: string): boolean
		local found = false
		for _, p in pages:peek() do
			if p.id == id then
				found = true
				break
			end
		end
		if not found or page:peek() == id then
			return false
		end
		page:set(id)
		guessed = false
		if tree_state then
			tree_state:set(filter_tree())
		end
		if self.reload then
			self.reload()
		end
		return true
	end

	function self.attach(source: any, service: any, offs: { () -> () })
		source.pages = pages
		source.page = page
		source.page_reveal = reveal
		source.page_source = self
		source.tree_all = self.tree_all
		svc = service
		source.components_all = self.components
		source.components_loaded = self.components_loaded
		-- Roots on any page, laid out as `scene` gives them (Component cards
		-- for pages not shown): done(roots or nil).
		source.component_roots = function(ids: { string }, done: (roots: { any }?) -> ())
			service:call("scene", { did = did, roots = ids, max_bytes = 50000000 }):after(function(r: any)
				done(if type(r) == "table" and type(r.roots) == "table" then r.roots else nil)
			end, function(err: any)
				print("component_roots: " .. tostring(err))
				done(nil)
			end)
		end
		source.call = function(name: string, args: any): any
			args = table.clone(args or {})
			args.did = did
			return service:call(name, args)
		end
		local n = 0
		table.insert(offs, service:on("pages", function(e: any)
			if type(e) ~= "table" or e.did ~= did then
				return
			end
			service:call("pages", { did = did }):after(function(r: any)
				if type(r) == "table" then
					adopt(r.pages, if type(r.current) == "string" and (page:peek() == nil or guessed) then r.current else nil)
					components_moved(r.version)
				end
			end, function() end)
		end))
		table.insert(offs, service:on("page_view", function(e: any)
			if type(e) == "table" and e.did == did and type(e.current) == "string" and e.chat ~= nil then
				-- an agent switched pages for its chat: follow it
				n += 1
				reveal:set({ page = e.current, n = n })
			end
		end))
		table.insert(offs, service:on("page_reveal", function(e: any)
			if type(e) == "table" and e.did == did then
				n += 1
				reveal:set({ page = e.page, id = e.id, n = n })
			end
		end))
	end

	return self
end

return M
