--!strict
-- A bot's flow steps, as its page adds to the shipped flow editor
-- (ds/orch_flow_editor's `inspect`, `flags` and `step_line`):
--
--   the entry      Starts when: the triggers that start this flow (each in
--                  plain words, opening its editor), and Add a time or event
--   a Bot step     what it may use for this step: the connectors (never more
--                  than the bot may) and the skills, by name
--   an Action      the connector and its tool (the tool's list asked of the
--                  engine where the step runs: loading, failed and not
--                  available yet said as such), its arguments a line each
--                  (`name: value`, a value that reads as JSON taken as it,
--                  `{{steps.2.output}}` for an earlier step's output), and
--                  whether it waits for your approval
--   every step     where it runs (the bot's own machine unless said)
--
-- A step whose connector isn't on the machine it runs on is flagged, with
-- why: its card edged, counted in the toolbar, and Run asks first.
--
--   steps.inspect(bot, flow, id, node, change)   more of a step's inspector
--   steps.flags(bot, flow)                       { [step id] = why }
--   steps.line(bot, node)                        a card's second line, or nil
--   steps.parse_args(text) / steps.args_text(args)

local ds = require("@ds")
local locale = require("@ds/locale")
local Menu = require("@ds/menu")
local mcp = require("@account/mcp")
local sessions = require("@account/sessions")
local orchestration = require("@account/orchestration")
local grants = require("@account/bots_grants")
local words = require("@app/screens/orchestrator/bot_words")
local CanUse = require("@app/screens/orchestrator/can_use")
local editor = require("@app/screens/orchestrator/trigger_editor")

local M = {}

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

local function server_of(id: string?): any
	for _, sv in mcp.now:get().servers or {} do
		if sv.id == id then
			return sv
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

-- Where a step runs: its own machine, else its bot's.
local function where(bot: string?, n: any): string?
	if type(n.device_id) == "string" and n.device_id ~= "" then
		return n.device_id
	end
	return CanUse.host_of(bot)
end

-- `name: value` a line, a value that reads as JSON taken as it (a number,
-- true, a list), else as words. Nil and a locale key when a line isn't one.
function M.parse_args(text: string): (any, string?)
	local out: { [string]: any } = {}
	for line in string.gmatch(text .. "\n", "([^\n]*)\n") do
		local l = string.match(line, "^%s*(.-)%s*$") or ""
		if l ~= "" then
			local k, raw = string.match(l, "^([%w_%-%.]+)%s*:%s*(.*)$")
			if not k then
				return nil, "bots.step.args_error"
			end
			local v: string = raw or ""
			local value: any = v
			if string.match(v, "^[%[{]") or v == "true" or v == "false" or string.match(v, "^%-?%d+%.?%d*$") then
				local ok, decoded = pcall(function(): any
					return ui.json.decode(v)
				end)
				if ok and decoded ~= nil then
					value = decoded
				end
			end
			out[k] = value
		end
	end
	return out, nil
end

function M.args_text(args: any): string
	local keys: { string } = {}
	for k in (if type(args) == "table" then args else {}) :: { [string]: any } do
		table.insert(keys, k)
	end
	table.sort(keys)
	local out: { string } = {}
	for _, k in keys do
		local v = args[k]
		table.insert(out, `{k}: {if type(v) == "string" then v else ui.json.encode(v)}`)
	end
	return table.concat(out, "\n")
end

function M.flags(bot: string?, f: any): { [string]: string }
	local out: { [string]: string } = {}
	if type(f) ~= "table" then
		return out
	end
	for _, n in f.nodes or {} do
		local device = where(bot, n)
		local names: { string } = {}
		local function check(server_id: string?)
			local sv = server_of(server_id)
			if sv and not CanUse.on_machine(sv, device) then
				table.insert(names, sv.name)
			end
		end
		if n.kind == "action" and n.action then
			check(n.action.server)
		end
		for _, c in (n.uses and n.uses.connectors) or {} do
			check(c)
		end
		if #names > 0 then
			out[n.id] = s("bots.step.not_on", { what = table.concat(names, ", "), machine = device_name(device) })
		end
	end
	return out
end

function M.line(bot: string?, n: any): string?
	local elsewhere = type(n.device_id) == "string" and n.device_id ~= "" and n.device_id ~= CanUse.host_of(bot)
	local on = if elsewhere then s("bots.step.on", { machine = device_name(n.device_id) }) else nil
	if n.kind == "bot" then
		local own = s("bots.step.own_chat")
		return if on then `{own} · {on}` else own
	elseif n.kind == "action" then
		local a = n.action or {}
		local sv = server_of(a.server)
		local what = if (a.tool or "") ~= "" then `{if sv then sv.name else a.server} · {a.tool}` else s("bots.step.choose_tool")
		return if on then `{what} · {on}` else what
	end
	return on
end

-- The machines a step can run on: its bot's own first.
local function device_options(bot: string?): { any }
	local host = CanUse.host_of(bot)
	local out = { { value = "", label = s("bots.step.own_machine", { machine = device_name(host) }) } }
	for _, d in sessions.now:get().devices or {} do
		if not d.cloud and d.id ~= host then
			table.insert(out, { value = d.id, label = d.name })
		end
	end
	return out
end

-- What a bot may use: the connectors not Off for it.
local function usable(bot: string?): { any }
	local eff = CanUse.effective(bot)
	local out: { any } = {}
	for _, sv in mcp.now:get().servers or {} do
		if sv.enabled ~= false and grants.connector_level(eff, sv.id) ~= "off" then
			table.insert(out, sv)
		end
	end
	return out
end

local function runs_on(bot: string?, n: any, change: ((any) -> ()) -> ()): Node
	local value = ui.use_state((n.device_id or "") :: string)
	return ds.Select {
		value = value,
		label = ui.t("bots.step.runs_on") :: any,
		options = function(): { any }
			return device_options(bot)
		end,
		size = "sm",
		w_full = true,
		on_change = function(v: any)
			change(function(x: any)
				x.device_id = if v ~= "" then v else nil
			end)
		end,
	}
end

local function starts_when(bot: string?, flow_id: string?): Node
	local list = ui.computed(function(): { any }
		local out: { any } = {}
		for _, t in orchestration.triggers_of(bot) do
			local th = t["then"] or {}
			if th.kind == "start_flow" and th.flow_id == flow_id then
				table.insert(out, t)
			end
		end
		return out
	end)
	return ui.column {
		id = "bot-step-starts",
		w_full = true,
		gap = "$space.2",
		ds.Text { ui.t("bots.step.starts_when") :: any, style = "label", tone = "secondary" },
		ui.show(function(): boolean
			return #list:get() == 0
		end, Menu.Note { ui.t("bots.flows.by_hand") :: any }),
		ui.each(list, function(t: any, _i: number, now: State<any>): Node
			return ds.Tag {
				function(): string
					return words.source(now:get())
				end,
				icon = words.icon(t) :: any,
				size = "sm",
				on_click = function()
					editor.edit(now:peek())
				end,
			}
		end, { key = function(t: any): string
			return t.id
		end, direction = "row", flex_wrap = true, gap = "$space.2" }),
		ui.show(function(): boolean
			return flow_id ~= nil and bot ~= nil
		end, ui.row {
			ds.Button {
				ds.Icon { name = "plus", size = "sm" },
				ui.t("bots.runs.add") :: any,
				id = "bot-step-add-start",
				tone = "secondary",
				size = "sm",
				on_click = function()
					if bot and flow_id then
						editor.add(bot, flow_id)
					end
				end,
			},
		}),
	}
end

-- A Bot step: the connectors it may use for this step, and its skills.
local function bot_uses(bot: string?, n: any, change: ((any) -> ()) -> ()): Node
	local skills = ui.use_state(table.concat((n.uses and n.uses.skills) or {}, ", "))
	local function chosen(): { [string]: boolean }
		local out: { [string]: boolean } = {}
		local list = n.uses and n.uses.connectors
		if not list then
			for _, sv in usable(bot) do
				out[sv.id] = true
			end
			return out
		end
		for _, c in list do
			out[c] = true
		end
		return out
	end
	local picked = ui.use_state(chosen())
	local function write()
		local cs: { string } = {}
		for id, on in picked:peek() do
			if on then
				table.insert(cs, id)
			end
		end
		table.sort(cs)
		local ss: { string } = {}
		for name in string.gmatch(skills:peek(), "[^,%s]+") do
			table.insert(ss, name)
		end
		change(function(x: any)
			x.uses = { skills = ss, connectors = cs }
		end)
	end
	return ui.column {
		id = "bot-step-uses",
		w_full = true,
		gap = "$space.2",
		ds.Text { ui.t("bots.step.may_use") :: any, style = "label", tone = "secondary" },
		ui.each(ui.computed(function(): { any }
			return usable(bot)
		end), function(sv: any): Node
			return ds.Checkbox {
				label = sv.name,
				value = function(): boolean
					return picked:get()[sv.id] == true
				end,
				on_change = function(on: boolean)
					local now = table.clone(picked:peek())
					now[sv.id] = on
					picked:set(now)
					write()
				end,
			}
		end, { key = function(sv: any): string
			return sv.id
		end }),
		ds.TextField {
			value = skills,
			label = ui.t("bots.step.skills"),
			placeholder = function(): string
				return "triage, release-notes"
			end,
			hint = ui.t("bots.step.skills_hint") :: any,
			w_full = true,
			on_commit = function()
				write()
			end,
		},
	}
end

-- An Action: its connector, its tool, its arguments, and whether it waits
-- for you.
local function action_parts(bot: string?, n: any, change: ((any) -> ()) -> ()): Node
	local a = n.action or {}
	local server = ui.use_state((a.server or "") :: string)
	local tool = ui.use_state((a.tool or "") :: string)
	local args = ui.use_state(M.args_text(a.args))
	local args_error = ui.use_state(nil :: string?)
	local function device(): string?
		local d = n.device_id
		-- (Asked of the machine it runs on, unless that's this one.)
		return if d and d ~= sessions.now:get().here then d else nil
	end
	-- The tools of the connector chosen, asked as they show.
	ui.effect(function()
		local sv = server:get()
		if sv ~= "" then
			mcp.want_tools(sv, device())
		end
	end)
	local function tools(): any
		local sv = server:get()
		return if sv ~= "" then mcp.tools_of(sv, device()) else { state = "none", tools = {} }
	end
	local function set_call()
		change(function(x: any)
			local old = x.action or {}
			x.action = { server = server:peek(), tool = tool:peek(), args = old.args or {} }
		end)
	end
	-- Its arguments applied as typing rests (a line that isn't one said).
	local typed = 0
	local first = true
	ui.effect(function()
		local text = args:get()
		if first then
			first = false
			return
		end
		typed += 1
		local mine = typed
		ui.after(400, function()
			if mine ~= typed then
				return
			end
			local parsed, err = M.parse_args(text)
			args_error:set(err)
			if parsed then
				change(function(x: any)
					local old = x.action or {}
					x.action = { server = old.server or server:peek(), tool = old.tool or tool:peek(), args = parsed }
				end)
			end
		end)
	end)
	local function level(): string?
		local t = tool:get()
		if t == "" then
			return nil
		end
		local read_only: boolean? = nil
		for _, info in tools().tools or {} do
			if info.name == t then
				read_only = info.readOnly
			end
		end
		return grants.tool_level(CanUse.effective(bot), server:get(), t, read_only)
	end
	return ui.column {
		id = "bot-step-action",
		w_full = true,
		gap = "$space.3",
		ds.Select {
			value = server,
			label = ui.t("bots.step.connector") :: any,
			placeholder = ui.t("bots.step.connector_pick") :: any,
			options = function(): { any }
				local out = {}
				for _, sv in usable(bot) do
					table.insert(out, { value = sv.id, label = sv.name })
				end
				return out
			end,
			size = "sm",
			w_full = true,
			on_change = function()
				tool:set("")
				set_call()
			end,
		},
		ui.presence(function(): string
			return tools().state or "loading"
		end, function(kind: string): Node
			if kind == "loading" then
				return Menu.Loading { label = ui.t("bots.step.tools_loading") :: any }
			elseif kind == "unavailable" then
				return Menu.Note { ui.t("bots.step.tools_unavailable") :: any }
			elseif kind == "failed" then
				return ui.row {
					w_full = true,
					gap = "$space.2",
					items = "center",
					Menu.Note { ui.t("bots.step.tools_failed") :: any, failed = true },
					ds.Button { ui.t("bots.trigger.log.retry") :: any, tone = "secondary", size = "sm", on_click = function()
						mcp.reload_tools(server:peek(), device())
					end },
				}
			elseif kind == "none" then
				return ui.div {}
			end
			return ds.Select {
				value = tool,
				label = ui.t("bots.step.tool") :: any,
				placeholder = ui.t("bots.step.tool_pick") :: any,
				options = function(): { any }
					local out = {}
					for _, info in tools().tools or {} do
						table.insert(out, { value = info.name, label = info.name })
					end
					return out
				end,
				size = "sm",
				w_full = true,
				on_change = function()
					set_call()
				end,
			}
		end, { w_full = true }),
		ui.show(function(): boolean
			return level() ~= nil
		end, ds.Text {
			function(): string
				local l = level()
				return if l == "ask" then s("bots.step.waits") elseif l == "off" then s("bots.step.off") else s("bots.step.runs")
			end,
			id = "bot-step-level",
			style = "caption",
			tone = "secondary",
			wrap = true,
		}),
		ds.TextArea {
			value = args,
			label = ui.t("bots.step.args") :: any,
			hint = function(): string
				return s("bots.step.args_hint", { example = "{{steps.2.output}}" })
			end,
			placeholder = ui.t("bots.step.args_placeholder") :: any,
			error = function(): string?
				local e = args_error:get()
				return if e then s(e) else nil
			end,
			rows = 3,
			max_rows = 10,
			w_full = true,
		},
	}
end

function M.inspect(bot: string?, flow_id: string?, _id: string, n: any, change: ((any) -> ()) -> ()): Node?
	if n.kind == "chief" then
		return starts_when(bot, flow_id)
	elseif n.kind == "finish" then
		return nil
	end
	local parts: { Node } = {}
	if n.kind == "bot" then
		table.insert(parts, bot_uses(bot, n, change))
	elseif n.kind == "action" then
		table.insert(parts, action_parts(bot, n, change))
	end
	if n.kind ~= "gate" then
		table.insert(parts, runs_on(bot, n, change))
	end
	local col: { [any]: any } = { w_full = true, gap = "$space.3" }
	for _, p in parts do
		table.insert(col, p)
	end
	return ui.column(col)
end

return M
