-- Zeron's own `/` commands, beside the agent's (crates/ui/src/composer.rs `WorkspaceCommand`, run by shell.rs): each does something in the window rather than goin

local locale = require("@ds/locale")

local M = {}

export type Command = { name: string, detail: string, chat: boolean }

M.CATALOG = {
	{ name = "pen", detail = "Open a .pen project in Design Lab", chat = false },
	{ name = "model", detail = "Zeron: choose agent, model, and reasoning", chat = false },
	{ name = "new", detail = "Zeron: start a new conversation", chat = false },
	{ name = "resume", detail = "Zeron: search and open conversations", chat = false },
	{ name = "settings", detail = "Zeron: open settings", chat = false },
	{ name = "files", detail = "Zeron: open project files", chat = true },
	{ name = "terminal", detail = "Zeron: open a terminal", chat = true },
	{ name = "rename", detail = "Zeron: rename this conversation", chat = true },
	{ name = "stop", detail = "Zeron: stop the active run", chat = true },
} :: { Command }

function M.rows(taken: { [string]: boolean }, in_chat: boolean): { any }
	local out = {}
	for _, c in M.CATALOG do
		if c.name == "pen" and not require("@app/screens/panel/board").available() then
			continue
		end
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
			detail = if c.name == "pen" then c.detail else locale.s(`chat.zeron_commands.{c.name}`),
			icon = "command",
			consume = true,
			zeron = c.name,
		})
	end
	return out
end

function M.of_text(text: string, rows: { any }): string?
	local token = string.match(text, "^/([%w%./_:%-]+)%s*$")
	if not token then
		return nil
	end
	for _, r in rows do
		if r.zeron and r.value == token then
			return r.zeron
		end
	end
	return nil
end

function M.run(name: string, session: string?)
	local req: any = require
	if name == "pen" then
		ui.invoke("app.run_menu_command", "design-lab/open-pen")
	elseif name == "model" then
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
