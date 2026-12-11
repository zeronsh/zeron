--!strict
-- Becoming a bot, from three doors, one dialog each:
--
-- New bot (the sidebar's +, the palette, the Control room's invite): one
-- sentence of what it should do, then Zeron's proposal: its face, a name
-- and what it's for, then a line each for what starts it, what it can use,
-- where it runs and whether it has a crew, each one changeable in place.
-- Create makes it (`createOrchestrator`, `crew = false` unless a crew was
-- asked for), then what starts it (`putTrigger`), and opens its page.
--
-- Make it a bot… (a chat's menu): the same proposal for that chat, its
-- name the chat's and its machine the chat's own; Make it a bot sends
-- `makeBot` (a chat orchestrating keeps its crew; a crew asked for: then
-- `orchestrateChat`).
--
-- Edit first (an agent's bot proposal in its conversation): the proposal,
-- filled from the agent's, its routines in place of what starts it; Create
-- answers it (`createOrchestrator` with its ask), then its routines.
--
-- Give it a crew (a bot's row menu, its settings): what that adds, asked
-- once; Give it a crew sends `orchestrateChat`, the bot orchestrating.
--
-- Zeron's proposal is the app's own for now: a free name from a short list
-- and a free colour, the sentence as what it's for, a mention to start it
-- and the account's defaults for what it may use. Every line says it can be
-- changed later.
--
--   NewBot.Dialogs()   both, placed once (screens/orchestrator/dialogs)

local ds = require("@ds")
local locale = require("@ds/locale")
local orchestration = require("@account/orchestration")
local sessions = require("@account/sessions")
local rows = require("@account/rows")
local actions = require("@app/screens/orchestrator/actions")
local orch_hue = require("@ds/orch_hue")
local orch_face = require("@ds/orch_face")
local FaceChoice = require("@ds/orch_face_choice")
local toast = require("@ds/toast")
local words = require("@app/screens/orchestrator/bot_words")

local M = {}

local function trim(s: string): string
	return string.match(s, "^%s*(.-)%s*$") or ""
end

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

-- Names Zeron offers, the first not taken that the sentence leads to.
M.NAMES = { "Vigie", "Scout", "Echo", "Atlas", "Juno", "Otto", "Nova", "Pilot", "Relay", "Wren", "Iris", "Milo" }

function M.propose_name(sentence: string): string
	local taken: { [string]: boolean } = {}
	for _, o in (orchestration.now:peek() or {}).orchestrators or {} do
		taken[string.lower(o.name or "")] = true
	end
	local at = orch_hue.seed_of(string.lower(trim(sentence))) % #M.NAMES
	for i = 0, #M.NAMES - 1 do
		local name = M.NAMES[(at + i) % #M.NAMES + 1]
		if not taken[string.lower(name)] then
			return name
		end
	end
	return s("bots.new.fallback_name")
end

-- What starts it, as offered: none (you write to it), a mention, or a
-- schedule.
M.STARTS = { "mention", "weekday_morning", "every_morning", "hourly", "none" }

local function start_options(): { any }
	local out = {}
	for _, k in M.STARTS do
		table.insert(out, { value = k, label = s(`bots.new.start.{k}`) })
	end
	return out
end

-- The trigger a choice makes for bot `bot` (nil: none).
function M.trigger_for(choice: string, bot: string): any
	local source: any = nil
	if choice == "mention" then
		source = { kind = "mention" }
	elseif choice == "weekday_morning" then
		source = { kind = "schedule", at = { "09:00" }, weekdays_only = true, tz = "" }
	elseif choice == "every_morning" then
		source = { kind = "schedule", at = { "09:00" }, weekdays_only = false, tz = "" }
	elseif choice == "hourly" then
		source = { kind = "schedule", every_minutes = 60, at = {}, weekdays_only = false, tz = "" }
	end
	if not source then
		return nil
	end
	local now = os.time()
	return {
		id = string.format("tr-%x%06x", now, math.random(0, 0xffffff)),
		bot_id = bot,
		enabled = true,
		source = source,
		["then"] = { kind = "wake", prompt = "" },
		created = now,
		updated = now,
	}
end

-- The machines it can live on (not the Cloud's sessions), this one first.
local function device_options(): { any }
	local now = sessions.now:get()
	local out: { any } = {}
	for _, d in now.devices or {} do
		if not d.cloud then
			local o = { value = d.id, label = d.name }
			if d.id == now.here then
				table.insert(out, 1, o)
			else
				table.insert(out, o)
			end
		end
	end
	return out
end

local function device_name(id: string?): string
	for _, d in sessions.now:get().devices or {} do
		if d.id == id then
			return d.name
		end
	end
	return id or ""
end

local function NewBotDialog(): Node
	local step = ui.state("bot_new_step", "sentence")
	local sentence = ui.state("bot_new_sentence", "")
	local name = ui.state("bot_new_name", "")
	local goal = ui.state("bot_new_goal", "")
	local start = ui.state("bot_new_start", "mention")
	local device = ui.state("bot_new_device", "")
	local crew = ui.state("bot_new_crew", false)
	local face = ui.state("bot_new_face", "kawaii")
	local hue = ui.state("bot_new_hue", 285)
	local looks = ui.state("bot_new_looks", false)
	local busy = ui.state("bot_new_busy", false)
	-- (This opening's request: the engine answers the same one again with
	-- the bot the first made.)
	local request = ui.state("bot_new_request", "")
	-- Sent on with the step's field empty: the field says what it needs,
	-- until it's filled.
	local missing = ui.state("bot_new_missing", false)
	-- The sentence the proposal was made from: back to it and on again
	-- unchanged, the proposal stays as the person left it.
	local proposed_from = ui.state("bot_new_proposed_from", "")
	-- An agent's proposal it's filled from: its ask and its routines.
	local function agent(): any?
		return actions.bot_proposal:get()
	end

	local function from(): string?
		return actions.bot_from:get()
	end
	-- Opened: a new bot starts at its sentence; a chat goes straight to its
	-- proposal, named as it is, on its own machine.
	ui.effect(function()
		if not actions.bot_open:get() then
			return
		end
		local chat = actions.bot_from:peek()
		local seed = actions.bot_seed:peek()
		local proposed = actions.bot_proposal:peek()
		ui.batch(function()
			busy:set(false)
			missing:set(false)
			proposed_from:set("")
			looks:set(false)
			crew:set(false)
			request:set(string.format("bot-new-%d-%d", os.time(), math.random(0, 0xffffff)))
			local pick = orch_hue.FACE_HUES[math.random(1, #orch_hue.FACE_HUES)]
			hue:set(orchestration.free_hue(chat, pick[1] :: number))
			face:set(orch_face.looks[math.random(2, #orch_face.looks)])
			if chat then
				local c = rows.chat(chat)
				name:set(if c and c.title and c.title ~= "" then c.title else s("bots.new.fallback_name"))
				goal:set("")
				device:set((c and c.device) or sessions.now:peek().here or "")
				start:set("mention")
				-- (A chat orchestrating keeps its crew.)
				crew:set(orchestration.has_crew(rows.orchestrator(chat)))
				step:set("proposal")
			elseif proposed then
				local p = proposed.proposal
				name:set(if p.name and p.name ~= "" then p.name else s("bots.new.fallback_name"))
				goal:set(p.purpose or "")
				device:set((seed and seed.device) or sessions.now:peek().here or "")
				start:set("none")
				step:set("proposal")
			else
				step:set("sentence")
				device:set((seed and seed.device) or sessions.now:peek().here or "")
			end
		end)
	end)
	local function to_proposal()
		local text = trim(sentence:peek())
		if text == "" then
			missing:set(true)
			return
		end
		ui.batch(function()
			missing:set(false)
			if text ~= proposed_from:peek() then
				proposed_from:set(text)
				goal:set(text)
				name:set(M.propose_name(text))
				start:set("mention")
			end
			step:set("proposal")
		end)
	end
	local function done(id: string)
		local chosen_face, chosen_hue = face:peek(), hue:peek()
		actions.update(id, { face = chosen_face, hue = orchestration.free_hue(id, chosen_hue) })
		local proposed = actions.bot_proposal:peek()
		local triggers: { any } = {}
		if proposed then
			-- (Its routines, as the agent proposed them.)
			for _, r in proposed.proposal.routines or {} do
				local now = os.time()
				table.insert(triggers, {
					id = string.format("tr-%x%06x", now, math.random(0, 0xffffff)),
					bot_id = id,
					enabled = true,
					source = r.source,
					["then"] = { kind = "wake", prompt = r.prompt or "" },
					created = now,
					updated = now,
				})
			end
		else
			local t = M.trigger_for(start:peek(), id)
			if t then
				table.insert(triggers, t)
			end
		end
		for _, t in triggers do
			orchestration.put_trigger(t):after(function() end, function()
				toast.show { title = s("bots.new.trigger_failed"), tone = "danger" }
			end)
		end
		ui.batch(function()
			sentence:set("")
			busy:set(false)
			actions.bot_open:set(false)
		end)
	end
	local function create()
		local n = trim(name:peek())
		local req = request:peek()
		if n == "" then
			missing:set(true)
			return
		end
		if busy:peek() or req == "" then
			return
		end
		ui.batch(function()
			busy:set(true)
			request:set("")
		end)
		local chat = actions.bot_from:peek()
		local function failed()
			ui.batch(function()
				busy:set(false)
				request:set(req)
			end)
		end
		if chat then
			-- (A crew asked for, where it has none: it orchestrates too.)
			local crewed = crew:peek() and not orchestration.has_crew(rows.orchestrator(chat))
			orchestration.make_bot(chat):after(function(reply: any)
				local id = if type(reply) == "table" and type(reply.id) == "string" then reply.id else chat
				if crewed then
					actions.orchestrate(id, {})
				end
				local fields: { [string]: any } = { name = string.sub(n, 1, 80) }
				local g = trim(goal:peek())
				if g ~= "" then
					fields.goal = g
				end
				actions.update(id, fields)
				done(id)
				actions.open(id)
			end, function()
				failed()
				toast.show { title = s("bots.new.make_failed"), tone = "danger" }
			end)
			return
		end
		local d = device:peek()
		local seed = actions.bot_seed:peek()
		local proposed = actions.bot_proposal:peek()
		actions
			.create({
				name = string.sub(n, 1, 80),
				goal = trim(goal:peek()),
				project = if proposed and seed then seed.project else nil,
				device = if d ~= "" and d ~= sessions.now:peek().here then d else nil,
				crew = crew:peek(),
				request_id = req,
				ask = if proposed then proposed.ask else nil,
			})
			:after(function(reply: any)
				local id = if type(reply) == "table" then reply.id elseif type(reply) == "string" then reply else nil
				if type(id) == "string" then
					done(id)
				else
					failed()
				end
			end, failed)
	end
	local function line(label: string, control: Node, description: (() -> string)?): Node
		return ds.Settings.Row {
			label = ui.t(label) :: any,
			description = description,
			control = control,
			control_width = "md",
		}
	end
	local sentence_step = ui.column {
		id = "bot-new-sentence",
		w_full = true,
		gap = "$space.3",
		ds.TextArea {
			value = sentence,
			label = ui.t("bots.new.sentence") :: any,
			placeholder = ui.t("bots.new.sentence_placeholder") :: any,
			hint = ui.t("bots.new.sentence_hint") :: any,
			error = function(): string?
				return if missing:get() and trim(sentence:get()) == "" then s("bots.new.sentence_needed") else nil
			end,
			rows = 3,
			max_rows = 6,
			autofocus = true,
			w_full = true,
		},
	}
	local proposal = ui.column {
		id = "bot-new-proposal",
		w_full = true,
		gap = "$space.4",
		-- Who it is: its face, its name and what it's for.
		ui.row {
			w_full = true,
			gap = "$space.4",
			items = "start",
			ui.column {
				shrink = 0,
				items = "center",
				gap = "$space.2",
				-- (The New orchestrator dialog's face, as it shows one.)
				FaceChoice.Preview {
					hue = function(): number
						return hue:get()
					end,
					face = function(): string
						return face:get()
					end,
				},
				ds.Button {
					ui.t("bots.new.change_look") :: any,
					id = "bot-new-looks",
					tone = "ghost",
					size = "xs",
					on_click = function()
						looks:set(not looks:peek())
					end,
				},
			},
			ui.column {
				grow = 1,
				min_w = 0,
				gap = "$space.3",
				ds.TextField {
					value = name,
					label = ui.t("bots.new.name"),
					error = function(): string?
						return if missing:get() and trim(name:get()) == "" then s("bots.new.name_needed") else nil
					end,
					w_full = true,
				},
				ds.TextArea {
					value = goal,
					label = ui.t("bots.new.what_for") :: any,
					placeholder = ui.t("bots.new.what_for_placeholder") :: any,
					rows = 2,
					max_rows = 5,
					w_full = true,
				},
			},
		},
		ui.show(function(): boolean
			return looks:get()
		end, ui.column {
			id = "bot-new-face",
			w_full = true,
			gap = "$space.3",
			FaceChoice.ColourChoice {
				id = "bot-new-colour",
				value = function(): number
					return hue:get()
				end,
				on_pick = function(angle: number)
					hue:set(orchestration.free_hue(from(), angle))
				end,
			},
			FaceChoice.FaceChoice {
				id = "bot-new-faces",
				hue = function(): number
					return hue:get()
				end,
				value = function(): string
					return face:get()
				end,
				on_pick = function(look: string)
					face:set(look)
				end,
			},
		}),
		-- What it will do: each line its own choice.
		ds.Settings.Group {
			line("bots.new.runs_when", ui.presence(function(): string
				return if agent() then "routines" else "choice"
			end, function(kind: string): Node
				if kind == "choice" then
					return ds.Select { value = start, options = start_options, label = ui.t("bots.new.runs_when") :: any }
				end
				-- (The agent's routines, as it proposed them.)
				return ds.Text {
					function(): string
						local said: { string } = {}
						local p = agent()
						for _, r in (p and p.proposal.routines) or {} do
							table.insert(said, words.source({ source = r.source }))
						end
						return if #said > 0 then table.concat(said, "\n") else s("bots.new.start.none")
					end,
					id = "bot-new-routines",
					style = "body",
					tone = "secondary",
					wrap = true,
				}
			end), function(): string
				return s("bots.new.runs_when_hint")
			end),
			line("bots.new.can_use", ds.Text { ui.t("bots.new.can_use_defaults") :: any, style = "body", tone = "secondary" }, function(): string
				return s("bots.new.can_use_hint")
			end),
			line("bots.new.runs_on", ui.presence(function(): string
				return if from() then "fixed" else "choice"
			end, function(kind: string): Node
				if kind == "fixed" then
					return ds.Text {
						function(): string
							return device_name(device:get())
						end,
						style = "body",
						tone = "secondary",
					}
				end
				return ds.Select { value = device, options = device_options, label = ui.t("bots.new.runs_on") :: any }
			end), function(): string
				return s("bots.new.runs_on_hint")
			end),
			line("bots.new.crew", ds.Switch {
				value = crew,
				label = ui.t("bots.new.crew") :: any,
				-- (A chat orchestrating keeps its crew.)
				disabled = function(): boolean
					local chat = from()
					return chat ~= nil and orchestration.has_crew(rows.orchestrator(chat))
				end,
			}, function(): string
				return s("bots.new.crew_hint")
			end),
		},
	}
	return ds.Dialog {
		open = actions.bot_open,
		title = function(): string
			if from() then
				return s("bots.new.make_title")
			end
			return if step:get() == "sentence" then s("bots.new.title") else s("bots.new.proposal_title")
		end,
		body = function(): string
			if from() then
				return s("bots.new.make_body")
			end
			return if step:get() == "sentence" then s("bots.new.body") else s("bots.new.proposal_body")
		end,
		size = "lg",
		-- Back to the sentence from Zeron's proposal (a chat's, an agent's,
		-- has none).
		aside = {
			label = ui.t("common.back") :: any,
			keep_open = true,
			hidden = function(): boolean
				return from() ~= nil or agent() ~= nil or step:get() ~= "proposal"
			end,
			disabled = function(): boolean
				return busy:get()
			end,
			on_click = function()
				ui.batch(function()
					missing:set(false)
					step:set("sentence")
				end)
			end,
		},
		confirm = {
			label = function(): string
				if step:get() == "sentence" then
					return s("bots.new.next")
				end
				return if from() then s("bots.new.make") else s("bots.new.create")
			end,
			keep_open = true,
			busy = function(): boolean
				return busy:get()
			end,
			-- (Never disabled: sent on empty, the field says what it needs.)
			on_click = function()
				if step:peek() == "sentence" then
					to_proposal()
				else
					create()
				end
			end,
		},
		ui.show(function(): boolean
			return step:get() == "sentence"
		end, sentence_step),
		ui.show(function(): boolean
			return step:get() == "proposal"
		end, proposal),
	}
end

-- Give it a crew: what it adds, and that nothing it has is lost.
local function CrewDialog(): Node
	local function name(): string
		local o = rows.orchestrator(actions.crew_of:get())
		return if o then o.name else ""
	end
	return ds.Dialog {
		open = actions.crew_open,
		title = function(): string
			return s("bots.crew.title", { name = name() })
		end,
		body = ui.t("bots.crew.body") :: any,
		icon = "users-group-rounded",
		size = "sm",
		confirm = {
			label = ui.t("bots.crew.confirm") :: any,
			on_click = function()
				local id = actions.crew_of:peek()
				if not id then
					return
				end
				orchestration.orchestrate(id):after(function() end, function()
					toast.show { title = s("bots.crew.failed"), tone = "danger" }
				end)
			end,
		},
	}
end

function M.Dialogs(): Node
	return ui.div {
		id = "bot-dialogs",
		NewBotDialog(),
		CrewDialog(),
	}
end

return M
