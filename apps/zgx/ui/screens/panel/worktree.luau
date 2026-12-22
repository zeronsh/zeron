--!strict
-- "Delete worktree" in the session's info: asks first, runs the project's teardown action, and when that fails shows its output and keeps everything unless told otherwise.

local ds = require("@ds")
local locale = require("@ds/locale")
local PanelHome = require("@ds/panel_home")
local sessions = require("@account/sessions")
local api = require("@app/screens/panel/home_api")

local M = {}

type Failure = { name: string?, reason: string, code: number?, output: string }
export type Target = { space: string, repo: string, device: string, worktree: string, branch: string, key: string }

local OUTPUT_H = 240

-- When each worktree was deleted: chats from before have nothing left to delete, while a later one may run in a new worktree at the same path.
local deleted = ui.persist("panel_deleted_worktrees", {} :: { [string]: number })

-- The worktree a chat runs in, when Zeron made it for this project and its device can run a teardown.
function M.target(chat: sessions.Chat?, project: sessions.Project?, device: sessions.Device?): Target?
	if not chat or not project or not device or project.device ~= chat.device then
		return nil
	end
	local cwd, branch = chat.cwd or "", chat.branch or ""
	if cwd == "" or cwd == project.path or string.sub(branch, 1, 6) ~= "zeron/" then
		return nil
	end
	if not device.worktree_teardown or (not device.here and device.online == false) then
		return nil
	end
	return { space = project.id, repo = project.path, device = chat.device, worktree = cwd, branch = branch, key = `{chat.device}|{cwd}` }
end

local function message(err: any): string
	return if type(err) == "table" and err.message then tostring(err.message) else tostring(err)
end

function M.Delete(props: { chat: () -> sessions.Chat?, target: () -> Target?, teardown: () -> string? }): Node
	local asking = ui.use_state(false)
	local failed = ui.use_state(false)
	local busy = ui.use_state(false)
	local problem = ui.use_state(nil :: string?)
	local failure = ui.use_state(nil :: Failure?)
	local at = ui.use_state(nil :: Target?)

	local function working(): boolean
		return busy:get()
	end
	local function run(skip: boolean)
		local t = at:peek()
		if not t or busy:peek() then
			return
		end
		busy:set(true)
		problem:set(nil)
		api.delete_worktree(t, skip):after(function(out: any)
			busy:set(false)
			asking:set(false)
			if out.ok then
				failed:set(false)
				deleted:set_key(t.key, os.time())
			else
				failure:set(out.failure)
				failed:set(true)
			end
		end, function(err: any)
			busy:set(false)
			problem:set(message(err))
		end)
	end
	local function others(): number
		local t, own = at:get(), props.chat()
		local n = 0
		for _, c in sessions.now:get().chats do
			if t and c.device == t.device and c.cwd == t.worktree and not (own and c.id == own.id) then
				n += 1
			end
		end
		return n
	end
	local function said(id: string): Node
		return ui.show(function(): boolean
			return problem:get() ~= nil
		end, ui.text {
			function(): string
				return problem:get() or ""
			end,
			id = id,
			literal = true,
			wrap = true,
			text_size = "$font.size.sm",
			color = "$danger",
		})
	end
	local function note(show: () -> boolean, text: () -> string): Node
		return ui.show(show, ui.text { text, literal = true, wrap = true, text_size = "$font.size.md", line_height = 20, color = "$text.secondary" })
	end

	local confirm = ds.Dialog {
		open = asking,
		tone = "danger",
		size = "md",
		title = locale.t("panel.home.worktree.title") :: any,
		body = function(): string
			local t = at:get()
			return locale.s("panel.home.worktree.body", { branch = if t then t.branch else "" })
		end,
		hold = working,
		confirm = {
			label = locale.t("panel.home.worktree.confirm") :: any,
			keep_open = true,
			busy = working,
			on_click = function()
				run(false)
			end,
		},
		ui.text {
			function(): string
				local t = at:get()
				return if t then t.worktree else ""
			end,
			id = "panel-worktree-path",
			literal = true,
			wrap = true,
			font = "$font.mono",
			text_size = "$font.size.sm",
			color = "$text.primary",
		},
		note(function(): boolean
			return props.teardown() ~= nil
		end, function(): string
			return locale.s("panel.home.worktree.teardown_first", { name = props.teardown() or "" })
		end),
		note(function(): boolean
			return others() > 0
		end, function(): string
			return locale.s("panel.home.worktree.others", { n = others() })
		end),
		said("panel-worktree-problem"),
	}

	local refused = ds.Dialog {
		open = failed,
		tone = "danger",
		size = "lg",
		title = locale.t("panel.home.worktree.failed_title") :: any,
		body = function(): string
			local f = failure:get()
			local name = if f then f.name else nil
			if not f or not name then
				return locale.s("panel.home.worktree.failed_read")
			elseif f.reason == "timeout" then
				return locale.s("panel.home.worktree.failed_timeout", { name = name })
			elseif f.reason == "exit" and f.code then
				return locale.s("panel.home.worktree.failed_exit", { name = name, code = tostring(f.code) })
			end
			return locale.s("panel.home.worktree.failed_error", { name = name })
		end,
		hold = working,
		confirm = {
			label = locale.t("panel.home.worktree.anyway") :: any,
			keep_open = true,
			busy = working,
			on_click = function()
				run(true)
			end,
		},
		ui.show(function(): boolean
			local f = failure:get()
			return f ~= nil and f.output ~= ""
		end, ui.div {
			role = "group",
			label = locale.t("panel.home.worktree.output"),
			w_full = true,
			rounded = "$radius.lg",
			border = 1,
			border_color = "$border.subtle",
			ui.scroll {
				w_full = true,
				max_h = ui.raw(OUTPUT_H, "a dozen lines of output, then it scrolls"),
				ui.text {
					function(): string
						local f = failure:get()
						return if f then f.output else ""
					end,
					id = "panel-worktree-output",
					literal = true,
					wrap = true,
					selectable = true,
					p = "$space.3",
					font = "$font.mono",
					text_size = "$font.size.sm",
					color = "$text.primary",
				},
			},
		}),
		said("panel-worktree-refused-problem"),
	}

	return ui.column {
		w_full = true,
		ui.show(function(): boolean
			local t, chat = props.target(), props.chat()
			local gone = if t then deleted:get()[t.key] else nil
			return t ~= nil and chat ~= nil and (gone == nil or chat.created > gone)
		end, PanelHome.Row {
			id = "panel-home-delete-worktree",
			icon = "trash-bin-minimalistic",
			label = locale.t("panel.home.worktree.delete"),
			tone = "muted",
			on_click = function()
				at:set(props.target())
				problem:set(nil)
				asking:set(true)
			end,
		}),
		ui.div { confirm, refused },
	}
end

return M
