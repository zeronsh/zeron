--!strict
-- Capabilities (/capabilities, under the Control room in the sidebar): what
-- chats and bots can reach, in what state, and on which machine, on one page.
-- Three tabs (Connectors, Skills, Plugins), each a list across the page; a
-- row opens its own page within Capabilities (/capabilities/<tab>/<id>), and
-- back finds the list as it was left. A filter by machine at the head when the
-- account has more than one. It reads what Settings already keeps
-- (account/mcp, screens/plugins/state, the composer's skills) and reuses
-- Settings' flows.

local ds = require("@ds")
local route = require("@app/screens/shell/route")
local parts = require("@app/screens/capabilities/parts")
local machines = require("@app/screens/capabilities/machines")
local connectors = require("@app/screens/capabilities/connectors")
local skills = require("@app/screens/capabilities/skills")
local plugins = require("@app/screens/capabilities/plugins")

local M = {}

M.TABS = { "connectors", "skills", "plugins" }
M.tab = ui.persist("capabilities_tab", "connectors")

function M.show_tab(tab: string)
	if table.find(M.TABS, tab) then
		M.tab:set(tab)
	end
end

-- The head: its name and what it's for, then the tabs with their counts, the
-- machine filter (more than one machine) and the tab's add action at the end.
local ADD: { [string]: { label: string, run: () -> () } } = {
	connectors = { label = "capabilities.add.connector", run = connectors.add },
	plugins = { label = "capabilities.add.plugin", run = plugins.add },
}

local function add_action(): Node
	return ui.switch(function(): string
		local tab = M.tab:get()
		return if ADD[tab] then tab else "none"
	end, {
		none = function(): Node
			return ui.div {}
		end,
		connectors = function(): Node
			return ds.Button {
				size = "sm",
				tone = "secondary",
				class = "capabilities-add",
				on_click = ADD.connectors.run,
				ui.t(ADD.connectors.label),
			}
		end,
		plugins = function(): Node
			return ds.Button {
				size = "sm",
				tone = "secondary",
				class = "capabilities-add",
				on_click = ADD.plugins.run,
				ui.t(ADD.plugins.label),
			}
		end,
	})
end

local function head(): Node
	return ui.column {
		id = "capabilities-head",
		w_full = true,
		gap = "$space.4",
		ui.column {
			w_full = true,
			gap = "$space.1",
			ds.Text { ui.t("capabilities.title"), style = "heading", heading = 1 },
			ds.Text { ui.t("capabilities.subtitle"), style = "caption", tone = "secondary", wrap = true },
		},
		ui.column {
			id = "capabilities-tabs",
			w_full = true,
			ds.Tabs {
				value = M.tab,
				label = ui.t("capabilities.tabs.label") :: any,
				options = {
					{
						value = "connectors",
						label = ui.t("capabilities.tabs.connectors") :: any,
						count = connectors.count,
					},
					{ value = "skills", label = ui.t("capabilities.tabs.skills") :: any, count = skills.count },
					{ value = "plugins", label = ui.t("capabilities.tabs.plugins") :: any, count = plugins.count },
				},
				trail = ui.row {
					gap = "$space.2",
					items = "center",
					ui.show(machines.several, function(): Node
						return ui.div {
							id = "capabilities-machine",
							ds.Select {
								value = machines.filter,
								name = ui.t("capabilities.where.filter"),
								size = "sm",
								options = machines.options :: any,
							},
						}
					end),
					add_action(),
				},
			},
		},
	}
end

local MODULES: { [string]: any } = { connectors = connectors, skills = skills, plugins = plugins }

-- The item open, if one is: its tab and its id, from the route.
local function opened(): (string?, string?)
	local c = route.current:get()
	if c.name == "capabilities" and c.item and MODULES[c.page or ""] then
		return c.page, c.item
	end
	return nil, nil
end

local function list_view(): Node
	return ui.column {
		w_full = true,
		h_full = true,
		min_h = 0,
		gap = "$space.6",
		head(),
		ui.column {
			id = "capabilities-body",
			w_full = true,
			grow = 1,
			min_h = 0,
			ui.switch(function(): string
				local tab = M.tab:get()
				return if table.find(M.TABS, tab) then tab else "connectors"
			end, {
				connectors = connectors.List,
				skills = skills.List,
				plugins = plugins.List,
			}),
		},
	}
end

-- An item's page; if it's gone (removed, or not on the machine listed), says
-- so, with the way back.
local function item_view(key: string): Node
	local tab, id = string.match(key, "^([^|]+)|(.*)$")
	local m = MODULES[tab or ""]
	local body: Node? = if m then m.Detail(id) else nil
	return parts.Page {
		name = "capability-page",
		back = ui.t(`capabilities.tabs.{tab}`),
		on_back = function()
			if tab and M.tab:peek() ~= tab then
				M.tab:set(tab)
			end
			route.capabilities_back()
		end,
		body or parts.Nothing {
			icon = "magic-stick",
			title = ui.t("capabilities.gone"),
			body = ui.t("capabilities.gone_body"),
		},
	}
end

M.Page = ui.component(function(): Node
	-- Opened from a link, a relaunch or the history: its tab is the one the
	-- list comes back on.
	ui.effect(function()
		local tab = opened()
		if tab and M.tab:peek() ~= tab then
			M.tab:set(tab)
		end
	end)
	local mounted: { Node } = {}
	for _, m in { connectors, skills, plugins } do
		for _, n in m.Mount() do
			table.insert(mounted, n)
		end
	end
	return ui.column {
		id = "capabilities",
		w_full = true,
		h_full = true,
		min_h = 0,
		px = "$space.6",
		pt = "$space.4",
		ui.presence(function(): string
			local tab, id = opened()
			if not tab then
				return "list"
			end
			-- (Built again once the item turns up: skills come in after the page.)
			local m = MODULES[tab :: string]
			local there = m.Detail ~= nil and m.Exists(id)
			return `{tab}|{id}|{if there then "1" else "0"}`
		end, function(key: string): Node
			if key == "list" then
				return list_view()
			end
			return item_view((string.match(key, "^(.*)|[01]$")) :: string)
		end, { w_full = true, grow = 1, min_h = 0 }),
		table.unpack(mounted),
	}
end)

return M
