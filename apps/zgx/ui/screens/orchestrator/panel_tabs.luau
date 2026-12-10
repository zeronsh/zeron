-- A bot's things in its conversation's panel (screens/panel). The panel's
-- home is the bot's profile (`Profile`): its face, name and what it's for,
-- paused or not, pause and settings; then a row for each of its things,
-- what it says beside its name (how many, when it next starts, what it can
-- use): Tasks and Crew (an orchestrator's), Runs when, Workflows, Memory,
-- Can use, and where it runs on what model. A row opens its thing in the
-- home's place, with the way back (`Home`); a card opens over Tasks, a
-- workflow over Workflows (the shipped editor, the panel expanded to give
-- it room). Its settings are edited there too (screens/orchestrator/
-- dialogs' form). Tabs stay for real work (a browser, a terminal, a crew
-- thread's chat): a bot's tab saved from before still draws (`Tab`).
--
--   tabs.open(bot, kind, data?)    its chat's panel on its profile, that
--                                  thing open: "tasks", "crew", "workflows",
--                                  "runs", "can_use", "memory"; "flow" with
--                                  { flow = id }; "card" with { item = id }
--   tabs.profile(bot)              its chat's panel on its profile
--   tabs.back(bot)                 what was open under it, else its profile
--   tabs.title(kind, data)         a card's or a workflow's name, as it is
--                                  now
--   tabs.Tab { kind, data }        a thing's content
--   tabs.Profile { session }       the profile, first on the panel's home
--   tabs.Home { session, home }    the panel's home, or what's open in its
--                                  place
--   tabs.covered(chat)             whether something is open in the home's
--                                  place (tracked)
--   tabs.is_bot(chat)              whether a chat is a bot's own (tracked)

local ds = require("@ds")
local locale = require("@ds/locale")
local control = require("@ds/control")
local material = require("@ds/material")
local hue = require("@ds/orch_hue")
local data = require("@ds/orch_data")
local decide = require("@ds/orch_decide")
local MapModel = require("@ds/orch_map_model")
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
local actions = require("@app/screens/orchestrator/actions")
local dialogs = require("@app/screens/orchestrator/dialogs")
local TriggerEditor = require("@app/screens/orchestrator/trigger_editor")

local M = {}

M.PLUGIN = "orchestrators"

-- Each kind's name's key and its glyph.
local KINDS: { [string]: { title: string, icon: string } } = {
	tasks = { title = "orch.panel.tasks", icon = "checklist" },
	crew = { title = "orch.panel.crew", icon = "users-group-rounded" },
	workflows = { title = "bots.panel.workflows", icon = "widget" },
	runs = { title = "bots.panel.runs", icon = "clock-circle" },
	can_use = { title = "bots.panel.can_use", icon = "plug-circle" },
	memory = { title = "bots.panel.memory", icon = "lightbulb-minimalistic" },
	flow = { title = "bots.home.workflow", icon = "widget" },
	connector = { title = "bots.panel.can_use", icon = "plug-circle" },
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

-- The window's layout, as the shell has it.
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
	elseif kind == "connector" then
		local sv = CanUse.server(d.server)
		return if sv and type(sv.name) == "string" and sv.name ~= "" then sv.name else nil
	end
	return nil
end

-- What's open in each bot's profile, by its id: a stack, its top shown in
-- the home's place (kept as the panel's tabs are: across a reload).
local stacks = ui.state("orch_profile_open", {} :: { [string]: { { [string]: any } } })
-- A card, a workflow or a connector opens over what it was opened from;
-- anything else opens from the profile.
local DETAIL: { [string]: boolean } = { card = true, flow = true, connector = true }

local function top_of(id: string, peek: boolean?): { [string]: any }?
	local all = if peek then stacks:peek() else stacks:get()
	local stack = all[id]
	return if stack then stack[#stack] else nil
end

-- Its settings being edited, in its profile (screens/orchestrator/actions).
local function editing(id: string): boolean
	return actions.settings_open:get() and actions.settings_of:get() == id
end

function M.covered(id: string?): boolean
	return id ~= nil and M.is_bot(id) and (top_of(id) ~= nil or editing(id))
end

-- Its chat shown, its panel open on its home; then `after`.
local function reveal(bot: string, after: (() -> ())?)
	local function show()
		require("@app/screens/panel/state").activate(`chat:{bot}`, nil)
		local v = shell_view()
		if v then
			v.set_files(true)
		end
		if after then
			after()
		end
	end
	local route = require("@app/screens/shell/route")
	local at = route.current:peek()
	if at.name == "session" and at.session == bot then
		show()
		return
	end
	route.orchestrator(bot)
	-- (Once its chat is the one shown: the panel opens for the chat it's on.)
	ui.after(0, show)
end

function M.open(bot: string?, kind: string, extra: { [string]: any }?)
	if not bot or not KINDS[kind] then
		return
	end
	local d: { [string]: any } = { bot = bot, kind = kind, key = kind }
	if kind == "flow" then
		d.flow = if extra then extra.flow else nil
		d.key = `flow:{d.flow or ""}`
	elseif kind == "card" then
		d.item = if extra then extra.item else nil
		d.key = `card:{d.item or ""}`
	elseif kind == "connector" then
		d.server = if extra then extra.server else nil
		d.key = `connector:{d.server or ""}`
	end
	local stack = table.clone(stacks:peek()[bot] or {})
	local top = stack[#stack]
	if not (top and top.key == d.key) then
		if not DETAIL[kind] then
			stack = { d }
		elseif top and DETAIL[top.kind] then
			stack[#stack] = d
		else
			table.insert(stack, d)
		end
	end
	ui.batch(function()
		stacks:set_key(bot, stack)
		if actions.settings_of:peek() == bot then
			actions.settings_open:set(false)
		end
		-- (Its memory opens to be read, never on an edit left open.)
		Memory.cancel()
	end)
	reveal(bot, function()
		-- (A workflow's canvas wants the room: the panel over the
		-- conversation, its own control bringing it back beside it.)
		local v = shell_view()
		if kind == "flow" and v and v.files:peek() and not v.expanded:peek() then
			v.toggle_expanded()
		end
	end)
end

function M.profile(bot: string)
	stacks:set_key(bot, nil)
	reveal(bot)
end

function M.back(bot: string)
	local stack = table.clone(stacks:peek()[bot] or {})
	table.remove(stack)
	ui.batch(function()
		stacks:set_key(bot, if #stack > 0 then stack else nil)
		Memory.cancel()
	end)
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
		return scrolled(
			"orch-panel-can_use",
			CanUse.CanUse {
				of = of,
				on_open = function(server: string)
					M.open(id, "connector", { server = server })
				end,
			}
		)
	elseif kind == "connector" then
		return scrolled("orch-panel-connector", CanUse.Connector { of = of, server = d.server or "" })
	elseif kind == "memory" then
		-- Read, or edited with Save and Cancel at its foot, as its settings are.
		return ui.column {
			w_full = true,
			grow = 1,
			min_h = 0,
			scrolled("orch-panel-memory", Memory.Memory { of = of }),
			ui.show(
				function(): boolean
					return Memory.editing:get() == id
				end,
				dialogs.Foot {
					id = "bot-memory",
					on_cancel = Memory.cancel,
					on_save = function()
						Memory.save(id)
					end,
				}
			),
		}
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
					-- (On the edge Tasks' sections and the bar's back start on.)
					px = "$space.3",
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

-- Under way: the crew counts these as working.
local WORKING: { [string]: boolean } = { working = true, connecting = true, waiting = true }

-- (A component: its measures and effects its own.)
local Profile = ui.component(function(props: { bot: string }): Node
	local id = props.bot
	local function of(): string?
		return id
	end
	local function bot(): any
		return rows.orchestrator(id)
	end
	local chats = ui.computed(function(): { [string]: any }
		return data.chats(sessions.now:get())
	end)
	local function name_of(who: string?): string?
		return data.name_of(orchestration.now:get(), chats:get(), who)
	end
	-- Its crew, and those of it at work: working, waiting on their own
	-- work, or parked on a usage limit their host resumes them from.
	local crew = ui.computed(function(): { total: number, working: number }
		local all = chats:get()
		local total, working = 0, 0
		for _, m in (orchestration.now:get() or {}).crew or {} do
			if m.orchestrator_id == id and not m.released then
				total += 1
				local c = all[m.chat_id]
				if c and (WORKING[c.status or ""] or MapModel.status_of(c) == "limited") then
					working += 1
				end
			end
		end
		return { total = total, working = working }
	end)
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
	local function paused(): boolean
		local o = bot()
		return o ~= nil and o.paused == true
	end
	local function toggle_paused()
		local o = bot()
		if o then
			actions.set_paused(o.id, not o.paused)
		end
	end
	local function goal(): string
		local o = bot()
		return if o then o.goal or "" else ""
	end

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
	local function can_use(): string
		local names = CanUse.names(id)
		if #names == 0 then
			return ""
		elseif #names <= 2 then
			return table.concat(names, ", ")
		end
		return locale.s("bots.page.can_use_more", { names = `{names[1]}, {names[2]}`, n = #names - 2 })
	end
	-- The machine its chat runs on, and its model.
	local function machine(): string
		local c = rows.chat(id)
		local device = c and c.device
		for _, d in sessions.now:get().devices or {} do
			if d.id == device then
				return d.name
			end
		end
		return device or ""
	end
	local function model(): string
		local c = rows.chat(id)
		return CrewList.model_name(c and c.model) or ""
	end

	-- Who it is: its face, large, as the sidebar's grid shows it; its name,
	-- paused said beside it; what it's for; pause and its settings.
	local top = ui.column {
		id = "bot-profile-top",
		w_full = true,
		items = "center",
		gap = "$space.2",
		hue.Dot {
			hue = function(): number?
				local o = bot()
				return o and o.hue
			end,
			size = 10,
			w = hue.GRID_FACE[2],
			pulse = function(): boolean
				return crew:get().working > 0 and not paused()
			end,
			-- (Zimmer's faces show what it's doing.)
			state = function(): string
				return hue.orchestrator_face(chats:get()[id], needs:get(), crew:get().working)
			end,
		},
		ui.row {
			w_full = true,
			justify = "center",
			items = "center",
			gap = "$space.2",
			ds.FadeText {
				function(): string
					local o = bot()
					return if o then o.name else ""
				end,
				id = "orch-name",
				style = "headline",
				tone = "primary",
				shrink = 1,
				min_w = 0,
			},
			ui.show(
				paused,
				ui.div {
					id = "orch-paused",
					shrink = 0,
					ds.Badge {
						ui.t("orch.page.paused") :: any,
						size = "sm",
						icon = "action-pause",
						tone = "warning",
					},
				}
			),
		},
		ui.show(
			function(): boolean
				return goal() ~= ""
			end,
			ds.Text {
				goal,
				id = "orch-goal",
				style = "body",
				tone = "secondary",
				wrap = true,
				align = "center",
				w_full = true,
			}
		),
		ui.row {
			items = "center",
			gap = "$space.1",
			pt = "$space.1",
			-- Paused: a word to resume it by; else its pause, a glyph.
			ui.presence(function(): string
				return if paused() then "paused" else "running"
			end, function(kind: string): Node
				if kind == "paused" then
					return ds.Button {
						ds.Icon { name = "action-play", size = "sm" },
						ui.t("orch.page.resume") :: any,
						id = "orch-pause",
						tone = "secondary",
						size = "xs",
						tooltip = locale.s(if crewed(id) then "orch.page.resume_tip" else "bots.page.resume_tip"),
						on_click = toggle_paused,
					}
				end
				return ds.IconButton {
					id = "orch-pause",
					icon = "action-pause",
					label = ui.t("orch.page.pause") :: any,
					tooltip = function(): string
						return locale.s(if crewed(id) then "orch.page.pause_tip" else "bots.page.pause_tip")
					end,
					tooltip_side = "bottom",
					size = "sm",
					tone = "quiet",
					on_click = toggle_paused,
				}
			end, { shrink = 0 }),
			ds.IconButton {
				id = "orch-settings",
				icon = "settings",
				label = ui.t("orch.page.settings") :: any,
				tooltip_side = "bottom",
				size = "sm",
				tone = "quiet",
				on_click = function()
					actions.settings(id)
				end,
			},
		},
	}

	-- A bot's (no Tasks to hold them): what it needs from you, Needs you's
	-- own rows (an Approval opening whole in the shipped overlay).
	local asks = ui.column {
		id = "bot-needs",
		w_full = true,
		px = "$space.3",
		rounded = "$radius.xl",
		bg = material.card(),
		border = control.HAIRLINE,
		border_color = "$border.subtle",
		hidden = function(): boolean
			return crewed(id) or needs:get() == 0
		end,
		NeedsYou.Asks {
			now = function(): any
				return orchestration.now:get()
			end,
			sessions = function(): any
				return sessions.now:get()
			end,
			orchestrator = of,
			name_of = name_of,
			recent = false,
			limit = 2,
		},
	}

	-- Its things, each opening in the home's place.
	local things = ui.column {
		id = "bot-profile-things",
		w_full = true,
		gap = "$zeron.list.gap",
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
				local c = crew:get()
				return locale.s("orch.page.working_of", { working = c.working, total = c.total })
			end),
			function(): boolean
				return crewed(id)
			end
		),
		row(
			"runs",
			quiet(function(): string
				local next = words.next_start(id)
				return if next then locale.s("bots.page.next", { when = next }) else ""
			end)
		),
		row(
			"workflows",
			quiet(function(): string
				local n = #flows.list(id)
				return if n > 0 then tostring(n) else ""
			end)
		),
		row("memory"),
		row("can_use", quiet(can_use)),
		PanelHome.Row {
			id = "bot-machine",
			tone = "muted",
			icon = "monitor",
			label = machine,
			trail = quiet(model),
		},
	}

	return ui.column {
		id = "bot-profile",
		w_full = true,
		gap = "$space.5",
		top,
		asks,
		things,
	}
end)

function M.Profile(props: { session: string }): Node
	local id = props.session
	return ui.show(function(): boolean
		return M.is_bot(id)
	end, function(): Node
		return Profile { bot = id }
	end)
end

-- The one thing to do in what's open, at its bar's end, where the panel's
-- own actions sit: add to its list, edit its memory, its connector's page
-- in Capabilities. (An empty list's own empty state offers it instead.)
local function bar_action(id: string, d: { [string]: any }?): Node?
	local kind = if d then d.kind else nil
	local function button(p: { id: string, icon: string, label: any, on_click: () -> () }): Node
		return ds.IconButton {
			id = p.id,
			icon = p.icon :: any,
			label = p.label,
			tooltip_side = "bottom",
			size = "sm",
			tone = "quiet",
			on_click = p.on_click,
		}
	end
	if kind == "runs" then
		return ui.show(
			function(): boolean
				return #orchestration.triggers_of(id) > 0
			end,
			button {
				id = "bot-runs-add",
				icon = "plus",
				label = ui.t("bots.runs.add"),
				on_click = function()
					TriggerEditor.add(id)
				end,
			}
		)
	elseif kind == "workflows" then
		return ui.show(
			function(): boolean
				return Workflows.can_add(id)
			end,
			button {
				id = "bot-flows-new",
				icon = "plus",
				label = ui.t("bots.flows.new"),
				on_click = function()
					Workflows.create(id, function(flow: string)
						M.open(id, "flow", { flow = flow })
					end)
				end,
			}
		)
	elseif kind == "memory" then
		return ui.show(
			function(): boolean
				return Memory.editing:get() ~= id and Memory.notes(id) ~= ""
			end,
			button {
				id = "bot-memory-edit",
				icon = "pen",
				label = ui.t("bots.memory.edit"),
				on_click = function()
					Memory.edit(id)
				end,
			}
		)
	elseif kind == "connector" and d then
		local server = d.server
		return button {
			id = "bot-can-use-capabilities",
			icon = "arrow-up-right",
			label = ui.t("bots.grants.in_capabilities"),
			on_click = function()
				if server then
					require("@app/screens/shell/route").capability("connectors", server)
				end
			end,
		}
	end
	return nil
end

-- What's open in the profile's place: a thing (`d`), else its settings;
-- the way back over it, its name, and what's done there. Escape goes back
-- too (what's open inside it, a field's edit or a menu, closing first).
local function Opened(id: string, d: { [string]: any }?): Node
	local function back()
		if d then
			M.back(id)
		else
			actions.settings_open:set(false)
		end
	end
	return ui.column {
		w_full = true,
		grow = 1,
		min_h = 0,
		on_key = function(e: any): boolean?
			if e.key == "Escape" and not (e.cmd or e.ctrl or e.alt or e.shift) then
				back()
				return true
			end
			return nil
		end,
		ui.row {
			id = "bot-profile-bar",
			w_full = true,
			shrink = 0,
			items = "center",
			gap = "$space.2",
			px = "$space.3",
			pt = "$space.2",
			ds.IconButton {
				id = "bot-profile-back",
				icon = "alt-arrow-left",
				label = ui.t("common.back") :: any,
				tooltip = locale.s("common.back"),
				tooltip_side = "bottom",
				size = "sm",
				tone = "quiet",
				on_click = back,
			},
			ds.FadeText {
				function(): string
					if not d then
						return locale.s("orch.page.settings")
					end
					return M.title(d.kind, d) or locale.s(KINDS[d.kind].title)
				end,
				style = "heading",
				tone = "primary",
				grow = 1,
				shrink = 1,
				min_w = 0,
			},
			bar_action(id, d),
		},
		if d then Tab { kind = d.kind, data = d } else dialogs.Settings { bot = id, close = back },
	}
end

function M.Home(props: { session: string, home: Node }): Node
	local id = props.session
	return ui.column {
		w_full = true,
		grow = 1,
		min_h = 0,
		ui.column {
			w_full = true,
			grow = 1,
			min_h = 0,
			hidden = function(): boolean
				return M.covered(id)
			end,
			props.home,
		},
		ui.column {
			id = "bot-profile-open",
			w_full = true,
			grow = 1,
			min_h = 0,
			hidden = function(): boolean
				return not M.covered(id)
			end,
			-- (One view for each thing opened, made again as another opens.)
			ui.presence(function(): string
				if not M.covered(id) then
					return ""
				end
				local top = top_of(id)
				return if top then top.key else "settings"
			end, function(key: string): Node
				if key == "" then
					return ui.div {}
				end
				return Opened(id, if key == "settings" then nil else top_of(id, true))
			end, { w_full = true, grow = 1, min_h = 0 }),
		},
	}
end

return M
