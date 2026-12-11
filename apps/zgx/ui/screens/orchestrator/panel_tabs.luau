-- A bot's things in its conversation's panel (screens/panel). The panel's
-- home is the bot's profile (`Profile`), its content shown in place: its
-- face, name and how it stands (waiting on you, working, idle, paused),
-- pause and settings quiet at its end; what it's for; then its Routines
-- (screens/orchestrator/runs_when: a row a trigger, opening its editor; Add),
-- what it Remembers (its notes' first lines; See all, its Memory), what it's
-- Working on (its tasks under way and its crew; See all, its Tasks), its
-- Limits in a sentence (Edit, its settings), and a row each for its
-- Workflows and what it Can use. A thing opens in the home's place, with
-- the way back (`Home`); a card opens over Tasks, a workflow over Workflows
-- (the shipped editor, the panel expanded to give it room). Its settings
-- are edited there too (screens/orchestrator/dialogs' form). Tabs stay for
-- real work (a browser, a terminal, a crew thread's chat): a bot's tab
-- saved from before still draws (`Tab`).
--
--   tabs.open(bot, kind, data?)    its chat's panel on its profile, that
--                                  thing open: "tasks", "crew", "workflows",
--                                  "can_use", "memory"; "flow" with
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
--   tabs.has_row(chat)             whether it's a bot's or orchestrates
--                                  (tracked)
--   tabs.crew_of(bot)              its crew: { total, working } (tracked)
--   tabs.Orchestrate { session }   a chat's Orchestrate group, on the
--                                  panel's home (screens/orchestrator/
--                                  orchestrate)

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
local Markdown = require("@ds/markdown")
local status = require("@ds/status")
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
local actions = require("@app/screens/orchestrator/actions")
local dialogs = require("@app/screens/orchestrator/dialogs")

local M = {}

M.PLUGIN = "orchestrators"

-- Each kind's name's key and its glyph.
local KINDS: { [string]: { title: string, icon: string } } = {
	tasks = { title = "orch.panel.tasks", icon = "checklist" },
	crew = { title = "orch.panel.crew", icon = "users-group-rounded" },
	workflows = { title = "bots.panel.workflows", icon = "widget" },
	can_use = { title = "bots.panel.can_use", icon = "plug-circle" },
	memory = { title = "bots.panel.memory", icon = "lightbulb-minimalistic" },
	flow = { title = "bots.home.workflow", icon = "widget" },
	connector = { title = "bots.panel.can_use", icon = "plug-circle" },
	card = { title = "bots.home.task", icon = "checklist" },
}
M.KINDS = KINDS

-- (A chat orchestrating has a row too, but no profile: it isn't a bot.)
function M.is_bot(chat: string?): boolean
	return chat ~= nil and orchestration.is_bot(rows.orchestrator(chat))
end

function M.has_row(chat: string?): boolean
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
	return id ~= nil and M.has_row(id) and (top_of(id) ~= nil or editing(id))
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
M.WORKING = WORKING

-- Its crew, and those of it at work: working, waiting on their own work, or
-- parked on a usage limit their host resumes them from (tracked).
function M.crew_of(id: string?): { total: number, working: number }
	local all = data.chats(sessions.now:get())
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
end

-- "a", "a and b", "a, b and c".
local function listed(names: { string }): string
	if #names <= 1 then
		return names[1] or ""
	end
	return locale.s("bots.profile.and", { first = table.concat(names, ", ", 1, #names - 1), last = names[#names] })
end

-- A device's name.
local function device_name(device: string?): string?
	for _, d in sessions.now:get().devices or {} do
		if d.id == device then
			return d.name
		end
	end
	return device
end

-- What it remembers first: its notes' first lines, a list's marks left off.
local function first_notes(id: string, n: number): string
	local out: { string } = {}
	for line in string.gmatch(Memory.notes(id), "[^\n]+") do
		local text = string.match(line, "^%s*[-*+]%s+(.-)%s*$")
			or string.match(line, "^%s*%d+[.)]%s+(.-)%s*$")
			or string.match(line, "^%s*#*%s*(.-)%s*$")
			or ""
		if text ~= "" then
			table.insert(out, `- {text}`)
			if #out >= n then
				break
			end
		end
	end
	return table.concat(out, "\n")
end

-- Its tasks under way, as they're ordered on its board, at most `n`.
local function under_way(id: string, n: number): { any }
	local out: { any } = {}
	for _, it in (orchestration.now:get() or {}).items or {} do
		if it.orchestrator_id == id and it.state == "active" and not it.removed then
			table.insert(out, it)
		end
	end
	table.sort(out, function(a: any, b: any): boolean
		if (a.order or 0) ~= (b.order or 0) then
			return (a.order or 0) < (b.order or 0)
		end
		return tostring(a.id) < tostring(b.id)
	end)
	while #out > n do
		table.remove(out)
	end
	return out
end

-- How a task's threads stand: its one thread's state, else how many work.
local function threads_word(it: any): string
	local all = data.chats(sessions.now:get())
	local total, working = 0, 0
	local only: string? = nil
	for _, chat in it.threads or {} do
		total += 1
		local c = all[chat]
		local st = MapModel.status_of(c)
		if WORKING[st] then
			working += 1
		end
		only = st
	end
	if total == 0 then
		return locale.s("bots.profile.no_thread")
	elseif total == 1 and only then
		local info = status.KINDS[(if WORKING[only] then "working" else only) :: any]
		return if info then info.label else locale.s("bots.profile.idle")
	end
	return locale.s("bots.profile.working_of", { working = working, total = total })
end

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
	local crew = ui.computed(function(): { total: number, working: number }
		return M.crew_of(id)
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
	-- How it stands: paused, waiting on you, working (itself or its crew),
	-- or idle.
	local standing = ui.computed(function(): string
		if paused() then
			return "paused"
		elseif needs:get() > 0 then
			return "waiting"
		end
		local c = chats:get()[id]
		if (c and WORKING[c.status or ""]) or crew:get().working > 0 then
			return "working"
		end
		return "idle"
	end)

	local function quiet(text: () -> string): Node
		return ds.Text { text, style = "caption", tone = "tertiary", tabular = true, shrink = 0 }
	end
	-- One of its things, opened in the profile's place.
	local function row(kind: string, trail: Node?): Node
		local k = KINDS[kind]
		return PanelHome.Row {
			id = `bot-open-{kind}`,
			class = "panel-home-choice",
			icon = k.icon :: any,
			label = locale.t(k.title),
			trail = trail,
			on_click = function()
				M.open(id, kind)
			end,
		}
	end
	local function group(gid: string, heading: Node, ...: Node): Node
		return ui.column { id = gid, w_full = true, gap = "$zeron.list.gap", heading, ... }
	end
	-- Words under a heading, on the rows' edge.
	local function line(text: () -> string, lid: string): Node
		return ds.Text { text, id = lid, style = "body", tone = "secondary", wrap = true, w_full = true, px = "$space.2" }
	end

	-- Who it is, centred: its face (which edits it: its settings in the
	-- profile's place), its name, how it stands, what it's for. Pause sits
	-- quiet in the corner.
	local top = ui.column {
		id = "bot-profile-top",
		w_full = true,
		relative = true,
		items = "center",
		gap = "$space.3",
		PanelHome.Face {
			id = "bot-face",
			label = function(): string
				local o = bot()
				return locale.s("bots.profile.edit", { name = if o then o.name else "" })
			end,
			on_click = function()
				actions.settings(id)
			end,
			face = hue.Dot {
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
		},
		ui.column {
			w_full = true,
			items = "center",
			gap = "$zeron.space.hair",
			ds.Text {
				function(): string
					local o = bot()
					return if o then o.name else ""
				end,
				id = "orch-name",
				style = "heading",
				tone = "primary",
				align = "center",
				wrap = "balance",
				w_full = true,
			},
			ds.Text {
				function(): string
					return locale.s(`bots.profile.status.{standing:get()}`)
				end,
				id = "bot-status",
				style = "caption",
				align = "center",
				-- (Waiting on you is the one to act on: the accent.)
				tone = function(): string
					local st = standing:get()
					return if st == "waiting" then "accent" elseif st == "working" then "secondary" else "tertiary"
				end :: any,
			},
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
				align = "center",
				wrap = "balance",
				w_full = true,
				px = "$space.2",
			}
		),
		-- Paused: a word to resume it by; else its pause, a glyph.
		ui.row {
			absolute = true,
			top = 0,
			inset_end = 0,
			ui.presence(function(): string
				return if paused() then "paused" else "running"
			end, function(kind: string): Node
				if kind == "paused" then
					return ds.Button {
						ds.Icon { name = "action-play", size = 14 },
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
		},
	}

	-- A bot's (no Tasks to hold them): what it needs from you, Needs you's
	-- own rows (an Approval opening whole in the shipped overlay).
	local asks = ui.column {
		id = "bot-needs",
		w_full = true,
		px = "$space.3",
		rounded = "$radius.xl",
		bg = material.pick("$zeron.settings.tint", "$zeron.settings.card"),
		border = 1,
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

	-- What it remembers first; all of it in its Memory.
	local notes = ui.computed(function(): string
		return first_notes(id, 3)
	end)
	local remembers = ui.show(
		function(): boolean
			return notes:get() ~= ""
		end,
		group(
			"bot-remembers",
			PanelHome.Heading {
				label = locale.t("bots.profile.remembers"),
				trail = PanelHome.Action {
					id = "bot-open-memory",
					label = locale.t("bots.profile.see_all"),
					name = locale.t("bots.profile.see_memory"),
					on_click = function()
						M.open(id, "memory")
					end,
				},
			},
			ui.div {
				w_full = true,
				px = "$space.2",
				Markdown {
					text = function(): string
						return notes:get()
					end,
					small = true,
				},
			}
		)
	)

	-- What it's doing: its tasks under way, then its crew; each opening its
	-- board's list or its crew in the profile's place.
	local tasks = ui.computed(function(): { any }
		return under_way(id, 3)
	end)
	local function task_row(_it: any, _i: number, now: State<any>): Node
		return PanelHome.Row {
			class = "bot-working-task",
			lead = status.Spinner {},
			label = function(): string
				return now:get().title or ""
			end,
			meta = function(): string
				return threads_word(now:get())
			end,
			on_click = function()
				M.open(id, "tasks")
			end,
		}
	end
	local working_on = ui.show(
		function(): boolean
			return crewed(id) or #tasks:get() > 0
		end,
		group(
			"bot-working-on",
			PanelHome.Heading {
				label = locale.t("bots.profile.working_on"),
				trail = ui.show(
					function(): boolean
						return has_tasks(id)
					end,
					PanelHome.Action {
						id = "bot-open-tasks",
						label = locale.t("bots.profile.see_all"),
						name = locale.t("bots.profile.see_tasks"),
						on_click = function()
							M.open(id, "tasks")
						end,
					}
				),
			},
			ui.each(tasks, task_row, {
				key = function(it: any): string
					return it.id
				end,
				w_full = true,
				gap = "$zeron.list.gap",
			}),
			ui.show(
				function(): boolean
					return crewed(id)
				end,
				PanelHome.Row {
					id = "bot-open-crew",
					class = "panel-home-choice",
					-- (Its crew at work: the ring; else who they are.)
					lead = ui.presence(function(): string
						return if crew:get().working > 0 then "working" else "still"
					end, function(kind: string): Node
						if kind == "working" then
							return status.Spinner {}
						end
						return ds.Icon { name = "users-group-rounded", size = PanelHome.ICON }
					end),
					label = locale.t("orch.panel.crew"),
					meta = function(): string
						local c = crew:get()
						if c.total == 0 then
							return locale.s("bots.profile.no_crew")
						end
						return locale.s("bots.profile.working_of", { working = c.working, total = c.total })
					end,
					on_click = function()
						M.open(id, "crew")
					end,
				}
			)
		)
	)

	-- Its limits in a sentence: where it runs, its crew's threads at once,
	-- what it asks you before.
	local function limits(): string
		local o = bot()
		local c = rows.chat(id)
		local own = c and c.device
		local parts: { string } = {}
		local here = device_name(own)
		if here and here ~= "" then
			table.insert(parts, locale.s("bots.profile.limit.runs_on", { machine = here }))
		end
		if orchestration.has_crew(o) then
			local names: { string } = {}
			for _, d in o.crew.devices or {} do
				table.insert(names, device_name(d) or d)
			end
			if #names == 0 and here then
				names = { here }
			end
			local max = o.crew.max_running
			if type(max) == "number" and max > 0 then
				table.insert(parts, locale.s("bots.profile.limit.crew", { n = max, machines = listed(names) }))
			else
				table.insert(parts, locale.s("bots.profile.limit.crew_any", { machines = listed(names) }))
			end
		end
		local asking = CanUse.asking(id)
		if #asking > 0 then
			table.insert(parts, locale.s("bots.profile.limit.asks", { names = listed(asking) }))
		end
		return table.concat(parts, " ")
	end
	local limits_group = group(
		"bot-limits",
		PanelHome.Heading {
			label = locale.t("bots.profile.limits_title"),
			trail = PanelHome.Action {
				id = "bot-limits-edit",
				label = locale.t("common.edit"),
				name = locale.t("bots.profile.edit_limits"),
				on_click = function()
					actions.settings(id)
				end,
			},
		},
		line(limits, "bot-limits-line")
	)

	-- Its workflows and what it can use, the rest of what it has.
	local function can_use(): string
		local names = CanUse.names(id)
		if #names == 0 then
			return ""
		elseif #names <= 2 then
			return table.concat(names, ", ")
		end
		return locale.s("bots.page.can_use_more", { names = `{names[1]}, {names[2]}`, n = #names - 2 })
	end
	local rest = ui.column {
		id = "bot-profile-things",
		w_full = true,
		gap = "$zeron.list.gap",
		row(
			"workflows",
			quiet(function(): string
				local n = #flows.list(id)
				return if n > 0 then tostring(n) else ""
			end)
		),
		row("can_use", quiet(can_use)),
	}

	return ui.column {
		id = "bot-profile",
		w_full = true,
		gap = "$space.5",
		top,
		asks,
		RunsWhen.Routines { of = of },
		remembers,
		working_on,
		ui.column { w_full = true, gap = "$space.3", limits_group, rest },
	}
end)

M.Orchestrate = require("@app/screens/orchestrator/orchestrate").Orchestrate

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
	if kind == "workflows" then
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
				text_size = "$font.size.lg",
				line_height = "$font.line.lg",
				weight = "$font.weight.medium",
				color = "$text.primary",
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
