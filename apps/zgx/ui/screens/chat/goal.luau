-- /goal works independently of the agent's invocation catalog. Only the
-- host changes a goal. In particular, status never becomes a chat message.
local ComposerAtoms = require("@ds/composer_atoms")
local Dock = require("@ds/composer_dock")
local Goal = require("@ds/composer_goal")
local Quote = require("@ds/quote")
local locale = require("@ds/locale")
local Invocations = require("@app/screens/chat/invocations")
local lanes = require("@app/screens/chat/lanes")
local route = require("@app/screens/shell/route")
local shared = require("@app/screens/chat/shared")
local store = require("@app/screens/chat/store")

local M = {}
local pending = ui.state("chat_goal_pending", {} :: { [string]: boolean })

local LIMITS: { [string]: string } = {
	["--rounds"] = "maxRounds",
	["--tokens"] = "tokenBudget",
	["--seconds"] = "timeBudgetSeconds",
}

-- Only leading flags count. Stop at the objective (or a literal --) and
-- preserve its internal whitespace, including newlines and other flags.
local function parse_set(arg: string, replace: boolean): (store.SetGoal?, string?)
	local limits: { [string]: number } = ui.object({})
	local verifier: string? = nil
	local rest = arg
	while string.sub(rest, 1, 2) == "--" do
		local flag = string.match(rest, "^%S+") :: string
		rest = string.sub(rest, string.find(rest, "%S", #flag + 1) or #rest + 1)
		if flag == "--" then
			break
		end
		if flag == "--verifier" then
			local provider = string.match(rest, "^%S+") or ""
			if verifier or (provider ~= "codex" and provider ~= "claude-code" and provider ~= "opencode") then
				return nil, "chat.goal.verifier_choice"
			end
			verifier = provider
			rest = string.sub(rest, string.find(rest, "%S", #provider + 1) or #rest + 1)
			continue
		end
		local key = LIMITS[flag]
		if not key or limits[key] then
			return nil, "chat.goal.flags"
		end
		local digits = string.match(rest, "^%S+") or ""
		local n = if string.match(digits, "^%d+$") then tonumber(digits) else nil
		if key == "maxRounds" and (not n or n < 1 or n > 200) then
			return nil, "chat.goal.rounds"
		elseif not n or n < 1 then
			return nil, "chat.goal.positive"
		elseif n >= 9e15 then
			-- zgx Value::to_json emits larger numbers as floats, which can't
			-- carry a u64 goal limit reliably. Never round a user's budget.
			return nil, "chat.goal.overflow"
		end
		limits[key] = n
		rest = string.sub(rest, string.find(rest, "%S", #digits + 1) or #rest + 1)
	end
	if rest == "" then
		return nil, "chat.goal.objective"
	end
	local objective = Invocations.encode(rest)
	if (utf8.len(objective) or #objective) > 4000 then
		return nil, "chat.goal.long"
	end
	return { action = "set", objective = objective, replace = replace, verifier = verifier, limits = limits }, nil
end

-- Indent to send a literal /goal. The control words must be the whole
-- argument, so "/goal pause the deploy" is an objective.
function M.parse(text: string): (store.GoalCommand | "status"?, string?)
	if text ~= "/goal" and not string.match(text, "^/goal%s") then
		return nil, nil
	end
	local start = string.find(text, "%S", 6)
	local arg = if start then string.match(string.sub(text, start), "^.*%S") or "" else ""
	local lower = string.lower(arg)
	if lower == "" or lower == "status" then
		return "status", nil
	elseif lower == "pause" or lower == "resume" or lower == "clear" then
		return { action = lower }, nil
	elseif lower == "replace" then
		return nil, "chat.goal.replace"
	end
	local replace = string.match(lower, "^replace%s") ~= nil
	return parse_set(if replace then string.match(arg, "^%S+%s+(.*)") or "" else arg, replace)
end

function M.failure(err: any): string
	local why = if type(err) == "table" then err.message else err
	if why == "unsupported" then
		return locale.s("chat.goal.unsupported")
	end
	return if type(why) == "string" and string.find(why, " ", 1, true) then why else locale.s("chat.goal.failed")
end

-- Creation may finish after the person has moved on. Restore the original
-- slash draft to its owner, never over text written while the call was out.
function M.restore(id: string, text: string, atoms: { ComposerAtoms.AtomEntry }, quotes: { [string]: string })
	if shared.peek_text_of(id) ~= "" then
		return
	end
	ui.batch(function()
		if shared.showing() == id then
			ComposerAtoms.apply(shared.text, shared.atoms, text, atoms)
			shared.quotes:set(quotes)
		else
			shared.set_draft_of(id, "text", text)
			shared.set_draft_of(id, "atoms", atoms)
			shared.set_draft_of(id, "quotes", quotes)
		end
	end)
end

export type Bind = {
	id: () -> string?,
	session: () -> store.Session?,
	tray: State<Dock.Tray?>,
	notice: State<any>,
	text: State<string>,
	atoms: State<{ ComposerAtoms.AtomEntry }>,
	quotes: State<{ [string]: string }>,
	cargo: State<{ any }>,
	editing: () -> boolean,
	fresh: () -> boolean,
	blocked: State<string?>,
	first: (command: store.SetGoal) -> any,
}

function M.bind(b: Bind): (Goal.Props, (text: string) -> boolean)
	local value = ui.computed(function(): Goal.Value?
		local session = b.session()
		return if session and session.id == b.id() and type(session.goal) == "table" then session.goal else nil
	end)
	local function busy(): boolean
		local id = b.id()
		return id ~= nil and pending:get()[id] == true
	end
	local function say(text: string, tone: string, usage: boolean?)
		ui.batch(function()
			b.notice:set({ text = text, tone = tone, dismissable = true, body = if usage then locale.s("chat.goal.help") else nil })
			b.tray:set("alerts")
		end)
	end
	local function consume(text: string)
		if b.text:peek() == text then
			ui.batch(function()
				b.text:set("")
				b.atoms:set({})
				b.quotes:set({})
			end)
		end
	end
	local function execute(command: store.GoalCommand, text: string?)
		local id = b.id()
		if busy() then
			return
		end
		local request: any
		if b.fresh() then
			if command.action ~= "set" then
				say(locale.s("chat.goal.empty"), "info", true)
				return
			end
			local why = b.blocked:peek()
			if why then
				say(why, "warning")
				return
			end
			-- The main page owns its creation, navigation and failure callbacks.
			-- A new side chat returns a promise like an existing chat.
			request = b.first(command)
			if not request then
				return
			end
		elseif id then
			request = store.goal(id, command)
		else
			return
		end
		if not id then
			return
		end
		pending:set_key(id, true)
		local function done(): boolean
			pending:set_key(id, nil)
			return b.id() == id
		end
		request:after(function()
			local here = done()
			if not text then
				return
			end
			if here and b.text:peek() == text then
				consume(text)
				b.notice:set(nil)
			elseif not here and b.text == shared.text and shared.peek_text_of(id) == text then
				-- Acknowledged after navigation. Don't leave a second copy of
				-- the command in the parked draft, or touch the new chat.
				ui.batch(function()
					shared.set_draft_of(id, "text", "")
					shared.set_draft_of(id, "atoms", {})
					shared.set_draft_of(id, "quotes", {})
				end)
			end
		end, function(err: any)
			if done() then
				say(M.failure(err), "danger")
			end
		end)
	end
	local function submit(text: string): boolean
		if string.sub(text, 1, 5) ~= "/goal" or b.editing() then
			return false
		end
		local encoded = ComposerAtoms.encode(text, ComposerAtoms.live(b.atoms))
		local command, error_key = M.parse(Quote.expand(encoded, Quote.kept(encoded, b.quotes:peek())))
		if error_key then
			say(locale.s(error_key), "warning", true)
		elseif not command then
			return false
		elseif command == "status" then
			consume(text)
			if value:peek() then
				b.notice:set(nil)
				b.tray:set("goal")
			else
				say(locale.s("chat.goal.empty"), "info", true)
			end
		else
			if command.action == "set" then
				local here = value:peek()
				if #b.cargo:peek() > 0 then
					-- GoalCommand has no attachment payload. Leave everything
					-- in place rather than sending or dropping the files.
					say(locale.s("chat.goal.attachments"), "warning")
					return true
				elseif here and here.status ~= "complete" and here.status ~= "budgetLimited" and not command.replace then
					say(locale.s("chat.goal.exists"), "warning")
					return true
				end
			end
			execute(command, text)
		end
		return true
	end
	return {
		value = value,
		busy = busy,
		on_action = function(action: Goal.Action)
			execute({ action = action })
		end,
		on_verifier = function(child: string, round: number)
			local owner = route.chat:peek().session or b.id()
			if owner then
				-- Verifiers are archived chats, not tool snapshots. Watch their
				-- real transcript in the read-only subagent lane.
				lanes.open(owner, {
					kind = "subagent",
					id = child,
					title = locale.s("chat.goal.verifier", { n = round }),
					data = { parent = b.id() },
				})
			end
		end,
	}, submit
end

return M
