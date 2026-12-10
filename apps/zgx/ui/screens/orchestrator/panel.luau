-- A bot's side panel, beside its conversation: a tab for each thing it has.
-- Tasks (screens/orchestrator/tasks) and Crew (ds/orch_crew_list), each
-- with its count, for an orchestrator (Tasks too for a bot with any); then,
-- for every bot, Runs when (screens/orchestrator/runs_when), Can use
-- (screens/orchestrator/can_use) and Memory (screens/orchestrator/memory).
-- Too narrow for every tab's words, the tabs not chosen show their glyph
-- alone (their name in their tooltip). A card opened shows its detail here
-- in their place (screens/orchestrator/detail), with a way back; a thread
-- opened (a Crew row, a card's Open thread or thread row) opens its chat.
-- Which tab shows and which sections are folded are kept for each bot
-- (screens/orchestrator/panel_state); a head chip opens it on its own tab
-- (`state.set(id, "tab", …)`).
--
--   Panel { of = fn -> id, crew = fn -> members, working = fn -> number,
--     needs = fn -> number, name_of = fn, device_name = fn, open_link = fn,
--     place = State<number> }   -- where the Tasks tab is scrolled

local ds = require("@ds")
local locale = require("@ds/locale")
local KeptScroll = require("@ds/kept_scroll")
local CrewList = require("@ds/orch_crew_list")
local orchestration = require("@account/orchestration")
local NeedsYou = require("@app/screens/control/needs")
local Tasks = require("@app/screens/orchestrator/tasks")
local Detail = require("@app/screens/orchestrator/detail")
local state = require("@app/screens/orchestrator/panel_state")
local RunsWhen = require("@app/screens/orchestrator/runs_when")
local CanUse = require("@app/screens/orchestrator/can_use")
local Memory = require("@app/screens/orchestrator/memory")
local Workflows = require("@app/screens/orchestrator/workflows")
local flows = require("@app/screens/orchestrator/flows")
local rows = require("@account/rows")

local M = {}

M.TABS = { "tasks", "crew", "workflows", "runs", "can_use", "memory" }

-- The room each tab takes with its words: past what the panel has, the tabs
-- not chosen show their glyph alone.
local TAB_ROOM = 96

-- Whether bot `id` has a crew, and whether it has tasks (tracked).
local function crewed(id: string): boolean
	return orchestration.has_crew(rows.orchestrator(id))
end
local function has_tasks(id: string): boolean
	return crewed(id) or Tasks.count(orchestration.now:get(), id) > 0
end

-- Whether bot `id` has a workflow (tracked).
local function has_flows(id: string): boolean
	return #flows.list(id) > 0
end

-- The tabs bot `id` shows now, in order.
function M.tabs_of(id: string): { string }
	local out: { string } = {}
	if has_tasks(id) then
		table.insert(out, "tasks")
	end
	if crewed(id) then
		table.insert(out, "crew")
	end
	if has_flows(id) then
		table.insert(out, "workflows")
	end
	table.insert(out, "runs")
	table.insert(out, "can_use")
	table.insert(out, "memory")
	return out
end

-- The tab it opens on: an orchestrator its Tasks, a bot what starts it.
function M.first_tab(id: string): string
	return if crewed(id) then "tasks" else "runs"
end

export type Props = {
	of: () -> string?,
	crew: () -> { any },
	needs: () -> number,
	name_of: (id: string?) -> string?,
	device_name: (id: string) -> string?,
	open_link: (link: any) -> (),
	place: State<number>,
	-- A workflow opened from its tab: the page's Flow view on it.
	open_flow: ((flow_id: string) -> ())?,
}

-- (A component: each orchestrator's tab, folds and scroll its own.)
local Body = ui.component(function(p: { props: Props, orch: string }): Node
	local props, id = p.props, p.orch
	-- (Its own, by name: never another orchestrator's.)
	local tab = ui.state(`orch_panel_tab:{id}`, state.peek(id).tab or M.first_tab(id))
	ui.effect(function()
		state.set(id, "tab", tab:get())
	end)
	-- (Set from elsewhere: a head chip opening it on its tab.)
	ui.effect(function()
		local kept = state.get(id).tab
		if kept and kept ~= tab:peek() then
			tab:set(kept)
		end
	end)
	-- A tab it no longer has (its crew taken away): its first.
	local function shown_tab(): string
		local t = tab:get()
		local all = M.tabs_of(id)
		return if table.find(all, t) then t else all[1]
	end
	local tabs_w = ui.use_state(0)
	local function roomy(): boolean
		local w = tabs_w:get()
		return w <= 0 or w >= TAB_ROOM * #M.tabs_of(id)
	end
	local fold = {
		open = function(key: string, default: boolean): boolean
			return not state.folded(id, key, not default)
		end,
		set = function(key: string, open: boolean)
			state.fold(id, key, not open)
		end,
	}
	local function open_detail(item: string)
		state.detail:set({ item = item })
	end
	-- A thread (Open thread, a card's thread row, a Crew row): its chat, in
	-- one click.
	local function open_thread(chat: string, message: string?)
		state.detail:set(nil)
		NeedsYou.open_chat(chat, message)
	end
	local kept = KeptScroll.use(props.place)
	-- The Crew tab's view and what's in it, measured: the room under its
	-- list, which Working fills before it folds (ds/orch_crew_list).
	local crew_view = ui.use_state(0)
	local crew_content = ui.use_state(0)
	local function measure(into: State<number>): (size: any, el: any) -> ()
		return function(size: any, _el: any)
			if math.abs(size.h - into:peek()) >= 1 then
				into:set(size.h)
			end
		end
	end
	local function scroller(sid: string, child: Node, keep: boolean, measured: boolean?): Node
		return ui.scroll {
			id = sid,
			w_full = true,
			grow = 1,
			min_h = 0,
			fade = { 12, 12 },
			fade_overflow = true,
			offset = if keep then kept.offset else nil,
			on_wheel = if keep then kept.on_wheel else nil,
			on_press = if keep then kept.on_press else nil,
			on_key = if keep then kept.on_key else nil,
			ui.column {
				w_full = true,
				on_resize = if keep then kept.on_resize elseif measured then measure(crew_content) else nil,
				px = "$space.2",
				pt = "$space.1",
				pb = "$space.6",
				child,
			},
		}
	end
	local function option(value: string, label: string, icon: string, count: (() -> number)?, when: (() -> boolean)?): any
		return {
			value = value,
			label = ui.t(label) :: any,
			icon = icon :: any,
			count = count,
			when = when,
			id = `orch-tab-{value}`,
			-- (Its words while there's room, or it's the one chosen.)
			label_when = function(): boolean
				return roomy() or shown_tab() == value
			end,
			tooltip = locale.s(label),
		}
	end
	local tabs = ui.row {
		id = "orch-panel-tabs",
		w_full = true,
		shrink = 0,
		px = "$space.3",
		pt = "$space.3",
		pb = "$space.2",
		items = "center",
		on_resize = function(size: any)
			if math.abs(size.w - tabs_w:peek()) >= 1 then
				tabs_w:set(size.w)
			end
		end,
		ds.Tabs {
			value = tab,
			chosen = function(v: any): boolean
				return v == shown_tab()
			end,
			look = "pill",
			size = "sm",
			label = ui.t("bots.panel.label") :: any,
			options = {
				option("tasks", "orch.panel.tasks", "checklist", function(): number
					return Tasks.count(orchestration.now:get(), id)
				end, function(): boolean
					return has_tasks(id)
				end),
				option("crew", "orch.panel.crew", "users-group-rounded", function(): number
					return #props.crew()
				end, function(): boolean
					return crewed(id)
				end),
				option("workflows", "bots.panel.workflows", "widget", nil, function(): boolean
					return has_flows(id)
				end),
				option("runs", "bots.panel.runs", "clock-circle"),
				option("can_use", "bots.panel.can_use", "plug-circle"),
				option("memory", "bots.panel.memory", "lightbulb-minimalistic"),
			},
		},
	}
	local tasks_props: Tasks.Props = {
		of = props.of,
		name_of = props.name_of,
		open_link = props.open_link,
		needs = props.needs,
		fold = fold,
		on_open_card = open_detail,
		on_open_thread = open_thread,
	}
	local tasks = scroller("orch-live", Tasks.Tasks(tasks_props), true)
	-- One of every bot's tabs: its content, scrolled.
	local function bot_tab(value: string, content: Node): Node
		return ui.column {
			id = `orch-panel-{value}`,
			w_full = true,
			grow = 1,
			min_h = 0,
			hidden = function(): boolean
				return shown_tab() ~= value
			end,
			ui.scroll {
				w_full = true,
				grow = 1,
				min_h = 0,
				fade = { 12, 12 },
				fade_overflow = true,
				ui.column {
					w_full = true,
					px = "$space.3",
					pt = "$space.1",
					pb = "$space.6",
					content,
				},
			},
		}
	end
	local crew = scroller("orch-crew-scroll", CrewList.CrewList {
		members = props.crew,
		-- The colour its crew's faces wear.
		hue = function(): number?
			for _, o in orchestration.orchestrators:get() do
				if o.id == id then
					return o.hue
				end
			end
			return nil
		end,
		asks = function(): { any }
			return (orchestration.now:get() or {}).asks or {}
		end,
		device_name = props.device_name,
		open = function(group: string): boolean
			return fold.open(`crew_{group}`, group ~= "idle")
		end,
		on_toggle = function(group: string, open: boolean)
			fold.set(`crew_{group}`, open)
		end,
		on_open = function(chat: string)
			open_thread(chat)
		end,
		room = function(): number
			local view = crew_view:get()
			return if view > 0 then view - crew_content:get() else 0
		end,
	}, false, true)
	return ui.column {
		w_full = true,
		h_full = true,
		ui.column {
			w_full = true,
			grow = 1,
			min_h = 0,
			hidden = function(): boolean
				return state.detail:get() ~= nil
			end,
			tabs,
			ui.column {
				id = "orch-panel-tasks",
				w_full = true,
				grow = 1,
				min_h = 0,
				hidden = function(): boolean
					return shown_tab() ~= "tasks"
				end,
				tasks,
			},
			ui.column {
				id = "orch-panel-crew",
				w_full = true,
				grow = 1,
				min_h = 0,
				on_resize = measure(crew_view),
				hidden = function(): boolean
					return shown_tab() ~= "crew"
				end,
				crew,
			},
			bot_tab("workflows", Workflows.Workflows {
				of = props.of,
				on_open = function(flow_id: string)
					local open = props.open_flow
					if open then
						open(flow_id)
					end
				end,
			}),
			bot_tab("runs", RunsWhen.RunsWhen { of = props.of }),
			bot_tab("can_use", CanUse.CanUse { of = props.of }),
			bot_tab("memory", Memory.Memory { of = props.of }),
		},
		ui.show(function(): boolean
			return state.detail:get() ~= nil
		end, Detail.Detail {
			-- (A card's detail is the board's: it takes the board's props.)
			board = Tasks.board_props(tasks_props),
			of = function(): any
				return state.detail:get()
			end,
			on_back = function()
				state.detail:set(nil)
			end,
		}),
	}
end)

function M.Panel(props: Props): Node
	-- (Made again for each orchestrator: its own tab and folds; a detail
	-- open on another's let go.)
	local last: string? = nil
	ui.effect(function()
		local id = props.of()
		if last ~= nil and last ~= id and state.detail:peek() ~= nil then
			state.detail:set(nil)
		end
		last = id
	end)
	return ui.presence(function(): string
		return props.of() or ""
	end, function(id: string): Node
		if id == "" then
			return ui.div {}
		end
		return Body { props = props, orch = id }
	end, { w_full = true, h_full = true, id = "orch-panel" })
end


return M
