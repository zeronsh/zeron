--!strict
-- Capabilities → Plugins: the plugins installed on a machine (screens/plugins/
-- state, the same list as Settings → Plugins), what each one gives and may do,
-- and where it's on.
--
-- Where a plugin is: each machine keeps its own plugins and its own switch for
-- each; one whose switch is the account's (`scope = "account"`) is on or off
-- on every machine at once. The list is one machine's at a time, as Settings
-- → Plugins' is: this one, or the machine the filter names.

local ds = require("@ds")
local route = require("@app/screens/shell/route")
local state = require("@app/screens/plugins/state")
local words = require("@app/screens/plugins/words")
local menus = require("@app/screens/plugins/menus")
local plugin_settings = require("@app/screens/plugins/settings")
local parts = require("@app/screens/capabilities/parts")
local machines = require("@app/screens/capabilities/machines")

local M = {}

M.selected = ui.state("capabilities_plugin", nil :: string?)

local function t(key: string, args: { [string]: any }?): string
	return ui.t(key, args):get()
end

-- The machine whose plugins are listed: the filter's, else this one.
local function machine(): string?
	local on = machines.chosen()
	local here = machines.here()
	if on and here and on == here.id then
		return nil
	end
	return on
end

local function machine_name(): string
	local on = machine()
	return if on then machines.name(on) else machines.here_name()
end

local function away(): boolean
	return machine() ~= nil and state.remote:get().state == "offline"
end

local function all(): { state.Item }
	if machine() then
		return if state.remote:get().state == "ready" then state.remote:get().list or {} else {}
	end
	return state.list:get()
end

local function list(): { state.Item }
	local out: { state.Item } = {}
	for _, p in all() do
		if parts.matches(p.name, words.about(p)) then
			table.insert(out, p)
		end
	end
	return out
end

local function item(id: string?): state.Item?
	for _, p in all() do
		if p.id == id then
			return p
		end
	end
	return nil
end

-- On, off, waiting for your review, or broken: Settings → Plugins' reading.
local function kind(p: state.Item): string
	if p.failed then
		return "broken"
	elseif p.status == "pending" or p.status == "tampered" then
		return "review"
	elseif p.status == "off" and #(p.ask or {}) > 0 then
		return "review"
	elseif p.status == "on" then
		return "on"
	elseif p.status == "off" then
		return "off"
	end
	return "broken"
end
local WORDS = {
	on = "capabilities.plugins.state.on",
	off = "capabilities.state.off",
	review = "capabilities.plugins.state.review",
	broken = "capabilities.state.error",
}
local TONES: { [string]: parts.Tone } = { on = "success", off = "neutral", review = "warning", broken = "danger" }

local function State(get: () -> state.Item?): Node
	return parts.State {
		class = "capability-state",
		word = function(): string
			local p = get()
			return if p then t(WORDS[kind(p)]) else ""
		end,
		tone = function(): parts.Tone
			local p = get()
			return if p then TONES[kind(p)] else "neutral"
		end,
	}
end

function M.where(p: state.Item): string
	return if state.account(p) then machines.every() else machine_name()
end

-- Its page: kept as the row to come back to.
local function open(id: string)
	M.selected:set(id)
	parts.restore:set(`plugins|{id}`)
	route.capability("plugins", id)
end

-- On or off from its row: the account's switch, or the listed machine's.
local function switch(p: state.Item, value: boolean, undo: (() -> ())?)
	local target = if state.account(p) then nil else machine()
	local asked: any = state.set_off(p.id, not value, target)
	if asked ~= nil then
		asked:after(function(_: any) end, function(_: any)
			if undo then
				undo()
			end
			ds.toast.show {
				title = ui.t("plugins.page.couldnt_switch", { name = p.name }),
				tone = "warning",
			}
		end)
	end
end

local function PluginRow(now: State<state.Item>): Node
	local id = now:peek().id
	local function name(): string
		return now:get().name
	end
	return parts.Row {
		key = `plugins|{id}`,
		class = "capability-row plugin-row",
		selected = function(): boolean
			return M.selected:get() == id
		end,
		on_focus = function()
			M.selected:set(id)
		end,
		on_open = function()
			open(id)
		end,
		lead = words.tile(now:peek(), 28),
		name = name,
		line = function(): string
			return words.about(now:get())
		end,
		where = function(): string
			return M.where(now:get())
		end,
		state = State(function(): state.Item?
			return now:get()
		end),
		trail = parts.More {
			name = name,
			items = {
				{
					icon = "action-pause",
					label = function(): string
						return t("capabilities.plugins.turn_off")
					end,
					shown = function(): boolean
						return kind(now:get()) == "on"
					end,
					run = function()
						switch(now:peek(), false)
					end,
				},
				{
					icon = "action-play",
					label = function(): string
						return t("capabilities.plugins.turn_on")
					end,
					shown = function(): boolean
						return kind(now:get()) == "off"
					end,
					run = function()
						switch(now:peek(), true)
					end,
				},
				{
					icon = "settings-minimalistic",
					label = function(): string
						return t("capabilities.plugins.in_settings")
					end,
					run = function()
						route.settings("plugins")
					end,
				},
			},
		},
	}
end

-- The list: the machine's plugins, then how to get more.
function M.List(): Node
	local shown = ui.computed(list)
	return ui.show(function(): boolean
		return machine() ~= nil or state.now:get().state ~= "offline"
	end, function(): Node
		return parts.List {
			tab = "plugins",
			label = ui.t("capabilities.tabs.plugins"),
			search = ui.t("capabilities.plugins.search"),
			parts.Group {
				title = function(): string
					return t("capabilities.plugins.on_machine", { machine = machine_name() })
				end,
				count = function(): number
					return #shown:get()
				end,
				ui.show(
					function(): boolean
						return #shown:get() == 0
					end,
					parts.Hint(function(): string
						if parts.query:get() ~= "" then
							return t("capabilities.no_match", { query = parts.query:get() })
						end
						if away() then
							return t("capabilities.plugins.away", { machine = machine_name() })
						elseif machine() and state.remote:get().state ~= "ready" then
							return t("capabilities.plugins.loading", { machine = machine_name() })
						end
						return t("capabilities.plugins.none")
					end)
				),
				parts.Each(shown, function(p: state.Item): string
					return `{machine() or ""}/{p.id}`
				end, PluginRow),
			},
			parts.Group {
				title = ui.t("capabilities.plugins.add"),
				parts.Row {
					key = "plugins|more",
					class = "capability-row plugin-more-row",
					selected = function(): boolean
						return false
					end,
					on_focus = function() end,
					on_open = function()
						route.settings("plugins")
					end,
					lead = ds.ProviderCard.disc(ds.Icon { name = "plus", size = "md" }),
					name = function(): string
						return t("capabilities.plugins.install")
					end,
					line = function(): string
						return t("capabilities.plugins.install_line")
					end,
				},
			},
		}
	end, function(): Node
		return parts.Nothing {
			icon = "widget",
			title = ui.t("plugins.page.offline_title"),
			body = ui.t("plugins.page.offline_body"),
		}
	end)
end

-- What it gives: its pages, its menu items, the tools it hands agents, its
-- MCP server, its settings, and the parts of Zeron it changes.
local function gives(p: state.Item): { { icon: string, title: string, detail: string? } }
	local out = {}
	local pages: { string } = {}
	for _, page in (ui.shared("plugins.pages", {} :: { any }):get() or {}) :: { any } do
		if page.plugin == p.id and type(page.title) == "string" then
			table.insert(pages, page.title)
		end
	end
	if #pages > 0 then
		table.insert(out, {
			icon = "list",
			title = t("capabilities.plugins.gives.pages", { n = #pages }),
			detail = parts.listed(pages),
		})
	end
	local items: { string } = {}
	for _, m in menus.items:get() or {} do
		if m.plugin == p.id then
			table.insert(items, m.label)
		end
	end
	if #items > 0 then
		table.insert(out, {
			icon = "more-horizontal",
			title = t("capabilities.plugins.gives.menus", { n = #items }),
			detail = parts.listed(items),
		})
	end
	local tools: { string } = {}
	for _, tool in p.tools or {} do
		if type(tool) == "table" and type(tool.name) == "string" then
			table.insert(tools, tool.name)
		end
	end
	if #tools > 0 then
		table.insert(out, {
			icon = "magic-stick",
			title = t("capabilities.plugins.gives.tools", { n = #tools }),
			detail = parts.listed(tools),
		})
	end
	if p.mcp then
		table.insert(out, { icon = "plug-circle", title = t("capabilities.plugins.gives.mcp") })
	end
	local ui_lists: any = p.ui or {}
	if ui_lists.change and #ui_lists.change > 0 then
		table.insert(
			out,
			{ icon = "pen", title = t("capabilities.plugins.gives.changes"), detail = words.places(ui_lists.change) }
		)
	end
	if ui_lists.replace and #ui_lists.replace > 0 then
		table.insert(out, {
			icon = "danger-triangle",
			title = t("capabilities.plugins.gives.replaces"),
			detail = words.places(ui_lists.replace),
		})
	end
	if machine() == nil and plugin_settings.has(p.id) then
		table.insert(out, { icon = "settings-minimalistic", title = t("capabilities.plugins.gives.settings") })
	end
	return out
end

local function Line(l: { icon: string, title: string, detail: string? }): Node
	return ds.Settings.Row {
		label = l.title,
		description = l.detail,
		icon = l.icon :: any,
	}
end

-- Rows of lines in one card, a rule between two, rebuilt as they change.
local function Lines(get: () -> { { icon: string, title: string, detail: string? } }, empty: Message): Node
	return ui.presence(function(): string
		local keys: { string } = {}
		for _, l in get() do
			table.insert(keys, `{l.icon}\1{l.title}\1{l.detail or ""}`)
		end
		return table.concat(keys, "\0")
	end, function(_: string): Node
		local rows: { Node } = {}
		for _, l in get() do
			table.insert(rows, Line(l))
		end
		if #rows == 0 then
			table.insert(rows, ds.Settings.Row { label = empty })
		end
		return ds.Settings.Group(rows :: any)
	end, { w_full = true })
end

local function PluginDetail(props: { id: string }): Node
	local id = props.id
	local function get(): state.Item?
		return item(id)
	end
	local first = get() :: state.Item
	local on = ui.use_state(first.status == "on")
	ui.effect(function()
		local p = get()
		local want = p ~= nil and p.status == "on"
		if on:peek() ~= want then
			on:set(want)
		end
	end)
	local function field(f: (p: state.Item) -> string): () -> string
		return function(): string
			local p = get()
			return if p then f(p) else ""
		end
	end
	return ui.column {
		id = "plugin-detail",
		w_full = true,
		gap = "$space.6",
		parts.Head {
			lead = words.tile(first, 40),
			name = field(function(p: state.Item): string
				return p.name
			end),
			line = field(function(p: state.Item): string
				local by = words.author(p)
				return if p.version ~= ""
					then t("capabilities.plugins.by_version", { by = by, version = p.version })
					else by
			end),
			state = State(get),
			actions = ui.row {
				gap = "$space.2",
				items = "center",
				flex_wrap = true,
				ui.show(
					function(): boolean
						local p = get()
						return p ~= nil and kind(p) == "review"
					end,
					ds.Button {
						tone = "primary",
						size = "sm",
						on_click = function()
							local on_device = machine()
							state.review(id, on_device, if on_device then machine_name() else nil)
						end,
						ui.t("plugins.page.review"),
					}
				),
				ui.show(
					function(): boolean
						return machine() == nil and plugin_settings.has(id)
					end,
					ds.Button {
						tone = "secondary",
						size = "sm",
						on_click = function()
							plugin_settings.open(id)
						end,
						ui.t("capabilities.plugins.settings"),
					}
				),
				ds.Button {
					tone = "secondary",
					size = "sm",
					on_click = function()
						route.settings("plugins")
					end,
					ui.t("capabilities.plugins.in_settings"),
				},
			},
		},
		ui.show(
			function(): boolean
				local p = get()
				return p ~= nil and (kind(p) == "on" or kind(p) == "off")
			end,
			ds.Settings.Section {
				title = ui.t("capabilities.connectors.use"),
				ds.Settings.Group {
					ds.Settings.Row {
						label = ui.t("capabilities.plugins.on"),
						description = function(): string
							local p = get()
							if p and state.account(p) then
								return t("capabilities.plugins.switch_account")
							end
							return t("capabilities.plugins.switch_machine", { machine = machine_name() })
						end,
						control = ds.Switch {
							value = on,
							label = field(function(p: state.Item): string
								return p.name
							end),
							on_change = function(value: boolean)
								local p = get()
								if not p then
									return
								end
								switch(p, value, function()
									local now = get()
									on:set(now ~= nil and now.status == "on")
								end)
							end,
						},
					},
				},
			}
		),
		ds.Settings.Section {
			title = ui.t("capabilities.plugins.gives_title"),
			Lines(function()
				local p = get()
				return if p then gives(p) else {}
			end, ui.t("capabilities.plugins.gives_nothing")),
		},
		ds.Settings.Section {
			title = ui.t("capabilities.plugins.may_title"),
			Lines(function()
				local p = get()
				if not p then
					return {}
				end
				local out = {}
				for _, l in words.lines(p, if #(p.allowed or {}) > 0 then p.allowed else p.permissions) do
					table.insert(out, { icon = l.icon, title = l.title, detail = l.detail })
				end
				return out
			end, ui.t("capabilities.plugins.may_nothing")),
		},
		parts.Section {
			title = ui.t("capabilities.where.title"),
			parts.Fact {
				label = ui.t("capabilities.where.available"),
				value = field(M.where),
			},
			ds.Settings.Rule(),
			parts.Fact {
				label = ui.t("capabilities.plugins.switch"),
				value = field(function(p: state.Item): string
					return if state.account(p)
						then t("capabilities.plugins.switch_account_short")
						else t("capabilities.plugins.switch_machine_short")
				end),
			},
		},
	}
end

function M.Exists(id: string): boolean
	return item(id) ~= nil
end

-- A plugin's page; nil when it's gone (or not on the machine listed).
function M.Detail(id: string): Node?
	return if item(id) then PluginDetail { id = id } else nil
end

-- (The machine listed follows the filter, as Settings → Plugins' picker:
-- they share one choice.)
function M.Mount(): { Node }
	ui.effect(function()
		local on = machine()
		if state.device() ~= on then
			state.target(on)
		end
	end)
	return {}
end

-- (For the page's head: how many there are, on the machine shown.)
function M.count(): number
	return #all()
end

-- The tab row's add action: there's no store; Settings → Plugins installs.
function M.add()
	route.settings("plugins")
end

return M
