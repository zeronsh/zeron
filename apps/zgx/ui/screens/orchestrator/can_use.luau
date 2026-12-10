--!strict
-- A bot's Can use tab: what it may reach, the account's defaults narrowed
-- by its own (account/bots_grants). Each connector at its level (Off,
-- Reads, Asks you, Allowed), "Changed" where the bot's own differs from the
-- account's; one this bot's machine doesn't have greyed, saying where it is;
-- "Approval not enforced" where the engine says Asks you can't be held for
-- it. A row opens the connector's levels here (screens/orchestrator/
-- grant_editor: its level, each tool's), with the way back; its page in
-- Capabilities is one link away. Then its skills (every one on its machine,
-- or only these) and which bots it may message (every one, only these,
-- none). Every change is the bot's own grants, whole (`setGrants`).
--
--   CanUse { of = fn -> bot id }

local ds = require("@ds")
local locale = require("@ds/locale")
local mcp = require("@account/mcp")
local sessions = require("@account/sessions")
local rows = require("@account/rows")
local orchestration = require("@account/orchestration")
local grants = require("@account/bots_grants")
local words = require("@app/screens/orchestrator/bot_words")
local route = require("@app/screens/shell/route")
local Levels = require("@app/screens/orchestrator/grant_editor")
local toast = require("@ds/toast")

local M = {}

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

-- The device a bot's chat lives on.
function M.host_of(id: string?): string?
	for _, c in sessions.now:get().chats or {} do
		if c.id == id then
			return c.device
		end
	end
	return nil
end

local function device_name(id: string?): string
	for _, d in sessions.now:get().devices or {} do
		if d.id == id then
			return d.name
		end
	end
	return id or ""
end

-- Whether a connector is on a machine: one in the vault follows the account;
-- one this engine keeps (`local`) is this machine's alone.
function M.on_machine(server: any, device: string?): boolean
	if server.storage == "vault" or device == nil then
		return true
	end
	return device == sessions.now:get().here
end

-- A bot's effective grants (tracked).
function M.effective(id: string?): any
	local o = rows.orchestrator(id)
	return grants.effective(orchestration.defaults(), o and o.grants)
end

-- What a connector's row says under its name.
function M.detail(id: string?, server: any): string
	local parts: { string } = {}
	local host = M.host_of(id)
	if not M.on_machine(server, host) then
		table.insert(parts, s("bots.can_use.not_on", { machine = device_name(host) }))
	end
	local o = rows.orchestrator(id)
	if o and grants.changed(orchestration.defaults(), o.grants, server.id) then
		table.insert(parts, s("bots.can_use.changed"))
	end
	if grants.enforced(o, server.id) == false and grants.connector_level(M.effective(id), server.id) == "ask" then
		table.insert(parts, s("bots.can_use.not_enforced"))
	end
	return table.concat(parts, " · ")
end

-- The names of what it may use (not Off), for its page's head.
function M.names(id: string?): { string }
	local eff = M.effective(id)
	local out: { string } = {}
	for _, server in mcp.now:get().servers or {} do
		if server.enabled ~= false and grants.connector_level(eff, server.id) ~= "off" then
			table.insert(out, server.name)
		end
	end
	return out
end

-- A bot's own grants, changed: sent whole.
local function save(id: string?, g: any)
	if not id then
		return
	end
	orchestration.set_grants(id, g):after(function() end, function()
		toast.show { title = s("bots.grants.failed"), tone = "danger" }
	end)
end

local function own(id: string?): any
	local o = rows.orchestrator(id)
	return (o and o.grants) or {}
end

-- Which bots it may message: every one, only these, or none.
local function Messages(props: { of: () -> string? }): Node
	local kind = ui.use_state("all")
	ui.effect(function()
		local m = own(props.of()).message
		local k = if type(m) == "table" then (m.kind or "all") else "all"
		if kind:peek() ~= k then
			kind:set(k)
		end
	end)
	local function chosen(): { string }
		local m = own(props.of()).message
		return if type(m) == "table" and m.kind == "bots" then (m.bots or {}) else {}
	end
	local function write(k: string, list: { string })
		local g = table.clone(own(props.of()))
		g.message = if k == "bots" then { kind = "bots", bots = list } else { kind = k }
		save(props.of(), g)
	end
	local others = ui.computed(function(): { any }
		local out: { any } = {}
		for _, o in (orchestration.now:get() or {}).orchestrators or {} do
			if o.kind == "standard" and not o.archived and o.id ~= props.of() then
				table.insert(out, o)
			end
		end
		return out
	end)
	return ui.column {
		id = "bot-can-message",
		w_full = true,
		gap = "$space.3",
		ds.RadioGroup {
			value = kind,
			label = ui.t("bots.can_use.message") :: any,
			options = {
				{ value = "all", label = ui.t("bots.can_use.message_all") :: any },
				{ value = "bots", label = ui.t("bots.grants.message_these") :: any },
				{ value = "none", label = ui.t("bots.can_use.message_none") :: any },
			},
			on_change = function(v: any)
				write(v, chosen())
			end,
		},
		ui.show(function(): boolean
			return kind:get() == "bots"
		end, ui.column {
			w_full = true,
			gap = "$space.2",
			pl = "$space.5",
			ui.each(others, function(o: any): Node
				return ds.Checkbox {
					label = o.name,
					value = function(): boolean
						return table.find(chosen(), o.id) ~= nil
					end,
					on_change = function(on: boolean)
						local list = table.clone(chosen())
						local at = table.find(list, o.id)
						if on and not at then
							table.insert(list, o.id)
						elseif not on and at then
							table.remove(list, at)
						end
						write("bots", list)
					end,
				}
			end, { key = function(o: any): string
				return o.id
			end }),
		}),
	}
end

-- Its skills: every one on its machine, or only these (by name).
local function Skills(props: { of: () -> string? }): Node
	local some = ui.use_state(false)
	local names = ui.use_state("")
	ui.effect(function()
		local list = own(props.of()).skills
		local now = type(list) == "table"
		if some:peek() ~= now then
			some:set(now)
		end
		local text = if now then table.concat(list, ", ") else ""
		if names:peek() ~= text then
			names:set(text)
		end
	end)
	local function write(on: boolean, text: string)
		local g = table.clone(own(props.of()))
		if on then
			local list: { string } = {}
			for n in string.gmatch(text, "[^,%s]+") do
				table.insert(list, n)
			end
			g.skills = list
		else
			g.skills = nil
		end
		save(props.of(), g)
	end
	return ui.column {
		id = "bot-can-skills",
		w_full = true,
		gap = "$space.3",
		ds.Switch {
			value = function(): boolean
				return some:get()
			end,
			label = ui.t("bots.grants.skills_some") :: any,
			on_change = function(on: boolean)
				some:set(on)
				write(on, names:peek())
			end,
		},
		ui.show(function(): boolean
			return not some:get()
		end, ds.Text { ui.t("bots.can_use.skills_all") :: any, style = "caption", tone = "tertiary" }),
		ui.show(function(): boolean
			return some:get()
		end, ds.TextField {
			value = names,
			label = ui.t("bots.step.skills"),
			placeholder = function(): string
				return "triage, release-notes"
			end,
			w_full = true,
			on_commit = function(text: string)
				write(true, text)
			end,
		}),
	}
end

function M.CanUse(props: { of: () -> string? }): Node
	-- The connector open (its levels), else the list.
	local open = ui.use_state(nil :: string?)
	local servers = ui.computed(function(): { any }
		local out: { any } = {}
		for _, server in mcp.now:get().servers or {} do
			table.insert(out, server)
		end
		return out
	end)
	local function row(server: any, _i: number, now: State<any>): Node
		local function cur(): any
			return now:get()
		end
		return ds.Settings.Row {
			label = function(): string
				return cur().name
			end,
			description = function(): string
				return M.detail(props.of(), cur())
			end,
			value = function(): string
				return words.level(grants.connector_level(M.effective(props.of()), cur().id))
			end,
			truncate = true,
			disabled = function(): boolean
				return not M.on_machine(cur(), M.host_of(props.of()))
			end,
			on_click = function()
				open:set(now:peek().id)
			end,
		}
	end
	local function server(): any
		local want = open:get()
		for _, sv in mcp.now:get().servers or {} do
			if sv.id == want then
				return sv
			end
		end
		return nil
	end
	local detail = ui.column {
		id = "bot-can-use-detail",
		w_full = true,
		gap = "$space.4",
		ui.row {
			w_full = true,
			gap = "$space.2",
			items = "center",
			ds.Button {
				ds.Icon { name = "alt-arrow-left", size = "sm" },
				ui.t("bots.panel.can_use") :: any,
				id = "bot-can-use-back",
				tone = "ghost",
				size = "xs",
				on_click = function()
					open:set(nil)
				end,
			},
			ui.div { grow = 1 },
			ds.Button {
				ui.t("bots.grants.in_capabilities") :: any,
				tone = "ghost",
				size = "xs",
				on_click = function()
					local id = open:peek()
					if id then
						route.capability("connectors", id)
					end
				end,
			},
		},
		ds.Text {
			function(): string
				local sv = server()
				return if sv then sv.name else ""
			end,
			literal = true,
			style = "heading",
		},
		ui.presence(function(): string
			return open:get() or ""
		end, function(id: string): Node
			if id == "" then
				return ui.div {}
			end
			return Levels.Levels {
				server = server,
				own = function(): any
					return own(props.of())
				end,
				base = function(): any
					return orchestration.defaults()
				end,
				bot = function(): any
					return rows.orchestrator(props.of())
				end,
				device = function(): string?
					local host = M.host_of(props.of())
					return if host and host ~= sessions.now:get().here then host else nil
				end,
				on_change = function(g: any)
					save(props.of(), g)
				end,
			}
		end, { w_full = true }),
	}
	local list = ui.column {
		id = "bot-can-use-list",
		w_full = true,
		gap = "$space.5",
		ds.Settings.Section {
			title = ui.t("bots.can_use.connectors") :: any,
			ds.Settings.Each(servers, row, { key = function(server: any): string
				return server.id
			end }),
			ui.show(function(): boolean
				return #servers:get() == 0
			end, ds.EmptyState {
				icon = "plug-circle",
				size = "sm",
				title = ui.t("bots.can_use.none_title") :: any,
				body = ui.t("bots.can_use.none_body") :: any,
				action = {
					label = ui.t("bots.can_use.open_capabilities") :: any,
					on_click = function()
						route.capabilities()
					end,
				},
			}),
		},
		ds.Settings.Section {
			title = ui.t("bots.can_use.skills") :: any,
			Skills { of = props.of },
		},
		ds.Settings.Section {
			title = ui.t("bots.can_use.message") :: any,
			Messages { of = props.of },
		},
	}
	return ui.column {
		id = "bot-can-use",
		w_full = true,
		ui.show(function(): boolean
			return open:get() == nil
		end, list),
		ui.show(function(): boolean
			return open:get() ~= nil
		end, detail),
	}
end

return M
