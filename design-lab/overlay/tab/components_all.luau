--!nonstrict
-- (lane 14) The Components tab over the whole Design. The canvas loads only
-- the open page's roots (lane 02), so Components on other pages come from
-- the service's `component_list` (drawn there, cached per version). Linked
-- library roots are left out: they are the Libraries tab's. A card on
-- another page shows its page's name, and a click goes there (lane 02's
-- `page_nav.reveal`) before it selects the Component. Lane 02's
-- `source.components_all()` is the list when present; this lane's call only
-- adds the drawings.
local ui = require("./pointer").ui
local Look = require("./look")

local M = {}

local function paged(source: any): boolean
	local ps = source.page_source
	return ps ~= nil and type(ps.paged) == "function" and ps.paged()
end

local function state(source: any): any
	if not source.comp_away then
		source.comp_away = ui.state(`design.{source.lib_did or source.did or "?"}.comp_away`, {} :: { any })
		source.comp_away:set({})
	end
	return source.comp_away
end

local function page_names(source: any): ({ [string]: string }, number)
	local out, n = {}, 0
	local list = if source.pages then source.pages:get() else {}
	for _, p in list or {} do
		if type(p) == "table" and type(p.id) == "string" then
			out[p.id] = p.name or p.id
			n += 1
		end
	end
	return out, n
end

-- Keeps the other pages' list fresh while the Components tab is open.
function M.watch(source: any)
	local away = state(source)
	local busy, again = false, false
	local function fetch()
		if not source.lib_call or not paged(source) then
			if #away:peek() > 0 then
				away:set({})
			end
			return
		end
		if busy then
			again = true
			return
		end
		busy = true
		local skip = {}
		for _, r in source.roots:peek() or {} do
			for _, it in r.nodes or {} do
				if it.comp then
					table.insert(skip, it.id)
				end
			end
		end
		source.lib_call("component_list", { skip = skip }, function(res: any)
			busy = false
			if type(res) == "table" and type(res.components) == "table" then
				away:set(res.components)
			end
			if again then
				again = false
				fetch()
			end
		end, function()
			busy = false
		end)
	end
	local pending = false
	ui.effect(function()
		local _ = if source.lib_tick then source.lib_tick:get() else nil
		local _p = if source.page then source.page:get() else nil
		local _r = source.roots:get()
		if pending then
			return
		end
		pending = true
		ui.after(250, function()
			pending = false
			fetch()
		end)
	end)
end

-- The tab's list: the loaded Components (`out`, from source.roots), then
-- those the window hasn't loaded. Every card gets its page's name once the
-- Design has more than one page.
function M.extend(source: any, out: { any }): { any }
	local away = if source.comp_away then source.comp_away:get() else {}
	if not paged(source) then
		return out
	end
	local names, n = page_names(source)
	local current = if source.page then source.page:get() else nil
	local have = {}
	for _, c in out do
		have[c.id] = true
		if n > 1 and c.root and source.page_source.page_of then
			local p = source.page_source.page_of(c.root.id)
			c.page_name = p and names[p]
		end
	end
	-- (lane 02's document-wide list leads when it is there; drawings come
	-- from component_list either way)
	local drawn = {}
	for _, c in away do
		if type(c) == "table" and type(c.id) == "string" then
			drawn[c.id] = c
		end
	end
	local lead = nil
	if type(source.components_all) == "function" then
		local ok, l = pcall(source.components_all)
		if ok and type(l) == "table" and (type(source.components_loaded) ~= "function" or source.components_loaded()) then
			lead = {}
			for _, c in l do
				if type(c) == "table" and type(c.id) == "string" and not c.linked then
					local d = drawn[c.id]
					table.insert(lead, { id = c.id, name = c.name, root = c.root, page = c.page, page_name = c.page_name,
						nodes = d and d.nodes, box = d and d.box })
				end
			end
		end
	end
	for _, c in lead or away do
		if type(c) == "table" and type(c.id) == "string" and not have[c.id] then
			have[c.id] = true
			table.insert(out, {
				id = c.id,
				name = c.name,
				root = { id = c.root, nodes = c.nodes or {} },
				it = { id = c.id, comp = true, box = c.box or { x = 0, y = 0, w = 1, h = 1 } },
				away = c.page ~= nil and c.page ~= current,
				page = c.page,
				page_name = if n > 1 and c.page then names[c.page] or c.page_name else nil,
			})
		end
	end
	return out
end

-- A card's name and, under it, its page's name.
function M.label(L: any, c: any): Node
	return ui.column {
		w_full = true,
		min_w = 0,
		gap = 2,
		ui.text { c.name or "Component", text_size = 12, color = L.fg, font = Look.UI, truncate = true, min_w = 0 },
		ui.text { c.page_name, text_size = 11, color = L.faint, font = Look.UI, truncate = true, min_w = 0 },
	}
end

-- A click on a card from another page: lane 02's page_nav opens that page
-- in this window and selects it; without pages, the plain selection.
function M.reveal(source: any, c: any, api: () -> any)
	local ok, Nav = pcall(function()
		return require("./page_nav")
	end)
	if ok and type(Nav) == "table" and type(Nav.reveal) == "function" then
		Nav.reveal(source, api, c.id, true)
		return
	end
	if ok and type(Nav) == "table" and type(Nav.switch) == "function" and c.page and source.page and c.page ~= source.page:peek() then
		Nav.switch(source, api, c.page, { reveal = c.id, push = true })
		return
	end
	source.selection:set({ c.id })
	local a = api()
	if a and a.zoom_to_selection then
		a.zoom_to_selection()
	end
end

return M
