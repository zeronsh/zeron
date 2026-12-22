--!nonstrict
-- (lane 02, audit 013–015) Pages in the command palette, the right-click
-- menu and the keyboard: add, duplicate, rename, delete, go to, next and
-- previous page, move the selected Screens to another page, copy page and
-- layer ids and design:… links. Alt+PageUp / Alt+PageDown change pages.
local Nav = require("../page_nav")

local M = { id = "02-pages" }

local function pages_of(ctx: any): { any }
	return if ctx.source.pages then ctx.source.pages:peek() else {}
end

local function current(ctx: any): any
	local cur = ctx.source.page and ctx.source.page:peek()
	for _, p in pages_of(ctx) do
		if p.id == cur then
			return p
		end
	end
	return pages_of(ctx)[1]
end

-- The selection when every layer is a top-level one (a Screen).
local function roots_selected(ctx: any, ids: { string }): { string }?
	local api = ctx.api()
	local ix = api and api.index and api.index:peek()
	if not ix or #ids == 0 then
		return nil
	end
	for _, id in ids do
		local n = ix.by[id]
		if not n or (n.parent ~= nil and n.parent ~= "") then
			return nil
		end
	end
	return ids
end

local function move_to(ctx: any, ids: { string }, page: any)
	Nav.edit(ctx.source, { action = "assign", ids = ids, page = page.id }, function(r: any)
		local n = if r.moved then #r.moved else 0
		ctx.source.selection:set({})
		if ctx.source.select then
			ctx.source.select({})
		end
		Nav.toast(if n == 1 then `Moved to {page.name}` else `{n} layers moved to {page.name}`)
	end)
end

function M.actions(ctx: any, add: any)
	local src = ctx.source
	if not src.pages then
		return
	end
	local api = ctx.api
	local cur = current(ctx)
	local list = pages_of(ctx)
	add({ section = "Pages", label = "Add page", icon = "plus", run = function() Nav.add(src, api) end })
	if cur then
		add({ section = "Pages", label = "Duplicate page", icon = "copy", run = function() Nav.duplicate(src, api, cur.id) end })
		add({ section = "Pages", label = "Rename page", icon = "pencil", run = function() Nav.renaming(src):set(cur.id) end })
		add({ section = "Pages", label = "Delete page", icon = "trash",
			why = function() return if #pages_of(ctx) <= 1 then "A design keeps at least one page" else nil end,
			run = function() Nav.delete(src, api, cur.id) end })
		add({ section = "Pages", label = "Copy page ID", icon = "hash", run = function() Nav.copy(cur.id, "Page ID") end })
		add({ section = "Pages", label = "Copy link to page", icon = "link", run = function() Nav.copy(Nav.link(src, cur.id), "Page link") end })
	end
	add({ section = "Pages", label = "Next page", icon = "chevRight", keys = { "Alt", "PageDown" },
		why = function() return if #pages_of(ctx) < 2 then "Only one page" else nil end,
		run = function() Nav.step(src, api, 1) end })
	add({ section = "Pages", label = "Previous page", icon = "chevLeft", keys = { "Alt", "PageUp" },
		why = function() return if #pages_of(ctx) < 2 then "Only one page" else nil end,
		run = function() Nav.step(src, api, -1) end })
	for _, p in list do
		if not cur or p.id ~= cur.id then
			add({ section = "Pages", label = `Go to page {p.name}`, icon = "arrowRight", run = function() Nav.switch(src, api, p.id) end })
		end
	end
	local sel = ctx.selection()
	if #sel > 0 then
		add({ section = "Pages", label = if #sel == 1 then "Copy link to layer" else "Copy links to layers", icon = "link", run = function()
			local links = {}
			for _, id in ctx.selection() do
				local pg = src.page_source and src.page_source.page_of(id) or (if cur then cur.id else nil)
				table.insert(links, Nav.link(src, pg or (cur and cur.id), id))
			end
			Nav.copy(table.concat(links, "\n"), if #links == 1 then "Layer link" else "Layer links")
		end })
		add({ section = "Pages", label = if #sel == 1 then "Copy layer ID" else "Copy layer IDs", icon = "hash", run = function()
			Nav.copy(table.concat(ctx.selection(), "\n"), "Layer ID")
		end })
		local roots = roots_selected(ctx, sel)
		if roots then
			for _, p in list do
				if not cur or p.id ~= cur.id then
					add({ section = "Pages", label = `Move to page {p.name}`, icon = "swap", run = function() move_to(ctx, roots, p) end })
				end
			end
		end
	end
end

function M.context_menu(ctx: any, ids: { string }, add: any, sep: any)
	local src = ctx.source
	if not src.pages then
		return
	end
	local cur = current(ctx)
	if #ids == 0 then
		add("Add page", nil, function() Nav.add(src, ctx.api) end)
		if cur then
			add("Copy page ID", nil, function() Nav.copy(cur.id, "Page ID") end)
		end
		return
	end
	add(if #ids == 1 then "Copy link to layer" else "Copy links to layers", nil, function()
		local links = {}
		for _, id in ids do
			local pg = src.page_source and src.page_source.page_of(id)
			table.insert(links, Nav.link(src, pg or (cur and cur.id), id))
		end
		Nav.copy(table.concat(links, "\n"), if #links == 1 then "Layer link" else "Layer links")
	end)
	local roots = roots_selected(ctx, ids)
	local others = {}
	for _, p in pages_of(ctx) do
		if not cur or p.id ~= cur.id then
			table.insert(others, p)
		end
	end
	if roots and #others > 0 then
		sep()
		for i, p in others do
			if i > 8 then
				break
			end
			add(`Move to {p.name}`, nil, function() move_to(ctx, roots, p) end)
		end
	end
end

function M.key(ctx: any, k: any): boolean
	if k.editing or not ctx.source.pages then
		return false
	end
	if k.alt and not k.cmd and not k.shift and (k.key == "PageDown" or k.key == "PageUp") then
		Nav.step(ctx.source, ctx.api, if k.key == "PageDown" then 1 else -1)
		return true
	end
	return false
end

return M
