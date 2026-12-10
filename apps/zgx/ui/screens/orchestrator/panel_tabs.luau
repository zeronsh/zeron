-- A bot's things as tabs of its conversation's panel (screens/panel), where
-- a chat's files, terminals and side chats open: Tasks and Crew (an
-- orchestrator's), Workflows, Runs when, Can use and Memory. Each opens from
-- the panel's home (`Home`: its rows, under Bot) or the bot's head
-- (screens/orchestrator/head), and is closed, moved and kept like any tab.
-- A card opens as a tab of its own (the board's detail of it), as does a
-- workflow (the shipped editor), the panel expanded to give it room.
--
--   tabs.open(bot, kind, data?)    its panel, open on that tab: "tasks",
--                                  "crew", "workflows", "runs", "can_use",
--                                  "memory"; "flow" with { flow = id };
--                                  "card" with { item = id }
--   tabs.title(kind, data)         a card's or a workflow's tab's name, as
--                                  it is now
--   tabs.Tab { kind, data, close } a tab's content (screens/panel draws it
--                                  for a tab of plugin "orchestrators")
--   tabs.Home { session }          the panel home's rows for a bot's chat
--   tabs.is_bot(chat)              whether a chat is a bot's own (tracked)
--   tabs.seed(bot)                 an orchestrator's first showing here: its
--                                  panel open on its Tasks

local ds = require("@ds")
local locale = require("@ds/locale")
local data = require("@ds/orch_data")
local decide = require("@ds/orch_decide")
local Links = require("@ds/links")
local KeptScroll = require("@ds/kept_scroll")
local CrewList = require("@ds/orch_crew_list")
local BoardDetail = require("@ds/orch_board_detail")
local Flow = require("@ds/orch_flow")
local FlowEditor = require("@ds/orch_flow_editor")
local PanelHome = require("@ds/panel_home")
local toast = require("@ds/toast")
local orchestration = require("@account/orchestration")
local sessions = require("@account/sessions")
local rows = require("@account/rows")
local store = require("@app/screens/chat/store")
local NeedsYou = require("@app/screens/control/needs")
local Tasks = require("@app/screens/orchestrator/tasks")
local RunsWhen = require("@app/screens/orchestrator/runs_when")
local CanUse = require("@app/screens/orchestrator/can_use")
local Memory = require("@app/screens/orchestrator/memory")
local Workflows = require("@app/screens/orchestrator/workflows")
local Steps = require("@app/screens/orchestrator/steps")
local flows = require("@app/screens/orchestrator/flows")
local folds = require("@app/screens/orchestrator/panel_state")
local words = require("@app/screens/orchestrator/bot_words")

local M = {}

M.PLUGIN = "orchestrators"

-- Each kind's tab: its name's key and its glyph.
local KINDS: { [string]: { title: string, icon: string } } = {
	tasks = { title = "orch.panel.tasks", icon = "checklist" },
	crew = { title = "orch.panel.crew", icon = "users-group-rounded" },
	workflows = { title = "bots.panel.workflows", icon = "widget" },
	runs = { title = "bots.panel.runs", icon = "clock-circle" },
	can_use = { title = "bots.panel.can_use", icon = "plug-circle" },
	memory = { title = "bots.panel.memory", icon = "lightbulb-minimalistic" },
	flow = { title = "bots.home.workflow", icon = "widget" },
	card = { title = "bots.home.task", icon = "checklist" },
}
M.KINDS = KINDS

function M.is_bot(chat: string?): boolean
	return chat ~= nil and rows.orchestrator(chat) ~= nil
end

local function crewed(id: string?): boolean
	return orchestration.has_crew(rows.orchestrator(id))
end
M.crewed = crewed

local function has_tasks(id: string?): boolean
	return crewed(id) or Tasks.count(orchestration.now:get(), id) > 0
end

-- The panel (screens/panel) and the window's layout, as the shell has them
-- (a fixture may mount a bot's tab alone).
local function panel(): any
	local ok, found = pcall(function(): any
		return (require :: any)("@app/screens/panel")
	end)
	return if ok then found else nil
end
local function shell_view(): any
	local ok, found = pcall(function(): any
		return (require :: any)("@app/screens/shell/view")
	end)
	return if ok then found else nil
end

-- A tab's name as it is now (tracked): a workflow's or a card's own, which
-- may change while its tab is open; nil for the others, named once.
function M.title(kind: string?, d: { [string]: any }?): string?
	if not d then
		return nil
	end
	if kind == "flow" then
		for _, e in flows.list(d.bot) do
			if e.id == d.flow and e.name ~= "" then
				return e.name
			end
		end
		-- (Just made: held here before the engine lists it.)
		local f: any = if type(d.flow) == "string" then flows.row_of(d.flow) else nil
		return if type(f) == "table" and type(f.name) == "string" and f.name ~= "" then f.name else nil
	elseif kind == "card" then
		local it = rows.item(d.item)
		return if it and type(it.title) == "string" and it.title ~= "" then it.title else nil
	end
	return nil
end

function M.open(bot: string?, kind: string, extra: { [string]: any }?)
	local k = KINDS[kind]
	local p: any = panel()
	if not bot or not k or p == nil or p.open_plugin_tab == nil then
		return
	end
	local key = kind
	local d: { [string]: any } = { bot = bot }
	if kind == "flow" then
		local flow = if extra then extra.flow else nil
		d.flow = flow
		key = `flow:{flow or ""}`
	elseif kind == "card" then
		local item = if extra then extra.item else nil
		d.item = item
		key = `card:{item or ""}`
	end
	d.key = key
	local title = M.title(kind, d) or locale.s(k.title)
	local open_tab: any = p.open_plugin_tab
	open_tab(bot, { plugin = M.PLUGIN, kind = kind, title = title, icon = k.icon, data = d })
	-- (A workflow's canvas wants the room: the panel over the conversation,
	-- its own control bringing it back beside it.)
	if kind == "flow" then
		local v = shell_view()
		if v and v.files:peek() and not v.expanded:peek() then
			v.toggle_expanded()
		end
	end
end

-- An orchestrator shown here for the first time: its panel open on its
-- Tasks, its Crew beside them (a bot's stays shut until asked for). Once:
-- closed after, it stays closed.
local seeded = ui.state("orch_panel_seeded", {} :: { [string]: boolean })
function M.seed(bot: string)
	if seeded:peek()[bot] or not crewed(bot) then
		return
	end
	seeded:set_key(bot, true)
	local state = require("@app/screens/panel/state")
	if panel() == nil or #state.of(`chat:{bot}`).tabs > 0 then
		return
	end
	M.open(bot, "crew")
	M.open(bot, "tasks")
end

-- A bot's tab's content, scrolled.
local function scrolled(id: string, content: Node): Node
	return ui.scroll {
		id = id,
		w_full = true,
		grow = 1,
		min_h = 0,
		fade = { 12, 12 },
		fade_overflow = true,
		ui.column {
			w_full = true,
			px = "$space.3",
			pt = "$space.2",
			pb = "$space.6",
			content,
		},
	}
end

local function said(key: string, tone: string)
	toast.show { title = locale.s(key), tone = tone :: any }
end

-- The models the composer's device offers, as `harness/model`, grouped by
-- agent: a flow block's choices.
local function model_options(): { any }
	local cat = store.catalog:get()
	local labels: { [string]: string } = {}
	for _, h in cat.harnesses or {} do
		labels[h.id] = h.label
	end
	local out: { any } = {}
	for _, m in cat.models or {} do
		table.insert(out, { value = m.value, label = m.label, group = labels[m.harness] or m.harness })
	end
	return out
end

-- A workflow, to edit: the engine's row (screens/orchestrator/flows), else
-- as kept on this device from before.
local function flow_tab(id: string, want: string?): Node
	local function of(): string?
		return id
	end
	local function entry(): any
		local list = flows.list(id)
		for _, e in list do
			if e.id == want then
				return e
			end
		end
		-- (Just made here, not yet in what the engine says: its row as held.)
		if want and flows.row_of(want) then
			return { id = want, name = "" }
		end
		return if want == nil then list[1] else nil
	end
	local function row_id(): string?
		local e = entry()
		return if e and not e.legacy then e.id else nil
	end
	local function latest_run(): any
		local rid = row_id()
		if rid then
			return orchestration.runs_of(rid)[1]
		end
		local o = rows.orchestrator(id)
		return o and o.flow_run
	end
	-- Its run as the editor shows it: its state, the step it's at and its
	-- name, and the steps whose cards are done.
	local function run(): any
		local r = latest_run()
		if type(r) ~= "table" then
			return nil
		end
		local done: { [string]: boolean } = {}
		for node, card in r.cards or {} do
			local it = rows.item(card)
			if it and it.state == "done" then
				done[node] = true
			end
		end
		local step: string? = nil
		if r.at and type(r.flow) == "table" then
			for _, n in r.flow.nodes or {} do
				if n.id == r.at then
					step = n.name
				end
			end
		end
		return { state = r.state, at = r.at, step = step, done = done }
	end
	local function shown(): any
		local rid = row_id()
		return if rid then flows.row_of(rid) else flows.of(id)
	end
	local function set(f: any)
		local rid = row_id()
		if rid then
			flows.set_row(rid, f)
		elseif not entry() and flows.rows() then
			-- (Its first: a row of its own.)
			want = flows.create(id, f).id
		else
			flows.set(id, f)
		end
	end
	return ui.column {
		id = "orch-flow-view",
		w_full = true,
		grow = 1,
		min_h = 0,
		FlowEditor.FlowEditor {
			flow = shown,
			on_change = set,
			-- A bot's own steps, and its crew's when it has one.
			kinds = function(): { string }
				return if crewed(id) then Flow.STEPS else Flow.BOT_STEPS
			end,
			inspect = function(nid: string, n: any, change: ((any) -> ()) -> ()): Node?
				return Steps.inspect(id, row_id(), nid, n, change)
			end,
			flags = function(): { [string]: string }
				return Steps.flags(id, shown())
			end,
			step_line = function(n: any): string?
				return Steps.line(id, n)
			end,
			hue = function(): number?
				local o = rows.orchestrator(id)
				return o and o.hue
			end,
			scope = of,
			models = model_options,
			on_start = function(kind: string)
				set(if kind == "default" then Flow.initial() else Flow.blank())
			end,
			run = run,
			on_run = function(task: string)
				-- (Its last edit there first: the run follows the flow as shown.)
				local rid = row_id()
				if rid then
					flows.flush_row(rid)
					orchestration.start_flow(id, rid, task):after(function() end, function()
						said("orch.flow.run.failed", "danger")
					end)
					return
				end
				flows.flush(id)
				orchestration.op({ op = "startFlow", orchestratorId = id, task = task }):after(
					function() end,
					function()
						said("orch.flow.run.failed", "danger")
					end
				)
			end,
			on_stop = function()
				if row_id() then
					local r = latest_run()
					orchestration.stop_flow(id, r and r.id):after(function() end, function()
						said("orch.flow.run.stop_failed", "danger")
					end)
					return
				end
				orchestration.op({ op = "stopFlow", orchestratorId = id }):after(function() end, function()
					said("orch.flow.run.stop_failed", "danger")
				end)
			end,
			on_import = function()
				flows.import_file(function(f: any, err: string?)
					if f then
						set(f)
						said("orch.flow.imported", "success")
					elseif err then
						said(err, "danger")
					end
				end)
			end,
			on_export = function()
				local f = shown()
				if f then
					flows.export_file(f, function(saved: boolean, err: string?)
						if saved then
							said("orch.flow.exported", "success")
						elseif err then
							said(err, "danger")
						end
					end)
				end
			end,
			on_save_template = function()
				local f = shown()
				if f then
					flows.save_template(f)
					said("orch.flow.template_saved", "success")
				end
			end,
		},
	}
end

export type TabProps = {
	kind: string,
	data: { [string]: any }?,
	-- Closes this tab (a card dropped or done leaves nothing to show).
	close: (() -> ())?,
}

-- (A component: each tab's folds, scroll and measures its own.)
local Tab = ui.component(function(props: TabProps): Node
	local d: { [string]: any } = props.data or {}
	local id: string = d.bot or ""
	local kind = props.kind
	local function of(): string?
		return id
	end
	if id == "" or not KINDS[kind] then
		return ui.div {}
	end
	if kind == "flow" then
		return flow_tab(id, d.flow)
	elseif kind == "workflows" then
		return scrolled(
			"orch-panel-workflows",
			Workflows.Workflows {
				of = of,
				on_open = function(flow_id: string)
					M.open(id, "flow", { flow = flow_id })
				end,
			}
		)
	elseif kind == "runs" then
		return scrolled("orch-panel-runs", RunsWhen.RunsWhen { of = of })
	elseif kind == "can_use" then
		return scrolled("orch-panel-can_use", CanUse.CanUse { of = of })
	elseif kind == "memory" then
		return scrolled("orch-panel-memory", Memory.Memory { of = of })
	end

	local chats = ui.computed(function(): { [string]: any }
		return data.chats(sessions.now:get())
	end)
	local function name_of(who: string?): string?
		return data.name_of(orchestration.now:get(), chats:get(), who)
	end
	-- A link of a card's or an ask's: a chat opened here, a web one outside.
	local function open_link(link: any)
		if link.kind == "chat" then
			NeedsYou.open_chat(link.target)
		elseif string.match(link.target or "", "^https?://") then
			Links.open(link.target)
		end
	end
	-- A thread (Open thread, a card's thread row, a Crew row): its chat.
	local function open_thread(chat: string, message: string?)
		NeedsYou.open_chat(chat, message)
	end
	local fold = {
		open = function(key: string, default: boolean): boolean
			return not folds.folded(id, key, not default)
		end,
		set = function(key: string, open: boolean)
			folds.fold(id, key, not open)
		end,
	}

	if kind == "crew" then
		-- Its crew, each with its thread's row.
		local crew = ui.computed(function(): { any }
			local all = chats:get()
			local out = {}
			for _, m in (orchestration.now:get() or {}).crew or {} do
				if m.orchestrator_id == id and not m.released then
					table.insert(out, { member = m, chat = all[m.chat_id] })
				end
			end
			return out
		end)
		-- The view and what's in it, measured: the room under its list,
		-- which Working fills before it folds (ds/orch_crew_list).
		local view = ui.use_state(0)
		local content = ui.use_state(0)
		local function measure(into: State<number>): (size: any, el: any) -> ()
			return function(size: any, _el: any)
				if math.abs(size.h - into:peek()) >= 1 then
					into:set(size.h)
				end
			end
		end
		return ui.column {
			id = "orch-panel-crew",
			w_full = true,
			grow = 1,
			min_h = 0,
			on_resize = measure(view),
			ui.scroll {
				id = "orch-crew-scroll",
				w_full = true,
				grow = 1,
				min_h = 0,
				fade = { 12, 12 },
				fade_overflow = true,
				ui.column {
					w_full = true,
					on_resize = measure(content),
					px = "$space.2",
					pt = "$space.2",
					pb = "$space.6",
					CrewList.CrewList {
						members = function(): { any }
							return crew:get()
						end,
						-- The colour its crew's faces wear.
						hue = function(): number?
							local o = rows.orchestrator(id)
							return o and o.hue
						end,
						asks = function(): { any }
							return (orchestration.now:get() or {}).asks or {}
						end,
						device_name = function(device: string): string?
							for _, dv in sessions.now:get().devices or {} do
								if dv.id == device then
									return dv.name
								end
							end
							return nil
						end,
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
							local v = view:get()
							return if v > 0 then v - content:get() else 0
						end,
					},
				},
			},
		}
	end

	-- (Not an ask answered and on its way: ds/orch_decide.)
	local needs = ui.computed(function(): number
		local n = 0
		for _, need in NeedsYou.of(orchestration.now:get(), sessions.now:get(), id) do
			if data.counted_need(need, decide.counted) then
				n += 1
			end
		end
		return n
	end)
	local tasks_props: Tasks.Props = {
		of = of,
		name_of = name_of,
		open_link = open_link,
		needs = function(): number
			return needs:get()
		end,
		fold = fold,
		on_open_card = function(item: string)
			M.open(id, "card", { item = item })
		end,
		on_open_thread = open_thread,
	}
	if kind == "card" then
		-- A card's detail is the board's own: it takes the board's props.
		local board: { [string]: any } = Tasks.board_props(tasks_props)
		local item: string? = d.item
		board.card = function(): string?
			return item
		end
		board.flat = true
		return scrolled("orch-detail", BoardDetail.Card(board :: any))
	end

	-- Tasks: where it's scrolled kept as the board changes under it.
	local kept = KeptScroll.use(ui.state(`orch_tasks_scroll:{id}`, 0))
	return ui.column {
		id = "orch-panel-tasks",
		w_full = true,
		grow = 1,
		min_h = 0,
		ui.scroll {
			id = "orch-live",
			w_full = true,
			grow = 1,
			min_h = 0,
			fade = { 12, 12 },
			fade_overflow = true,
			offset = kept.offset,
			on_wheel = kept.on_wheel,
			on_press = kept.on_press,
			on_key = kept.on_key,
			ui.column {
				w_full = true,
				on_resize = kept.on_resize,
				px = "$space.2",
				pt = "$space.2",
				pb = "$space.6",
				Tasks.Tasks(tasks_props),
			},
		},
	}
end)

function M.Tab(props: TabProps): Node
	return Tab(props)
end

-- The panel home's rows for a bot's chat: each of its things, opened as a
-- tab; what it says beside its name (how many, when it next starts, what it
-- can use) is what its head's chips said.
function M.Home(props: { session: string }): Node
	local id = props.session
	local function quiet(text: () -> string): Node
		return ds.Text { text, style = "caption", tone = "tertiary", tabular = true, shrink = 0 }
	end
	local function row(kind: string, trail: Node?, when: (() -> boolean)?): Node
		local k = KINDS[kind]
		local node = PanelHome.Row {
			id = `bot-open-{kind}`,
			class = "panel-home-choice",
			icon = k.icon :: any,
			label = locale.t(k.title),
			trail = trail,
			on_click = function()
				M.open(id, kind)
			end,
		}
		return if when then ui.show(when, node) else node
	end
	return ui.show(function(): boolean
		return M.is_bot(id)
	end, function(): Node
		return ui.column {
			id = "panel-home-bot",
			w_full = true,
			gap = "$zeron.list.gap",
			PanelHome.Heading { label = locale.t("bots.home.heading") },
			row(
				"tasks",
				quiet(function(): string
					return tostring(Tasks.count(orchestration.now:get(), id))
				end),
				function(): boolean
					return has_tasks(id)
				end
			),
			row(
				"crew",
				quiet(function(): string
					local n = 0
					for _, m in (orchestration.now:get() or {}).crew or {} do
						if m.orchestrator_id == id and not m.released then
							n += 1
						end
					end
					return tostring(n)
				end),
				function(): boolean
					return crewed(id)
				end
			),
			row(
				"workflows",
				quiet(function(): string
					local n = #flows.list(id)
					return if n > 0 then tostring(n) else ""
				end)
			),
			row(
				"runs",
				quiet(function(): string
					local next = words.next_start(id)
					return if next then locale.s("bots.page.next", { when = next }) else ""
				end)
			),
			row(
				"can_use",
				quiet(function(): string
					local names = CanUse.names(id)
					if #names == 0 then
						return ""
					elseif #names <= 2 then
						return table.concat(names, ", ")
					end
					return locale.s("bots.page.can_use_more", { names = `{names[1]}, {names[2]}`, n = #names - 2 })
				end)
			),
			row("memory"),
		}
	end)
end

return M
