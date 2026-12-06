-- Settings → Providers → Add an agent: every agent that speaks the Agent Client Protocol (the ACP registry, account/registry), a page of its own inside Providers

local ds = require("@ds")
local host = require("@app/screens/settings/host")
local registry = require("@account/registry")
local Text = require("@ds/text")
local motion = require("@ds/motion")
local skeleton = require("@ds/skeleton")
local control = require("@ds/control")
local sizes = require("@ds/sizes")

local M = {}

export type Nav = { go: (view: string) -> (), device: () -> string }

local function back(label: Message, to: string, nav: Nav): Node
	return ui.row {
		self = "start",
		ds.Link {
			label,
			tone = "quiet",
			size = "sm",
			icon = "alt-arrow-left",
			name = ui.t("settings.providers.add.back", {
				page = function(): string
					return (label :: any):get()
				end,
			}),
			on_click = function()
				nav.go(to)
			end,
		},
	}
end

local function sub_page(where: Node, page: Node): Node
	return ui.column {
		w_full = true,
		self = "center",
		max_w = ui.theme.get("zeron.settings.measure") :: number?,
		gap = "$space.4",
		where,
		page,
	}
end

local BUILT_IN_MARKS: { [string]: string } = {
	["claude-code"] = "claude",
	codex = "openai",
	cursor = "cursor",
	devin = "devin",
	grok = "grok",
	opencode = "opencode",
	pi = "pi",
	antigravity = "antigravity",
}

local function by_id(a: registry.Agent): string
	return a.id
end

local function matches(a: registry.Agent, q: string): boolean
	if q == "" then
		return true
	end
	local hay = string.lower(`{a.name} {a.by} {a.about} {a.id}`)
	return string.find(hay, q, 1, true) ~= nil
end

function M.registry_page(nav: Nav): Node
	local query = ui.state("settings_add_agent_query", "")
	local function q(): string
		return string.lower((string.gsub(query:get(), "^%s*(.-)%s*$", "%1")))
	end
	local listed = ui.computed(function(): { registry.Agent }
		local needle = q()
		local out = {}
		for _, a in registry.now:get().agents do
			if not a.delisted and not a.own and matches(a, needle) then
				table.insert(out, a)
			end
		end
		return out
	end)
	local function count(): number
		local n = 0
		for _, a in registry.now:get().agents do
			if not a.delisted and not a.own then
				n += 1
			end
		end
		return n
	end
	local own_row = ds.Settings.Row {
		label = ui.t("settings.providers.add.own_row"),
		description = ui.t("settings.providers.add.own_row_description"),
		lead = ds.ProviderCard.disc(ds.Icon { name = "terminal", size = "md" }),
		on_click = function()
			nav.go("own")
		end,
	}

	local function row(r: State<registry.Agent>): Node
		local first = r:peek()
		local function control(): string
			local a = r:get()
			if a.built_in then
				return "built_in"
			elseif a.added then
				return if a.added ~= a.version then "update" else "added"
			end
			return "none"
		end
		return ds.Settings.Row {
			label = first.name,
			description = function()
				return r:get().about
			end,
			lead = ds.AgentMark {
				label = first.name,
				seed = first.id,
				mark = if first.built_in then BUILT_IN_MARKS[first.built_in :: string] else nil,
				icon = first.icon,
				size = 32,
			},
			badge = if first.by ~= "" and not first.built_in then ds.Badge { first.by } else nil,
			control = if first.built_in
				then ds.Hint { ui.t("settings.providers.add.built_in") }
				else nil,
			value = if first.built_in
				then nil
				else function(): string
					local k = control()
					if k == "added" then
						return ui.t("settings.providers.add.added"):get()
					elseif k == "update" then
						return ui.t("settings.providers.add.update_badge"):get()
					end
					return ""
				end,
			on_click = if first.built_in
				then nil
				else function()
					nav.go(`agent:{first.id}`)
				end,
		}
	end

	local function list(): Node
		return ui.column {
			w_full = true,
			gap = "$space.3",
			ui.show(function()
				return registry.now:get().offline
			end, ds.Hint { ui.t("settings.providers.add.offline") }),
			ui.show(
				function()
					return #listed:get() > 0
				end,
				ds.Settings.Group {
					ui.column {
						w_full = true,
						ui.each(listed, function(_a: registry.Agent, i: number, r: State<registry.Agent>): Node
							return ui.column {
								w_full = true,
								ui.show(function()
									local l = listed:get()
									return l[1] ~= nil and l[1].id ~= r:get().id
								end, ds.Settings.Rule()),
								row(r),
							}
						end, { key = by_id }),
						ds.Settings.Rule(),
						own_row,
					},
				}
			),
			ui.show(
				function()
					return #listed:get() == 0
				end,
				ds.EmptyState {
					icon = "search",
					title = function(): string
						return ui.t("settings.providers.add.no_match_title", { q = query:get() }):get()
					end,
					body = ui.t("settings.providers.add.no_match_body"),
					size = "sm",
					action = {
						label = ui.t("settings.providers.add.clear"),
						on_click = function()
							query:set("")
						end,
					},
				}
			),
		}
	end

	local function body(state: string): Node
		if state == "looking" then
			return ds.Settings.Group {
				skeleton.Row { title = 120, line = 260 },
				skeleton.Row { title = 96, line = 220 },
				skeleton.Row { title = 140, line = 240 },
			}
		elseif state == "unavailable" then
			return ds.Callout {
				tone = "danger",
				title = function(): string
					return ui.t("settings.providers.add.unavailable", { device = nav.device() }):get()
				end,
				body = ui.t("settings.providers.add.unavailable_hint"),
				action = {
					label = ui.t("settings.providers.add.try_again"),
					on_click = function()
						registry.load(true)
					end,
				},
			}
		end
		return list()
	end

	return sub_page(
		back(ui.t("settings.providers.title"), "agents", nav),
		ds.Settings.Page {
			title = ui.t("settings.providers.add.title"),
			description = function(): string
				local n = count()
				return if n > 0
					then ui.t("settings.providers.add.description", { n = n }):get()
					else ui.t("settings.providers.add.description_none"):get()
			end,
			trail = ds.SearchField {
				value = query,
				placeholder = ui.t("settings.providers.add.search"),
				name = ui.t("settings.providers.add.search"),
				size = "sm",
				w = sizes.FIELD.search,
				autofocus = true,
			},
			ui.presence(function(): string
				return registry.now:get().state
			end, body, { w_full = true, enter = motion.timed({ opacity = { 0, 1 } }, "instant"), exit = motion.timed({ opacity = 0 }, "instant", "exit"), mode = "wait" }),
		}
	)
end

local function runs(a: registry.Agent, device: string): string
	local r, k = a.readiness, a.kind
	if r == "no-build" or not k then
		return ui.t("settings.providers.add.runs.none", { device = device }):get()
	elseif k == "binary" then
		return ui.t("settings.providers.add.runs.binary", { device = device, host = a.host or "" }):get()
	elseif k == "npx" then
		return ui.t(if r == "needs-node" then "settings.providers.add.runs.npx_missing" else "settings.providers.add.runs.npx", { device = device }):get()
	end
	return ui.t(if r == "needs-uv" then "settings.providers.add.runs.uvx_missing" else "settings.providers.add.runs.uvx", { device = device }):get()
end

local function checked(a: registry.Agent): string
	if a.checksum == true then
		return ui.t("settings.providers.add.checked.sha"):get()
	elseif a.checksum == false then
		return ui.t("settings.providers.add.checked.none"):get()
	elseif a.kind == "npx" then
		return ui.t("settings.providers.add.checked.npm", { version = a.version }):get()
	elseif a.kind == "uvx" then
		return ui.t("settings.providers.add.checked.pypi", { version = a.version }):get()
	end
	return ""
end

local function facts(a: registry.Agent, device: string): Node
	local items: { any } = {}
	if a.by ~= "" then
		table.insert(items, { key = ui.t("settings.providers.add.fact.by"), value = a.by })
	end
	table.insert(items, { key = ui.t("settings.providers.add.fact.version"), value = a.version })
	if a.license then
		table.insert(items, { key = ui.t("settings.providers.add.fact.license"), value = a.license })
	end
	if a.source and a.source_url then
		local url = a.source_url :: string
		table.insert(items, {
			key = ui.t("settings.providers.add.fact.source"),
			value = ds.Link {
				a.source :: string,
				external = true,
				href = url,
				size = "sm",
				tone = "quiet",
				on_click = function()
					host.invoke("open_url", url)
				end,
			},
		})
	end
	table.insert(items, { key = ui.t("settings.providers.add.fact.runs"), value = runs(a, device) })
	local check = checked(a)
	if check ~= "" then
		table.insert(items, { key = ui.t("settings.providers.add.fact.checked"), value = check })
	end
	table.insert(items, { key = ui.t("settings.providers.add.fact.models"), value = ui.t("settings.providers.add.models", { name = a.name }):get() })
	table.insert(items, { key = ui.t("settings.providers.add.fact.sign_in"), value = ui.t("settings.providers.add.sign_in"):get() })
	return ds.Settings.Section {
		ds.Settings.Group {
			ui.column { w_full = true, px = "$space.4", py = "$space.3", ds.KeyValue { items = items, key_width = 84 } },
		},
	}
end

function M.visit(id: string)
	local phase = ui.state(`settings_add_agent_phase_{id}`, "idle")
	if phase:peek() ~= "adding" then
		phase:set("idle")
	end
end

function M.agent_page(id: string, nav: Nav): Node
	local first = registry.find(id)
	if not first then
		return sub_page(
			back(ui.t("settings.providers.add.title"), "add", nav),
			ds.EmptyState {
				icon = "search",
				title = ui.t("settings.providers.add.gone_title"),
				body = ui.t("settings.providers.add.gone_body"),
				size = "sm",
			}
		)
	end
	local a = first :: registry.Agent
	local device = nav.device()
	local phase = ui.state(`settings_add_agent_phase_{id}`, "idle")
	local reason = ui.state(`settings_add_agent_reason_{id}`, "")
	local removing = ui.state(`settings_add_agent_removing_{id}`, false)
	local function now(): registry.Agent
		return registry.find(id) or a
	end
	local function add()
		phase:set("adding")
		registry.add(id):after(function()
			phase:set("added")
		end, function(err: any)
			local m = if type(err) == "table" then err.message else tostring(err)
			reason:set(if m == "offline" then "" else m or "")
			phase:set("failed")
		end)
	end
	local function busy(): boolean
		return phase:get() == "adding" or now().adding
	end
	local function shown(): string
		local p = phase:get()
		if p == "added" or p == "failed" then
			return p
		end
		local now_a = now()
		if busy() or not now_a.added then
			return "offer"
		end
		return if now_a.added ~= now_a.version then "outdated" else "on_device"
	end
	local function outcome(k: string): Node
		if k == "added" then
			return ds.Callout {
				tone = "success",
				title = ui.t("settings.providers.add.added_title", { name = a.name }),
				body = ui.t("settings.providers.add.added_body", { device = device }),
				action = {
					label = ui.t("settings.providers.add.open_providers"),
					on_click = function()
						nav.go("agents")
					end,
				},
			}
		elseif k == "failed" then
			return ds.Callout {
				tone = "danger",
				title = ui.t("settings.providers.add.failed_title", { name = a.name }),
				body = function(): string
					local why = reason:get()
					return if why == ""
						then ui.t("settings.providers.add.failed_offline", { device = device }):get()
						else ui.t("settings.providers.add.failed_body", { reason = why, device = device }):get()
				end,
				action = {
					label = ui.t("settings.providers.add.try_again"),
					on_click = add,
				},
			}
		elseif k == "on_device" or k == "outdated" then
			local outdated = k == "outdated"
			return ds.Settings.Group {
				ds.Settings.Row {
					label = ui.t("settings.providers.add.on_device", { device = device }),
					description = function(): string
						local n = now()
						return if outdated
							then ui.t("settings.providers.add.outdated", { version = n.added or "", latest = n.version }):get()
							else ui.t("settings.providers.add.installed", { version = n.added or "" }):get()
					end,
					lead = ds.ProviderCard.disc(ds.Icon { name = "check", size = "md" }, "success"),
					control = ui.row {
						gap = "$space.2",
						items = "center",
						ds.Button {
							ui.t("settings.providers.add.remove"),
							tone = "ghost",
							size = "sm",
							on_click = function()
								removing:set(true)
							end,
						},
						if outdated
							then ds.Button {
								ui.t("settings.providers.add.update_to", { version = a.version }),
								tone = "secondary",
								size = "sm",
								on_click = add,
							}
							else nil,
					},
				},
			}
		end
		local ready = a.readiness == "ready"
		return ui.column {
			w_full = true,
			gap = "$space.3",
			ui.row {
				w_full = true,
				gap = "$space.2",
				items = "start",
				px = ds.Settings.inset(),
				color = "$text.tertiary",
				ds.Icon { name = "shield-check", size = "sm", mt = "$zeron.space.hair" },
				Text {
					ui.t("settings.providers.add.consent", { name = a.name, device = device }),
					style = "caption",
					tone = "inherit",
					grow = 1,
					min_w = 0,
					wrap = true,
				},
			},
			ui.row {
				w_full = true,
				justify = "end",
				gap = "$space.3",
				items = "center",
				ui.show(busy, ds.Hint { ui.t("settings.providers.add.adding_hint") }),
				ds.Button {
					ui.t("settings.providers.add.add", { device = device }),
					disabled = not ready,
					busy = busy,
					on_click = add,
				},
			},
		}
	end
	return ui.column {
		w_full = true,
		sub_page(
			back(ui.t("settings.providers.add.title"), "add", nav),
			ds.Settings.Page {
				title = a.name,
				description = a.about,
				trail = ds.AgentMark { label = a.name, seed = a.id, icon = a.icon, size = 48 },
				facts(a, device),
				ui.presence(shown, outcome, motion.swap({ w_full = true })),
			}
		),
		ds.Dialog {
			open = removing,
			title = ui.t("settings.providers.add.remove_title", { name = a.name, device = device }),
			body = ui.t("settings.providers.add.remove_body"),
			tone = "danger",
			confirm = {
				label = ui.t("settings.providers.add.remove"),
				on_click = function()
					registry.remove(id):after(function()
						phase:set("idle")
					end, function()
						reason:set("")
						phase:set("idle")
					end)
				end,
			},
		},
	}
end

function M.own_page(nav: Nav): Node
	local name = ui.state("settings_own_agent_name", "")
	local command = ui.state("settings_own_agent_command", "")
	local env = ui.state("settings_own_agent_env", "")
	local phase = ui.state("settings_own_agent_phase", "idle")
	local why = ui.state("settings_own_agent_why", "")
	local device = nav.device()
	local function ready(): boolean
		return string.match(name:get(), "%S") ~= nil and string.match(command:get(), "%S") ~= nil and phase:get() ~= "adding"
	end
	local function add()
		if not ready() then
			return
		end
		phase:set("adding")
		registry.add_own(name:peek(), command:peek(), env:peek()):after(function()
			phase:set("idle")
			name:set("")
			command:set("")
			env:set("")
			nav.go("agents")
		end, function(err: any)
			local m = if type(err) == "table" then err.message else tostring(err)
			why:set(if m == "offline" then "" else m or "")
			phase:set("failed")
		end)
	end
	return sub_page(
		back(ui.t("settings.providers.add.title"), "add", nav),
		ds.Settings.Page {
			title = ui.t("settings.providers.add.own.title"),
			description = ui.t("settings.providers.add.own.description", { device = device }),
			ds.Settings.Group {
				ds.Settings.Row {
					label = ui.t("settings.providers.add.own.name"),
					description = ui.t("settings.providers.add.own.name_hint"),
					control = ds.TextField {
						value = name,
						name = ui.t("settings.providers.add.own.name"),
						placeholder = ui.t("settings.providers.add.own.name_placeholder"),
						w = ui.theme.get("zeron.settings.control") :: number,
						autofocus = true,
					},
				},
				ds.Settings.Row {
					label = ui.t("settings.providers.add.own.command"),
					description = ui.t("settings.providers.add.own.command_hint"),
					stacked = true,
					control = ds.TextArea {
						value = command,
						name = ui.t("settings.providers.add.own.command"),
						placeholder = "~/code/halcyon-agent/bin/agent --acp",
						mono = true,
						rows = 1,
						max_rows = 3,
						w_full = true,
					},
				},
				ds.Settings.Row {
					label = ui.t("settings.providers.add.own.env"),
					description = ui.t("settings.providers.add.own.env_hint", { device = device }),
					stacked = true,
					control = ds.TextArea {
						value = env,
						name = ui.t("settings.providers.add.own.env"),
						placeholder = "OPENAI_API_KEY=sk-…",
						mono = true,
						rows = 2,
						max_rows = 6,
						w_full = true,
					},
				},
			},
			ui.show(function()
				return phase:get() == "failed"
			end, ds.Callout {
				tone = "danger",
				title = ui.t("settings.providers.add.own.failed"),
				body = function(): string
					local w = why:get()
					return if w == ""
						then ui.t("settings.providers.add.failed_offline", { device = device }):get()
						else ui.t("settings.providers.add.failed_body", { reason = w, device = device }):get()
				end,
			}),
			ui.row {
				w_full = true,
				justify = "end",
				ds.Button {
					ui.t("settings.providers.add.add", { device = device }),
					disabled = function(): boolean
						return not ready()
					end,
					busy = function(): boolean
						return phase:get() == "adding"
					end,
					on_click = add,
				},
			},
		}
	)
end

return M
