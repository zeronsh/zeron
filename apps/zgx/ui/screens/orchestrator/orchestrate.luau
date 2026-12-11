--!strict
-- Orchestrate, a group of every chat's panel home (screens/panel/home):
-- a plain chat's, and a bot's under its profile; never a crew thread's.
--
-- Off, one row and its switch, and what orchestrating gives it. Turned on,
-- its limits first, before anything starts: its crew's size (threads at
-- once), the machines its threads run on, what its agent asks the person
-- before, whether it stops by itself once the work is done, and a flow to
-- follow (its own, a bot's; else one of the account's, made its own); Start
-- (one `orchestrateChat`, its limits with it) or Cancel. Orchestrating, how
-- its crew stands, its limits in a sentence (Edit opens them again), a row
-- a crew thread (its chat), and its board (its Tasks, in its profile's
-- place). Turned off, asked first, in place: it goes back to a chat,
-- nothing deleted; its threads still working let finish (it says so until
-- they have, with a way to keep orchestrating) or stopped
-- (actions.stand_down).
--
--   Orchestrate { session = chat id }
--   M.adjust(chat, seed)   its limits opened, filled from an agent's proposal

local ds = require("@ds")
local locale = require("@ds/locale")
local status = require("@ds/status")
local PanelHome = require("@ds/panel_home")
local OrchChips = require("@ds/orch_chips")
local MapModel = require("@ds/orch_map_model")
local data = require("@ds/orch_data")
local orchestration = require("@account/orchestration")
local sessions = require("@account/sessions")
local rows = require("@account/rows")
local actions = require("@app/screens/orchestrator/actions")
local flows = require("@app/screens/orchestrator/flows")
local NeedsYou = require("@app/screens/control/needs")

local M = {}

-- Crew threads at once, to start with (New orchestrator's).
local AT_ONCE = 3
-- No flow: it decides how to go about it.
local NONE = "none"
local FLOW, STARTER = "flow:", "starter:"
-- Under way: its crew counts these as working.
local WORKING: { [string]: boolean } = { working = true, connecting = true, waiting = true }

-- What its agent may be told to ask the person before, in the agent's
-- words (what is sent), and how each reads here; the first two ticked to
-- start with.
local ASKS = {
	{ word = "publishing or merging", label = "orch.orchestrate.ask.publish", first = true },
	{ word = "touching anything outside this project", label = "orch.orchestrate.ask.outside", first = true },
	{ word = "starting each new thread", label = "orch.orchestrate.ask.thread", first = false },
}

-- Where each chat's group is, by its id (kept across a reload): as it
-- stands (nil), its limits open ("limits"; "edit" while it orchestrates),
-- on its way ("starting", "stopping"), or asked to stand down ("down").
local steps = ui.state("orch_orchestrate_step", {} :: { [string]: string })

-- Limits handed in, by chat id, for its group to open with: an agent's
-- proposal to orchestrate, adjusted before it starts (`ask` answers it).
export type Seed = {
	ask: string,
	devices: { string }?,
	max_running: number?,
	ask_before: { string }?,
	until_done: boolean?,
}
local seeds = ui.state("orch_orchestrate_seed", {} :: { [string]: Seed })

function M.adjust(chat: string, seed: Seed)
	ui.batch(function()
		seeds:set_key(chat, seed)
		steps:set_key(chat, "limits")
	end)
	-- (Required here: panel_tabs requires this module.)
	local tabs = (require :: any)("@app/screens/orchestrator/panel_tabs")
	tabs.profile(chat)
end

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

-- A device's name.
local function device_name(id: string?): string?
	for _, d in sessions.now:get().devices or {} do
		if d.id == id then
			return d.name
		end
	end
	return id
end

-- "a", "a and b", "a, b and c".
local function listed(names: { string }): string
	if #names <= 1 then
		return names[1] or ""
	end
	return s("bots.profile.and", { first = table.concat(names, ", ", 1, #names - 1), last = names[#names] })
end

-- Its crew threads, each with its chat and how it stands (tracked).
local function crew_of(id: string): { any }
	local chats = data.chats(sessions.now:get())
	local out: { any } = {}
	for _, m in (orchestration.now:get() or {}).crew or {} do
		if m.orchestrator_id == id and not m.released then
			local c = chats[m.chat_id]
			local st = MapModel.status_of(c)
			table.insert(out, { id = m.chat_id, chat = c, status = if WORKING[st] then "working" else st })
		end
	end
	table.sort(out, function(a: any, b: any): boolean
		local wa, wb = a.status == "working", b.status == "working"
		if wa ~= wb then
			return wa
		end
		return tostring(a.id) < tostring(b.id)
	end)
	return out
end

M.Orchestrate = ui.component(function(props: { session: string }): Node
	local id = props.session
	local function step(): string
		return steps:get()[id] or ""
	end
	local function go(to: string?)
		steps:set_key(id, to)
	end
	local function orchestrating(): boolean
		return orchestration.has_crew(rows.orchestrator(id))
	end
	-- (Standing down as its threads finish.)
	local function finishing(): boolean
		local o = rows.orchestrator(id)
		return orchestration.has_crew(o) and o.stands_down == "after_crew"
	end
	local crew = ui.computed(function(): { any }
		return crew_of(id)
	end)
	local function working(): { any }
		local out: { any } = {}
		for _, m in crew:get() do
			if m.status == "working" then
				table.insert(out, m)
			end
		end
		return out
	end
	-- (On its way: held until the engine says so.)
	ui.effect(function()
		local st, on = step(), orchestrating()
		if (st == "starting" and on) or (st == "stopping" and (not on or finishing())) then
			ui.after(0, function()
				if steps:peek()[id] == st then
					go(nil)
				end
			end)
		end
	end)

	-- Its limits, as being chosen.
	local size = ui.use_state(AT_ONCE)
	local chosen = ui.use_state({} :: { [string]: boolean })
	local flow = ui.use_state(NONE)
	local mode = ui.use_state("finish")
	-- What it asks before (ticked, by word), words of its own beyond ours,
	-- whether it stops by itself, and the proposal its Start answers.
	local asks = ui.use_state({} :: { [string]: boolean })
	local extra = ui.use_state({} :: { string })
	local until_done = ui.use_state(false)
	local answering = ui.use_state(nil :: string?)
	local function own(): string?
		local c = rows.chat(id)
		return c and c.device
	end
	-- None chosen is its own device (the engine's empty list): that one
	-- shows ticked, never "runs nowhere".
	local function shown(): { [string]: boolean }
		local set = chosen:get()
		if next(set) ~= nil then
			return set
		end
		local mine = own()
		return if mine then { [mine] = true } else {}
	end
	local function devices(): { string }
		local out: { string } = {}
		for d, on in chosen:peek() do
			if on then
				table.insert(out, d)
			end
		end
		table.sort(out)
		if #out == 1 and out[1] == own() then
			return {}
		end
		return out
	end
	-- Its words ticked: ours as given, any other its own.
	local function ticked(words: { string }?): ({ [string]: boolean }, { string })
		local on: { [string]: boolean } = {}
		local more: { string } = {}
		for _, w in words or {} do
			on[w] = true
			local ours = false
			for _, a in ASKS do
				ours = ours or a.word == w
			end
			if not ours then
				table.insert(more, w)
			end
		end
		return on, more
	end
	local function fill(editing: boolean, seed: Seed?)
		local o = rows.orchestrator(id)
		local policy = (seed or (editing and o and o.crew) or {}) :: any
		local set: { [string]: boolean } = {}
		for _, d in policy.devices or {} do
			set[d] = true
		end
		local words: { string }? = nil
		if seed then
			words = seed.ask_before
		elseif editing then
			words = (o and o.ask_before) or {}
		else
			words = {}
			for _, a in ASKS do
				if a.first then
					table.insert(words :: { string }, a.word)
				end
			end
		end
		local on, more = ticked(words)
		ui.batch(function()
			size:set(if seed or editing then policy.max_running or 0 else AT_ONCE)
			chosen:set(set)
			flow:set(NONE)
			asks:set(on)
			extra:set(more)
			until_done:set(
				if seed then seed.until_done == true else editing and o ~= nil and o.stands_down == "when_done"
			)
			answering:set(if seed then seed.ask else nil)
		end)
	end
	-- (Handed limits: taken once, as the group shows.)
	ui.effect(function()
		local seed = seeds:get()[id]
		if seed then
			ui.after(0, function()
				if seeds:peek()[id] == seed then
					fill(false, seed)
					seeds:set_key(id, nil)
				end
			end)
		end
	end)
	-- What it asks before, ours first, as sent.
	local function asked(): { string }
		local on = asks:peek()
		local out: { string } = {}
		for _, a in ASKS do
			if on[a.word] then
				table.insert(out, a.word)
			end
		end
		for _, w in extra:peek() do
			if on[w] then
				table.insert(out, w)
			end
		end
		return out
	end

	local function on_switch(on: boolean)
		local st = step()
		if on then
			if st == "down" then
				go(nil)
			elseif finishing() then
				actions.keep(id)
			elseif not orchestrating() then
				fill(false)
				go("limits")
			end
			return
		end
		if st == "limits" then
			go(nil)
		elseif orchestrating() and not finishing() then
			mode:set("finish")
			go("down")
		end
	end
	local function switch_on(): boolean
		local st = step()
		if st == "limits" or st == "starting" then
			return true
		elseif st == "down" or st == "stopping" then
			return false
		end
		return orchestrating() and not finishing()
	end
	local function start()
		local n = size:peek()
		local p: actions.Orchestrate = {
			devices = devices(),
			max_running = if n > 0 then n else nil,
			ask_before = asked(),
			until_done = until_done:peek(),
		}
		if step() == "edit" then
			actions.set_limits(id, p)
			go(nil)
			return
		end
		local f = flow:peek()
		if string.sub(f, 1, #FLOW) == FLOW then
			p.flow = string.sub(f, #FLOW + 1)
		elseif string.sub(f, 1, #STARTER) == STARTER then
			p.starter = string.sub(f, #STARTER + 1)
		end
		p.ask = answering:peek()
		go("starting")
		actions.orchestrate(id, p, function(ok: boolean)
			if not ok and steps:peek()[id] == "starting" then
				go(nil)
			end
		end)
	end
	local function stand_down()
		go("stopping")
		actions.stand_down(id, if #working() > 0 and mode:peek() == "finish" then "finish" else "now")
	end

	-- What it can follow: none (it decides), a bot's own flows, else the
	-- account's to start from.
	local function flow_options(): { any }
		local out: { any } = { { value = NONE, label = s("orch.orchestrate.flow_none") } }
		if rows.orchestrator(id) then
			for _, e in flows.list(id) do
				if not e.legacy and e.name ~= "" then
					table.insert(out, { value = FLOW .. e.id, label = e.name })
				end
			end
			return out
		end
		for _, st in flows.starters() do
			if st.value ~= flows.BLANK then
				table.insert(out, { value = STARTER .. st.value, label = st.label })
			end
		end
		return out
	end
	local function device_options(): { any }
		local out: { any } = {}
		for _, d in sessions.now:get().devices or {} do
			if not d.cloud then
				table.insert(out, { value = d.id, label = d.name })
			end
		end
		return out
	end

	-- Under the row's words, on their edge.
	local function under(node: Node, nid: string?): Node
		return ui.row {
			id = nid,
			w_full = true,
			px = "$space.2",
			gap = "$space.3",
			items = "start",
			ui.div { w = PanelHome.ICON, shrink = 0 },
			ui.column { grow = 1, min_w = 0, node },
		}
	end
	local function words(text: () -> string, wid: string?): Node
		return ds.Text { text, id = wid, style = "caption", tone = "tertiary", wrap = true, w_full = true }
	end
	local function label(): string
		if step() == "down" then
			return s("orch.orchestrate.stop_title")
		elseif finishing() then
			return s("orch.orchestrate.finishing")
		elseif orchestrating() and step() ~= "stopping" then
			return s("orch.orchestrate.on")
		end
		return s("orch.orchestrate.off")
	end

	-- The switch's own state, as its chat stands (moved only by on_switch).
	local switch_state = ui.use_state(false)
	ui.effect(function()
		switch_state:set(switch_on())
	end)
	-- The row: its words, how its crew stands, its switch.
	local head = PanelHome.Row {
		id = "orch-orchestrate-row",
		icon = "users-group-rounded",
		label = label,
		trail = ui.row {
			items = "center",
			gap = "$space.3",
			shrink = 0,
			ui.show(
				function(): boolean
					return orchestrating() and step() == "" and #crew:get() > 0
				end,
				ds.Text {
					function(): string
						return s("bots.profile.working_of", { working = #working(), total = #crew:get() })
					end,
					style = "caption",
					tone = "tertiary",
					tabular = true,
				}
			),
			ds.Switch {
				value = switch_state,
				label = label,
				on_change = function(on: boolean)
					on_switch(on)
					switch_state:set(switch_on())
				end,
			},
		},
	}

	-- Its limits, before it starts or as it works.
	local limits = ui.column {
		id = "orch-orchestrate-limits",
		w_full = true,
		gap = "$space.4",
		px = "$space.2",
		pt = "$space.2",
		pb = "$space.1",
		ds.NumberStepper {
			value = size,
			min = 0,
			max = 32,
			label = ui.t("orch.orchestrate.size") :: any,
			unit = ui.t("orch.orchestrate.at_once") :: any,
			-- (0 is none: the engine's no limit.)
			zero_label = function(): string
				return s("orch.dialog.no_limit")
			end,
		},
		OrchChips {
			ids = "orch-orchestrate-devices",
			label = ui.t("orch.orchestrate.machines") :: any,
			chosen = shown,
			on_change = function(set: { [string]: boolean })
				chosen:set(set)
			end,
			options = device_options,
		},
		ui.column {
			id = "orch-orchestrate-asks",
			w_full = true,
			gap = "$space.2",
			role = "group",
			label = ui.t("orch.orchestrate.ask_before") :: any,
			ds.Text { ui.t("orch.orchestrate.ask_before") :: any, style = "caption", tone = "secondary" },
			ui.each(
				ui.computed(function(): { any }
					local out: { any } = {}
					for _, a in ASKS do
						table.insert(out, { word = a.word, label = a.label })
					end
					for _, w in extra:get() do
						table.insert(out, { word = w })
					end
					return out
				end),
				function(a: any): Node
					return ds.Checkbox {
						value = function(): boolean
							return asks:get()[a.word] == true
						end,
						label = if a.label then ui.t(a.label) :: any else a.word,
						on_change = function(on: boolean)
							asks:set_key(a.word, on or nil)
						end,
					}
				end,
				{
					key = function(a: any): string
						return a.word
					end,
					w_full = true,
					gap = "$space.2",
				}
			),
		},
		ds.Checkbox {
			value = until_done,
			label = ui.t("orch.orchestrate.until_done") :: any,
		},
		ui.show(
			function(): boolean
				return step() == "limits"
			end,
			ds.Select {
				value = flow,
				label = ui.t("orch.orchestrate.flow") :: any,
				options = flow_options,
				w_full = true,
			}
		),
		ui.row {
			w_full = true,
			gap = "$space.2",
			ds.Button {
				ui.text {
					function(): string
						return s(if step() == "edit" then "orch.dialog.save" else "orch.orchestrate.start")
					end,
					literal = true,
				},
				id = "orch-orchestrate-start",
				grow = 1,
				on_click = start,
			},
			ds.Button {
				ui.t("common.cancel") :: any,
				id = "orch-orchestrate-cancel",
				tone = "secondary",
				on_click = function()
					go(nil)
				end,
			},
		},
	}

	-- Orchestrating: its limits in a sentence, its crew, its board.
	local function summary(): string
		local o = rows.orchestrator(id)
		local policy = (o and o.crew) or {}
		local names: { string } = {}
		for _, d in policy.devices or {} do
			table.insert(names, device_name(d) or d)
		end
		if #names == 0 then
			table.insert(names, device_name(own()) or "")
		end
		local max = policy.max_running
		local said = if type(max) == "number" and max > 0
			then s("orch.orchestrate.summary", { n = max, machines = listed(names) })
			else s("orch.orchestrate.summary_any", { machines = listed(names) })
		local words = (o and o.ask_before) or {}
		if #words > 0 then
			said = `{said} {s("orch.orchestrate.summary_asks", { what = listed(words) })}`
		end
		if finishing() then
			said = `{said} {s("orch.orchestrate.summary_finishing")}`
		elseif o and o.stands_down == "when_done" then
			said = `{said} {s("orch.orchestrate.summary_until")}`
		end
		return said
	end
	local function thread(_m: any, _i: number, now: State<any>): Node
		local function cur(): any
			return now:get()
		end
		return PanelHome.Row {
			class = "orch-orchestrate-thread",
			lead = ui.presence(function(): string
				local st = cur().status
				return if st == "working" or status.KINDS[st :: any] then st else "idle"
			end, function(st: string): Node
				if st == "working" then
					return status.Spinner {}
				elseif st == "idle" then
					return ds.Icon { name = "chat-round-line", size = PanelHome.ICON }
				end
				return ds.StatusIcon { kind = st :: any }
			end),
			label = function(): string
				return rows.name(cur().id)
			end,
			trail = ds.Text {
				function(): string
					local info = status.KINDS[cur().status :: any]
					return if info then info.label else s("bots.profile.idle")
				end,
				style = "caption",
				tone = "tertiary",
				shrink = 0,
			},
			on_click = function()
				NeedsYou.open_chat(now:peek().id)
			end,
		}
	end
	local running = ui.column {
		id = "orch-orchestrate-on",
		w_full = true,
		gap = "$zeron.list.gap",
		under(ui.row {
			w_full = true,
			items = "center",
			gap = "$space.2",
			ui.column { grow = 1, min_w = 0, words(summary, "orch-orchestrate-summary") },
			ui.show(
				finishing,
				PanelHome.Action {
					id = "orch-orchestrate-resume",
					label = ui.t("orch.orchestrate.keep_on") :: any,
					on_click = function()
						actions.keep(id)
					end,
				},
				PanelHome.Action {
					id = "orch-orchestrate-edit",
					label = ui.t("common.edit") :: any,
					name = ui.t("orch.orchestrate.edit") :: any,
					on_click = function()
						fill(true)
						go("edit")
					end,
				}
			),
		}),
		ui.each(crew, thread, {
			key = function(m: any): string
				return m.id
			end,
			w_full = true,
			gap = "$zeron.list.gap",
		}),
		PanelHome.Row {
			id = "orch-orchestrate-board",
			icon = "checklist",
			tone = "muted",
			label = ui.t("orch.orchestrate.board") :: any,
			on_click = function()
				-- (Required here: panel_tabs requires this module.)
				local tabs = (require :: any)("@app/screens/orchestrator/panel_tabs")
				tabs.open(id, "tasks")
			end,
		},
	}

	-- Asked to stand down: what it means, its threads still working let
	-- finish or stopped.
	local down = ui.column {
		id = "orch-orchestrate-down",
		w_full = true,
		gap = "$space.3",
		px = "$space.2",
		pt = "$space.2",
		pb = "$space.1",
		ds.Text {
			function(): string
				local w = working()
				local said = s("orch.orchestrate.stop_body")
				if #w == 0 then
					return said
				end
				local names: { string } = {}
				for _, m in w do
					table.insert(names, rows.name(m.id))
				end
				return `{said} {s("orch.orchestrate.stop_working", { n = #w, names = listed(names) })}`
			end,
			style = "body",
			tone = "secondary",
			wrap = true,
			w_full = true,
		},
		ui.show(
			function(): boolean
				return #working() > 0
			end,
			ds.RadioGroup {
				value = mode,
				label = ui.t("orch.orchestrate.threads") :: any,
				options = {
					{ value = "finish", label = ui.t("orch.orchestrate.finish") :: any },
					{ value = "now", label = ui.t("orch.orchestrate.now") :: any },
				},
			}
		),
		ui.row {
			w_full = true,
			gap = "$space.2",
			ds.Button {
				ui.t("orch.orchestrate.stand_down") :: any,
				id = "orch-orchestrate-stand-down",
				grow = 1,
				on_click = stand_down,
			},
			ds.Button {
				ui.t("orch.orchestrate.keep") :: any,
				id = "orch-orchestrate-keep",
				tone = "secondary",
				on_click = function()
					go(nil)
				end,
			},
		},
	}

	return ui.column {
		id = "panel-home-orchestrate",
		w_full = true,
		gap = "$zeron.list.gap",
		hidden = function(): boolean
			-- (A crew thread is its orchestrator's to run.)
			return rows.member(id) ~= nil
		end,
		PanelHome.Heading { label = ui.t("orch.orchestrate.title") :: any },
		head,
		ui.show(
			function(): boolean
				return step() == "" and not orchestrating()
			end,
			under(
				words(function(): string
					return s("orch.orchestrate.about")
				end),
				"orch-orchestrate-about"
			)
		),
		ui.show(function(): boolean
			local st = step()
			return st == "limits" or st == "edit"
		end, limits),
		ui.show(function(): boolean
			return step() == "" and orchestrating()
		end, running),
		ui.show(function(): boolean
			return step() == "down"
		end, down),
	}
end)

return M
