-- Orchestration as the host keeps it (src/orchestration.rs): orchestrators,
-- their crews, the board, what's asked of you and the Brain dump's dumps
-- (`WatchOrchestration`), what passes between agents (`WatchComms`) and how
-- busy each device is (`WatchDeviceLoads`, only while something shows it).
-- The shape is docs/design/orchestrators.md's "Bridge";
-- account/orchestration_sample.luau is a whole one.
--
--   orchestration.now:get()      { state = "loading" | "ready", orchestrators,
--                                  crew, items, asks, dumps }
--   orchestration.loads:get()    { [device id] = { cpu?, mem_used?, mem_total?,
--                                  load1?, cores?, online, at } }
--   orchestration.comms:get()    { { id, kind, from, to, summary, at } },
--                                newest last, at most 100
--   orchestration.loads_wanted(on)  a screen showing loads starts (true) or
--                                stops (false) wanting them; the host
--                                samples only while one does
--   orchestration.op(op)         one `Orchestrate` op, as the wire has it
--                                (`{ op = "dump", text }`): a promise of its
--                                reply
--   orchestration.dump(text)     the Brain dump takes it: a promise of its id
--   orchestration.answer(id, { option?, text? }, ask?)  an ask answered
--                                (option 1-based); orchestration.answer_ask
--                                on the host, else the `answerAsk` op in
--                                plain words (`ask`, or its option's label,
--                                gives them); fails after TIMEOUT_MS
--   orchestration.defer(id, until_ms?)  an ask put off (nil: back now);
--                                orchestration.defer_ask on the host, else
--                                the `deferAsk` op
--   orchestration.reason(err)    a failure's words
--   orchestration.dismiss(id)    an ask put away
--   orchestration.reroute(dump, route, target)  a route moved (or an unsure
--                                one placed): `target` as a route's
--                                (`{ kind = "orchestrator", id }`)
--   orchestration.move_item(id, state, order?)  a card moved on the board
--   orchestration.approve_item(id)              a card in Review approved
--   orchestration.request_changes(id, text)     changes asked for on one
--   orchestration.set_priority(id, priority)
--   orchestration.paused_card(chat)  the paused card it's a thread of, if any
--   orchestration.settings:get()  the profile's settings, synced and read by
--                                every engine: { crew_auto_archive,
--                                crew_idle_hours } (defaults until the
--                                engine says: on, 4)
--   orchestration.auto_archive   a state for a Switch: crew threads left
--                                idle archived (writes `updateSettings`)
--   orchestration.idle_hours     a state for a Select: how long idle first
--   orchestration.IDLE_HOURS     the windows offered (hours)
--
-- Chats come from `sessions.now` (account/sessions); their rows carry
-- `activity = { kind, label, since }` and `todo = { done, total, current? }`.
--
-- How far each chat's work has got (`WatchProgress`,
-- src/orchestration_progress.rs), read and never asked of the agent:
--
--   orchestration.progress:get() { [chat id] = { state, device_id, started?,
--                                  last_step?, step?, steps? = { done, total },
--                                  note?, note_at?, stalled, tool?,
--                                  tool_since?, refreshing, eta_secs?,
--                                  updated } }
--   orchestration.check(chat)    its note made fresh now: a promise of its
--                                row (`refreshing` while the note is on its
--                                way)
--
-- Bots (an orchestrator row with no crew is a bot; with one, an
-- orchestrator: the engine's bots contract, crates/proto orchestration/
-- {grants,trigger,flow}.rs). What the host adds to `now` (each nil from an
-- engine from before bots, so every reader takes `or {}`):
--
--   now.triggers        { { id, bot_id, enabled, source = { kind, … },
--                         gate?, then = { kind = "wake" | "start_flow",
--                         prompt?, flow_id? }, created, updated } }
--   now.trigger_states  { { trigger_id, last_fired?, next_due?,
--                         last_result? = { kind, reason? }, fired_today } }
--   now.flows           { { id, bot_id, workflow, enabled, archived, … } }
--   now.flow_runs       { flow_run } (every live run, each flow's last)
--   now.defaults        the account's grants
--   an orchestrator's   crew? (nil: a bot), grants, limits; bot (false: a
--                       chat orchestrating for a while, never a bot, its
--                       row gone once it stands down), crew_since?,
--                       stands_down? ("when_done" | "after_crew"),
--                       ask_before = { words }
--   an ask's            action? (an Approval's held action); proposal? (an
--                       agent's, kind "proposal": `{ kind = "orchestrate",
--                       threads, crew, ask_before, until_done }` or `{ kind =
--                       "bot", name, purpose, routines, space_id?, device_id?,
--                       connectors }`)
--
--   orchestration.has_crew(o)          whether a row is an orchestrator
--   orchestration.is_bot(o)            whether a row is a bot (a standing
--                                      role), not a chat orchestrating
--   orchestration.orchestrate(chat, fields)  `orchestrateChat`: a chat
--                                      orchestrating with its limits, or
--                                      them changed (fields as the wire's)
--   orchestration.stand_down(id, mode) `standDown`: "finish" | "now"
--   orchestration.triggers_of(id)      a bot's triggers (tracked)
--   orchestration.trigger_state(id)    a trigger's state, or nil (tracked)
--   orchestration.flows_of(id)         a bot's flows not archived (tracked)
--   orchestration.flow(id)             a flow row, or nil (tracked)
--   orchestration.runs_of(flow)        a flow's runs, newest first (tracked)
--   orchestration.make_bot(chat)       `makeBot`: a promise of `{ id }`
--   orchestration.put_trigger(t) / delete_trigger(id) / fire_trigger(id)
--   orchestration.trigger_log(id, before?)  a promise of `{ entries }`
--   orchestration.put_flow(f) / delete_flow(id)
--   orchestration.start_flow(bot, flow?, task) / stop_flow(bot, run?)
--   orchestration.set_grants(bot?, grants)  nil: the account's defaults
--   orchestration.held_args(ask)      its held action's whole arguments
--   orchestration.resolve_action(ask, verdict, words?, args?, digest?)
--                                      the person's answer to a held action:
--                                      "approve" (with `args` when edited),
--                                      "send_back" (with `words`) or "dismiss"

local M = {}

M.now = ui.shared("orchestration", {
	state = "loading",
	orchestrators = {},
	crew = {},
	items = {},
	asks = {},
	dumps = {},
	triggers = {},
	trigger_states = {},
	flows = {},
	flow_runs = {},
} :: any)
M.loads = ui.shared("orchestration.loads", {} :: { [string]: any })
M.comms = ui.shared("orchestration.comms", {} :: { any })

-- Its parts, each followed on its own.
M.orchestrators = ui.computed(function(): { any }
	return (M.now:get() or {}).orchestrators or {}
end)
M.dumps = ui.computed(function(): { any }
	return (M.now:get() or {}).dumps or {}
end)
M.asks = ui.computed(function(): { any }
	return (M.now:get() or {}).asks or {}
end)

function M.op(op: { [string]: any }): any
	return ui.call("orchestration.op", op)
end

-- The profile's settings (src/orchestration.rs `settings`). What was just
-- asked for shows at once, until the engine's state says it (or the ask
-- fails).
local DEFAULT_SETTINGS = { crew_auto_archive = true, crew_idle_hours = 4 }
local asked = ui.state("orchestration_settings_asked", {} :: { [string]: any })
M.settings = ui.computed(function(): { crew_auto_archive: boolean, crew_idle_hours: number }
	local s = (M.now:get() or {}).settings or DEFAULT_SETTINGS
	local a = asked:get()
	local out = table.clone(s)
	for k, v in a do
		out[k] = v
	end
	return out :: any
end)
-- (What the engine now says puts an ask to rest.)
ui.effect(function()
	local s = (M.now:get() or {}).settings
	local a = asked:peek()
	if not s then
		return
	end
	local left, settled = {}, false
	for k, v in a do
		if s[k] == v then
			settled = true
		else
			left[k] = v
		end
	end
	if settled then
		asked:set(left)
	end
end)

M.IDLE_HOURS = { 1, 4, 6, 12, 24, 72, 168 }

-- `key` (snake_case) set to `value` through `updateSettings`.
local function set_setting(key: string, value: any)
	asked:set_key({ key }, value)
	M.op({ op = "updateSettings", [M.camel(key)] = value }):after(function() end, function()
		local back = table.clone(asked:peek())
		back[key] = nil
		asked:set(back)
	end)
end

-- A state for `key` (a Switch's, a Select's): what the settings say, and a
-- change of the person's sent to the engine. (Each follows the other: what
-- the engine says is set here; what's set here and isn't what it says is
-- asked of it.)
local function setting_state(key: string): any
	local st = ui.state(`orchestration_setting_{key}`, (DEFAULT_SETTINGS :: any)[key])
	ui.effect(function()
		local v = (M.settings:get() :: any)[key]
		if st:peek() ~= v then
			st:set(v)
		end
	end)
	ui.effect(function()
		local v = st:get()
		if (M.settings:peek() :: any)[key] ~= v then
			set_setting(key, v)
		end
	end)
	return st
end
M.auto_archive = setting_state("crew_auto_archive")
M.idle_hours = setting_state("crew_idle_hours")

-- Wanting loads, counted by the host (several screens may show them).
function M.loads_wanted(on: boolean)
	ui.invoke("orchestration.loads_wanted", on)
end

-- A dump: its words, and the files they carry (as the chat composer packs
-- a message's: `{ kind, path, name, on_host }`), sent on toward the Brain
-- dump's chat (`chat`, its id) as a message's are (src/orchestration.rs);
-- `picks`, the composer's (as a chat send's), become the op's `config`.
-- `refs`: what in the Control room it references (ds/orch_ref, dragged onto
-- Capture: `{ kind, id, label, context? }`), passed on to the engine as is.
function M.dump(text: string, attachments: { any }?, chat: string?, picks: { [string]: any }?, refs: { any }?): any
	local op: { [string]: any } = { op = "dump", text = text }
	op.chat = chat
	if attachments and #attachments > 0 then
		op.attachments = attachments
	end
	if refs and #refs > 0 then
		local list = {}
		for _, r in refs do
			table.insert(list, { kind = r.kind, id = r.id, label = r.label or "", context = r.context })
		end
		op.refs = list
	end
	-- The Brain dump's config as the composer has it picked (its model,
	-- agent, effort, Fast and options), applied to its chat before the run:
	-- the chat send's shape, made the engine's by the bridge.
	if picks and picks.model then
		op.picks = picks
	end
	return M.op(op)
end

-- A host action called (`ui.call`): kept apart so the fixtures can stand
-- in for the host (one without an action, one whose engine refuses).
function M.host(name: string, arg: any): any
	return ui.call(name, arg)
end

-- How long an answer or a defer waits on the engine before it's said to
-- have failed.
M.TIMEOUT_MS = 15000

-- What went wrong, in words: a promise's error (a `UiError`'s `message`),
-- or what a call raised, its script position gone.
function M.reason(err: any): string
	if type(err) == "string" then
		return (string.gsub(err, "^.-:%d+: ", ""))
	end
	if type(err) == "table" or type(err) == "userdata" then
		local ok, message = pcall(function(): any
			return (err :: any).message
		end)
		if ok and type(message) == "string" then
			return message
		end
	end
	return tostring(err)
end

-- Whether a call raised because the host has no such action (an app built
-- before it).
local function missing(err: any): boolean
	return string.find(M.reason(err), "no host action named", 1, true) ~= nil
end

-- A promise of our own (its `:after` as `ui.call`'s), settled once: by the
-- engine's reply, its error, or the timeout (`{ kind = "timeout" }`).
local function promise(): any
	local p: any = { done = false }
	type Waiter = { on_value: ((any) -> ())?, on_error: ((any) -> ())? }
	local waiting: { Waiter } = {}
	local stop: (() -> ())? = nil
	local function settle(ok: boolean, v: any)
		if p.done then
			return
		end
		p.done, p.ok, p.value = true, ok, v
		p.error = if ok then nil else v
		local cancel = stop
		stop = nil
		if cancel then
			cancel()
		end
		for _, w in waiting do
			local f = if ok then w.on_value else w.on_error
			if f then
				f(v)
			end
		end
		table.clear(waiting)
	end
	function p.after(self: any, on_value: ((any) -> ())?, on_error: ((any) -> ())?): any
		if self.done then
			local f = if self.ok then on_value else on_error
			if f then
				f(self.value)
			end
		else
			table.insert(waiting, { on_value = on_value, on_error = on_error })
		end
		return self
	end
	p.resolve = function(v: any)
		settle(true, v)
	end
	p.reject = function(e: any)
		settle(false, e)
	end
	stop = ui.after(M.TIMEOUT_MS, function()
		stop = nil
		settle(false, { kind = "timeout", message = "timeout" })
	end)
	return p
end

-- `call`'s promise, or (nil and) what it raised.
local function attempt(call: () -> any): (any?, any?)
	local ok, p = pcall(call)
	if ok then
		return p, nil
	end
	return nil, p
end

-- An answer as plain words, for an engine that takes only words: the
-- option's label, and " — <words>" when there are words too. `about` is
-- the ask (its options give the label) or the label itself.
function M.plain_answer(about: any, o: { option: number?, text: string? }): string
	local label: string? = nil
	if type(about) == "string" then
		label = about
	elseif type(about) == "table" and o.option then
		local opt = (about.options or {})[o.option]
		label = opt and opt.label
	end
	if label == "" then
		label = nil
	end
	local words = if o.text then string.match(o.text, "^%s*(.-)%s*$") or "" else ""
	if label and words ~= "" then
		return `{label} — {words}`
	end
	return label or words
end

-- Whether the engine turned the option down (one from before options: an
-- unknown field, or an empty answer when only the option was sent).
local function refuses_option(err: any): boolean
	local r = string.lower(M.reason(err))
	return string.find(r, "option", 1, true) ~= nil or string.find(r, "empty", 1, true) ~= nil
end

-- An ask answered: an option of it (1-based, as Luau counts), words of
-- the person's, or both (one of them, at least). Needs you, a board card,
-- the decision overlay and the floating composer all answer through here.
-- (A plain string is taken as the words.) `about`, the ask or its
-- option's label, gives the plain words an older engine takes instead. A
-- promise of the engine's `{ id }`, rejected with what went wrong (or
-- `{ kind = "timeout" }` past TIMEOUT_MS).
--
-- An app without `orchestration.answer_ask` sends the `answerAsk` op, the
-- answer as plain words; an engine that refuses the option (or says the
-- answer is empty) is asked once more, with the plain words.
function M.answer(ask_id: string, opts: { option: number?, text: string? } | string, about: any?): any
	local o: { option: number?, text: string? } = if type(opts) == "string" then { text = opts } else opts
	local plain = M.plain_answer(about, o)
	local out = promise()
	local function by_op(err: any)
		if plain == "" then
			out.reject(err)
			return
		end
		local p, raised = attempt(function(): any
			return M.op({ op = "answerAsk", id = ask_id, answer = plain })
		end)
		if not p then
			out.reject(raised)
			return
		end
		p:after(out.resolve, out.reject)
	end
	local function by_host(call: { [string]: any }, again: boolean)
		local p, raised = attempt(function(): any
			return M.host("orchestration.answer_ask", call)
		end)
		if not p then
			if missing(raised) then
				by_op(raised)
			else
				out.reject(raised)
			end
			return
		end
		p:after(out.resolve, function(e: any)
			if again and call.option and plain ~= "" and refuses_option(e) then
				by_host({ id = ask_id, text = plain }, false)
			else
				out.reject(e)
			end
		end)
	end
	local call: { [string]: any } = { id = ask_id }
	call.option = o.option
	if o.text and o.text ~= "" then
		call.text = o.text
	end
	by_host(call, true)
	return out
end

-- An ask put off until `until_ms` (Unix milliseconds): out of Needs you,
-- "Deferred" on its card, back (and said again) when the time comes. No
-- time: back now. A promise of the engine's `{ id }`, rejected as
-- `answer`'s is. An app without `orchestration.defer_ask` sends the
-- `deferAsk` op; an engine without that op says so, and that's the error.
function M.defer(ask_id: string, until_ms: number?): any
	local secs = if until_ms then math.floor(until_ms / 1000) else nil
	local out = promise()
	local call: { [string]: any } = { id = ask_id }
	call["until"] = secs
	local p, raised = attempt(function(): any
		return M.host("orchestration.defer_ask", call)
	end)
	if not p and missing(raised) then
		local op: { [string]: any } = { op = "deferAsk", id = ask_id }
		op["until"] = if secs then os.date("!%Y-%m-%dT%H:%M:%SZ", secs) else nil
		p, raised = attempt(function(): any
			return M.op(op)
		end)
	end
	if not p then
		out.reject(raised)
	else
		p:after(out.resolve, out.reject)
	end
	return out
end

function M.dismiss(ask_id: string): any
	return M.op({ op = "dismissAsk", id = ask_id })
end

-- A snake_case word as the wire spells it (`new_thread` → `newThread`).
local function camel(word: string): string
	return (string.gsub(word, "_(%l)", string.upper))
end
M.camel = camel

-- (A new thread or orchestrator not made yet goes with an empty id: the
-- wire's `newThread`/`newOrchestrator` carry one, and the engine makes it.)
local NEEDS_ID: { [string]: boolean } = { orchestrator = true, chat = true, new_orchestrator = true, new_thread = true, item = true }
function M.reroute(dump_id: string, route_id: string, target: { kind: string, id: string? }): any
	local id = target.id
	if id == nil and NEEDS_ID[target.kind] then
		id = ""
	end
	return M.op({ op = "reroute", dumpId = dump_id, routeId = route_id, target = { kind = camel(target.kind), id = id } })
end

function M.move_item(id: string, state: string, order: number?): any
	return M.op({ op = "upsertItem", item = { id = id, state = state, order = order } })
end

-- A card paused by the person: its threads stopped, their queued messages
-- held, the card Blocked in Paused. A promise.
function M.pause_item(id: string): any
	return M.op({ op = "pauseItem", id = id })
end

-- A paused card resumed into `state` (left out: Now). A promise.
function M.resume_item(id: string, state: string?): any
	return M.op({ op = "resumeItem", id = id, state = if state then camel(state) else nil })
end

-- A card in Review approved: Done, its approval recorded. A promise.
function M.approve_item(id: string): any
	return M.op({ op = "approveItem", id = id })
end

-- Changes asked for on a card in Review: `text` to its thread, the card
-- back in Now. A promise.
function M.request_changes(id: string, text: string): any
	return M.op({ op = "requestChanges", id = id, text = text })
end

-- What the person does to a card on the board, where the engine works its
-- place out: marked done (or dropped), opened again, kept for later (or
-- let go), and opened (seen: its dot gone). Each a promise.
function M.close_item(id: string, dropped: boolean?): any
	return M.op({ op = "closeItem", id = id, dropped = if dropped then true else nil })
end

function M.reopen_item(id: string): any
	return M.op({ op = "reopenItem", id = id })
end

function M.hold_item(id: string, held: boolean): any
	return M.op({ op = "holdItem", id = id, held = held })
end

function M.seen_item(id: string): any
	return M.op({ op = "seenItem", id = id })
end

-- A new task from the board: a dump (toward the Brain dump's `chat`) that
-- names the orchestrator it's for, when one was chosen; else routed as any
-- dump is.
function M.new_task(text: string, orchestrator: { id: string, name: string? }?, chat: string?): any
	local refs = if orchestrator then { { kind = "orchestrator", id = orchestrator.id, label = orchestrator.name or "" } } else nil
	return M.dump(text, nil, chat, nil, refs)
end

function M.set_priority(id: string, priority: string): any
	return M.op({ op = "upsertItem", item = { id = id, priority = priority } })
end

-- A chat put on the board: its card (the one it has when one isn't done
-- yet, else a new one). A promise of the card's `{ id }`.
function M.add_to_board(chat_id: string): any
	return M.op({ op = "addToBoard", chatId = chat_id })
end

-- A Planned card started: its thread made (in its project), the card
-- Running. A promise. (Through `startItem`: the engine works a card's
-- place out, and `state` on `upsertItem` is going.)
function M.start_item(id: string): any
	return M.op({ op = "startItem", id = id })
end

-- A card taken off the board (kept, marked removed; its chat untouched).
function M.remove_item(id: string): any
	return M.op({ op = "removeItem", id = id })
end

-- A card the person deleted, sent once its Undo's while (`wait_ms`) is
-- over, unless `undo_remove` comes first: the host waits
-- (`orchestration.remove_later`), so a window closed meanwhile still sends
-- it, and the app's quit sends what still waits. An app without it waits
-- here. A promise: `true` once sent, nil when undone (or left for the
-- quit, with no engine), rejected with the engine's words when it refused.
local waiting: { [string]: { cancel: () -> (), done: any } } = {}
function M.remove_later(id: string, wait_ms: number): any
	local p, raised = attempt(function(): any
		return M.host("orchestration.remove_later", { id = id, ms = wait_ms })
	end)
	if p then
		return p
	end
	if not missing(raised) then
		error(raised, 0)
	end
	local was = waiting[id]
	if was then
		was.cancel()
		was.done.resolve(nil)
	end
	local out = promise()
	waiting[id] = {
		done = out,
		cancel = ui.after(wait_ms, function()
			waiting[id] = nil
			local q, err = attempt(function(): any
				return M.remove_item(id)
			end)
			if not q then
				out.reject(err)
				return
			end
			q:after(function()
				out.resolve(true)
			end, out.reject)
		end),
	}
	return out
end

function M.undo_remove(id: string)
	local was = waiting[id]
	if was then
		waiting[id] = nil
		was.cancel()
		was.done.resolve(nil)
		return
	end
	pcall(function()
		ui.invoke("orchestration.remove_undo", id)
	end)
end

-- Whether a chat has a card on the board not done yet.
function M.on_board(chat_id: string): boolean
	for _, it in (M.now:peek() or {}).items or {} do
		if it.state ~= "done" then
			for _, t in it.threads or {} do
				if t == chat_id then
					return true
				end
			end
		end
	end
	return false
end

-- Whether a card is paused by the person: Blocked, `paused_at` set (a
-- number or a date; false or empty once resumed).
function M.is_paused(it: any): boolean
	if type(it) ~= "table" or it.state ~= "blocked" or it.removed then
		return false
	end
	local p = it.paused_at
	if p == nil then
		p = it.pausedAt
	end
	return type(p) == "number" or (type(p) == "string" and p ~= "")
end

-- The paused card a chat is a thread of, if any: while it's paused, what's
-- sent to the chat is held in its queue. (Followed: read in a computed, it
-- changes as the board does.)
function M.paused_card(chat_id: string?): any
	if not chat_id then
		return nil
	end
	for _, it in (M.now:get() or {}).items or {} do
		if M.is_paused(it) and table.find(it.threads or {}, chat_id) then
			return it
		end
	end
	return nil
end

-- A dump asked to be shown (its id): the Control room brings its receipt
-- into view, opened, and clears it. Set by a board card's source, from any
-- page (the page goes to the Control room as it sets it).
M.reveal_dump = ui.state("orchestration_reveal_dump", nil :: string?)

-- How far each chat's work has got, by chat id.
M.progress = ui.shared("orchestration.progress", {} :: { [string]: any })

function M.check(chat_id: string): any
	return ui.call("orchestration.progress_check", chat_id)
end

-- Who wears which face, for ds/orch_hue's faces (by hue, the thread
-- that names an orchestrator wherever it shows): its face as chosen, else
-- the one drawn from its id, and its seed from its id.
do
	local hue = require("@ds/orch_hue")
	local faces = ui.computed(function(): { [string]: { any } }
		local out: { [string]: { any } } = {}
		for _, o in M.orchestrators:get() do
			local key = if type(o.hue) == "number" then tostring(math.floor(o.hue)) else nil
			if key and out[key] == nil then
				out[key] = { o.face, hue.seed_of(o.id or "") }
			end
		end
		return out
	end)
	hue.identity = function(at: number): (string?, number?)
		local worn = (faces:get() or {})[tostring(at)]
		if not worn then
			return nil, nil
		end
		return worn[1], worn[2]
	end
end

-- ── Bots ────────────────────────────────────────────────────────────────

-- Whether a row is an orchestrator (a bot given a crew). A row from an
-- engine from before bots always has its crew.
function M.has_crew(o: any): boolean
	return type(o) == "table" and type(o.crew) == "table"
end

-- Whether a row is a bot: one an engine from before says nothing of is.
function M.is_bot(o: any): boolean
	return type(o) == "table" and o.bot ~= false
end

-- A list part of `now` (nil from an engine from before bots: empty).
local function part(name: string): { any }
	local v = (M.now:get() or {})[name]
	return if type(v) == "table" then v else {}
end

function M.triggers_of(bot_id: string?): { any }
	local out: { any } = {}
	for _, t in part("triggers") do
		if t.bot_id == bot_id and not t.archived then
			table.insert(out, t)
		end
	end
	return out
end

function M.trigger_state(trigger_id: string?): any
	for _, s in part("trigger_states") do
		if s.trigger_id == trigger_id then
			return s
		end
	end
	return nil
end

-- A bot's flows (not archived), oldest first: its first is the one an older
-- row had.
function M.flows_of(bot_id: string?): { any }
	local out: { any } = {}
	for _, f in part("flows") do
		if f.bot_id == bot_id and not f.archived then
			table.insert(out, f)
		end
	end
	table.sort(out, function(a: any, b: any): boolean
		if (a.created or 0) ~= (b.created or 0) then
			return (a.created or 0) < (b.created or 0)
		end
		return tostring(a.id) < tostring(b.id)
	end)
	return out
end

function M.flow(id: string?): any
	for _, f in part("flows") do
		if f.id == id then
			return f
		end
	end
	return nil
end

function M.runs_of(flow_id: string?): { any }
	local out: { any } = {}
	for _, r in part("flow_runs") do
		if r.flow_id == flow_id then
			table.insert(out, r)
		end
	end
	table.sort(out, function(a: any, b: any): boolean
		return (a.started or 0) > (b.started or 0)
	end)
	return out
end

-- The account's default grants (none from the engine: none set).
function M.defaults(): any
	local d = (M.now:get() or {}).defaults
	return if type(d) == "table" then d else {}
end

local wire = require("@account/bots_wire")
M.wire_grants = wire.grants
M.wire_trigger = wire.trigger
M.wire_workflow = wire.workflow
M.wire_flow = wire.flow

function M.make_bot(chat_id: string): any
	return M.op({ op = "makeBot", chatId = chat_id })
end

function M.orchestrate(chat_id: string, fields: { [string]: any }?): any
	local op: { [string]: any } = { op = "orchestrateChat", chatId = chat_id }
	for k, v in fields or {} do
		op[k] = v
	end
	return M.op(op)
end

function M.stand_down(id: string, mode: "finish" | "now"): any
	return M.op({ op = "standDown", id = id, mode = mode })
end

function M.put_trigger(t: any): any
	return M.op({ op = "putTrigger", trigger = wire.trigger(t) })
end

function M.delete_trigger(id: string): any
	return M.op({ op = "deleteTrigger", id = id })
end

function M.fire_trigger(id: string): any
	return M.op({ op = "fireTrigger", id = id })
end

-- A trigger's log, newest first (before `before`, Unix seconds): a promise
-- of `{ entries = { { triggerId, at, result = { kind, reason? }, summary,
-- count? } } }`, the reply as the wire has it.
function M.trigger_log(id: string, before: number?): any
	return M.op({ op = "triggerLog", triggerId = id, before = if before then wire.iso(before) else nil })
end

function M.put_flow(f: any): any
	return M.op({ op = "putFlow", flow = wire.flow(f) })
end

function M.delete_flow(id: string): any
	return M.op({ op = "deleteFlow", id = id })
end

function M.start_flow(bot_id: string, flow_id: string?, task: string): any
	return M.op({ op = "startFlow", orchestratorId = bot_id, flowId = flow_id, task = task })
end

function M.stop_flow(bot_id: string, run_id: string?): any
	return M.op({ op = "stopFlow", orchestratorId = bot_id, runId = run_id })
end

-- A bot's grants, or (no bot) the account's defaults, whole.
function M.set_grants(bot_id: string?, grants: any): any
	return M.op({ op = "setGrants", orchestratorId = bot_id, grants = wire.grants(grants) })
end

-- The person's answer to a held action (its ask's `action`): approve it
-- (`args`: their edits), send it back with `words`, or dismiss it. Its
-- digest is the one they were shown.
function M.resolve_action(ask: any, verdict: string, words: string?, args: any?, digest: string?): any
	return M.op(wire.resolve(ask, verdict, words, args, digest))
end

-- A held action's whole arguments (its preview cut some): a promise of
-- `{ args, digest }`. (person)
function M.held_args(ask: any): any
	return M.op({ op = "heldArgs", askId = ask.id, actionId = (ask.action or {}).id })
end

-- A hue for a colour picked for `id`: the colour's own angle, or the nearest
-- free one beside it, so no two orchestrators share one.
function M.free_hue(id: string?, angle: number): number
	local taken: { [number]: boolean } = {}
	for _, o in M.orchestrators:peek() do
		if o.id ~= id and type(o.hue) == "number" then
			taken[o.hue] = true
		end
	end
	for step = 0, 8 do
		for _, sign in { 1, -1 } do
			local h = (angle + sign * step + 360) % 360
			if not taken[h] then
				return h
			end
		end
	end
	return angle
end

return M
