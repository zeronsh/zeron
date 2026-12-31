-- Exercise the real composer, draft and lane routing with a local goal host.
-- Start with !go_s2|!goal_verifying, then ^role:button "Open Goal".
local chat = require("@app/chat_fixture")
local store = require("@app/screens/chat/store")
local Invocations = require("@app/screens/chat/invocations")
local Goal = require("@ds/composer_goal")

local requests = ui.state("goal_requests", {} :: { any })
local failure = ui.state("goal_failure", false)
local hold = ui.state("goal_hold", false)
local finish: (() -> ())? = nil

local function publish(goal: Goal.Value?)
	local session = table.clone(store.session:peek() :: store.Session)
	session.goal = goal
	store.session:set(session)
end

local function request(id: string, command: store.GoalCommand, fresh: any?): any
	requests:push({ id = id, command = command, first = fresh })
	return {
		after = function(_: any, done: () -> (), failed: (any) -> ())
			local function deliver()
				if failure:peek() then
					failed({ message = "unsupported" })
					return
				end
				local s = store.session:peek()
				if s and s.id == id then
					if command.action == "set" then
						publish({ id = "new", objective = command.objective, verifier = command.verifier, status = "active", iteration = 1 })
					elseif command.action == "clear" then
						publish(nil)
					elseif s.goal then
						local next = table.clone(s.goal)
						next.status = if command.action == "pause" then "paused" else "active"
						next.reason = nil
						publish(next)
					end
				end
				done()
			end
			if hold:peek() then
				finish = deliver
			else
				deliver()
			end
		end,
	}
end

local stub = store :: any
local send = store.send
stub.send = function(req: store.Request): any
	return if req.goal then request(req.session :: string, req.goal, req) else send(req)
end
stub.goal = request

ui.command { id = "goal_finish", title = "Finish the goal request", run = function()
	if finish then
		finish()
		finish = nil
	end
end }

ui.command { id = "goal_collision", title = "A harness with its own goal command", run = function()
	local invocations = Invocations :: any
	invocations.read = function(): any
		return { after = function(_: any, done: (any) -> ())
			done({ rows = { { kind = "command", name = "goal", label = "/goal", detail = "Agent command", link = "[/goal](zeron-invoke:abcd)" } } })
		end }
	end
end }

local function demo(status: string)
	local now = os.time() * 1000
	store.catalog:set({
		state = "ready",
		harnesses = { { id = "codex", label = "Codex", mark = "openai" } },
		models = { { value = "codex/gpt", harness = "codex", label = "GPT", effort = "medium" } },
	})
	local session = table.clone(store.session:peek() :: store.Session)
	session.model, session.agent, session.harness = "codex/gpt", "codex", "codex"
	store.session:set(session)
	local goal: Goal.Value = {
		id = "build",
		objective = "Fix the offline build and verify the release archive on both platforms.",
		status = status,
		iteration = 3,
		maxRounds = 25,
		tokensUsed = 12000,
		verifierTokensUsed = 1600,
		tokenBudget = 50000,
		timeBudgetSeconds = 1800,
		timeUsedSeconds = 252,
		verdicts = {
			{ iteration = 1, outcome = "notSatisfied", at = now - 200000, verifierChatId = "verifier-one",
				reason = "The archive still downloads a font.", nextAction = "Bundle the font with the app." },
			{ iteration = 2, outcome = "notSatisfied", at = now - 42000, verifierChatId = "verifier-two",
				reason = "The Linux archive passed. The macOS build still needs a clean run.", nextAction = "Rebuild on macOS without network access." },
		},
	}
	if status == "verifying" or status == "active" then
		goal.pending = { startedAt = now - 4000, kind = if status == "verifying" then "verify" else "turn", round = 3 }
	elseif status == "paused" then
		goal.reason = { kind = "verifierFailed", message = "The verifier timed out. Resume to try again." }
		table.insert(goal.verdicts :: { Goal.Verdict }, { iteration = 3, outcome = "failed", at = now, reason = "No result within 10 minutes." })
	elseif status == "complete" then
		table.insert(goal.verdicts :: { Goal.Verdict }, { iteration = 3, outcome = "pass", at = now,
			verifierChatId = "verifier-three", reason = "Both release archives launched offline." })
	elseif status == "budgetLimited" then
		goal.maxRounds, goal.iteration, goal.extensions = 3, 6, 1
		goal.reason = { kind = "maxRounds", message = "The goal reached its round limit." }
	end
	publish(goal)
	store.messages:set({
		{ id = "set", role = "system", origin = { kind = "goalEvent", event = "set" }, text = "Goal set · Fix the offline build" },
		{ id = "r2", role = "user", origin = { kind = "goal" }, text = "Goal · Round 2 · Bundle the font with the app" },
		{ id = "a2", role = "assistant", model = "Codex", text = "I bundled the missing font. The Linux archive now starts offline." },
		{ id = "r3", role = "user", origin = { kind = "goal" }, text = "Goal · Round 3 · Rebuild on macOS without network access" },
		{ id = "a3", role = "assistant", model = "Codex", text = "I rebuilt the app from a clean checkout and checked the archive on macOS." },
	})
end
for _, status in { "active", "verifying", "paused", "complete", "budgetLimited" } do
	ui.command { id = `goal_{status}`, title = `Show {status} goal`, run = function() demo(status) end }
end

ui.command { id = "goal_zh", title = "Simplified Chinese", run = function()
	ui.locale:set("zh-Hans")
end }
ui.command { id = "goal_light", title = "Light theme", run = function()
	ui.theme.current:set("zeron-light")
end }
ui.command { id = "goal_stacked", title = "Goal, todos and queued message", run = function()
	demo("verifying")
	store.session:set_key("todos", {
		{ id = "font", text = "Bundle the font", state = "done" },
		{ id = "mac", text = "Rebuild on macOS", state = "doing" },
	})
	store.session:set_key("queue", { { id = "notes", text = "Update the release notes" } })
end }

return chat
