-- Zeron's own `/` commands, beside the agent's (crates/ui/src/composer.rs `WorkspaceCommand`, run by shell.rs): each does something in the window rather than goin

local locale = require("@ds/locale")

local M = {}

export type Command = { name: string, detail: string, chat: boolean }

M.CATALOG = {
	{ name = "model", detail = "Zeron: choose agent, model, and reasoning", chat = false },
	{ name = "new", detail = "Zeron: start a new conversation", chat = false },
	{ name = "resume", detail = "Zeron: search and open conversations", chat = false },
	{ name = "settings", detail = "Zeron: open settings", chat = false },
	{ name = "files", detail = "Zeron: open project files", chat = true },
	{ name = "terminal", detail = "Zeron: open a terminal", chat = true },
	{ name = "rename", detail = "Zeron: rename this conversation", chat = true },
	{ name = "stop", detail = "Zeron: stop the active run", chat = true },
} :: { Command }

-- Unlike one-shot window commands, choosing this row starts an editable
-- argument. A fully typed /goal can also be submitted directly for status.
function M.goal_row(): any
	return {
		value = "goal",
		label = "/goal",
		detail = locale.s("chat.zeron_commands.goal"),
		icon = "flag",
		zeron = "goal",
		submit_exact = true,
	}
end

-- Offer arguments only for the exact leading token. Leave the rest of the
-- slash menu uncluttered and require a separate send for every mutation.
function M.goal_options(in_chat: boolean): { any }
	local rows = { M.goal_row() }
	local function add(arg: string, key: string, label: string?)
		table.insert(rows, {
			value = `goal {arg}`,
			label = if label then `/goal · {label}` else `/goal {arg}`,
			detail = locale.s(key),
			icon = "flag",
			zeron = "goal",
		})
	end
	if in_chat then
		add("status", "chat.goal.show")
		add("replace", "chat.goal.change")
		add("pause", "ds.goal.pause_goal")
		add("resume", "ds.goal.resume_goal")
		add("clear", "ds.goal.clear")
	end
	-- Pick a complete, editable example. Sending still takes a separate action.
	add("--rounds 5", "chat.goal.round_cap", locale.s("chat.goal.five_rounds"))
	add("--seconds 1800", "chat.goal.time_cap", locale.s("chat.goal.half_hour"))
	add("--tokens 50000", "chat.goal.token_cap", locale.s("chat.goal.fifty_k"))
	for _, option in { { "codex", "Codex" }, { "opencode", "OpenCode" }, { "claude-code", "Claude Code" } } do
		add("--verifier " .. option[1], "chat.goal.separate", locale.s("chat.goal.verify_with", { name = option[2] }))
	end
	return rows
end

function M.rows(taken: { [string]: boolean }, in_chat: boolean): { any }
	local out = {}
	for _, c in M.CATALOG do
		if c.chat and not in_chat then
			continue
		end
		local name = c.name
		while taken[name] do
			name = `zeron:{name}`
		end
		table.insert(out, {
			value = name,
			label = `/{name}`,
			detail = locale.s(`chat.zeron_commands.{c.name}`),
			icon = "command",
			consume = true,
			zeron = c.name,
		})
	end
	table.insert(out, M.goal_row())
	return out
end

function M.of_text(text: string, rows: { any }): string?
	local token = string.match(text, "^/([%w%./_:%-]+)%s*$")
	if not token then
		return nil
	end
	for _, r in rows do
		if r.zeron and r.consume and r.value == token then
			return r.zeron
		end
	end
	return nil
end

function M.run(name: string, session: string?)
	local req: any = require
	if name == "model" then
		req("@app/screens/chat/shared").open_model_picker()
	elseif name == "new" then
		req("@app/screens/shell/route").new_chat()
	elseif name == "resume" then
		req("@app/screens/shell/view").palette:set(true)
	elseif name == "settings" then
		req("@app/screens/shell/route").settings()
	elseif name == "files" then
		req("@app/screens/panel").show_files()
	elseif name == "terminal" then
		req("@app/screens/panel").show_terminal()
	elseif name == "rename" and session then
		req("@app/screens/shell/sidebar").rename(session)
	elseif name == "stop" and session then
		req("@app/screens/chat/store").interrupt(session)
	end
end

return M
