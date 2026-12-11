--!strict
-- Capabilities → Connectors: the account's MCP servers (account/mcp, the same
-- list as Settings → MCP), each with its state, where it is, and its detail;
-- then what you can connect. Settings → MCP's flows (connect, sign in, edit,
-- rename, remove) and their dialogs do the work.
--
-- Where a server is: kept in Zeron Vault (`storage = "vault"`), it follows the
-- account, every machine's engine reaching it through its MCP gateway; kept by
-- this machine's engine (`"local"`: an http:// address, a command, or chosen
-- so), it's this machine's alone, and a command runs here.

local ds = require("@ds")
local mcp = require("@account/mcp")
local sessions = require("@account/sessions")
local Mcp = require("@app/screens/settings/mcp") :: any
local route = require("@app/screens/shell/route")
local parts = require("@app/screens/capabilities/parts")
local machines = require("@app/screens/capabilities/machines")

local M = {}

local CUSTOM = "custom"
M.selected = ui.state("capabilities_connector", nil :: string?)

local function t(key: string, args: { [string]: any }?): string
	return ui.t(key, args):get()
end

local function snapshot(): mcp.Snapshot
	return mcp.now:get()
end

local function server(id: string?): mcp.Server?
	for _, s in snapshot().servers or {} do
		if s.id == id then
			return s
		end
	end
	return nil
end

local function preset(id: string?): mcp.Preset?
	for _, p in snapshot().presets or {} do
		if p.id == id then
			return p
		end
	end
	return nil
end

-- Its machines: nil for every machine (the account's), else this one.
function M.machines_of(s: mcp.Server): { string }?
	if s.storage == "vault" then
		return nil
	end
	local here = sessions.here:get()
	return if here then { here } else {}
end

function M.where(s: mcp.Server): string
	return if s.storage == "vault" then machines.every() else machines.only(nil)
end

-- Its state in plain words, from Settings → MCP's reading of it.
local WORDS: { [string]: string } = {
	connected = "capabilities.state.connected",
	ready = "capabilities.state.connected",
	waiting = "capabilities.state.signing_in",
	signin = "capabilities.state.needs_sign_in",
	client = "capabilities.state.needs_sign_in",
	expired = "capabilities.state.reconnect",
	error = "capabilities.state.error",
	off = "capabilities.state.off",
}
local TONES: { [string]: parts.Tone } = {
	connected = "success",
	ready = "success",
	waiting = "info",
	signin = "warning",
	client = "warning",
	expired = "warning",
	error = "danger",
	off = "neutral",
}

local function state_of(s: mcp.Server): string
	return Mcp.state_of(s)
end

local function State(get: () -> mcp.Server?): Node
	return parts.State {
		class = "capability-state",
		word = function(): string
			local s = get()
			return if s then t(WORDS[state_of(s)] or "capabilities.state.error") else ""
		end,
		tone = function(): parts.Tone
			local s = get()
			return if s then TONES[state_of(s)] or "danger" else "neutral"
		end,
	}
end

-- What it reaches: a command, or an address's host.
local function line_of(s: mcp.Server): string
	return Mcp.where_of(s)
end

local function shown_servers(): { mcp.Server }
	local out: { mcp.Server } = {}
	for _, s in snapshot().servers or {} do
		if machines.passes(M.machines_of(s)) and parts.matches(Mcp.full_name(s), line_of(s)) then
			table.insert(out, s)
		end
	end
	return out
end

local function to_add(): { mcp.Preset }
	local out: { mcp.Preset } = {}
	for _, p in snapshot().presets or {} do
		local taken = false
		for _, s in snapshot().servers or {} do
			taken = taken or s.preset == p.id or s.id == p.id
		end
		if not taken and parts.matches(p.name, p.description) then
			table.insert(out, p)
		end
	end
	return out
end

-- Its page: kept as the row to come back to.
local function open(key: string)
	M.selected:set(key)
	parts.restore:set(`connectors|{key}`)
	route.capability("connectors", key)
end

local function set_enabled(s: mcp.Server, value: boolean, undo: (() -> ())?)
	mcp.set_enabled(s.id, value):after(function() end, function(err: any)
		if undo then
			undo()
		end
		ds.toast.show {
			title = ui.t("settings.mcp.toast.couldnt_switch", { name = s.name }),
			body = Mcp.friendly(if type(err) == "table" then err.message else err),
			tone = "danger",
		}
	end)
end

local function signs_in(s: mcp.Server): boolean
	return s.authKind == "oauth"
end

local function ServerRow(now: State<mcp.Server>): Node
	local id = now:peek().id
	local function name(): string
		return Mcp.full_name(now:get())
	end
	return parts.Row {
		key = `connectors|{id}`,
		class = "capability-row connector-row",
		selected = function(): boolean
			return M.selected:get() == id
		end,
		on_focus = function()
			M.selected:set(id)
		end,
		on_open = function()
			open(id)
		end,
		lead = Mcp.logo(now:peek(), 28),
		name = name,
		line = function(): string
			return line_of(now:get())
		end,
		where = function(): string
			return M.where(now:get())
		end,
		state = State(function(): mcp.Server?
			return now:get()
		end),
		trail = parts.More {
			name = name,
			items = {
				{
					icon = "action-pause",
					label = function(): string
						return t("capabilities.connectors.turn_off")
					end,
					shown = function(): boolean
						return now:get().enabled
					end,
					run = function()
						set_enabled(now:peek(), false)
					end,
				},
				{
					icon = "action-play",
					label = function(): string
						return t("capabilities.connectors.turn_on")
					end,
					shown = function(): boolean
						return not now:get().enabled
					end,
					run = function()
						set_enabled(now:peek(), true)
					end,
				},
				{
					icon = "refresh",
					label = function(): string
						return t("settings.mcp.menu.sign_in_again")
					end,
					shown = function(): boolean
						return signs_in(now:get())
					end,
					run = function()
						Mcp.sign_in(now:peek())
					end,
				},
				{
					icon = "trash-bin-minimalistic",
					label = function(): string
						return t("common.remove")
					end,
					danger = true,
					run = function()
						Mcp.remove(now:peek())
					end,
				},
			},
		},
	}
end

local function PresetRow(now: State<mcp.Preset>): Node
	local key = `preset:{now:peek().id}`
	return parts.Row {
		key = `connectors|{key}`,
		class = "capability-row connector-preset-row",
		selected = function(): boolean
			return M.selected:get() == key
		end,
		on_focus = function()
			M.selected:set(key)
		end,
		on_open = function()
			open(key)
		end,
		lead = Mcp.preset_logo(now:peek().icon, now:peek().name, 28),
		name = function(): string
			return now:get().name
		end,
		line = function(): string
			return now:get().description
		end,
		trail = ds.Button {
			tone = "secondary",
			size = "sm",
			class = "connector-connect",
			focusable = false,
			on_click = function()
				Mcp.connect(now:peek())
			end,
			ui.t("settings.mcp.add.connect"),
		},
	}
end

-- The list: yours, then what you can connect (and a server of your own).
function M.List(): Node
	local servers = ui.computed(shown_servers)
	local presets = ui.computed(to_add)
	return ui.show(function(): boolean
		return snapshot().loaded
	end, function(): Node
		return parts.List {
			tab = "connectors",
			label = ui.t("capabilities.tabs.connectors"),
			search = ui.t("capabilities.connectors.search"),
			parts.Group {
				title = ui.t("capabilities.connectors.yours"),
				count = function(): number
					return #servers:get()
				end,
				ui.show(
					function(): boolean
						return #servers:get() == 0
					end,
					parts.Hint(function(): string
						if parts.query:get() ~= "" then
							return t("capabilities.no_match", { query = parts.query:get() })
						end
						local on = machines.chosen()
						return if on and #(snapshot().servers or {}) > 0
							then t("capabilities.connectors.none_on", { machine = machines.name(on) })
							else t("capabilities.connectors.none")
					end)
				),
				parts.Each(servers, function(s: mcp.Server): string
					return s.id
				end, ServerRow),
			},
			parts.Group {
				title = ui.t("capabilities.connectors.add"),
				parts.Each(presets, function(p: mcp.Preset): string
					return p.id
				end, PresetRow),
				ui.show(function(): boolean
					return #presets:get() > 0
				end, ds.Settings.Rule()),
				parts.Row {
					key = `connectors|{CUSTOM}`,
					class = "capability-row connector-custom-row",
					selected = function(): boolean
						return M.selected:get() == CUSTOM
					end,
					on_focus = function()
						M.selected:set(CUSTOM)
					end,
					on_open = function()
						Mcp.open_add()
					end,
					lead = ds.ProviderCard.disc(ds.Icon { name = "plus", size = "md" }),
					name = function(): string
						return t("settings.mcp.add.custom")
					end,
					line = function(): string
						return t("settings.mcp.add.custom_description")
					end,
				},
			},
		}
	end, function(): Node
		return parts.Nothing {
			icon = "plug-circle",
			title = ui.t("capabilities.connectors.loading"),
			body = ui.t("capabilities.connectors.loading_body"),
			action = {
				label = ui.t("capabilities.connectors.try_again"),
				on_click = function()
					mcp.refresh():after(function() end, function() end)
				end,
			},
		}
	end)
end

local TRANSPORT: { [string]: string } = {
	http = "capabilities.connectors.transport.http",
	sse = "capabilities.connectors.transport.sse",
	stdio = "capabilities.connectors.transport.stdio",
}
local AUTH: { [string]: string } = {
	oauth = "capabilities.connectors.auth.oauth",
	bearer = "capabilities.connectors.auth.bearer",
	headers = "capabilities.connectors.auth.headers",
	none = "capabilities.connectors.auth.none",
}

local function address(s: mcp.Server): string
	if s.transport == "stdio" then
		local parts_: { string } = { s.command or "" }
		for _, a in s.args or {} do
			table.insert(parts_, if string.find(a, "%s") then `"{a}"` else a)
		end
		return table.concat(parts_, " ")
	end
	return s.url or ""
end

local function problem(s: mcp.Server): string?
	local flow = mcp.auth_flows:get()[s.id]
	local err = if flow and flow.phase == "error" then flow.error else s.lastError
	local st = state_of(s)
	if err and err ~= "" and (st == "error" or st == "client" or st == "expired" or st == "signin") then
		return Mcp.friendly(err)
	end
	if st == "expired" then
		return t("settings.mcp.row.expired")
	elseif st == "client" then
		return t("settings.mcp.row.client")
	end
	return nil
end

-- What went wrong, and its fix beside it: sign in again, or ask again.
local function problem_callout(get: () -> mcp.Server?, fix: Message): Node
	return ui.column {
		w_full = true,
		class = "connector-problem",
		ds.Callout {
			tone = "warning",
			title = function(): string
				local s = get()
				return if s then problem(s) or "" else ""
			end,
			action = {
				label = fix,
				on_click = function()
					local s = get()
					if s and signs_in(s) then
						Mcp.sign_in(s)
					else
						mcp.refresh():after(function() end, function() end)
					end
				end,
			},
		},
	}
end

-- A server's detail: its state and actions, then how it connects, as whom,
-- and where it is.
-- The account's defaults for a connector: every bot's starting point, each
-- bot's own narrowing it (screens/orchestrator/grant_editor); then the bots
-- whose own differ, each opening its page.
local function BotDefaults(id: string, get: () -> mcp.Server?): Node
	local plugins = require("@account/plugins")
	if not plugins.on("orchestrators") then
		return ui.div {}
	end
	local orchestration = require("@account/orchestration")
	local grants = require("@account/bots_grants")
	local Levels = require("@app/screens/orchestrator/grant_editor")
	local toast = require("@ds/toast")
	local changed = ui.computed(function(): { any }
		local out: { any } = {}
		local defaults = orchestration.defaults()
		for _, o in (orchestration.now:get() or {}).orchestrators or {} do
			if
				o.kind == "standard"
				and not o.archived
				and orchestration.is_bot(o)
				and grants.changed(defaults, o.grants, id)
			then
				table.insert(out, o)
			end
		end
		return out
	end)
	return ui.column {
		id = "capabilities-bot-defaults",
		w_full = true,
		gap = "$space.5",
		ds.Settings.Section {
			title = ui.t("bots.grants.defaults_title"),
			description = ui.t("bots.grants.defaults_body"),
			Levels.Levels {
				server = function(): any
					return get()
				end,
				own = function(): any
					return orchestration.defaults()
				end,
				on_change = function(g: any)
					orchestration.set_grants(nil, g):after(function() end, function()
						toast.show { title = t("bots.grants.failed"), tone = "danger" }
					end)
				end,
			},
		},
		ui.show(function(): boolean
			return #changed:get() > 0
		end, ds.Settings.Section {
			title = ui.t("bots.grants.overrides"),
			ds.Settings.Each(changed, function(o: any, _i: number, now: State<any>): Node
				return ds.Settings.Row {
					label = function(): string
						return now:get().name
					end,
					description = function(): string
						local eff = grants.effective(orchestration.defaults(), now:get().grants)
						return require("@app/screens/orchestrator/bot_words").level(grants.connector_level(eff, id))
					end,
					on_click = function()
						route.orchestrator(now:peek().id)
					end,
				}
			end, { key = function(o: any): string
				return o.id
			end }),
		}),
	}
end

local function ServerDetail(props: { id: string }): Node
	local id = props.id
	local function get(): mcp.Server?
		return server(id)
	end
	local on = ui.use_state((get() or {} :: any).enabled == true)
	ui.effect(function()
		local s = get()
		if s and on:peek() ~= s.enabled then
			on:set(s.enabled)
		end
	end)
	local function field(f: (s: mcp.Server) -> string): () -> string
		return function(): string
			local s = get()
			return if s then f(s) else ""
		end
	end
	local first = get() :: mcp.Server
	return ui.column {
		id = "connector-detail",
		w_full = true,
		gap = "$space.6",
		-- The head and its problem, one item of the column: a hidden callout
		-- leaves no gap behind.
		ui.column {
			w_full = true,
			parts.Head {
				lead = Mcp.logo(first, 40),
				name = field(Mcp.full_name),
				line = field(line_of),
				state = State(get),
				actions = ui.row {
					gap = "$space.2",
					items = "center",
					flex_wrap = true,
					ui.show(
						function(): boolean
							local s = get()
							if not s or not signs_in(s) then
								return false
							end
							local st = state_of(s)
							return st == "signin" or st == "expired" or st == "client" or st == "error"
						end,
						ds.Button {
							tone = "primary",
							size = "sm",
							class = "connector-sign-in",
							on_click = function()
								local s = get()
								if s then
									Mcp.sign_in(s)
								end
							end,
							ui.text(function(): string
								local s = get()
								return if s and state_of(s) == "expired"
									then t("capabilities.connectors.reconnect")
									else t("settings.mcp.row.sign_in")
							end),
						}
					),
					ui.show(
						function(): boolean
							local s = get()
							return s ~= nil and signs_in(s) and s.status == "connected"
						end,
						ds.Button {
							tone = "secondary",
							size = "sm",
							on_click = function()
								local s = get()
								if s then
									Mcp.sign_in(s)
								end
							end,
							ui.t("settings.mcp.menu.sign_in_again"),
						}
					),
					ui.show(
						function(): boolean
							local s = get()
							return s ~= nil and (s.preset == nil or s.preset == "")
						end,
						ds.Button {
							tone = "secondary",
							size = "sm",
							on_click = function()
								local s = get()
								if s then
									Mcp.open_manage(s)
								end
							end,
							ui.t("settings.mcp.menu.edit"),
						}
					),
					ui.show(
						function(): boolean
							local s = get()
							return s ~= nil
								and s.transport ~= "stdio"
								and (s.authKind == "oauth" or s.authKind == "bearer")
						end,
						ds.Button {
							tone = "secondary",
							size = "sm",
							on_click = function()
								local s = get()
								if s then
									Mcp.rename(s)
								end
							end,
							ui.t("capabilities.connectors.name_account"),
						}
					),
					ds.Button {
						tone = "secondary",
						size = "sm",
						class = "connector-remove",
						on_click = function()
							local s = get()
							if s then
								Mcp.remove(s)
							end
						end,
						ui.t("common.remove"),
					},
				},
			},
			-- What went wrong, and its fix, beside it.
			ui.show(function(): boolean
				local s = get()
				return s ~= nil and s.enabled and problem(s) ~= nil
			end, function(): Node
				return ui.column {
					w_full = true,
					pt = "$space.4",
					ui.switch(function(): string
						local s = get()
						if s and not signs_in(s) then
							return "retry"
						end
						return if s and state_of(s) == "expired" then "reconnect" else "sign_in"
					end, {
						retry = function(): Node
							return problem_callout(get, ui.t("capabilities.connectors.try_again"))
						end,
						reconnect = function(): Node
							return problem_callout(get, ui.t("capabilities.connectors.reconnect"))
						end,
						sign_in = function(): Node
							return problem_callout(get, ui.t("settings.mcp.row.sign_in"))
						end,
					}),
				}
			end),
		},
		ds.Settings.Section {
			title = ui.t("capabilities.connectors.use"),
			ds.Settings.Group {
				ds.Settings.Row {
					label = ui.t("capabilities.connectors.on"),
					description = function(): string
						local s = get()
						return if s and s.enabled
							then t("capabilities.connectors.on_body")
							else t("capabilities.connectors.off_body")
					end,
					control = ds.Switch {
						value = on,
						label = field(Mcp.full_name),
						on_change = function(value: boolean)
							local s = get()
							if not s then
								return
							end
							set_enabled(s, value, function()
								on:set(not value)
							end)
						end,
					},
				},
			},
		},
		-- What bots may do with it (the account's defaults) and the bots with
		-- their own, while Orchestrators is on.
		BotDefaults(id, get),
		parts.Section {
			title = ui.t("capabilities.connectors.connection"),
			parts.Fact {
				label = ui.t("capabilities.connectors.signed_in_as"),
				value = field(function(s: mcp.Server): string
					if not signs_in(s) and s.authKind ~= "bearer" then
						return t("capabilities.connectors.no_account")
					end
					if s.authKind == "oauth" and s.status ~= "connected" then
						return t("settings.mcp.row.signin")
					end
					local label = s.accountLabel
					return if label and label ~= "" then label else t("settings.mcp.row.your_account")
				end),
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = ui.t("capabilities.connectors.agents_see"),
				mono = true,
				value = field(function(s: mcp.Server): string
					return s.agentName or s.id
				end),
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = ui.t("capabilities.connectors.transport_label"),
				value = field(function(s: mcp.Server): string
					return t(TRANSPORT[s.transport] or "capabilities.connectors.transport.http")
				end),
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = function(): string
					local s = get()
					return if s and s.transport == "stdio"
						then t("capabilities.connectors.command")
						else t("capabilities.connectors.address")
				end,
				mono = true,
				value = field(address),
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = ui.t("capabilities.connectors.sign_in"),
				value = field(function(s: mcp.Server): string
					return t(AUTH[s.authKind] or "capabilities.connectors.auth.none")
				end),
			},
			ui.show(
				function(): boolean
					local s = get()
					return s ~= nil and s.authKind == "oauth"
				end,
				ui.column {
					w_full = true,
					ds.Settings.Rule(),
					parts.Fact {
						label = ui.t("capabilities.connectors.scopes"),
						value = field(function(s: mcp.Server): string
							local scopes = s.scopes or {}
							return if #scopes > 0
								then table.concat(scopes, ", ")
								else t("capabilities.connectors.scopes_default")
						end),
					},
				}
			),
		},
		parts.Section {
			title = ui.t("capabilities.where.title"),
			parts.Fact {
				label = ui.t("capabilities.where.available"),
				value = field(M.where),
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = ui.t("capabilities.where.kept"),
				value = field(function(s: mcp.Server): string
					if s.storage == "vault" then
						return t("capabilities.connectors.kept_vault")
					end
					return if s.transport == "stdio"
						then t("capabilities.connectors.kept_command", { machine = machines.here_name() })
						else t("capabilities.connectors.kept_local", { machine = machines.here_name() })
				end),
			},
			-- Each machine of the account, and whether it reaches this one.
			ui.show(machines.several, function(): Node
				return ui.column {
					w_full = true,
					ds.Settings.Rule(),
					parts.Each(machines.list, function(d: sessions.Device): string
						return d.id
					end, function(now: State<sessions.Device>): Node
						return parts.Fact {
							label = function(): string
								local d = now:get()
								return if d.here
									then t("capabilities.where.this_device", { machine = d.name })
									else d.name
							end,
							value = function(): string
								local s, d = get(), now:get()
								return if s and (s.storage == "vault" or d.here)
									then t("capabilities.where.reaches")
									else t("capabilities.where.misses")
							end,
						}
					end),
				}
			end),
		},
	}
end

-- A service to connect: what it is, and Connect.
local function PresetDetail(props: { id: string }): Node
	local function get(): mcp.Preset?
		return preset(props.id)
	end
	local first = get() :: mcp.Preset
	local function field(f: (p: mcp.Preset) -> string): () -> string
		return function(): string
			local p = get()
			return if p then f(p) else ""
		end
	end
	return ui.column {
		id = "connector-detail",
		w_full = true,
		gap = "$space.6",
		parts.Head {
			lead = Mcp.preset_logo(first.icon, first.name, 40),
			name = field(function(p: mcp.Preset): string
				return p.name
			end),
			line = field(function(p: mcp.Preset): string
				return p.description
			end),
			actions = ui.row {
				gap = "$space.2",
				items = "center",
				ds.Button {
					tone = "primary",
					size = "sm",
					class = "connector-connect",
					on_click = function()
						local p = get()
						if p then
							Mcp.connect(p)
						end
					end,
					ui.t("settings.mcp.add.connect"),
				},
			},
		},
		parts.Section {
			title = ui.t("capabilities.connectors.connection"),
			parts.Fact {
				label = ui.t("capabilities.connectors.address"),
				mono = true,
				value = field(function(p: mcp.Preset): string
					return p.url
				end),
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = ui.t("capabilities.connectors.sign_in"),
				value = field(function(p: mcp.Preset): string
					return t(AUTH[p.authKind] or "capabilities.connectors.auth.none")
				end),
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = ui.t("capabilities.where.available"),
				value = function(): string
					return if snapshot().vaultAvailable then machines.every() else machines.here_name()
				end,
			},
		},
	}
end

function M.Exists(key: string): boolean
	if string.sub(key, 1, 7) == "preset:" then
		return preset(string.sub(key, 8)) ~= nil
	end
	return server(key) ~= nil
end

-- An item's page: a server of yours, or a service to connect; nil when it's
-- gone (removed, or another machine's).
function M.Detail(key: string): Node?
	if string.sub(key, 1, 7) == "preset:" then
		return if preset(string.sub(key, 8)) then PresetDetail { id = string.sub(key, 8) } else nil
	end
	return if server(key) then ServerDetail { id = key } else nil
end

-- What the page needs mounted whichever view shows: Settings → MCP's dialogs,
-- and a fresh read.
function M.Mount(): { Node }
	mcp.refresh():after(function() end, function() end)
	return Mcp.dialogs()
end

-- (For the page's head: how many there are.)
function M.count(): number
	local n = 0
	for _, s in snapshot().servers or {} do
		n += if machines.passes(M.machines_of(s)) then 1 else 0
	end
	return n
end

-- The tab row's add action: Settings → MCP's own picker.
function M.add()
	Mcp.open_add()
end

return M
