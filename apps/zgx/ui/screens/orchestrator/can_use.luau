--!strict
-- A bot's Can use tab: what it may reach, the account's defaults narrowed
-- by its own (account/bots_grants). Each connector at its level (Off,
-- Reads, Asks you, Allowed), "Changed" where the bot's own differs from the
-- account's; one this bot's machine doesn't have greyed, saying where it is;
-- "Approval not enforced" where the engine says Asks you can't be held for
-- it. Then its skills and which bots it may message, a line each. A row
-- opens the connector's page in Capabilities.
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

local function skills_line(id: string?): string
	local list = M.effective(id).skills
	if list == nil then
		return s("bots.can_use.skills_all")
	elseif #list == 0 then
		return s("bots.can_use.skills_none")
	end
	return table.concat(list, ", ")
end

local function message_line(id: string?): string
	local m = M.effective(id).message or {}
	if m.kind == "none" then
		return s("bots.can_use.message_none")
	elseif m.kind == "bots" then
		local names: { string } = {}
		for _, b in m.bots or {} do
			local o = rows.orchestrator(b)
			table.insert(names, if o then o.name else b)
		end
		return if #names == 0 then s("bots.can_use.message_none") else table.concat(names, ", ")
	end
	return s("bots.can_use.message_all")
end

function M.CanUse(props: { of: () -> string? }): Node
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
				route.capability("connectors", now:peek().id)
			end,
		}
	end
	return ui.column {
		id = "bot-can-use",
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
			title = ui.t("bots.can_use.more") :: any,
			ds.Settings.Group {
				ds.Settings.Row {
					label = ui.t("bots.can_use.skills") :: any,
					description = function(): string
						return skills_line(props.of())
					end,
				},
				ds.Settings.Row {
					label = ui.t("bots.can_use.message") :: any,
					description = function(): string
						return message_line(props.of())
					end,
				},
			},
		},
	}
end

return M
