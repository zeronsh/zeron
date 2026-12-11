--!strict
-- What a bot (or every bot: the account's defaults) may do with one
-- connector: its level (Off, Reads, Asks you, Allowed), then each of its
-- tools in two groups, Reads and Writes (by the tool's own read-only hint,
-- the connector's claim and said so; none is a write), each as its class
-- says or its own level, which only narrows its class. A bot's are never
-- looser than the account's: those choices are out of reach, and why is
-- said. A bot's own, changed from the account's, can be put back. A
-- connector Zeron can't hold calls of (a local program: `enforced` false)
-- says approval isn't enforced, and that while any level asks you or is
-- off it isn't given to the bot at all.
--
-- The tools are asked of the engine where the bot runs (`mcp.tools`), with
-- loading, failed (Retry) and not-available-yet said as such.
--
--   Levels {
--     server = fn -> server row,
--     own = fn -> grants (what's edited: a bot's own, or the defaults),
--     base = fn -> grants? (a bot's: the account's defaults; nil: editing
--                 the defaults themselves),
--     bot = fn -> bot row?,
--     device = fn -> device id? (where its tools are asked),
--     on_change = fn(grants),
--   }

local ds = require("@ds")
local locale = require("@ds/locale")
local mcp = require("@account/mcp")
local grants = require("@account/bots_grants")
local words = require("@app/screens/orchestrator/bot_words")
local editor = require("@app/screens/orchestrator/trigger_editor")

local M = {}

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

local RANK: { [string]: number } = { off = 0, reads = 1, ask = 2, allowed = 3 }
local TOOL_RANK: { [string]: number } = { off = 0, ask = 1, allowed = 2 }

-- Its connector's default for tools (`inherit`), then the tool levels.
local INHERIT = "inherit"

export type Props = {
	server: () -> any,
	own: () -> any,
	base: (() -> any)?,
	bot: (() -> any)?,
	device: (() -> string?)?,
	on_change: (any) -> (),
}

function M.Levels(props: Props): Node
	local function id(): string
		local sv = props.server()
		return if sv then sv.id else ""
	end
	local function base(): any
		return if props.base then props.base() else nil
	end
	-- The level shown: the bot's effective one, or the defaults'.
	local function effective(): any
		local b = base()
		return if b ~= nil then grants.effective(b, props.own()) else grants.effective(props.own(), nil)
	end
	local function ceiling(): number
		local b = base()
		return if b ~= nil then RANK[grants.connector_level(b, id())] else 3
	end
	local level = ui.use_state(grants.connector_level(effective(), id()))
	ui.effect(function()
		local now = grants.connector_level(effective(), id())
		if level:peek() ~= now then
			level:set(now)
		end
	end)
	local function level_options(): { any }
		local out = {}
		local most = ceiling()
		for _, l in words.LEVELS do
			table.insert(out, { value = l, label = words.level(l), disabled = RANK[l] > most })
		end
		return out
	end
	local function set_level(l: string)
		props.on_change(grants.with_level(props.own(), id(), l))
	end
	local function reset()
		local own = props.own()
		local out = if type(own) == "table" then table.clone(own) else {}
		local cs = table.clone(out.connectors or {})
		cs[id()] = nil
		out.connectors = cs
		props.on_change(out)
	end
	local function device(): string?
		return if props.device then props.device() else nil
	end
	ui.effect(function()
		local sv = id()
		if sv ~= "" then
			mcp.want_tools(sv, device())
		end
	end)
	local function tools(): any
		return mcp.tools_of(id(), device())
	end
	local function group(read: boolean): { any }
		local out: { any } = {}
		for _, t in tools().tools or {} do
			if (t.readOnly == true) == read then
				table.insert(out, t)
			end
		end
		return out
	end
	local function tool_row(t: any): Node
		local function own_level(): string?
			local c = ((props.own() or {}).connectors or {})[id()]
			return c and c.tools and c.tools[t.name]
		end
		local choice = ui.use_state((own_level() or INHERIT) :: string)
		ui.effect(function()
			local now = own_level() or INHERIT
			if choice:peek() ~= now then
				choice:set(now)
			end
		end)
		-- (Never looser than its class, nor, a bot's, than the account's.)
		local function tool_ceiling(): number
			local most = TOOL_RANK[grants.class_level(effective(), id(), t.readOnly == true)]
			local b = base()
			if b ~= nil then
				most = math.min(most, TOOL_RANK[grants.tool_level(b, id(), t.name, t.readOnly)])
			end
			return most
		end
		return ds.Settings.Row {
			label = t.name,
			description = function(): string
				local shown = grants.tool_level(effective(), id(), t.name, t.readOnly)
				local parts: { string } = {}
				if (t.description or "") ~= "" then
					table.insert(parts, t.description)
				end
				-- (A read by the connector's own word: said as such.)
				if t.readOnly == true and t.readOnlyFrom == "server" then
					table.insert(parts, s("bots.grants.claims_read"))
				end
				table.insert(parts, words.level(shown))
				return table.concat(parts, " · ")
			end,
			truncate = true,
			control_width = "md",
			control = ds.Select {
				value = choice,
				name = function(): string
					return s("bots.grants.tool_level", { tool = t.name })
				end,
				options = function(): { any }
					local most = tool_ceiling()
					return {
						{ value = INHERIT, label = s("bots.grants.as_connector") },
						{ value = "off", label = words.level("off"), disabled = false },
						{ value = "ask", label = words.level("ask"), disabled = TOOL_RANK.ask > most },
						{ value = "allowed", label = words.level("allowed"), disabled = TOOL_RANK.allowed > most },
					}
				end,
				on_change = function(v: any)
					props.on_change(grants.with_tool(props.own(), id(), t.name, if v == INHERIT then nil else v, base() ~= nil))
				end,
			},
		}
	end
	local function tools_group(read: boolean): Node
		local list = ui.computed(function(): { any }
			return group(read)
		end)
		return ui.show(function(): boolean
			return #list:get() > 0
		end, ds.Settings.Section {
			title = ui.t(if read then "bots.grants.reads" else "bots.grants.writes") :: any,
			description = ui.t(if read then "bots.grants.reads_hint" else "bots.grants.writes_hint") :: any,
			ds.Settings.Each(list, function(t: any): Node
				return tool_row(t)
			end, { key = function(t: any): string
				return t.name
			end }),
		})
	end
	local function changed(): boolean
		local b = base()
		return b ~= nil and ((props.own() or {}).connectors or {})[id()] ~= nil
	end
	-- A connector Zeron can't hold the calls of (the engine's `enforced`).
	local function not_enforced(): boolean
		local sv = props.server()
		return type(sv) == "table" and sv.enforced == false
	end
	return ui.column {
		id = "bot-levels",
		w_full = true,
		gap = "$space.5",
		ui.show(not_enforced, ui.div {
			id = "bot-levels-not-enforced",
			w_full = true,
			ds.Callout {
				tone = "warning",
				title = ui.t("bots.can_use.not_enforced") :: any,
				body = function(): string
					local b = base()
					-- (A bot's, any level held or off: not given to it.)
					if b ~= nil and grants.restricts(effective(), id()) then
						return s("bots.grants.withheld_body")
					end
					return s("bots.grants.local_body")
				end,
			},
		}),
		ds.Settings.Group {
			ds.Settings.Row {
				label = ui.t("bots.grants.level") :: any,
				description = function(): string
					local b = base()
					if b ~= nil and ceiling() < 3 then
						return s("bots.grants.ceiling", { level = words.level(grants.connector_level(b, id())) })
					end
					return s(`bots.grants.level_hint.{level:get()}`)
				end,
				control_width = "md",
				-- (A bot's own, changed: the way back to yours beside it.)
				control = ui.row {
					gap = "$space.2",
					items = "center",
					ui.show(changed, ds.IconButton {
						id = "bot-levels-reset",
						icon = "restart",
						label = ui.t("bots.grants.reset") :: any,
						size = "sm",
						tone = "quiet",
						on_click = reset,
					}),
					ds.Select {
						value = level,
						name = ui.t("bots.grants.level") :: any,
						options = level_options,
						on_change = function(v: any)
							set_level(v)
						end,
					},
				},
			},
		},
		ui.presence(function(): string
			return tools().state or "loading"
		end, function(kind: string): Node
			if kind == "loading" then
				return editor.loading(ui.t("bots.step.tools_loading") :: any)
			elseif kind == "unavailable" then
				return editor.note(ui.t("bots.step.tools_unavailable") :: any)
			elseif kind == "failed" then
				return ui.row {
					w_full = true,
					gap = "$space.2",
					items = "center",
					editor.note(ui.t("bots.step.tools_failed") :: any, true),
					ds.Button { ui.t("bots.trigger.log.retry") :: any, tone = "secondary", size = "sm", on_click = function()
						mcp.reload_tools(id(), device())
					end },
				}
			end
			return ui.column {
				w_full = true,
				gap = "$space.5",
				tools_group(true),
				tools_group(false),
			}
		end, { w_full = true }),
	}
end

return M
