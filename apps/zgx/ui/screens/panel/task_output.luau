-- A background command's output in a panel tab: what it printed so far, read again each second while it runs (the engine's ReadBackgroundTaskOutput, src/chat.rs `chat.task_output`), and how it ended once it has.

local ds = require("@ds")
local IconButton = require("@ds/icon_button").IconButton
local FadeText = require("@ds/fade_text")
local status = require("@ds/status")
local state = require("@app/screens/panel/state")
local api = require("@app/screens/panel/task_output_api")

type Tab = state.Tab

local M = {}

export type Ended = { status: string, exit_code: number?, at: number? }
export type Output = { text: string, truncated: boolean?, unavailable: boolean?, ended: Ended? }
-- A task's last read: its output, `gone` once the engine no longer knows it (ended and forgotten, or its agent's run is over), `failed` with why a read didn't go through.
export type Read = { output: Output?, gone: boolean?, failed: string? }
-- What the tab knows of its task as it opens: the tray row it came from.
export type Task = { id: string, name: string?, command: string?, since: number?, ended_at: number? }

M.POLL_MS = 1000

M.known = ui.state("task_output_known", {} :: { [string]: Read })

local function slot(session: string, task: string): string
	return `{session}\0{task}`
end

function M.read(session: string, task: string): Read?
	return M.known:get()[slot(session, task)]
end

function M.peek(session: string, task: string): Read?
	return M.known:peek()[slot(session, task)]
end

local function message(err: any): string
	return if type(err) == "table" and err.message then tostring(err.message) else tostring(err)
end

local reading: { [string]: boolean } = {}

function M.refresh(session: string, task: string)
	local k = slot(session, task)
	if reading[k] then
		return
	end
	reading[k] = true
	api.read(session, task):after(function(out: any)
		reading[k] = nil
		local before = M.known:peek()[k]
		if out == nil then
			M.known:set_key(k, { output = if before then before.output else nil, gone = true })
		else
			M.known:set_key(k, { output = out })
		end
	end, function(err: any)
		reading[k] = nil
		local before = M.known:peek()[k]
		M.known:set_key(k, { output = if before then before.output else nil, failed = message(err) })
	end)
end

-- Whether a read says the task has ended: it said how, or the engine has let it go.
function M.over(r: Read?): boolean
	return r ~= nil and (r.gone == true or (r.output ~= nil and r.output.ended ~= nil))
end

-- How an ended task ended, in a few words: for the tab's foot and the tray's row.
function M.ending(r: Read?): string
	local e = if r and r.output then r.output.ended else nil
	if not e then
		return ui.t("panel.output.ended"):get()
	end
	if e.status == "stopped" then
		return ui.t("panel.output.stopped"):get()
	end
	if e.exit_code ~= nil then
		local key = if e.exit_code == 0 then "panel.output.exited" else "panel.output.failed_code"
		return ui.t(key, { code = e.exit_code }):get()
	end
	if e.status == "completed" then
		return ui.t("panel.output.completed"):get()
	elseif e.status == "failed" then
		return ui.t("panel.output.failed"):get()
	end
	return ui.t("panel.output.ended"):get()
end

function M.failed(r: Read?): boolean
	local e = if r and r.output then r.output.ended else nil
	return e ~= nil and (e.status == "failed" or (e.exit_code ~= nil and e.exit_code ~= 0 and e.status ~= "stopped"))
end

-- Opens (or brings forward) the tab showing `task`'s output, in `session`'s panel.
function M.open(session: string, task: Task)
	local k = state.key(session, nil)
	if not k then
		return
	end
	local found: string? = nil
	for _, t in state.of(k).tabs do
		if t.kind == "output" and t.chat == session and type(t.data) == "table" and t.data.id == task.id then
			found = t.id
		end
	end
	if found then
		state.activate(k, found)
	else
		state.open(k, "output", { chat = session, title = task.name or task.command, data = task })
	end
	M.refresh(session, task.id)
	local ok, shell_view: any = pcall(function(): any
		return (require :: any)("@app/screens/shell/view")
	end)
	local set_files = if ok and shell_view then shell_view.set_files :: ((boolean) -> ())? else nil
	if set_files then
		set_files(true)
	end
end

function M.title(tab: Tab): string?
	local t = if type(tab.data) == "table" then tab.data else {}
	return tab.title or t.name or t.command
end

export type Props = { key: string, tab: string, [any]: any }

M.Output = ui.component(function(props: Props): Node
	local t0 = state.find(props.key, props.tab)
	local session = if t0 then t0.chat else nil
	local task: Task = if t0 and type(t0.data) == "table" then t0.data else { id = "" }
	if not session or task.id == "" then
		return ds.EmptyState {
			icon = "terminal",
			size = "sm",
			fill = true,
			title = ui.t("panel.output.unavailable") :: any,
		}
	end
	local sid: string = session
	local function read(): Read?
		return M.read(sid, task.id)
	end
	local over = ui.computed(function(): boolean
		return M.over(read())
	end)
	ui.effect(function()
		if over:get() then
			return
		end
		M.refresh(sid, task.id)
		ui.every(M.POLL_MS, function()
			M.refresh(sid, task.id)
		end)
	end)
	local now = ui.use_state(os.time())
	ui.effect(function()
		if over:get() then
			return
		end
		ui.every(1000, function()
			now:set(os.time())
		end)
	end)
	local stopping = ui.use_state(false)

	local function clock(): string
		local since = task.since
		if not since then
			return ""
		end
		local r = read()
		if M.over(r) then
			local e = if r and r.output then r.output.ended else nil
			local at = (if e then e.at else nil) or task.ended_at
			return if at and at >= since then status.elapsed(at - since) else ""
		end
		return status.elapsed(now:get() - since)
	end

	local head = ui.row {
		id = `task-output-head-{props.tab}`,
		w_full = true,
		h = 36,
		shrink = 0,
		px = "$space.3",
		gap = "$space.2",
		items = "center",
		ui.div {
			w = 18,
			h = 18,
			shrink = 0,
			items = "center",
			justify = "center",
			ui.switch(function(): string
				local r = read()
				if not M.over(r) then
					return "running"
				end
				return if M.failed(r) then "failed" else "done"
			end, {
				running = status.StatusIcon { kind = "working", size = 14 },
				done = status.StatusIcon { kind = "done", size = 14 },
				failed = status.StatusIcon { kind = "failed", size = 14 },
			}),
		},
		FadeText {
			task.command or task.name or "",
			literal = true,
			grow = 1,
			basis = 0,
			min_w = 0,
			font = "$font.mono",
			text_size = "$font.size.sm",
			color = "$text.primary",
		},
		ui.text {
			id = `task-output-clock-{props.tab}`,
			clock,
			shrink = 0,
			tabular = true,
			text_size = "$font.size.xs",
			color = "$text.tertiary",
		},
		ui.show(function(): boolean
			return not over:get()
		end, IconButton {
			icon = "stop",
			label = ui.t("panel.output.stop", { name = task.name or task.command or "" }),
			-- zgx-lint: allow(untracked-get)
			tooltip = ui.t("panel.output.stop_tooltip"):get(),
			size = "sm",
			tone = "quiet",
			on_click = function()
				if stopping:peek() then
					return
				end
				stopping:set(true)
				api.stop(sid, task.id):after(function()
					M.refresh(sid, task.id)
				end, function()
					stopping:set(false)
					ds.toast.show { title = ui.t("panel.output.couldnt_stop"):get(), tone = "danger" }
				end)
			end,
		}),
	}

	local function kind(): string
		local r = read()
		if not r then
			return "opening"
		end
		local out = r.output
		if out and out.text ~= "" then
			return "text"
		end
		if r.failed == "update" then
			return "update"
		elseif r.failed == "offline" then
			return "offline"
		elseif r.failed and not out then
			return "failed"
		end
		if not out or out.unavailable then
			return "unavailable"
		end
		return if M.over(r) then "silent" else "waiting"
	end

	local body = ui.presence(kind, function(which: string): Node
		if which == "opening" then
			return ui.column { w_full = true, grow = 1 }
		end
		if which ~= "text" then
			local words: { [string]: { string } } = {
				update = { "panel.output.unavailable", "panel.output.update" },
				offline = { "panel.output.unavailable", "panel.output.offline" },
				failed = { "panel.output.unavailable", "panel.output.read_failed" },
				unavailable = { "panel.output.unavailable", "panel.output.unavailable_body" },
				silent = { "panel.output.silent", "" },
				waiting = { "panel.output.waiting", "" },
			}
			local w = words[which]
			return ds.EmptyState {
				icon = "terminal",
				size = "sm",
				fill = true,
				title = ui.t(w[1]) :: any,
				body = (if w[2] ~= "" then ui.t(w[2]) else nil) :: any,
			}
		end
		return ui.scroll {
			id = `task-output-scroll-{props.tab}`,
			follow = true,
			w_full = true,
			grow = 1,
			min_h = 0,
			selectable = true,
			ui.column {
				w_full = true,
				py = "$space.2",
				ui.show(function(): boolean
					local r = read()
					return r ~= nil and r.output ~= nil and r.output.truncated == true
				end, ui.text {
					function(): string
						return ui.t("panel.output.truncated"):get()
					end,
					px = "$space.3",
					pb = "$space.2",
					text_size = "$font.size.xs",
					color = "$text.tertiary",
				}),
				ui.text {
					function(): string
						local r = read()
						return if r and r.output then r.output.text else ""
					end,
					id = `task-output-text-{props.tab}`,
					literal = true,
					w_full = true,
					px = "$space.3",
					font = "$font.mono",
					text_size = "$font.size.xs",
					line_height = "$font.line.xs",
					color = "$text.secondary",
				},
			},
		}
	end, { w_full = true, grow = 1, min_h = 0 })

	local foot = ui.show(function(): boolean
		return over:get()
	end, ui.row {
		id = `task-output-foot-{props.tab}`,
		w_full = true,
		h = 32,
		shrink = 0,
		px = "$space.3",
		gap = "$space.2",
		items = "center",
		ui.text {
			function(): string
				return M.ending(read())
			end,
			text_size = "$font.size.xs",
			weight = "$font.weight.medium",
			color = function(): string
				return if M.failed(read()) then "$zeron.tone.danger.ink" else "$text.secondary"
			end,
		},
	})

	return ui.column {
		id = `panel-output-{props.tab}`,
		w_full = true,
		grow = 1,
		min_h = 0,
		head,
		ui.div { w_full = true, h = 1, shrink = 0, bg = "$border.subtle" },
		body,
		ui.show(function(): boolean
			return over:get()
		end, ui.div { w_full = true, h = 1, shrink = 0, bg = "$border.subtle" }),
		foot,
	}
end)

return M
