--!strict
-- What a chat's agent proposes to the person (asks of kind "proposal"), in
-- its conversation, under the reply that proposed it (the latest that had
-- started by then): a card while it's open (ds/orch_proposal), its words in
-- the person's terms. To orchestrate this chat: its threads, where they'd
-- run and what it asks before, whether it stops by itself; Start (the
-- engine starts it), Adjust limits (its Orchestrate group opened, filled
-- from it, its Start answering it), No, do them here. To create a bot: its
-- name and purpose, its routines, where it runs and what it may use; Create
-- bot, Edit first (the New bot dialog, filled from it, its Create answering
-- it), No thanks. Answered, the card goes: the transcript's record of the
-- answer stands for it (ds/orch_injected).
--
--   proposals.Beneath { message = transcript row }   its open proposals
--   proposals.open(chat)                             a chat's, open (tracked)

local locale = require("@ds/locale")
local toast = require("@ds/toast")
local Proposal = require("@ds/orch_proposal")
local orchestration = require("@account/orchestration")
local sessions = require("@account/sessions")
local mcp = require("@account/mcp")
local rows = require("@account/rows")
local store = require("@app/screens/chat/store")
local actions = require("@app/screens/orchestrator/actions")
local words = require("@app/screens/orchestrator/bot_words")
local orchestrate = require("@app/screens/orchestrator/orchestrate")

local M = {}

local function s(key: string, args: { [string]: any }?): string
	return locale.s(key, args)
end

-- "a", "a and b", "a, b and c".
local function listed(names: { string }): string
	if #names <= 1 then
		return names[1] or ""
	end
	return s("bots.profile.and", { first = table.concat(names, ", ", 1, #names - 1), last = names[#names] })
end

local function device_name(id: string?): string
	for _, d in sessions.now:get().devices or {} do
		if d.id == id then
			return d.name
		end
	end
	return id or ""
end

local function connector_name(id: string): string
	for _, srv in mcp.now:get().servers or {} do
		if srv.id == id then
			return srv.name
		end
	end
	return id
end

-- A chat's proposals still open, oldest first.
function M.open(chat: string?): { any }
	local out: { any } = {}
	if not chat then
		return out
	end
	for _, a in orchestration.asks:get() or {} do
		local p = a.proposal
		if
			a.kind == "proposal"
			and a.from_chat == chat
			and a.state == "open"
			and type(p) == "table"
			and (p.kind == "orchestrate" or p.kind == "bot")
		then
			table.insert(out, a)
		end
	end
	table.sort(out, function(x: any, y: any): boolean
		return (x.created or 0) < (y.created or 0)
	end)
	return out
end

-- Each open proposal's reply (by message id): the latest one that had
-- started when it was made, else the latest. (Read only while there's one:
-- a reply as it streams costs nothing otherwise.)
local owners = ui.computed(function(): { [string]: { any } }
	local chat = store.session:get()
	local open = M.open(chat and chat.id)
	if #open == 0 then
		return {}
	end
	local messages = store.messages:get() or {}
	local out: { [string]: { any } } = {}
	for _, a in open do
		local owner, latest = nil, nil
		for _, m in messages do
			if m.role == "assistant" then
				latest = m.id
				if m.started and a.created and m.started <= a.created then
					owner = m.id
				end
			end
		end
		local at = owner or latest
		if at then
			out[at] = out[at] or {}
			table.insert(out[at], a)
		end
	end
	return out
end)

-- What it would be, a line each.
local function lines(a: any): { string }
	local p = a.proposal
	local out: { string } = {}
	if p.kind == "orchestrate" then
		local threads: { string } = p.threads or {}
		if #threads > 0 then
			table.insert(out, s("orch.proposal.threads", { names = table.concat(threads, ", ") }))
		end
		local names: { string } = {}
		for _, d in (p.crew or {}).devices or {} do
			table.insert(names, device_name(d))
		end
		if #names == 0 then
			local c = rows.chat(a.from_chat)
			table.insert(names, device_name(c and c.device))
		end
		local where = s("orch.proposal.where", { machines = listed(names) })
		local asks: { string } = p.ask_before or {}
		if #asks > 0 then
			where = `{where} {s("orch.proposal.asks", { what = listed(asks) })}`
		end
		table.insert(out, where)
		if p.until_done then
			table.insert(out, s("orch.proposal.until_done"))
		end
		return out
	end
	for _, r in p.routines or {} do
		local prompt = r.prompt or ""
		local when = words.source { source = r.source }
		table.insert(out, if prompt ~= "" then s("orch.proposal.routine", { when = when, what = prompt }) else when)
	end
	local where =
		s("orch.proposal.runs_on", { machine = device_name(p.device_id or (rows.chat(a.from_chat) or {}).device) })
	local uses: { string } = {}
	for _, c in p.connectors or {} do
		table.insert(uses, connector_name(c))
	end
	if #uses > 0 then
		where = `{where} {s("orch.proposal.uses", { what = listed(uses) })}`
	end
	table.insert(out, where)
	return out
end

-- Answers on their way, by ask id: which (1-based).
local busy = ui.state("orch_proposal_busy", {} :: { [string]: number })

local function answer(a: any, n: number)
	busy:set_key(a.id, n)
	local p = a.proposal
	orchestration.answer(a.id, { option = n }, a):after(function()
		busy:set_key(a.id, nil)
		if n ~= 2 then
			return
		end
		-- (Adjusted first: its limits, or the New bot dialog, filled from it;
		-- the ask stays open until they're sent.)
		if p.kind == "orchestrate" then
			local crew = p.crew or {}
			orchestrate.adjust(a.from_chat, {
				ask = a.id,
				devices = crew.devices,
				max_running = crew.max_running,
				ask_before = p.ask_before,
				until_done = p.until_done,
			})
		else
			actions.propose_bot(a)
		end
	end, function()
		busy:set_key(a.id, nil)
		toast.show { title = s("orch.proposal.failed"), tone = "danger" }
	end)
end

local function Card(props: { ask: any }): Node
	local a = props.ask
	local p = a.proposal
	local bot = p.kind == "bot"
	return Proposal {
		id = `orch-proposal-{a.id}`,
		kind = if bot then "bot" else "orchestrate",
		title = if bot
			then s("orch.proposal.bot", { name = p.name or "" })
			else s("orch.proposal.orchestrate", { n = #(p.threads or {}) }),
		about = if bot then p.purpose else nil,
		lines = function(): { string }
			return lines(a)
		end,
		answers = if bot
			then { s("orch.proposal.create"), s("orch.proposal.edit_first"), s("orch.proposal.no_thanks") }
			else { s("orch.orchestrate.start"), s("orch.proposal.adjust"), s("orch.proposal.here") },
		on_answer = function(n: number)
			answer(a, n)
		end,
		busy = function(): number?
			return busy:get()[a.id]
		end,
	}
end

-- Under a reply: the proposals it made, while they're open.
function M.Beneath(props: { message: any }): Node
	local id = props.message.id
	return ui.show(function(): boolean
		return owners:get()[id] ~= nil
	end, function(): Node
		return ui.each(
			ui.computed(function(): { any }
				return owners:get()[id] or {}
			end),
			function(a: any): Node
				return Card { ask = a }
			end,
			{
				key = function(a: any): string
					return a.id
				end,
				w_full = true,
				gap = "$space.3",
				pt = "$space.3",
			}
		)
	end)
end

return M
