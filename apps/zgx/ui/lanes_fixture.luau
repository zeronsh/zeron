ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local _stub = require("@app/files_stub")
local sessions = require("@account/sessions")
local store = require("@app/screens/chat/store")
local route = require("@app/screens/shell/route")
local lanes = require("@app/screens/chat/lanes")
local Panel = require("@app/screens/panel")
local Activity = require("@ds/activity")

local said = ui.state("calls", "")
local function note(what: string)
	said:set(if said:peek() == "" then what else `{said:peek()},{what}`)
end
do
	local stub_agents = require("@account/agents") :: any
	stub_agents.watch_device = function(key: string)
		note(`watch_device:{key}`)
	end
	stub_agents.refresh_device = function(key: string)
		note(`refresh_device:{key}`)
	end
	stub_agents.switch_on = function(key: string, id: string, account: string): any
		note(`switch_on:{key}:{id}:{account}`)
		return { after = function(_: any, done: (any) -> ()) done(nil) end }
	end
end

local function settled(ok: boolean, value: any): any
	return {
		after = function(_self: any, done: (any) -> (), failed: ((any) -> ())?)
			if ok then
				done(value)
			elseif failed then
				failed(value)
			end
		end,
	}
end

local NOW = os.time()
local parent_place = { branch = "main", cwd = "/proj" }
-- A second chat, another folder (`add_chat_2`): what a split's pane reads.
local with_chat_2 = false
local children = {
	{ id = "side-a", parent = "chat-1", title = "Looking at the tests", device = "d", status = "working", updated = NOW - 60, created = NOW - 120, agent = "openai" },
	{ id = "side-b", parent = "chat-1", title = "New side chat", device = "d", updated = NOW - 600, created = NOW - 700 },
}
local function publish()
	sessions.now:set({
		state = "ready",
		here = "d",
		devices = { { id = "d", name = "Mac", platform = "macos", here = true }, { id = "box", name = "Box", platform = "linux", here = false } },
		projects = {
			{ id = "p1", name = "atlas", device = "d", path = "/proj", git = true },
			{ id = "p2", name = "zephyr", device = "d", path = "/zephyr", git = true },
		},
		chats = {
			{ id = "chat-1", title = "Parent", project = "p1", device = "d", branch = parent_place.branch, cwd = parent_place.cwd, updated = NOW, created = NOW - 3600, running_subagents = 1, side_chats = #children, working_side_chats = 1 },
			if with_chat_2 then { id = "chat-2", title = "Other", project = "p2", device = "d", branch = "main", cwd = "/zephyr", updated = NOW - 5, created = NOW - 3600 } else nil,
		},
		archived = {},
		children = { ["chat-1"] = table.clone(children) },
		places = { pinned = {}, sections = {} },
		places_ready = true,
	} :: any)
end
publish()

store.session:set({ id = "chat-1", state = "ready", title = "Parent", harness = "claude-code", model = "claude-code/opus-5.5", effort = "high", access = "supervised", project = "p1", device = "d", branch = "main", cwd = "/proj" } :: any)
ui.command { id = "parent_in_worktree", title = "The parent works in an existing worktree", run = function()
	parent_place = { branch = "feature", cwd = "/proj/.zeron/worktrees/feature" }
	local parent = table.clone(store.session:peek() :: any)
	parent.branch, parent.cwd = parent_place.branch, parent_place.cwd
	store.session:set(parent)
	publish()
end }
store.catalog:set({
	state = "ready",
	harnesses = {
		{ id = "claude-code", label = "Claude Code", mark = "claude" },
		{ id = "codex", label = "Codex", mark = "openai" },
	},
	models = {
		{ value = "claude-code/opus-5.5", label = "Opus 5.5", harness = "claude-code" },
		{ value = "claude-code/sonnet-5", label = "Sonnet 5", harness = "claude-code" },
		{ value = "codex/gpt-6.1", label = "GPT-6.1", harness = "codex" },
		{ value = "codex/gpt-6.1-mini", label = "GPT-6.1 mini", harness = "codex" },
	},
} :: any)
store.messages:set({
	{ id = "m1", role = "user", text = "Scan it" },
	{
		id = "m2",
		role = "assistant",
		text = "",
		started = NOW - 300,
		tools = {
			{ id = "t1", kind = "agent", verb = "Ran a subagent", subagent = { ref = "chat-1--sub--1", title = "scan the repo", status = "running" } },
			{ id = "t2", kind = "agent", verb = "Ran a subagent", subagent = { ref = "chat-1--sub--2", title = "read the docs", status = "done" } },
			{ id = "t3", kind = "read", verb = "Read", target = "a.rs" },
		},
	},
} :: any)

local stub_sessions = sessions :: any
stub_sessions.create = function(req: any): any
	note(`create:{req.parent}:{req.id}`)
	if req.project or req.device or req.no_project then
		note(`place:{req.id}:{req.project or ""}:{req.device or ""}:{req.branch or ""}:{req.cwd or ""}:{if req.no_project then "none" else ""}`)
	end
	table.insert(children, 1, { id = req.id, parent = req.parent, title = "New side chat", device = "d", updated = os.time(), created = os.time() })
	publish()
	return settled(true, req.id)
end
local fork_fails = ui.state("test_fork_fails", false)
local fork_hold = ui.state("test_fork_hold", false)
local held: { () -> () } = {}
stub_sessions.archive = function(id: string): any
	note(`archive:{id}`)
	return settled(true, nil)
end
stub_sessions.link = function(id: string): any
	note(`link:{id}`)
	return settled(true, `https://zeron.sh/c/{id}`)
end
stub_sessions.fork = function(source: string, _parent: string?, id: string?): any
	note(`fork:{source}:{id}`)
	if fork_fails:peek() then
		return settled(false, { message = "Wait for a completed response before starting a side chat" })
	end
	if fork_hold:peek() then
		return {
			after = function(_self: any, done: (any) -> (), _failed: any)
				table.insert(held, function()
					done(id)
				end)
			end,
		}
	end
	return settled(true, id)
end
ui.command { id = "side_on_registry", title = "A side chat on Factory Droid", run = function()
	ui.shared("agent_icons", {} :: { [string]: string }):set({
		["acp.factory-droid"] = '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 16 16"><path fill="currentColor" d="M8 1l2 5 5 2-5 2-2 5-2-5-5-2 5-2z"/></svg>',
	})
	children[1].agent = "acp.factory-droid"
	publish()
end }
ui.command { id = "fork_hold", title = "Forks wait", run = function()
	fork_hold:set(true)
end }
ui.command { id = "fork_settle", title = "Held forks finish", run = function()
	local now = held
	held = {}
	for _, f in now do
		f()
	end
end }
ui.command { id = "fork_ok", title = "Forks work", run = function()
	fork_fails:set(false)
end }
local stub_store = store :: any
local send_fails = ui.state("test_send_fails", false)
stub_store.send = function(req: any): any
	note(`send:{req.session}:{req.text}{if req.fresh then ":fresh" else ""}`)
	note(`pick:{req.session}:{req.model or ""}:{req.harness or ""}:{req.effort or ""}:{req.access or ""}{if req.worktree then ":worktree" else ""}`)
	note(`mode:{req.session}:{if req.fast then "fast" else ""}:{if req.plan then "plan" else ""}`)
	for _, a in req.attachments or {} do
		note(`attach:{req.session}:{a.kind}:{a.name}{if a.on_host then "@" else ""}`)
	end
	if send_fails:peek() then
		return {
			after = function(_self: any, _done: any, failed: ((any) -> ())?)
				ui.after(0, function()
					if failed then
						failed("failed")
					end
				end)
			end,
		}
	end
	return settled(true, nil)
end
ui.command { id = "send_fails", title = "Sends fail", run = function()
	send_fails:set(true)
end }
stub_store.refs = function(path: string, _device: string?): any
	local worktree = if path == "/proj" and parent_place.cwd ~= "/proj" then parent_place.cwd else nil
	return settled(true, { { name = "main", current = true }, { name = "feature", current = false, worktree = worktree } })
end
stub_store.interrupt = function(id: string)
	note(`stop:{id}`)
end
local stub_lanes = lanes :: any
stub_lanes.watch = function(slot: string, id: string?, frozen: boolean?, _chat: string?)
	note(`watch:{id or "none"}{if frozen then ":frozen" else ""}`)
	if id then
		lanes.view(slot).messages:set({ { id = `{id}-m`, role = "assistant", text = `This is {id}` } })
		if id == "chat-2" then
			lanes.view(slot).session:set({ id = id, state = "ready", harness = "codex", model = "codex/gpt-6.1", project = "p2", device = "d", branch = "main", cwd = "/zephyr" })
		end
		if id == "side-a" then
			lanes.view(slot).session:set({ id = id, state = "ready", harness = "codex", model = "codex/gpt-6.1", effort = "medium", access = "edits", project = "p1", device = "d", branch = "feature", cwd = "/proj/.zeron/worktrees/feature", running = false, steers = true, context_tokens = 52000, context_window = 200000 })
		end
	end
end
local function side_says(fields: { [string]: any })
	local session = lanes.view("tab1").session
	local now = table.clone(session:peek() or {})
	for k, v in fields do
		now[k] = v
	end
	session:set(now)
end
ui.command { id = "side_running", title = "The side chat runs", run = function()
	side_says({ running = true })
end }
ui.command { id = "side_queue_with_file", title = "A message with a file waits in its queue", run = function()
	side_says({ queue = { { id = "q2", text = "Queued words" } } })
end }
ui.command { id = "side_queue_one", title = "A message waits in its queue", run = function()
	side_says({ queue = { { id = "q1", text = "Queued words" } } })
end }
ui.command { id = "side_steer_lands", title = "Its steered message joins its transcript", run = function()
	lanes.view("tab1").messages:push({ id = "q1", role = "user", text = "Queued words" })
	side_says({ queue = {} })
end }
ui.command { id = "side_approval", title = "It asks for approval", run = function()
	side_says({ ask = { request = "r1", kind = "approval", approval = { title = "Run this command?", command = "rm -rf build", cwd = "/proj" } } })
end }
ui.command { id = "side_question", title = "It asks a question", run = function()
	side_says({ ask = { request = "r2", kind = "question", question = { header = "Question", text = "Which branch?", options = { { value = "main", label = "main" }, { value = "fix", label = "A new branch" } } } } })
end }
ui.command { id = "side_todos", title = "It has todos", run = function()
	side_says({ todos = { { id = "t1", text = "Read the tests", status = "in_progress" } } })
end }
ui.command { id = "side_attach_passage", title = "A passage attached to it", run = function()
	require("@app/screens/chat/shared").attach_quote({ text = "the whole passage", who = "Reply" }, "side-a")
end }
ui.command { id = "side_edit_lost", title = "Its edit let go", run = function()
	side_says({ queue = { { id = "q1", text = "Queued words" } } })
end }
ui.command { id = "side_on_box", title = "It runs on another computer", run = function()
	side_says({ device = "box" })
end }
ui.command { id = "side_offline", title = "Its device goes away", run = function()
	side_says({ state = "offline" })
end }
ui.command { id = "side_fast", title = "It runs on Fast, in plan mode", run = function()
	side_says({ fast = true, plan = true })
end }
ui.command { id = "side_failed", title = "A message of its didn't go", run = function()
	lanes.view("tab1").messages:push({ id = "lost1", role = "user", text = "Lost on the way", waiting = "failed" })
end }
ui.command { id = "side_renamed", title = "It's renamed", run = function()
	children[#children - 1].title = "Renamed by a person"
	publish()
end }
ui.command { id = "side_rests", title = "It rests", run = function()
	children[#children - 1].status = nil
	publish()
end }
ui.command { id = "side_no_project", title = "It works in no project", run = function()
	side_says({ project = ui.null })
end }
ui.command { id = "send_mod_enter", title = "⌘↩ sends", run = function()
	require("@app/screens/settings/prefs").send_with:set("mod_enter")
end }
ui.command { id = "escape_stops", title = "Escape stops the agent", run = function()
	require("@app/screens/settings/prefs").escape_stops:set(true)
end }
ui.command { id = "lane_find", title = "⌘F", run = function()
	note(`find:{Panel.find_in_lane()}`)
end }
ui.command { id = "lane_model", title = "⌘/", run = function()
	note(`model:{Panel.model_in_lane()}`)
end }
stub_store.retry = function(id: string, message: string)
	note(`retry:{id}:{message}`)
end
local files_stub = require("@app/screens/files/api") :: any
files_stub.search = function(target: any, query: string): any
	note(`search:{target.chat or target.space or "?"}:{query}`)
	note(`search_on:{target.device or "here"}`)
	local found = {}
	for _, path in { "src/lib.rs", "README.md" } do
		if query == "" or string.find(string.lower(path), string.lower(query), 1, true) then
			table.insert(found, { path = path, dir = false })
		end
	end
	return settled(true, found)
end
local invocations_stub = require("@app/screens/chat/invocations") :: any
invocations_stub.read = function(harness: string, target: any): any
	note(`invocations:{harness}:{target.chat or target.space or "?"}`)
	return settled(true, { rows = { { kind = "command", name = "review", label = "/review", detail = "Review the diff", link = "[/review](zeron-invoke:review)" } } })
end
stub_store.queue = function(id: string, op: any)
	note(`queue:{id}:{op.op}:{op.item}`)
end
stub_store.queue_edit = function(id: string, item: string): any
	note(`queue_edit:{id}:{item}`)
	side_says({ queue = { { id = item, text = "Queued words", editing = true } } })
	return settled(true, {
		text = "Queued words",
		attachments = if item == "q2"
			then { { path = "/host/uploads/ea958e1e-note.txt", name = "note.txt", kind = "file", on_host = true } }
			else nil,
	})
end
stub_store.queue_finish = function(id: string, item: string, action: string, text: string?, attachments: { any }?): any
	local files = ""
	if attachments then
		local paths = {}
		for _, a in attachments do
			table.insert(paths, `{a.path}{if a.on_host then "@host" else ""}`)
		end
		files = `:files={table.concat(paths, ",")}`
	end
	note(`queue_finish:{id}:{item}:{action}:{text or ""}{files}`)
	side_says({ queue = { { id = item, text = if action == "commit" then text else "Queued words" } } })
	return settled(true, nil)
end
stub_store.approve = function(id: string, request: string, scope: string)
	note(`approve:{id}:{request}:{scope}`)
end
stub_store.answer = function(id: string, request: string, _answer: any)
	note(`answer:{id}:{request}`)
end
local stub_toast = ds.toast :: any
stub_toast.show = function(t: any): number
	note(`toast:{t.title}`)
	return 0
end

local menu_of = ui.state("test_menu_of", "")
local menu_labels = ui.state("test_menu_labels", "")
local menu_pick = ui.state("test_menu_pick", "")
local function tab_entries(): { any }
	for _, t in require("@app/screens/panel/state").of("chat:chat-1").tabs do
		if t.chat == menu_of:peek() then
			return Panel.tab_menu(t)
		end
	end
	return {}
end
ui.command { id = "tab_menu", title = "Tab menu", run = function()
	local out = {}
	for _, e in tab_entries() do
		table.insert(out, if e.separator then "---" elseif e.heading then `#{e.heading}` else e.label)
	end
	menu_labels:set(table.concat(out, ","))
end }
ui.command { id = "tab_menu_pick", title = "Tab menu pick", run = function()
	for _, e in tab_entries() do
		if e.label == menu_pick:peek() and e.on_select then
			e.on_select()
		end
	end
end }
local panel_state = require("@app/screens/panel/state")
do
	local said = ui.shared("chat.subagents", {} :: { any })
	ui.effect(function()
		said:set(require("@app/screens/chat/lanes").subagents_of(require("@app/screens/chat/store").messages:get()))
	end)
end
local was_active: string? = nil
ui.command { id = "panel_home", title = "Panel home", run = function()
	was_active = panel_state.of("chat:chat-1").active
	panel_state.activate("chat:chat-1", nil)
end }
ui.command { id = "panel_back", title = "Back to the tab", run = function()
	panel_state.activate("chat:chat-1", was_active)
end }
ui.command { id = "fork_fails", title = "Forks fail", run = function()
	fork_fails:set(true)
end }
ui.command { id = "many", title = "Many side chats", run = function()
	for i = 1, 10 do
		table.insert(children, { id = `side-{i}`, parent = "chat-1", title = `Side {i}`, device = "d", updated = NOW - 1000 - i, created = NOW - 2000 })
	end
	publish()
end }
ui.command { id = "finish", title = "Subagent finishes", run = function()
	local now = table.clone(store.messages:peek()) :: any
	local reply = table.clone(now[2])
	local tools = table.clone(reply.tools)
	tools[1] = table.clone(tools[1])
	tools[1].subagent = { ref = "chat-1--sub--1", title = "scan the repo", status = "done" }
	reply.tools = tools
	now[2] = reply
	store.messages:set(now)
end }

-- What a lane's links open (screens/chat/links/lane): the host's answers
-- (`links.resolve`, by the words asked) and the panel's calls noted. A lane's
-- slot is `test_link_slot` ("tab1", the first tab opened); `lane_links`
-- gives it a reply with links and a read and an edit, its tools' paths
-- inside its folder and outside it.
local links_api = require("@app/screens/chat/links/api") :: any
local RESOLVED: { [string]: any } = {
	["./a.rs"] = { kind = "workspace_file", path = "src/a.rs", line = 3, how = "literal" },
	["file:///proj/.zeron/worktrees/feature/src/lexer.rs"] = { kind = "workspace_file", path = "src/lexer.rs", how = "literal" },
	["file:///proj/src/lexer.rs"] = { kind = "workspace_file", path = "src/lexer.rs", how = "literal" },
	["file:///Users/me/notes.md"] = { kind = "outside_file", path = "/Users/me/notes.md" },
	["zeron-chat:chat-1"] = { kind = "chat", chat = { id = "chat-1" } },
	-- Where the agent moved to (the lane's own commands above the reply).
	["src/moved.rs:5"] = { kind = "workspace_file", path = "lib/src/moved.rs", line = 5, how = "agent_dir" },
}
local resolve_ctx = ui.state("resolve_ctx", "")
links_api.resolve = function(ctx: any, candidates: { any }): any
	resolve_ctx:set(`{ctx.owner}|{ctx.device or "-"}|{ctx.root or "-"}|{ctx.base_dir or "-"}|{ctx.doc}`)
	local answers: { [string]: any } = {}
	-- (What the agent ran above the reply, as the host is told it.)
	note(`cmds:{table.concat(ctx.agent_cmds or {}, "|")}`)
	for _, c in candidates do
		note(`resolve:{c.source}:{c.text}`)
		answers[c.id] = RESOLVED[c.text] or { kind = "missing" }
	end
	return settled(true, answers)
end
links_api.open_chat = function(url: string): any
	note(`open_chat:{url}`)
	return settled(true, "opened")
end
local function at_word(at: any): string
	return if type(at) == "table" and at.line then `@{at.line}` else ""
end
local panel_stub = Panel :: any
panel_stub.open_file = function(session: any, path: string, _project: any, at: any)
	note(`open_file:{if type(session) == "table" then session.id else session}:{path}{at_word(at)}`)
end
panel_stub.open_host_file = function(owner: string, absolute: string, device: string?, at: any)
	note(`open_host_file:{owner}:{absolute}:{device or ""}{at_word(at)}`)
end
-- The app's browser tab, as a web link in a lane reaches it (ds/links): whose
-- panel it was asked for is noted.
local DsLinks = require("@ds/links")
DsLinks.in_app = function(): boolean
	return true
end
DsLinks.panel = function(url: string, owner: string?): boolean
	note(`panel_for:{owner or "-"}:{url}`)
	return true
end
DsLinks.opener = function(url: string, owner: string?): boolean
	return (DsLinks.panel :: any)(url, owner)
end
local link_slot = ui.state("test_link_slot", "tab1")
ui.command { id = "lane_links", title = "A reply with links in a lane", run = function()
	local reply = "See [dot](./a.rs), [parent](zeron-chat:chat-1) and [docs](https://example.com/a.rs)."
	-- (The paths a lane's tools say: the lane's folder, the parent's, and a
	-- file outside both.)
	local tools = {
		{ id = "r1", kind = "read", verb = "Read", target = "lexer.rs", path = "/proj/.zeron/worktrees/feature/src/lexer.rs" },
		{ id = "r2", kind = "read", verb = "Read", target = "parent lexer.rs", path = "/proj/src/lexer.rs" },
		{ id = "r3", kind = "read", verb = "Read", target = "notes.md", path = "/Users/me/notes.md" },
	}
	lanes.view(link_slot:peek()).messages:push {
		id = "lane-links",
		role = "assistant",
		text = reply,
		model = "Opus",
		at = "Sep 8, 1:53 PM",
		copy = reply,
		blocks = {
			{ id = "g:r", kind = "tools", summary = "Read 3 files", live = true, tools = tools },
			{ id = "t", kind = "text", text = reply },
		},
	}
end }
-- A lane's reply after its agent moved: the tools `cd lib`, then a link to a
-- path written short, which the host finds there.
ui.command { id = "lane_cd", title = "A lane's reply after a cd", run = function()
	local reply = "Now [moved](src/moved.rs:5)."
	lanes.view(link_slot:peek()).messages:push {
		id = "lane-cd",
		role = "assistant",
		text = reply,
		model = "Opus",
		at = "Sep 8, 1:56 PM",
		copy = reply,
		blocks = {
			{ id = "g:c", kind = "tools", summary = "Ran 1 command", tools = {
				{ id = "c1", kind = "exec", verb = "Ran", target = "cd lib && make" },
			} },
			{ id = "t", kind = "text", text = reply },
		},
	}
end }
-- A split's pane (a chat of its own, in the page's split) beside the panel:
-- `split_pane` shows chat-2's, in /zephyr.
local split_on = ui.state("test_split_on", false)
ui.command { id = "split_pane", title = "A split pane for chat-2", run = function()
	with_chat_2 = true
	publish()
	-- (The page watches a pane's chat, not its tab: its session is set here.)
	lanes.view("split-slot").session:set({ id = "chat-2", state = "ready", project = "p2", device = "d", branch = "main", cwd = "/zephyr" })
	split_on:set(true)
end }
ui.command { id = "go_chat_1", title = "Back to the parent", run = function()
	route.open_session("chat-1")
end }
-- A side chat's reply that spawned a subagent (its chip opens the subagent's
-- tab, as a transcript's does).
ui.command { id = "lane_spawns", title = "A lane's reply spawned a subagent", run = function()
	lanes.view(link_slot:peek()).messages:push {
		id = "lane-spawn",
		role = "assistant",
		text = "",
		model = "Opus",
		at = "Sep 8, 1:54 PM",
		blocks = {
			{ id = "g:s", kind = "tools", summary = "Ran a subagent", live = true, tools = {
				{ id = "sp1", kind = "agent", verb = "Ran a subagent", subagent = { ref = "side-a--sub--1", title = "inner scan", status = "running" } },
			} },
		},
	}
end }
-- A read in a lane whose result kept a picture (its path an app asset, so it
-- loads where a file of the chat's would).
ui.command { id = "lane_picture", title = "A lane's read kept a picture", run = function()
	lanes.view(link_slot:peek()).messages:push {
		id = "lane-picture",
		role = "assistant",
		text = "",
		model = "Opus",
		at = "Sep 8, 1:55 PM",
		blocks = {
			{ id = "g:p", kind = "tools", summary = "Read 1 file", live = true, tools = {
				{ id = "pic1", kind = "read", verb = "Read", target = "shot.png", pictures = { { path = "assets/composer/shell.png", name = "shot.png" } } },
			} },
		},
	}
end }
ui.command { id = "lane_slot_2", title = "The second lane opened", run = function()
	link_slot:set("tab2")
end }
-- (A chat brought on show: the host would watch it; noted here.)
route.opening = function(id: string)
	note(`open:{id}`)
end
local route_now = ui.state("route_session", "")
ui.effect(function()
	local s = route.session:get()
	route_now:set(if s and s.id then s.id else "")
end)

route.open_session("chat-1")
lanes.enabled:set(true)
lanes.visible:set(true)

local session = ui.state("test_lanes_session", { id = "chat-1", cwd = "/proj" } :: any)

return ui.row {
	w_full = true,
	h_full = true,
	gap = "$space.4",
	ui.column {
		shrink = 0,
		p = "$space.3",
		gap = "$space.4",
		lanes.Card(),
		ui.row {
			gap = "$space.2",
			ui.div { id = "carry-session", w = 40, h = 20, on_drag = function(): any
				return { session = "chat-1" }
			end },
			ui.div { id = "carry-paths", w = 40, h = 20, on_drag = function(): any
				return { paths = { "src/lib.rs" }, root = "/proj" }
			end },
		},
		ui.show(function(): boolean
			return split_on:get()
		end, ui.column {
			id = "fixture-split",
			w = 420,
			h = 360,
			relative = true,
			require("@app/screens/chat/lane_tab").Tab { tab = { id = "split-slot", kind = "side_chat", chat = "chat-2", title = "", data = { split = true, focused = function(): boolean return false end } } },
		}),
		ui.column {
			id = "fixture-chips",
			w = 320,
			Activity {
				key = "fixture-chips",
				tools = function(): { any }
					return (store.messages:get()[2] :: any).tools
				end,
				live = function(): boolean
					return true
				end,
				open_subagent = function(sub: any)
					lanes.open_subagent("chat-1", sub)
				end,
			},
		},
	},
	ui.text {
		id = "subagent-count",
		function(): string
			return tostring(#lanes.subagents())
		end,
	},
	Panel.Panel {
		session = session,
		project = { id = "p1", path = "/proj", name = "proj" },
		grow = 1,
		h_full = true,
	},
}
