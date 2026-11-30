ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local stub = require("@app/files_stub")
local settle = stub.settle

local tapi = require("@app/screens/panel/terminal_api") :: any
local term_said: { string } = {}
local term_calls = ui.state("test_term_calls", "")
local function term_note(what: string)
	table.insert(term_said, what)
	term_calls:set(table.concat(term_said, ","))
end
local busy = ui.state("test_term_busy", false)
local opened = 0
local sessions: { [string]: any } = {}
tapi.start = function(_target: any): any
	opened += 1
	term_note(`open:term-{opened}`)
	return settle({ command = `bridge term-{opened}`, claim = `claim-{opened}` })
end
tapi.claimed = function(claim: string): any
	return settle(`term-{string.match(claim, "%d+")}`)
end
tapi.command = function(id: string, _device: string?): any
	return settle(`bridge {id}`)
end
tapi.status = function(_id: string, _device: string?): any
	return settle({ busy = busy:peek(), exited = false })
end
tapi.close = function(id: string, _device: string?): any
	term_note(`close:{id}`)
	return settle(nil)
end
tapi.term = function(key: string, options: any?): any
	local s = sessions[key]
	if not s and options then
		term_note(`start:{key}:{options.command}`)
		s = {
			title = nil,
			close = function()
				term_note(`end:{key}`)
				sessions[key] = nil
			end,
		}
		s.focus = function(self: any)
			local el = if self.node then self.node:peek() else nil
			if el then
				el:focus()
			end
		end
		sessions[key] = s
	end
	return s
end
tapi.view = function(props: any): Node
	local r = ui.ref()
	if props.term then
		props.term.node = r
	end
	return ui.column {
		id = "stub-terminal",
		ref = r,
		focusable = true,
		label = "Terminal",
		grow = 1,
		on_key = function(e): boolean?
			if e.cmd or e.ctrl then
				return nil
			end
			term_note(`key:{e.key}`)
			return true
		end,
		ui.text { `terminal {props.label}`, literal = true },
	}
end

local bapi = require("@app/screens/panel/browser_api") :: any
local web_said: { string } = {}
local web_calls = ui.state("test_web_calls", "")
local function web_note(what: string)
	table.insert(web_said, what)
	web_calls:set(table.concat(web_said, ","))
end
local pages: { [string]: any } = {}
local page_handlers: { [string]: any } = {}
local web_nonce = ui.state("test_web_nonce", 0)
local find_at = 1
local function fake_web(id: string): any
	local fields: { [string]: any } = {
		url = ui.state(`test_web_url_{id}`, ""),
		title = ui.state(`test_web_title_{id}`, ""),
		loading = ui.state(`test_web_loading_{id}`, false),
		progress = ui.state(`test_web_progress_{id}`, 0),
		can_go_back = ui.state(`test_web_back_{id}`, false),
		can_go_forward = ui.state(`test_web_forward_{id}`, false),
		error = ui.state(`test_web_error_{id}`, nil :: string?),
		focused = ui.state(`test_web_focused_{id}`, false),
	}
	local methods: { [string]: any } = {
		load = function(_self: any, url: string)
			web_note(`load:{url}`)
			fields.url:set(url)
			fields.title:set(`Page at {string.match(url, "^%a+://([^/]+)") or url}`)
			fields.can_go_back:set(true)
		end,
		back = function()
			web_note("back")
		end,
		forward = function()
			web_note("forward")
		end,
		reload = function()
			web_note("reload")
		end,
		stop = function()
			web_note("stop")
		end,
		focus = function() end,
		blur = function() end,
		zoom = function(_self: any, z: number)
			web_note(`zoom:{math.floor(z * 100 + 0.5)}`)
		end,
		devtools = function()
			web_note("devtools")
		end,
		run = function(_self: any, js: string)
			if string.find(js, "__zeronFind", 1, true) then
				web_note("find:clear")
			elseif string.find(js, "__zeronAnnotator.start", 1, true) then
				web_note("run:start")
				web_nonce:set(tonumber(string.match(js, "__zeronAnnotator%.start%((%d+)") or "0") or 0)
			elseif string.find(js, ".stop()", 1, true) then
				web_note("run:stop")
			elseif string.find(js, ".sync(", 1, true) then
				web_note(`run:sync{string.match(js, "sync%((%b[])%)") or ""}`)
			elseif string.find(js, ".keep(", 1, true) then
				web_note(`run:keep{string.match(js, "keep%((%b[])%)") or ""}`)
			elseif string.find(js, ".label(", 1, true) then
				web_note(`run:label{string.match(js, "label(%b())") or ""}`)
			else
				web_note("run:other")
			end
		end,
		close = function()
			web_note(`close:{id}`)
			pages[id] = nil
		end,
		eval = function(_self: any, js: string, reply: ((value: any, err: string?) -> ())?)
			if string.find(js, "__zeronFind", 1, true) then
				local q = string.match(js, "%.find%((%b\"\")") or string.match(js, "%.find%(('[^']*')")
				local by = string.match(js, "%.step%((%-?%d+)%)")
				web_note(if q then `find:{string.sub(q, 2, -2)}` elseif by then `step:{by}` else "find:clear")
				if reply then
					if q and q ~= '""' and q ~= "''" then
						find_at = 1
						reply({ count = 3, current = 1 })
					elseif by then
						find_at = ((find_at - 1 + tonumber(by) :: number + 3) % 3) + 1
						reply({ count = 3, current = find_at })
					else
						reply({ count = 0, current = 0 })
					end
				end
			elseif string.find(js, "icon", 1, true) then
				web_note("eval:icon")
				if reply then
					reply(nil, nil)
				end
			elseif reply then
				reply(nil, nil)
			end
		end,
	}
	return setmetatable({}, {
		__index = function(_, k: string): any
			local s = fields[k]
			if s then
				return s:get()
			end
			return methods[k]
		end,
	})
end
bapi.web = function(id: string, _options: any?): any
	local w = pages[id]
	if not w then
		w = fake_web(id)
		pages[id] = w
		ui.state("test_web_last_id", ""):set(id)
	end
	return w
end
bapi.view = function(props: any): Node
	page_handlers[props.id or "page"] = props
	return ui.column {
		id = "stub-web",
		grow = 1,
		ui.text {
			function(): string
				return `page {props.web.url}`
			end,
		},
	}
end
bapi.open_externally = function(url: string)
	web_note(`external:{url}`)
end
local web_window = ui.state("test_web_window", "")
ui.command {
	id = "test.web_new_window",
	title = "Web New Window",
	run = function()
		for _, h in page_handlers do
			if h.on_new_window then
				h.on_new_window(web_window:peek())
			end
		end
	end,
}
local remove_id = ui.state("test_remove_cargo", "")
ui.command {
	id = "test.remove_cargo",
	title = "Remove Chip",
	run = function()
		local shared: any = require("@app/screens/chat/shared")
		shared.remove_cargo(remove_id:peek())
	end,
}
local web_download_mode = ui.state("test_web_download_mode", "save")
local web_download_step = ui.state("test_web_download_step", 0)
local download_opts: any = nil
ui.command {
	id = "test.web_download",
	title = "Web Download",
	run = function()
		local mode = web_download_mode:peek()
		local d = {
			url = "https://example.com/report.pdf",
			name = "report.pdf",
			mime = "application/pdf",
		}
		function d.ask(_self: any, opts: any): any
			download_opts = opts
			web_note(`download:ask:{d.name}`)
			return {
				after = function(_p: any, ok: (any) -> (), _err: any)
					if mode == "cancel" then
						ok(nil)
					else
						ok({ path = "/tmp/report.pdf", name = "report.pdf", size = 0, type = "application/pdf" })
					end
				end,
			}
		end
		for _, h in page_handlers do
			if h.on_download then
				h.on_download(d)
			end
		end
	end,
}
ui.command {
	id = "test.web_download_step",
	title = "Web Download Step",
	run = function()
		if not download_opts then
			return
		end
		local step = web_download_step:peek() + 1
		web_download_step:set(step)
		if step == 1 then
			download_opts.on_progress(50, 100)
		else
			local fail = web_download_mode:peek() == "fail"
			download_opts.on_finish(not fail, if fail then "disk full" else nil)
		end
	end,
}
local web_nav_kind = ui.state("test_web_nav_kind", "committed")
ui.command {
	id = "test.web_navigate",
	title = "Web Navigate",
	run = function()
		for _, h in page_handlers do
			if h.on_navigate then
				h.on_navigate({ kind = web_nav_kind:peek(), url = "https://example.com/next" })
			end
		end
	end,
}
local web_message = ui.state("test_web_message", nil :: any)
ui.command {
	id = "test.web_message",
	title = "Web Message",
	run = function()
		for _, h in page_handlers do
			if h.on_message then
				h.on_message(web_message:peek(), "https://example.com", true)
			end
		end
	end,
}

local Panel = require("@app/screens/panel")
local Workspace = require("@app/screens/files/workspace")

local session = ui.state("test_panel_session", { id = "chat-1", cwd = "/proj" } :: any)
local generation = ui.state("test_panel_generation", 1)
local panel_closed = ui.state("test_panel_closed", 0)
local visible = ui.state("test_panel_visible", true)
local closed = ui.state("test_panel_closed_focused", "")
ui.command {
	id = "test.close_focused_tab",
	title = "Close Focused Tab",
	run = function()
		closed:set(tostring(Panel.close_focused_tab()))
	end,
}
ui.command {
	id = "test.close_active_tab",
	title = "Close Active Tab",
	run = function()
		closed:set(tostring(Panel.close_active_tab()))
	end,
}
local stepped = ui.state("test_panel_stepped", "")
ui.command {
	id = "test.step_tab",
	title = "Next Tab",
	run = function()
		stepped:set(tostring(Panel.step_tab(1)))
	end,
}
ui.command {
	id = "test.toggle_terminal",
	title = "Terminal",
	run = function()
		Panel.toggle_terminal()
	end,
}
ui.command {
	id = "test.show_files",
	title = "Files",
	run = function()
		Panel.show_files()
	end,
}
ui.command {
	id = "test.show_terminal",
	title = "New Terminal",
	run = function()
		Panel.show_terminal()
	end,
}
local found = ui.state("test_find_in_browser", "")
ui.command {
	id = "test.find",
	title = "Find",
	run = function()
		found:set(tostring(Panel.find_in_browser()))
	end,
}
local open_url = ui.state("test_open_url", "")
ui.command {
	id = "test.open_url",
	title = "Open Link",
	run = function()
		Panel.open_url(session:peek(), open_url:peek())
	end,
}
local open_path = ui.state("test_open_path", "")
local open_at = ui.state("test_open_at", nil :: any)
ui.command {
	id = "test.open_file",
	title = "Open File",
	run = function()
		Panel.open_file(session:peek(), open_path:peek(), nil, open_at:peek())
	end,
}
-- A folder of the chat's, shown in its owner's Files pane (Panel.reveal_dir):
-- `test_reveal_dir` its path from the folder.
local reveal_dir = ui.state("test_reveal_dir", "")
ui.command {
	id = "test.reveal_dir",
	title = "Reveal Folder",
	run = function()
		Panel.reveal_dir(session:peek().id, reveal_dir:peek(), nil)
	end,
}
-- A name to find, put in its owner's Files pane's filter (Panel.find_in_files):
-- `test_find_query` the name.
local find_query = ui.state("test_find_query", "")
ui.command {
	id = "test.find_in_files",
	title = "Find In Files",
	run = function()
		Panel.find_in_files(session:peek().id, find_query:peek(), nil)
	end,
}
-- A file outside the chat's folder, opened in its owner's panel
-- (Panel.open_host_file): `test_open_host` its whole path, `test_open_host_device`
-- the device it's on ("": this Mac), `test_open_host_at` where in it.
local open_host = ui.state("test_open_host", "")
local open_host_device = ui.state("test_open_host_device", "")
local open_host_at = ui.state("test_open_host_at", nil :: any)
ui.command {
	id = "test.open_host_file",
	title = "Open Outside File",
	run = function()
		local device = open_host_device:peek()
		Panel.open_host_file(session:peek().id, open_host:peek(), if device == "" then nil else device, open_host_at:peek())
	end,
}
-- This Mac's id, as the account says it (`sessions.here`): `test_here`.
local here_id = ui.state("test_here", "")
ui.command {
	id = "test.set_here",
	title = "This Mac's Id",
	run = function()
		(require("@account/sessions") :: any).now:set_key("here", here_id:peek())
	end,
}
ui.command {
	id = "test.open_git",
	title = "Open Git's Changes",
	run = function()
		local s = session:peek()
		Panel.open_plugin_tab(s.id, { plugin = "git", kind = "git-changes", title = "Changes", icon = "file-diff", data = { session = s.id } })
	end,
}
ui.command {
	id = "test.open_git_history",
	title = "Open Git's History",
	run = function()
		local s = session:peek()
		Panel.open_plugin_tab(s.id, { plugin = "git", kind = "git-history", title = "History", icon = "git-commit", data = { session = s.id } })
	end,
}
for _, which in { "a", "b" } do
	ui.command {
		id = `test.open_commit_{which}`,
		title = `Open commit {which}`,
		run = function()
			local s = session:peek()
			Panel.open_plugin_tab(s.id, { plugin = "git", kind = "git-commit", title = "Fix the build", icon = "git-commit", data = { session = s.id, key = `commit:{which}` } })
		end,
	}
end
local built = generation:peek()

return ui.column {
	w_full = true,
	h_full = true,
	on_focus = function()
		Panel.focus_moved()
	end,
	on_key = function(e): boolean
		return Panel.home_key(e)
	end,
	ui.presence(function(): string
		return tostring(generation:get())
	end, function(): Node
		if generation:peek() ~= built then
			built = generation:peek()
			Workspace.forget()
		end
		return Panel.Panel {
			visible = function(): boolean
				return visible:get()
			end,
			session = session,
			project = { id = "p1", path = "/proj", name = "proj" },
			on_last_closed = function()
				panel_closed:set(panel_closed:peek() + 1)
			end,
			w_full = true,
			h_full = true,
		}
	end, { w_full = true, grow = 1, min_h = 0 }),
	ui.div { id = "outside", label = "Outside", role = "button", focusable = true, h = 4, w_full = true },
}
