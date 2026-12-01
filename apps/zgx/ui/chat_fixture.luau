ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local store = require("@app/screens/chat/store")
local route = require("@app/screens/shell/route")
local chat = require("@app/screens/chat")
local sessions = require("@account/sessions")
local files = require("@app/screens/files/api")
require("./cloud_stub")

local EFFORT = {
	{ value = "low", label = "Low" },
	{ value = "medium", label = "Medium" },
	{ value = "high", label = "High" },
}
store.catalog:set {
	state = "ready",
	harnesses = { { id = "claude-code", label = "Claude", mark = "claude" } },
	models = {
		{ value = "opus", label = "Opus", harness = "claude-code", efforts = EFFORT, effort = "high" },
		{ value = "sonnet", label = "Sonnet", harness = "claude-code", efforts = EFFORT, effort = "medium" },
		{
			value = "fusion",
			label = "Fusion",
			harness = "claude-code",
			efforts = EFFORT,
			effort = "high",
			fast = true,
			options = {
				{ id = "lead", label = "Lead", default = "fable", choices = { { id = "fable", label = "Fable 5.1" }, { id = "sol", label = "GPT-6 Sol" } } },
				{ id = "sidekick", label = "Sidekick", default = "swe-medium", choices = { { id = "swe-medium", label = "SWE-2 Medium" }, { id = "swe-high", label = "SWE-2 High" } } },
			},
		},
	},
}

local function long(n: number): { any }
	local out = {}
	for i = 1, n do
		table.insert(out, { id = `u{i}`, role = "user", text = `Question number {i}: how does part {i} work?` })
		table.insert(out, {
			id = `a{i}`,
			role = "assistant",
			text = `Part {i} works like this.\n\nIt reads its input, then it writes **its answer**, then it stops. That's the whole of part {i}.`,
			model = "Opus",
			at = `Sep 8, 4:{10 + i} PM`,
			copy = `Part {i} works like this.`,
			tools = { { id = `t{i}`, kind = "read", verb = "Read", target = `part{i}.rs` } },
		})
	end
	return out
end
local TRANSCRIPTS: { [string]: { any } } = {
	s1 = long(30),
	s2 = { { id = "x1", role = "user", text = "Hello there" }, { id = "x2", role = "assistant", text = "Hi! What shall we work on?", model = "Opus" } },
}
local META: { [string]: any } = {
	s1 = { title = "Long chat", project = "atlas", model = "opus", effort = "high", access = "full", plan = false },
	s2 = { title = "Short chat", project = "atlas", model = "sonnet", effort = "medium", access = "edits", plan = false },
}

local said: { string } = {}
local calls = ui.state("calls", "")
local function note(what: string)
	table.insert(said, what)
	calls:set(table.concat(said, ","))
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
	stub_agents.target = function(device: string?)
		note(`target:{device or ""}`)
	end
	stub_agents.sign_in_to = function(id: string, provider: string)
		note(`sign_in_to:{id}:{provider}`)
	end
end

local function publish(id: string, patch: { [string]: any }?)
	local s = table.clone(META[id] or {})
	s.id = id
	s.state = if META[id] then "ready" else "missing"
	if s.steers == nil then
		s.steers = true
	end
	for k, v in patch or {} do
		s[k] = v
	end
	META[id] = s
	store.session:set(s)
end

local stub = store :: any
ui.command {
	id = "task_running",
	title = "A background process runs",
	run = function()
		local s = store.session:peek()
		if s and s.id then
			publish(s.id, { tasks = { { id = "bg1", kind = "process", name = "npm run dev", detail = ":5173", since = os.time() } } })
		end
	end,
}
do
	local lanes = require("@app/screens/chat/lanes") :: any
	lanes.open_subagent = function(session: string, sub: any)
		note(`open_subagent:{session}:{sub.ref}`)
	end
	local open_lane = lanes.open
	lanes.open = function(session: string, lane: any)
		note(`open_lane:{session}:{lane.kind}:{lane.id}`)
		open_lane(session, lane)
	end
	ui.command {
		id = "child_chats",
		title = "s2 has child chats: two a Zeron chat started, one the person did",
		run = function()
			local now = table.clone(sessions.now:peek() :: any)
			local children = table.clone(now.children or {})
			children.s2 = {
				{ id = "k3", parent = "s2", title = "my own side chat", device = "mac", updated = 30, created = 30 },
				{ id = "k2", parent = "s2", title = "draft the release notes", device = "mac", updated = 20, created = 20, child_kind = "side" },
				{ id = "k1", parent = "s2", title = "audit the parser", device = "mac", status = "working", updated = 10, created = 10, child_kind = "subagent" },
			}
			now.children = children
			sessions.now:set(now)
		end,
	}
	ui.command {
		id = "delegated",
		title = "s2 waits on children it delegated to, one asking for approval",
		run = function()
			local now = table.clone(sessions.now:peek() :: any)
			local children = table.clone(now.children or {})
			children.s2 = {
				{ id = "k1", parent = "s2", title = "Audit the parser", device = "box", status = "input", updated = 20, created = 10, since = os.time() - 192, child_kind = "subagent", harness_name = "Codex" },
				{ id = "k2", parent = "s2", title = "Draft the release notes", device = "mac", status = "working", updated = 20, created = 20, since = os.time() - 65, child_kind = "subagent", harness_name = "Cursor" },
			}
			now.children = children
			sessions.now:set(now)
			ui.shared("chat.ask_details", {} :: { [string]: any }):set({
				k1 = { request = "r1", kind = "approval", command = "cargo fuzz run parse -- -max_total_time=60" },
			})
			ui.shared("chat.asks", {} :: { [string]: string }):set({ k1 = "approval" })
		end,
	}
	ui.command {
		id = "delegated_question",
		title = "The asking child asks a question instead",
		run = function()
			ui.shared("chat.ask_details", {} :: { [string]: any }):set({
				k1 = { request = "r2", kind = "question", detail = "Which branch should I audit?", options = { "main", "release/1.9", "The one this chat is on" } },
			})
			ui.shared("chat.asks", {} :: { [string]: string }):set({ k1 = "question" })
		end,
	}
	local function handing(live: boolean)
		return {
			id = "start1",
			role = "assistant",
			text = "",
			streaming = live,
			model = "Opus",
			blocks = {
				{ id = "t1", kind = "text", text = "I'll have the parser audited and the notes drafted while I look at the benchmark." },
				{
					id = "d:c1",
					kind = "delegated",
					what = "subagents",
					live = live,
					tasks = {
						{ title = "Audit the parser", agent = "openai", chat = if live then nil else "k1", pending = live },
						{ title = "Draft the release notes", agent = "cursor", chat = if live then nil else "k2", pending = live },
					},
				},
				if live then nil else { id = "t2", kind = "text", text = "Both are running. I'll pick this up when they report back." },
			},
		}
	end
	ui.command {
		id = "delegated_many",
		title = "s2 delegated to a dozen, in every state",
		run = function()
			local names = {
				"Audit the parser for panics reachable from untrusted input, and write up each with a reproducer", "Draft the release notes",
				"Time the benchmark", "Port the settings page", "Check the Windows installer signs every binary it ships", "Read the docs",
				"Find the flaky test", "Bisect the regression", "Review the migration", "Translate the new strings", "Profile the cold start", "Tidy the changelog",
			}
			local looks = { { "openai", "Codex" }, { "cursor", "Cursor" }, { "claude", "Claude" } }
			local stands = { "input", "working", "working", nil, "failed", "waiting", "input", nil, "working", nil, "working", nil }
			local now = table.clone(sessions.now:peek() :: any)
			local children = table.clone(now.children or {})
			local rows, handed, results = {}, {}, {}
			for i, name in names do
				local look = looks[i % 3 + 1]
				table.insert(rows, {
					id = `n{i}`, parent = "s2", title = name, device = if i % 4 == 1 then "box" else "mac", status = stands[i], agent = look[1],
					harness_name = look[2], updated = 40, created = i, since = os.time() - 37 * i, child_kind = "subagent",
				})
				table.insert(handed, { title = name, agent = look[1], chat = `n{i}`, pending = false })
				if stands[i] == nil then
					table.insert(results, { chat = `n{i}`, title = name, agent = look[1], status = "done", said = "Done: four files changed, every test passes, and one thing to decide before it merges, which I left in the pull request" })
				end
			end
			children.s2 = rows
			now.children = children
			sessions.now:set(now)
			ui.shared("chat.ask_details", {} :: { [string]: any }):set({
				n1 = { request = "r1", kind = "approval", command = "cargo fuzz run parse -- -max_total_time=60 -max_len=65536 \\\n  -dict=fuzz/dictionaries/parse.dict fuzz/corpus/parse", detail = "Runs for a minute and writes to fuzz/corpus" },
				n7 = { request = "r7", kind = "question", detail = "The test passes alone and fails beside two others. Should I quarantine it, or keep looking?", options = { "Quarantine it", "Keep looking" } },
			})
			ui.shared("chat.asks", {} :: { [string]: string }):set({ n1 = "approval", n7 = "question" })
			store.messages:push { id = "many1", role = "assistant", text = "", model = "Opus", blocks = {
				{ id = "t1", kind = "text", text = "I'll split this up." },
				{ id = "d:many", kind = "delegated", what = "subagents", live = false, tasks = handed },
			} }
			store.messages:push { id = "many2", role = "wake", text = "", wake = { kind = "results", open = 8, tasks = results } }
			store.messages:push { id = "many3", role = "assistant", text = "Four are back.", model = "Opus" }
		end,
	}
	ui.command {
		id = "delegating",
		title = "s2 is handing work to children",
		run = function()
			publish("s2", { running = true })
			store.messages:push(handing(true))
		end,
	}
	ui.command {
		id = "delegating_done",
		title = "s2 handed it over",
		run = function()
			local list = table.clone(store.messages:peek())
			list[#list] = handing(false)
			store.messages:set(list)
			publish("s2", { running = false })
		end,
	}
	ui.command {
		id = "delegated_woke",
		title = "s2 is woken with its children's results",
		run = function()
			store.messages:push {
				id = "wake1",
				role = "wake",
				text = "",
				wake = {
					kind = "results",
					open = 1,
					tasks = {
						{ chat = "k1", title = "Audit the parser", agent = "openai", status = "done", said = "No unsafe paths left: 3 fuzz targets, 41 million inputs, no crash" },
						{ chat = "k2", title = "Draft the release notes", agent = "cursor", status = "failed", said = "Cursor isn't signed in on this device" },
						{ chat = "gone", title = "Time the benchmark", agent = "claude", status = "stopped" },
					},
				},
			}
			store.messages:push { id = "wake2", role = "assistant", text = "The parser audit came back clean. The release notes run failed, so I'm writing those here while the benchmark finishes.", model = "Opus" }
		end,
	}
	local published = ui.shared("chat.subagents", {} :: { any })
	ui.command {
		id = "subagents_running",
		title = "Subagents run: two working, one done",
		run = function()
			published:set({
				{ ref = "d1", title = "scan the repo", status = "running" },
				{ ref = "d2", title = "read the docs", status = "running" },
				{ ref = "d3", title = "find the flaky test", status = "done" },
			})
		end,
	}
end
for _, d in { "box", "old" } do
	ui.command {
		id = `session_on_{d}`,
		title = `The open session runs on {d}`,
		run = function()
			local s = store.session:peek()
			if s and s.id then
				publish(s.id, { device = d })
			end
		end,
	}
end
ui.command {
	id = "session_on_cloud",
	title = "The open session runs on Cloud",
	run = function()
		local now = table.clone(sessions.now:peek() :: any)
		local devices = table.clone(now.devices)
		table.insert(devices, { id = "cloud-s2", name = "Cloud machine", platform = "cloud", here = false, online = false, cloud = true })
		now.devices = devices
		sessions.now:set(now)
		local s = store.session:peek()
		if s and s.id then
			publish(s.id, { device = "cloud-s2" })
		end
	end,
}
local kept_open = ui.state("fixture_opened", nil :: string?)
local opened: string? = kept_open:peek()
local TAIL_FIRST = ui.state("fixture_tail_first", 0)
ui.command {
	id = "tail_first",
	title = "Chats open with their newest rows first",
	run = function()
		TAIL_FIRST:set(16)
	end,
}
local SLOW_OPEN = ui.state("fixture_slow_open", false)
ui.command {
	id = "slow_open",
	title = "Chats open as the host opens one it no longer holds",
	run = function()
		SLOW_OPEN:set(true)
	end,
}
local NEVER_OPEN = ui.state("fixture_never_open", false)
ui.command {
	id = "never_open",
	title = "Chats open and never arrive",
	run = function()
		NEVER_OPEN:set(true)
	end,
}
local pending_history: { any }? = nil
ui.command {
	id = "history",
	title = "The open chat's whole history arrives",
	run = function()
		local whole = pending_history
		pending_history = nil
		if whole then
			store.messages:set(whole)
		end
	end,
}
stub.open = function(id: string?)
	if id == opened then
		return
	end
	opened = id
	kept_open:set(id)
	note(`open:{id or "none"}`)
	if not id then
		return
	end
	local function arrive()
		local whole = TRANSCRIPTS[id] or {}
		local tail = TAIL_FIRST:peek()
		if tail > 0 and #whole > tail then
			pending_history = whole
			store.messages:set(table.move(whole, #whole - tail + 1, #whole, 1, {}))
		else
			pending_history = nil
			store.messages:set(whole)
		end
		store.draft:set { id = "", text = "" }
		publish(id)
	end
	if NEVER_OPEN:peek() then
		ui.batch(function()
			store.messages:set({})
			store.draft:set { id = "", text = "" }
			publish(id, { state = "loading" })
		end)
		return
	end
	if SLOW_OPEN:peek() then
		ui.batch(function()
			store.messages:set({})
			store.draft:set { id = "", text = "" }
			publish(id, { state = "loading" })
		end)
		ui.after(300, function()
			if opened == id then
				arrive()
			end
		end)
		return
	end
	arrive()
end
ui.effect(function()
	if store.session:get() == nil and opened and META[opened] then
		local id = opened :: string
		ui.after(0, function()
			if opened == id and store.session:peek() == nil then
				store.session:set(META[id])
			end
		end)
	end
end)
local function settled(value: any): any
	return {
		after = function(self: any, ok: (any) -> (), _err: any)
			ok(value)
		end,
	}
end
local SEND_FAILS = ui.state("fixture_send_fails", false)
ui.command {
	id = "send_fails",
	title = "The next send doesn't go",
	run = function()
		SEND_FAILS:set(true)
	end,
}
stub.warm = function(id: string, req: any, typed: boolean): any
	local m = META[id]
	note(`warm:{if m then id else "new"}:{if typed then "typed" else "open"}`)
	note(`warm_ask:{id}|{req.model or "-"}|{req.cwd or "-"}|{req.device or "-"}`)
	return { after = function(_: any, done: (any) -> ()) done("started") end }
end
stub.unwarm = function(id: string)
	note(`unwarm:{if META[id] then id else "new"}`)
end
stub.warm_cleared = function(id: string)
	note(`warm_cleared:{if META[id] then id else "new"}`)
end
stub.warm_taken = function(id: string)
	note(`warm_taken:{id}`)
end
stub.send = function(req: any)
	note(`send:{req.session or "new"}:{req.text}`)
	if req.at or req.issued_at or req.sent_at or req.expires_at then
		note(`stamped:{req.text}`)
	end
	if SEND_FAILS:peek() then
		SEND_FAILS:set(false)
		return {
			after = function(_self: any, _ok: any, err: (any) -> ())
				err({ message = "failed" })
			end,
		}
	end
	for _, a in req.attachments or {} do
		note(`att:{a.path}|{if a.on_host then "host" else "upload"}`)
	end
	for _, a in req.attachments or {} do
		note(`attname:{a.name or "-"}`)
	end
	for _, a in req.appshots or {} do
		note(`appshot:{a.app}|{a.title or "-"}|{a.path}|{if a.text then "text" else "-"}`)
	end
	if req.session and not req.fresh and (req.model or req.effort or req.fast ~= nil) then
		note(`took:{req.session}:{req.harness or "-"}|{req.model or "-"}|{req.effort or "-"}`)
		if not (META[req.session] and META[req.session].running) then
			local patch: { [string]: any } = {}
			for _, k in { "harness", "model", "effort", "fast" } do
				if req[k] ~= nil then
					patch[k] = req[k]
				end
			end
			publish(req.session, patch)
		end
	end
	if req.fresh then
		note(`run:{req.cwd or "-"}|{if req.worktree then "worktree" else "local"}|{req.branch or "-"}`)
	end
	if req.fresh then
		local m = META[req.session]
		local on_cloud = m ~= nil and type(m.device) == "string" and string.sub(m.device, 1, 6) == "cloud-"
		TRANSCRIPTS[req.session] = {
			{ id = req.message_id or `{req.session}u`, role = "user", text = req.text, waiting = if on_cloud then "sending" else nil },
		}
		if opened == req.session then
			store.messages:set(TRANSCRIPTS[req.session])
		end
	end
	return settled(nil)
end
stub.retry = function(id: string, message: string)
	note(`retry:{id}:{message}`)
end
local no_removal = false
ui.command {
	id = "engine_without_removal",
	title = "The engine can't take a send out of its outbox",
	run = function()
		no_removal = true
	end,
}
stub.remove_held = function(id: string, item: string, message: string?): any
	note(`remove_held:{id}:{item}:{message or "-"}`)
	if no_removal then
		return { after = function(_self: any, _ok: any, err: (any) -> ()) err({ message = "unsupported" }) end }
	end
	local s = META[id]
	local kept, found = {}, false
	for _, w in (s and s.waiting) or {} do
		if w.id == item then
			found = true
		else
			table.insert(kept, w)
		end
	end
	if found then
		publish(id, { waiting = kept })
	end
	return settled(found)
end
local REFS: { [string]: { any } } = {
	["/tmp/atlas"] = {
		{ name = "main", current = true },
		{ name = "fix/render-loop", current = false, worktree = "/tmp/atlas-wt/render-loop" },
		{ name = "release/2.4", current = false },
	},
	["/srv/borealis"] = {
		{ name = "trunk", current = true },
		{ name = "feature/sync", current = false },
	},
}
local CLIPBOARD_IMAGE = ui.state("fixture_clipboard_image", true)
stub.paste_image = function()
	note("paste_image")
	return settled(if CLIPBOARD_IMAGE:peek() then "assets/favicons/zgx.png" else nil)
end
ui.command {
	id = "clipboard_empty",
	title = "The clipboard holds no picture",
	run = function()
		CLIPBOARD_IMAGE:set(false)
	end,
}
REFS["/tmp/atlas-wt/pr"] = {
	{ name = "main", current = false },
	{ name = "zeron/readme-pr", current = true, worktree = "/tmp/atlas-wt/pr" },
}
ui.command {
	id = "session_in_worktree",
	title = "The open session works in a worktree, on its own branch",
	run = function()
		local s = store.session:peek()
		if s and s.id then
			publish(s.id, { cwd = "/tmp/atlas-wt/pr", branch = "main" })
		end
	end,
}
stub.refs = function(path: string, device: string?)
	note(`refs:{path}:{device or "here"}`)
	return settled(REFS[path] or {})
end
ui.command {
	id = "undelivered",
	title = "A send wasn't delivered",
	run = function()
		store.messages:push { id = "lost1", role = "user", text = "Lost on the way", waiting = "failed" }
	end,
}
stub.interrupt = function(id: string)
	note(`interrupt:{id}`)
end
stub.respond_child = function(chat: string, request: string, decision: string, option: string?): any
	note(`respond_child:{chat}:{request}:{option or decision}`)
	return settled(nil)
end
do
	local children_stub = require("@account/sessions") :: any
	children_stub.stop = function(id: string): any
		note(`stop:{id}`)
		return settled(nil)
	end
end
local STOP_FAILS = ui.state("fixture_stop_fails", false)
stub.stop_task = function(session: string, task: string): any
	note(`stop_task:{session}:{task}`)
	if STOP_FAILS:peek() then
		STOP_FAILS:set(false)
		return {
			after = function(_self: any, _ok: any, err: (any) -> ())
				err("failed")
			end,
		}
	end
	return settled(true)
end
ui.command {
	id = "stop_fails",
	title = "The next Stop fails",
	run = function()
		STOP_FAILS:set(true)
	end,
}
stub.configure = function(id: string, patch: any)
	local keys = {}
	for k, v in patch do
		table.insert(keys, `{k}={tostring(v)}`)
	end
	table.sort(keys)
	note(`configure:{id}:{table.concat(keys, ";")}`)
	publish(id, patch)
end
stub.approve = function(id: string, request: string, scope: string)
	note(`approve:{id}:{request}:{scope}`)
	publish(id, { ask = ui.null })
end
stub.deny = function(id: string, request: string)
	note(`deny:{id}:{request}`)
end
stub.answer = function() end
local STEER_FAILS = ui.state("fixture_steer_fails", false)
stub.queue = function(id: string, op: any, failed: (() -> ())?)
	if op.op ~= "send" then
		return
	end
	note(`queue:{id}:send:{op.item}`)
	if STEER_FAILS:peek() then
		STEER_FAILS:set(false)
		if failed then
			failed()
		end
	end
end
ui.command {
	id = "steer_lands",
	title = "The steered message joins the transcript",
	run = function()
		store.messages:push { id = "q1", role = "user", text = "Queued words", attachments = {} }
		if opened then
			publish(opened, { queue = {} })
		end
	end,
}
ui.command {
	id = "steer_fails",
	title = "The next steer doesn't go",
	run = function()
		STEER_FAILS:set(true)
	end,
}
local QUEUED_FILES = {
	{ path = "/host/uploads/9e97a72f-shot.png", name = "shot.png", kind = "image", src = "/host/uploads/9e97a72f-shot.png", on_host = true },
	{ path = "/host/uploads/ea958e1e-note.txt", name = "note.txt", kind = "file", on_host = true },
}
stub.queue_edit = function(id: string, item: string): any
	note(`queue_edit:{id}:{item}`)
	local s = table.clone(META[id] or {})
	local q = table.clone(s.queue or {})
	for i, row in q do
		if row.id == item then
			q[i] = { id = row.id, text = row.text, editing = true }
		end
	end
	publish(id, { queue = q })
	if item == "q2" then
		return settled({ text = "Queued with files", attachments = QUEUED_FILES })
	end
	return settled({ text = "Queued words" })
end
stub.queue_finish = function(id: string, item: string, action: string, text: string?, attachments: { any }?): any
	local files = ""
	if attachments then
		local names = {}
		for _, a in attachments do
			table.insert(names, `{a.path}{if a.on_host then "@host" else ""}`)
		end
		files = `:files={table.concat(names, ",")}`
	end
	note(`queue_finish:{id}:{item}:{action}:{text or ""}{files}`)
	publish(id, { queue = { { id = item, text = if action == "commit" then text else "Queued words" } } })
	return settled(nil)
end
ui.command {
	id = "queue_with_files",
	title = "A message with files waits in the queue",
	run = function()
		if opened then
			publish(opened, { queue = { { id = "q2", text = "Queued with files" } } })
		end
	end,
}
ui.command {
	id = "queue_one",
	title = "A message waits in the queue",
	run = function()
		if opened then
			publish(opened, { queue = { { id = "q1", text = "Queued words" } } })
		end
	end,
}
ui.command {
	id = "queue_switch",
	title = "A provider-switching message waits in the queue while steering is available",
	run = function()
		if opened then
			publish(opened, {
				running = true,
				steers = true,
				queue = { { id = "q-sw", text = "Switch to GPT", reconfigures = true } },
			})
		end
	end,
}
stub.load_catalog = function() end
stub.catalog_on = function(device: string?)
	note(`catalog_on:{device or "here"}`)
end

local FILES = { "src/chat.rs", "src/main.rs", "ui/screens/chat/composer.luau", "README.md" }
local files_stub = files :: any
files_stub.search = function(target: any, query: string): any
	note(`search:{target.chat or target.space or "?"}:{query}`)
	note(`search_on:{target.device or "here"}`)
	local found = {}
	for _, path in FILES do
		if query == "" or string.find(string.lower(path), string.lower(query), 1, true) then
			table.insert(found, { path = path, dir = false })
		end
	end
	return settled(found)
end

local Invocations = require("@app/screens/chat/invocations")
local invocations_stub = Invocations :: any
invocations_stub.read = function(harness: string, target: any): any
	note(`invocations:{harness}:{target.chat or target.space or "?"}`)
	return settled({
		rows = {
			{ kind = "command", name = "review", label = "/review", detail = "Review the diff · <branch>", link = "[/review](zeron-invoke:7b226b696e64223a22636f6d6d616e64222c226e616d65223a22726576696577227d)" },
			{ kind = "command", name = "compact", label = "/compact", detail = "Summarize the conversation", link = "[/compact](zeron-invoke:7b7d)" },
			{ kind = "command", name = "new", label = "/new", detail = "The agent's new", link = "[/new](zeron-invoke:7b7d)" },
			{ kind = "skill", name = "code-review", label = "Code Review", detail = "Careful review — /s/code-review/SKILL.md", link = "[$code-review](zeron-invoke:7b7d)" },
		},
	})
end

ui.command {
	id = "engine_copy",
	title = "The engine's copy of the prompt lands",
	run = function()
		local all = store.messages:peek()
		local list = table.clone(all)
		local last = list[#list]
		if last and last.role == "user" then
			list[#list] = { id = last.id, role = "user", text = last.text, attachments = {}, waiting = "sending" }
			store.messages:set(list)
		end
	end,
}
ui.command {
	id = "cloud_setup_lands",
	title = "The Cloud machine's own setup steps land",
	run = function()
		local n = store.messages:len()
		local prompt = store.messages:peek()[n]
		if not prompt or prompt.role ~= "user" then
			return
		end
		local mid = prompt.id
		local machine = { id = `{mid}.cloud-machine`, kind = "cloud", verb = "Woke the machine", output = "ready after 12s" }
		local clone = { id = `{mid}.cloud-clone`, kind = "git", verb = "Cloning acme/atlas", call = "git clone acme/atlas" }
		ui.batch(function()
			store.messages:set_key({ n, "waiting" }, ui.null)
			store.messages:push {
				id = `{mid}.cloud-setup`,
				role = "assistant",
				text = "",
				streaming = true,
				started = ui.now() / 1000,
				tools = { machine, clone },
				blocks = {
					{ id = `g:{mid}.cloud-machine`, kind = "tools", summary = "Woke the Cloud machine", live = true, tools = { machine, clone } },
				},
			}
		end)
	end,
}
ui.command {
	id = "turn_starts",
	title = "The turn begins",
	run = function()
		local n = store.messages:len()
		local last = store.messages:peek()[n]
		if last and last.role == "user" then
			ui.batch(function()
				store.messages:set_key({ n, "waiting" }, "working")
				store.messages:set_key({ n, "since" }, ui.now() / 1000)
			end)
		end
	end,
}

local REPLY = "Here is a longer answer, written a few words at a time so the transcript grows in place while you read it. It keeps going for a while."
local shown = 0
ui.command {
	id = "start_reply",
	title = "A reply starts",
	run = function()
		if not opened then
			return
		end
		shown = 0
		local n = store.messages:len()
		local prompt = store.messages:peek()[n]
		if prompt and prompt.role == "user" and prompt.waiting then
			store.messages:set_key({ n, "waiting" }, ui.null)
		end
		store.messages:push {
			id = "live",
			role = "assistant",
			text = "",
			model = "Opus",
			streaming = true,
			started = ui.now() / 1000,
			tools = {},
			at = "Sep 8, 5:00 PM",
			copy = "early",
		}
		store.draft:set { id = "live", text = "" }
		publish(opened, { running = true })
	end,
}
ui.command {
	id = "start_block_reply",
	title = "A reply in blocks starts",
	run = function()
		if not opened then
			return
		end
		store.messages:push {
			id = "live",
			role = "assistant",
			text = "",
			model = "Opus",
			streaming = true,
			started = ui.now() / 1000,
			tools = {},
			blocks = { { id = "t", kind = "text", text = "" } },
		}
		store.draft:set { id = "live", text = "", part = "t", part_text = "" }
		publish(opened, { running = true })
	end,
}
ui.command {
	id = "stream_words",
	title = "The reply writes a few words",
	run = function()
		local stop = string.find(REPLY, " ", shown + 12) or #REPLY
		shown = stop
		store.draft:set { id = "live", text = string.sub(REPLY, 1, shown) }
	end,
}
ui.command {
	id = "add_tool",
	title = "The reply runs a tool",
	run = function()
		local n = store.messages:len()
		local m = store.messages:peek()[n]
		if not m or m.role ~= "assistant" then
			return
		end
		local tools = table.clone(m.tools or {})
		table.insert(tools, { id = `lt{#tools + 1}`, kind = "exec" :: any, verb = "Ran", target = "cargo test" })
		store.messages:set_key({ n, "tools" }, tools)
	end,
}
ui.command {
	id = "reply_stalls",
	title = "The reply's host stops reporting",
	run = function()
		local n = store.messages:len()
		if n > 0 then
			store.messages:set_key({ n, "started" }, ui.now() / 1000 - 120)
		end
		if opened then
			publish(opened, { running = false })
		end
	end,
}
ui.command {
	id = "waiting_old",
	title = "A message sent three days ago, not yet taken",
	run = function()
		if opened then
			publish(opened, { waiting = { { id = "w1", message = "m-w1", text = "Sent long ago", sent = os.time() - 3 * 86400, expires = os.time() + 4 * 86400 } } })
		end
	end,
}
ui.command {
	id = "waiting_expired",
	title = "A message that waited past its week",
	run = function()
		if opened then
			publish(opened, { waiting = { { id = "w2", message = "m-w2", text = "Too late", sent = os.time() - 8 * 86400, expires = os.time() - 86400 } } })
		end
	end,
}
ui.command {
	id = "waiting_store_full",
	title = "A message whose files the store refused",
	run = function()
		if opened then
			publish(opened, { waiting = { { id = "o1", message = "m-o1", text = "With files", sent = os.time(), held = true, failure = "too many files are waiting for Cloud machines to collect them; retry once one has" } } })
		end
	end,
}
ui.command {
	id = "waiting_outbox",
	title = "Two sends in this device's outbox",
	run = function()
		if opened then
			publish(opened, { waiting = {
				{ id = "o-up", message = "m-up", text = "Still uploading", sent = os.time(), held = true },
				{ id = "o-stop", message = "m-stop", text = "Gave up", sent = os.time(), held = true, failure = "upload failed" },
			} })
		end
	end,
}
ui.command {
	id = "queue_old",
	title = "A message queued three days ago",
	run = function()
		if opened then
			publish(opened, { queue = { { id = "q-old", text = "Old words", at = os.time() - 3 * 86400 } } })
		end
	end,
}
ui.command {
	id = "end_reply",
	title = "The turn ends",
	run = function()
		local n = store.messages:len()
		if n == 0 then
			return
		end
		ui.batch(function()
			store.messages:set_key({ n, "text" }, store.draft:peek().text)
			store.messages:set_key({ n, "streaming" }, false)
			store.draft:set { id = "", text = "" }
		end)
		if opened then
			publish(opened, { running = false })
		end
	end,
}
ui.command {
	id = "ask_approval",
	title = "The agent asks to run a command",
	run = function()
		if opened then
			publish(opened, {
				ask = {
					request = "r1",
					kind = "approval",
					approval = { title = "Run this command?", command = "rm -rf build", cwd = "~/atlas" },
				},
			})
		end
	end,
}

ui.command {
	id = "reply_without_time",
	title = "A reply with no time",
	run = function()
		store.messages:push { id = "notime1", role = "assistant", text = "Answered with no clock.", copy = "Answered with no clock." }
	end,
}

ui.command {
	id = "messages_from_chats",
	title = "Other chats send messages",
	run = function()
		store.messages:push { id = "from1", role = "user", text = "The layout pass is done.", at = "Sep 8, 5:00 PM", copy = "The layout pass is done.", sender = { chat = "s2", title = "Old title" } }
		store.messages:push { id = "from2", role = "user", text = "Waiting on you.", at = "Sep 8, 5:01 PM", copy = "Waiting on you.", sender = { chat = "gone", title = "Gone chat" } }
		store.messages:push { id = "from3", role = "user", text = "And a word from far away.", at = "Sep 8, 5:02 PM", copy = "And a word from far away.", sender = { chat = "gone2", title = string.rep("A very long chat title ", 12) } }
	end,
}

ui.command { id = "theme_light", title = "Light theme", run = function() ui.theme.follow_system(false); ui.theme.current:set("zeron-light") end }
ui.command { id = "theme_dark", title = "Dark theme", run = function() ui.theme.follow_system(false); ui.theme.current:set("zeron-dark") end }
ui.command { id = "opaque", title = "Opaque surfaces", run = function() require("@ds/material").frosted:set(false) end }
ui.command { id = "frosted", title = "Frosted surfaces", run = function() require("@ds/material").frosted:set(true) end }

ui.command {
	id = "attach_passage",
	title = "A reply's passage attached",
	run = function()
		chat.shared.attach_quote {
			text = "Layout dominates on both machines, so that is where the work should go first.",
			who = "GPT-5.5",
			from = "Sep 8, 1:43 PM",
		}
	end,
}
ui.command {
	id = "ask_question",
	title = "The agent asks a question",
	run = function()
		if opened then
			publish(opened, {
				ask = {
					request = "q1",
					kind = "question",
					question = {
						header = "Question",
						text = "Which branch should the fix go on?",
						options = {
							{ value = "main", label = "main", detail = "Straight onto the default branch." },
							{ value = "fix", label = "A new branch", detail = "fix/render-loop, opened as a PR." },
						},
					},
				},
			})
		end
	end,
}

ui.command {
	id = "ask_question_page2",
	title = "The agent's question, on its second page",
	run = function()
		if opened then
			publish(opened, {
				ask = {
					request = "q2",
					kind = "question",
					question = {
						header = "Question",
						text = "And which reviewer?",
						page = 2,
						pages = 2,
						options = {
							{ value = "ada", label = "Ada", detail = "Knows the render loop." },
							{ value = "alan", label = "Alan", detail = "Knows the host." },
						},
					},
				},
			})
		end
	end,
}
stub.question_back = function(id: string, request: string): any
	note(`question_back:{id}:{request}`)
	if opened then
		publish(opened, {
			ask = {
				request = request,
				kind = "question",
				question = {
					header = "Question",
					text = "Which branch should the fix go on?",
					page = 1,
					pages = 2,
					options = {
						{ value = "main", label = "main", detail = "Straight onto the default branch." },
						{ value = "fix", label = "A new branch", detail = "fix/render-loop, opened as a PR." },
					},
				},
			},
		})
	end
	return settled({ "fix" })
end

local ICONS = {
	["acp.factory-droid"] = [==[<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 900 900" fill="none"><path fill="currentColor" d="M622.037 192.524a10.58 10.58 0 0 1-4.056-2.001 10.573 10.573 0 0 1-3.98-7.89 10.595 10.595 0 0 1 .804-4.452c20.214-49.194 29.134-88.555 14.74-105.033-38.123-43.716-191.004 43.219-239.75 72.663a10.596 10.596 0 0 1-10.841.041 10.576 10.576 0 0 1-4.396-5.07c-20.491-49.089-42.031-83.233-63.865-84.714-57.871-3.96-104.516 165.624-118.17 220.895a10.574 10.574 0 0 1-1.993 4.057 10.572 10.572 0 0 1-7.884 3.977 10.586 10.586 0 0 1-4.447-.802c-49.194-20.215-88.572-29.134-105.033-14.74-43.717 38.123 43.202 191.005 72.644 239.75a10.553 10.553 0 0 1 1.454 4.279 10.573 10.573 0 0 1-6.481 10.958c-49.072 20.491-83.216 42.031-84.715 63.864-3.944 57.871 165.624 104.516 220.913 118.171a10.566 10.566 0 0 1 5.658 3.601 10.57 10.57 0 0 1 2.355 6.281 10.58 10.58 0 0 1-.799 4.442c-20.214 49.194-29.134 88.572-14.739 105.033 38.121 43.717 191.021-43.202 239.767-72.644a10.566 10.566 0 0 1 15.238 5.027c20.489 49.072 42.013 83.216 63.862 84.715 57.871 3.944 104.516-165.624 118.153-220.913a10.603 10.603 0 0 1 9.895-8.021 10.566 10.566 0 0 1 4.449.808c49.193 20.214 88.553 29.116 105.032 14.738 43.718-38.121-43.219-191.022-72.663-239.767a10.602 10.602 0 0 1 1.326-12.655 10.604 10.604 0 0 1 3.703-2.582c49.089-20.49 83.233-42.031 84.714-63.863 3.96-57.871-165.624-104.516-220.895-118.153Zm-66.394-55.478c11.123 19.938-46.196 152.797-88.83 245.724a8.36 8.36 0 0 1-8.239 4.855 8.374 8.374 0 0 1-7.412-6.043c-17.219-60.42-36.899-131.411-57.957-191.675a10.557 10.557 0 0 1 4.924-12.759c52.586-28.721 142.568-66.86 157.514-40.102ZM303.635 153.49c21.953 6.233 75.365 140.709 110.92 236.564a8.364 8.364 0 0 1-2.394 9.249 8.364 8.364 0 0 1-9.504.978c-54.943-30.493-119.013-66.824-176.522-94.546a10.565 10.565 0 0 1-5.528-12.501c16.926-57.44 53.532-148.095 83.028-139.744ZM137.064 343.322c19.921-11.123 152.795 46.197 245.707 88.83a8.369 8.369 0 0 1-1.189 15.652c-60.401 17.219-131.411 36.899-191.675 57.957a10.552 10.552 0 0 1-12.742-4.925c-28.668-52.584-66.876-142.568-40.101-157.514Zm16.443 252.009c6.217-21.953 140.709-75.365 236.564-110.921a8.368 8.368 0 0 1 10.227 11.898c-30.511 54.945-66.842 119.014-94.563 176.507a10.548 10.548 0 0 1-5.229 5.075 10.544 10.544 0 0 1-7.271.468c-57.441-16.822-148.095-53.531-139.728-83.027ZM343.34 761.902c-11.14-19.922 46.197-152.796 88.829-245.707a8.383 8.383 0 0 1 5.713-4.66 8.38 8.38 0 0 1 7.182 1.664 8.371 8.371 0 0 1 2.758 4.184c17.217 60.403 36.898 131.412 57.957 191.675a10.558 10.558 0 0 1-4.942 12.743c-52.568 28.668-142.568 66.875-157.445 40.101h-.052Zm252.009-16.443c-21.971-6.216-75.383-140.709-110.939-236.564a8.37 8.37 0 0 1 11.916-10.228c54.926 30.494 119.014 66.842 176.506 94.563a10.538 10.538 0 0 1 5.527 12.502c-16.909 57.526-53.515 148.094-83.01 139.727Zm166.57-189.834c-19.938 11.141-152.796-46.197-245.724-88.83a8.367 8.367 0 0 1-2.993-12.892 8.378 8.378 0 0 1 4.182-2.759c60.419-17.218 131.41-36.899 191.675-57.958a10.577 10.577 0 0 1 12.758 4.943c28.652 52.568 66.86 142.569 40.102 157.496Zm-16.444-252.009c-6.232 21.971-140.709 75.383-236.562 110.94a8.371 8.371 0 0 1-10.229-11.917c30.495-54.926 66.825-119.012 94.547-176.505a10.555 10.555 0 0 1 12.5-5.528c57.441 16.909 148.096 53.516 139.744 83.01Z"/></svg>]==],
}
local agent_icons = ui.shared("agent_icons", {} :: { [string]: string })
agent_icons:set(ICONS)
ui.command { id = "forget_icons", title = "Forget the registry icons", run = function()
	agent_icons:set({})
end }
ui.command { id = "learn_icons", title = "Hear of the registry icons", run = function()
	agent_icons:set(ICONS)
end }

local function seed()
	local chats: { any } = {}
	for id, m in META do
		table.insert(chats, { id = id, title = m.title or id, project = m.project, device = "mac", updated = 0, created = 0, agent = m.agent })
	end
	table.sort(chats, function(a, b)
		return (a.id :: string) < (b.id :: string)
	end)
	sessions.now:set(({
		state = "ready",
		here = "mac",
		devices = {
			{ id = "mac", name = "MacBook Pro", platform = "macos", here = true, online = true },
			{ id = "box", name = "Build box", platform = "linux", here = false, online = true, seen = ui.now() / 1000 + 86400 },
			{ id = "old", name = "Old laptop", platform = "macos", here = false, online = false, seen = ui.now() / 1000 - 3 * 3600 },
		},
		projects = {
			{ id = "atlas", name = "Atlas", device = "mac", path = "/tmp/atlas", git = true, github = "acme/atlas" },
			{ id = "notes", name = "Notes", device = "mac", path = "/tmp/notes", git = false },
			{ id = "kit", name = "Kit", device = "mac", path = "assets", git = false },
			{ id = "borealis", name = "Borealis", device = "box", path = "/srv/borealis", git = true },
			{ id = "attic", name = "Attic", device = "old", path = "/Users/me/attic", git = true },
		},
		chats = chats,
		places = { pinned = {}, sections = {} },
		places_ready = true,
		archived = {},
	}) :: any)
end
seed()
ui.command {
	id = "fixture.cloud_copies",
	title = "Fixture: Cloud machines, each with a copy of Atlas's repository",
	run = function()
		local now = table.clone(sessions.now:peek() :: any)
		now.devices = table.clone(now.devices)
		now.projects = table.clone(now.projects)
		for i, created in { 100, 300, 200 } do
			table.insert(now.devices, { id = `cloud-m{i}`, name = "Cloud session", platform = "cloud", here = false, online = false, cloud = true })
			table.insert(now.projects, { id = `atlas-c{i}`, name = "atlas", device = `cloud-m{i}`, path = "/home/user/atlas", git = true, github = "acme/atlas", created = created })
		end
		sessions.now:set(now)
	end,
}
ui.command {
	id = "fixture.site_project",
	title = "Fixture: Site, a second repository Cloud can open",
	run = function()
		local now = table.clone(sessions.now:peek() :: any)
		now.projects = table.clone(now.projects)
		table.insert(now.projects, { id = "site", name = "Site", device = "box", path = "/srv/site", git = true, github = "acme/site" })
		sessions.now:set(now)
	end,
}
for _, c in { { "connection_reconnecting", "reconnecting" }, { "connection_offline", "offline" }, { "connection_back", nil } } do
	ui.command {
		id = c[1],
		title = `The connection: {c[2] or "back"}`,
		run = function()
			local now = table.clone(sessions.now:peek() :: any)
			now.connection = c[2]
			sessions.now:set(now)
		end,
	}
end
local made_chats = 0
local sessions_stub = sessions :: any
local SLOW_CLOUD_CREATE = ui.state("fixture_slow_cloud_create", false)
local CLOUD_CREATE_FAILS = ui.state("fixture_cloud_create_fails", false)
local held_create: { ok: (any) -> (), bad: (any) -> (), value: any }? = nil
ui.command { id = "slow_cloud_create", title = "Cloud takes a while to make a new chat", run = function()
	SLOW_CLOUD_CREATE:set(true)
end }
ui.command { id = "cloud_creates_fail", title = "Cloud refuses the next new chat", run = function()
	CLOUD_CREATE_FAILS:set(true)
end }
ui.command { id = "cloud_create_lands", title = "Cloud has made the new chat", run = function()
	local h = held_create
	held_create = nil
	if h then
		h.ok(h.value)
	end
end }
ui.command { id = "cloud_create_refused", title = "Cloud refuses the new chat being made", run = function()
	local h = held_create
	held_create = nil
	if h then
		h.bad({ message = "Cloud is out of credits for new machines." })
	end
end }
stub.creating = function(req: any)
	note(`creating:{req.session}`)
	META[req.session] = { title = "New chat", project = req.project, cloud = true }
	TRANSCRIPTS[req.session] = { { id = req.message_id, role = "user", text = req.text, attachments = {}, waiting = "sending" } }
	seed()
end
stub.created = function(id: string)
	note(`created:{id}`)
	if opened == id then
		publish(id)
	end
end
stub.create_failed = function(id: string)
	note(`create_failed:{id}`)
	META[id] = nil
	TRANSCRIPTS[id] = nil
	seed()
end
local CREATE_FAILS = ui.state("fixture_create_fails", false)
ui.command { id = "create_fails", title = "The next new chat isn't made", run = function()
	CREATE_FAILS:set(true)
end }
sessions_stub.create = function(req: any)
	if CREATE_FAILS:peek() and not req.cloud then
		CREATE_FAILS:set(false)
		note(`create_failed_for:{req.id or "-"}`)
		return { after = function(_self: any, _ok: any, bad: (any) -> ())
			bad("offline")
		end }
	end
	made_chats += 1
	local id = req.id or `new{made_chats}`
	note(`create:{req.project or "none"}:{req.config and req.config.model or ""}`)
	note(`made:{req.project or "-"}|{req.device or "-"}|{req.branch or "-"}|{req.cwd or "-"}{if req.cloud then "|cloud" else ""}`)
	META[id] = { title = "New chat", project = req.project, model = req.config and req.config.model }
	if req.cloud then
		META[id].device = `cloud-{id}`
	end
	TRANSCRIPTS[id] = TRANSCRIPTS[id] or {}
	seed()
	if req.cloud then
		if CLOUD_CREATE_FAILS:peek() then
			CLOUD_CREATE_FAILS:set(false)
			META[id] = nil
			return { after = function(_self: any, _ok: any, bad: (any) -> ())
				bad({ message = "Cloud is out of credits for new machines." })
			end }
		end
		if SLOW_CLOUD_CREATE:peek() then
			return { after = function(_self: any, ok: (any) -> (), bad: (any) -> ())
				held_create = { ok = ok, bad = bad, value = { id = id, cwd = "/home/user/atlas" } }
			end }
		end
		return settled({ id = id, cwd = "/home/user/atlas" })
	end
	return settled(id)
end
sessions_stub.archive = function(id: string)
	note(`archive:{id}`)
end

ui.command {
	id = "model_less",
	title = "A session with no model",
	run = function()
		META.s3 = { title = "No model", project = "atlas", access = "full", plan = false }
		TRANSCRIPTS.s3 = { { id = "z1", role = "user", text = "Hi" } }
		seed()
	end,
}
ui.command {
	id = "codex_model_less",
	title = "A Codex session with no model",
	run = function()
		META.s3 = { title = "Codex chat", project = "atlas", agent = "codex", harness = "codex", access = "full", plan = false }
		TRANSCRIPTS.s3 = { { id = "z1", role = "user", text = "Hi" } }
		seed()
	end,
}
do
	local long_chat = {}
	for n = 1, 4 do
		local lines = {}
		for l = 1, 14 do
			table.insert(lines, `Message {n}, line {l}: a sentence long enough to fill the bubble's width.`)
		end
		table.insert(long_chat, { id = `l{n}`, role = "user", text = table.concat(lines, "\n") })
		table.insert(long_chat, { id = `r{n}`, role = "assistant", text = `Reply {n}.`, model = "Opus" })
	end
	META.s4 = { title = "Long messages", project = "atlas", model = "opus", effort = "high", access = "full", plan = false }
	TRANSCRIPTS.s4 = long_chat
	seed()
end
local function tool_of(id: string, kind: string, verb: string, target: string): any
	return { id = id, kind = kind, verb = verb, target = target }
end
local GROUPED = {
	{ id = "q1", role = "user", text = "Look into the failing test" },
	{
		id = "w1",
		role = "assistant",
		model = "Opus",
		streaming = true,
		text = "",
		blocks = {
			{ id = "p1", kind = "text", text = "First I'll look around the tests." },
			{ id = "g:x1", kind = "tools", summary = "Ran 2 commands · read 1 file", tools = {
				tool_of("x1", "exec", "Ran", "cargo test"),
				tool_of("x2", "exec", "Ran", "git status"),
				tool_of("x3", "read", "Read", "chat.rs"),
			} },
			{ id = "p2", kind = "text", text = "The second check fails. Reading the code next." },
			{ id = "g:x4", kind = "tools", summary = "Read 2 files", live = true, tools = {
				tool_of("x4", "read", "Read", "lib.rs"),
				tool_of("x5", "read", "Read", "main.rs"),
			} },
		},
	},
}
META.s5 = { title = "Grouped tools", project = "atlas", model = "opus", effort = "high", access = "full", plan = false }
TRANSCRIPTS.s5 = GROUPED
local function line(id: string, role: string, minute: number, text: string, extra: any?): any
	local m: any = { id = id, role = role, text = text, at = `Sep 8, 1:{minute + 40} PM`, copy = text, model = "GPT-5.5" }
	if extra then
		for k, v in extra do
			m[k] = v
		end
	end
	return m
end
TRANSCRIPTS.s6 = {
	line("f0", "user", 0, "Profile the render loop and tell me where the frame time goes."),
	line("f1", "assistant", 1, "Layout is 61% of the frame and paint 22%. The rest is present and input.", {
		blocks = {
			{ id = "g:fr", kind = "tools", summary = "Thought process", tools = {
				{
					id = "fr",
					kind = "thought",
					verb = "Thought process",
					call = "**Reading the frame**\n\nLayout runs twice a frame. Paint is cheap by comparison, and present is a fixed cost whatever the scene holds, so the frame's shape is set by layout alone.\n\n**Where the time goes**\n\nThe second layout pass comes from the sidebar measuring itself after the transcript has settled, so every frame pays for two trees. Moving the sidebar's measure ahead of the transcript's would take one pass out, and the paint cost follows the layout's size, so it would fall too.\n\nI'll profile the present step next, in case the swap chain is waiting on the compositor.",
					prose = true,
				},
			} },
			{ id = "ft", kind = "text", text = "Layout is 61% of the frame and paint 22%. The rest is present and input." },
		},
	}),
	{ id = "switch:1", role = "switch", text = "", from = "Claude Code", to = "Codex", from_mark = "claude", to_mark = "openai" },
	line("f2", "user", 2, "Carry on from here and draft the summary table."),
	line("f3", "assistant", 3, "Here is the summary. Layout dominates on both machines, so that is where the work should go first.\n\nPaint is second, and present is small everywhere."),
	line("f4", "user", 4, "Thanks, ship it."),
	line("f5", "assistant", 5, "Done. The table is in the release notes."),
}
META.s6 = { title = "Switched agents", project = "atlas", model = "sonnet", effort = "medium", access = "full", plan = false }
seed()
ui.command {
	id = "group_grows",
	title = "A third tool joins the open group",
	run = function()
		local n = store.messages:len()
		store.messages:set_key({ n, "blocks", 4, "tools", 3 }, tool_of("x6", "search", "Searched", "fold"))
		store.messages:set_key({ n, "blocks", 4, "summary" }, "Read 2 files · searched 1 time")
	end,
}
do
	local tall = {}
	for i = 1, 20 do
		local paragraphs = {}
		for k = 1, 10 do
			table.insert(paragraphs, `Reply {i}, paragraph {k}: the layout pass runs first, then paint, then present.`)
		end
		local text = table.concat(paragraphs, "\n\n")
		table.insert(tall, { id = `tu{i}`, role = "user", text = `Turn {i}: tell me more.`, at = `Sep 9, 3:{10 + i} PM`, copy = `Turn {i}: tell me more.` })
		table.insert(tall, {
			id = `ta{i}`,
			role = "assistant",
			text = text,
			model = "Opus",
			at = `Sep 9, 4:{10 + i} PM`,
			copy = text,
			blocks = { { id = "t", kind = "text", text = text } },
		})
	end
	META.s7 = { title = "Tall replies", project = "atlas", model = "opus", effort = "high", access = "full", plan = false }
	TRANSCRIPTS.s7 = tall
	seed()
	local added = 0
	ui.command {
		id = "reply_away",
		title = "A reply lands in Tall replies",
		run = function()
			added += 1
			local n = 20 + added
			local paragraphs = {}
			for k = 1, 12 do
				table.insert(paragraphs, `Late reply {n}, paragraph {k}: it came while the chat was away.`)
			end
			local text = table.concat(paragraphs, "\n\n")
			local now = table.clone(TRANSCRIPTS.s7)
			table.insert(now, { id = `tu{n}`, role = "user", text = `Turn {n}: and then?`, at = "Sep 9, 5:00 PM", copy = `Turn {n}: and then?` })
			table.insert(now, { id = `ta{n}`, role = "assistant", text = text, model = "Opus", at = "Sep 9, 5:01 PM", copy = text, blocks = { { id = "t", kind = "text", text = text } } })
			TRANSCRIPTS.s7 = now
			if store.session:peek() and (store.session:peek() :: any).id == "s7" then
				store.messages:set(now)
			end
		end,
	}
	ui.command {
		id = "long_chat",
		title = "Tall replies becomes a long working chat",
		run = function()
			TRANSCRIPTS.s7 = (require("./long_chat_fixture") :: any).chat(150)
			if store.session:peek() and (store.session:peek() :: any).id == "s7" then
				store.messages:set(TRANSCRIPTS.s7)
			end
		end,
	}
	ui.command {
		id = "tall_reply",
		title = "A short chat with one very tall reply",
		run = function()
			TRANSCRIPTS.s7 = (require("./tall_reply_fixture") :: any).chat()
			if store.session:peek() and (store.session:peek() :: any).id == "s7" then
				store.messages:set(TRANSCRIPTS.s7)
			end
		end,
	}
	local STATUS_TABLE = [[
Beta.5 is almost out. Here's where everything stands:

| Area | Status |
|---|---|
| **Beta.5** | Windows and both Linux builds passed. macOS has been building, signing and notarizing for about 40 minutes; notarization usually takes the longest. It publishes right after. |
| **Memory** | Two of the three fixes are merged in zgx (#1960, #1981); #1945 merges after its checks. Together they bring memory after heavy use to about **264 MB** (was 315, and beta.1 was 271). The memory chat is now chasing the remaining ~50 MB stuck in partly used memory pages. |
| **Streaming** | ff4bff4f's three zgx PRs are open and in CI: append-only text, styled text that follows state, and the fade-in drawn as one piece. Next is the GPU-run fade-in under the glass, worked out with the render chat. Your staging app's build is at 5.9% (from 7.1%), with about 4–4.5% as the next target. |
| **Scrolling** | Waiting on zgx CI: accessibility updates (#1931), zgx's built-in scroll bar (#1961), and the "scrolling stopped" timer (#1975). The Zeron side of each is ready on branches. The working-rings fix is merged. |
| **The scroll-skip / overlapping-rows bug** | Not reproduced, and no cause yet. Tests are in place. If it happens again, send a screenshot and the chat name before navigating away. |
]]
	ui.command {
		id = "status_table",
		title = "A reply with a wide status table",
		run = function()
			TRANSCRIPTS.s7 = {
				{ id = "st1", role = "user", text = "Where does everything stand?" },
				{ id = "st2", role = "assistant", text = STATUS_TABLE, model = "Opus" },
			}
			if store.session:peek() and (store.session:peek() :: any).id == "s7" then
				store.messages:set(TRANSCRIPTS.s7)
			end
		end,
	}
	ui.command {
		id = "long_chat_cross",
		title = "Tall replies becomes a long working chat with other chats' messages",
		run = function()
			TRANSCRIPTS.s7 = (require("./long_chat_fixture") :: any).chat(150, false, true)
			if store.session:peek() and (store.session:peek() :: any).id == "s7" then
				store.messages:set(TRANSCRIPTS.s7)
			end
		end,
	}
	ui.command {
		id = "long_chat_cross_late",
		title = "A long working chat whose last rows aren't whole yet",
		run = function()
			local whole = (require("./long_chat_fixture") :: any).chat(150, false, true)
			local now = {}
			for i, m in whole do
				local early = table.clone(m)
				if i > #whole - 40 and (m.sender or string.sub(m.id, 1, 2) == "ly") then
					early.text = string.sub(m.text, 1, 40)
					early.copy = early.text
					if early.blocks then
						early.blocks = { early.blocks[1] }
					end
				end
				table.insert(now, early)
			end
			TRANSCRIPTS.s7 = now
			if store.session:peek() and (store.session:peek() :: any).id == "s7" then
				store.messages:set(now)
			end
		end,
	}
	ui.command {
		id = "long_chat_cross_fill",
		title = "The long working chat's last rows come whole",
		run = function()
			TRANSCRIPTS.s7 = (require("./long_chat_fixture") :: any).chat(150, false, true)
			if store.session:peek() and (store.session:peek() :: any).id == "s7" then
				store.messages:set(TRANSCRIPTS.s7)
			end
		end,
	}
	ui.command {
		id = "long_chat_sent",
		title = "Tall replies becomes a long working chat, its last turn to come",
		run = function()
			TRANSCRIPTS.s7 = (require("./long_chat_fixture") :: any).chat(150, true)
			if store.session:peek() and (store.session:peek() :: any).id == "s7" then
				store.messages:set(TRANSCRIPTS.s7)
			end
		end,
	}
	local stage = 0
	ui.command {
		id = "long_chat_streams",
		title = "The long working chat's last reply streams a step",
		run = function()
			local fixture = require("./long_chat_fixture") :: any
			local stages = fixture.stages()
			local n = store.messages:len()
			if stage < 0 then
				return
			end
			stage += 1
			if stage == 1 then
				local prompt = store.messages:peek()[n]
				if prompt and prompt.role == "user" and prompt.waiting then
					store.messages:set_key({ n, "waiting" }, ui.null)
				end
				store.messages:push { id = "orbit-trigger", role = "assistant", text = "", model = "Opus", streaming = true, started = ui.now() / 1000, tools = {}, blocks = {} }
				publish(opened :: any, { running = true })
				n += 1
			end
			local s = stages[stage]
			if s then
				ui.batch(function()
					store.messages:set_key({ n, "blocks" }, s.blocks)
					store.draft:set { id = "orbit-trigger", text = s.part_text or "", part = s.part, part_text = s.part_text }
				end)
				return
			end
			local done = fixture.trigger()
			local text = {}
			for _, b in done do
				if b.kind == "text" then
					table.insert(text, b.text)
				end
			end
			ui.batch(function()
				store.messages:set_key({ n, "blocks" }, done)
				store.messages:set_key({ n, "text" }, table.concat(text, "\n\n"))
				store.messages:set_key({ n, "streaming" }, false)
				store.messages:set_key({ n, "at" }, "Nov 10, 1:13 PM")
				store.draft:set { id = "", text = "" }
			end)
			publish(opened :: any, { running = false })
			stage = -1
		end,
	}
end
do
	local fix = "The second check fails: the engine drops before the write lands. The fix:\n\n```rust\nlet ack = engine.write(doc, change).await?;\nack.persisted().await?;\n```\n\nIt passes now, **200 runs** in a row."
	TRANSCRIPTS.s8 = {
		{ id = "cu0", role = "user", text = "Look into the failing test", at = "Sep 8, 1:40 PM", copy = "Look into the failing test" },
		{
			id = "ca0",
			role = "assistant",
			text = "First I'll look around the tests.\n\n" .. fix,
			model = "Opus",
			at = "Sep 8, 1:41 PM",
			copy = "First I'll look around the tests.\n\n" .. fix,
			blocks = {
				{ id = "p1", kind = "text", text = "First I'll look around the tests." },
				{ id = "g:k1", kind = "tools", summary = "Ran 1 command · read 1 file", tools = {
					{ id = "k1", kind = "exec", verb = "Ran", target = "cargo test" },
					{ id = "k2", kind = "read", verb = "Read", target = "chat.rs" },
				} },
				{ id = "p2", kind = "text", text = fix },
			},
			compact = {
				{ id = "work", kind = "work", summary = "Worked for 12s", tools = {
					{ id = "k1", kind = "exec", verb = "Ran", target = "cargo test" },
					{ id = "k2", kind = "read", verb = "Read", target = "chat.rs" },
				}, blocks = {
					{ id = "p1", kind = "text", text = "First I'll look around the tests." },
					{ id = "g:k1", kind = "tools", summary = "Ran 1 command · read 1 file", tools = {
						{ id = "k1", kind = "exec", verb = "Ran", target = "cargo test" },
						{ id = "k2", kind = "read", verb = "Read", target = "chat.rs" },
					} },
				} },
				{ id = "p2", kind = "text", text = fix },
			},
		},
		{ id = "cu1", role = "user", text = "Thanks, ship it.", at = "Sep 8, 1:42 PM", copy = "Thanks, ship it." },
		{ id = "ca1", role = "assistant", text = "Done. The release workflow is running.", model = "Opus", at = "Sep 8, 1:43 PM", copy = "Done. The release workflow is running.", blocks = { { id = "t", kind = "text", text = "Done. The release workflow is running." } } },
	}
	META.s8 = { title = "Fix the failing test", project = "atlas", model = "opus", effort = "high", access = "full", plan = false }
	TRANSCRIPTS.s9 = {
		line("g0", "user", 0, "Look at the flaky upload test."),
		line("g1", "assistant", 1, "It races the progress callback; I'll pin the order."),
		{ id = "switch:9", role = "switch", text = "", from = "Devin", to = "Factory Droid", from_mark = "devin", to_mark = "acp.factory-droid" },
		line("g2", "user", 2, "hello"),
	}
	META.s9 = { title = "Moved to Factory Droid", project = "atlas", model = "droid", effort = "high", access = "full", plan = false, agent = "acp.factory-droid" }
	seed()
end
ui.command {
	id = "bare_reply",
	title = "A reply starts with nothing to show",
	run = function()
		store.messages:push {
			id = "e1",
			role = "assistant",
			text = "",
			model = "Opus",
			streaming = true,
			started = ui.now() / 1000,
			blocks = {},
		}
	end,
}
ui.command {
	id = "add_to_chat",
	title = "Add two project files to the chat",
	run = function()
		require("@app/screens/chat/shared").add_to_chat({ "src/lib.rs", "docs/notes.md" }, "/tmp/atlas")
	end,
}
ui.command {
	id = "drop_pictures",
	title = "Drop a GIF, a HEIC and a PNG",
	run = function()
		require("@app/screens/chat/shared").attach_files({
			{ name = "spin.gif", path = "assets/spin.gif" },
			{ name = "photo.heic", path = "assets/photo.heic" },
			{ name = "zgx.png", path = "assets/favicons/zgx.png" },
		})
	end,
}
ui.command {
	id = "leave_comments",
	title = "Leave two review comments",
	run = function()
		local shared = require("@app/screens/chat/shared")
		local id = shared.attach_comment({ file = "src/app.rs", line = 12, body = "Rename this." })
		shared.attach_comment({ file = "docs/guide.md", line = 3, body = "Typo here.\nAnd here." })
		shared.update_comment(id, "Rename this.\nIt reads badly.")
	end,
}
ui.command {
	id = "comment_from_files",
	title = "Leave a comment from the files pane",
	run = function()
		local shared = require("@app/screens/chat/shared")
		local id = shared.attach_comment({ path = "/proj/src/app.rs", line = 12, body = "Rename this.", root = "/proj" })
		ui.state("test_comment_id", ""):set(id)
	end,
}
ui.command {
	id = "plugin_diff_comments",
	title = "A plugin leaves two comments on a diff",
	run = function()
		local shared = require("@app/screens/chat/shared")
		shared.attach_comment({ file = "src/graph.rs", line = 10, to = 12, side = "R", snippet = " fn lanes() {}\n-fn rows() {}\n+fn rows(n: usize) {}", body = "Keep the old name.", plugin = "git", key = "k1", session = "s2" })
		shared.attach_comment({ file = "src/old.rs", line = 4, side = "L", body = "Why did this go?", plugin = "git", key = "k2", session = "s2" })
	end,
}
local plugin_comments = ui.state("test_plugin_comments", "")
ui.effect(function()
	local shared = require("@app/screens/chat/shared")
	local keys: { string } = {}
	for key, c in shared.plugin_comments().git or {} do
		table.insert(keys, `{key}@{c.session}`)
	end
	table.sort(keys)
	plugin_comments:set(table.concat(keys, ","))
end)
local lifted: any = nil
local lifted_said = ui.state("test_lifted", "")
ui.command {
	id = "draft_lift",
	title = "A plugin takes the draft",
	run = function()
		lifted = require("@app/screens/chat/shared").lift()
		lifted_said:set(if lifted then `{lifted.text}|{#lifted.cargo}` else "nothing")
	end,
}
ui.command {
	id = "draft_lay",
	title = "A plugin puts the draft back",
	run = function()
		if lifted then
			require("@app/screens/chat/shared").lay(lifted)
			lifted = nil
		end
	end,
}
ui.command {
	id = "comment_moves",
	title = "The comment is carried two lines down",
	run = function()
		local shared = require("@app/screens/chat/shared")
		shared.move_comment(ui.state("test_comment_id", ""):peek(), 14)
	end,
}
local function long_reply_text(): string
	local parts: { string } = {}
	for i = 1, 100 do
		table.insert(parts, `## Part {i}`)
		table.insert(parts, `Part {i} explains how the render loop spends its frame: layout first, then paint, then present. The numbers below come from a trace of section {i}, read over several runs so one slow frame doesn't skew them.`)
		table.insert(parts, `- layout takes **{40 + i % 20}%**\n- paint takes {20 + i % 10}%\n- present takes the rest`)
		table.insert(parts, "```rust\nfn part_" .. i .. "(frame: &Frame) -> Duration {\n    frame.layout + frame.paint\n}\n```")
	end
	return table.concat(parts, "\n\n")
end
ui.command {
	id = "long_reply",
	title = "A long reply arrives",
	run = function()
		local text = long_reply_text()
		store.messages:push {
			id = "long1",
			role = "assistant",
			text = text,
			model = "Opus",
			at = "Sep 8, 2:00 PM",
			copy = text,
			blocks = { { id = "t", kind = "text", text = text } },
		}
	end,
}
local function long_thread(steps: number): { any }
	local blocks: { any } = {}
	for n = 1, steps do
		local text = `Step {n} of {steps}. I read src/invoices.ts and noted what step {n} needs from it.`
		if n % 5 == 0 then
			text ..= "\n\n```ts\nfunction summarize(invoice: Invoice): InvoiceSummary {\n  const total = invoiceTotal(invoice);\n  return { id: invoice.id, totalCents: total };\n}\n```"
		end
		table.insert(blocks, { id = `t{n}`, kind = "text", text = text })
		table.insert(blocks, {
			id = `g:toolu_{n}`,
			kind = "tools",
			summary = "Read 1 file",
			live = false,
			tools = { { id = `toolu_{n}`, kind = "read", verb = "Read", target = "invoices.ts", call = "src/invoices.ts" } },
		})
	end
	table.insert(blocks, { id = "tend", kind = "text", text = "All steps done. LONGTHREAD-END" })
	local texts = {}
	for _, b in blocks do
		if b.kind == "text" then
			table.insert(texts, b.text)
		end
	end
	local whole = table.concat(texts, "\n\n")
	return {
		{ id = "lt1", role = "user", text = `/longthread {steps}` },
		{ id = "lt2", role = "assistant", text = whole, model = "Opus", at = "Nov 13, 9:00 PM", copy = whole, blocks = blocks },
	}
end
ui.command {
	id = "long_thread",
	title = "A thread of a thousand steps",
	run = function()
		TRANSCRIPTS.s7 = long_thread(1000)
		if store.session:peek() and (store.session:peek() :: any).id == "s7" then
			store.messages:set(TRANSCRIPTS.s7)
		end
	end,
}
ui.command {
	id = "many_long_messages",
	title = "Many long messages",
	run = function()
		local words = string.rep("A line of a long message, about what was done and why. ", 120)
		for i = 1, 400 do
			local mine = i % 2 == 1
			store.messages:push {
				id = `many{i}`,
				role = if mine then "user" else "assistant",
				text = `Message {i}: {words}`,
				model = if mine then nil else "Opus",
				blocks = if mine then nil else { { id = "t", kind = "text", text = `Message {i}: {words}` } },
			}
		end
	end,
}
ui.command {
	id = "long_reply_grows",
	title = "The long reply grows",
	run = function()
		local n = store.messages:len()
		local m = store.messages:peek()[n]
		if not m or m.id ~= "long1" then
			return
		end
		local text = m.text .. "\n\nAnd one part more, at its end."
		store.messages:set_key({ n, "text" }, text)
		store.messages:set_key({ n, "blocks" }, { { id = "t", kind = "text", text = text } })
	end,
}
ui.command {
	id = "open_model_picker",
	title = "Open the model picker",
	run = function()
		note(`model_picker:{tostring(require("@app/screens/chat").open_model_picker())}`)
	end,
}
ui.command {
	id = "add_picture_to_chat",
	title = "Add a picture of a project here to the chat",
	run = function()
		require("@app/screens/chat/shared").add_to_chat({ "favicons/zgx.png" }, "assets")
	end,
}
ui.command {
	id = "add_far_picture_to_chat",
	title = "Add a picture of a project elsewhere to the chat",
	run = function()
		require("@app/screens/chat/shared").add_to_chat({ "ui/logo.png" }, "/srv/borealis")
	end,
}
ui.command {
	id = "emoji_turn",
	title = "A turn with emoji and wrapped code",
	run = function()
		local reply = "Shipped 🚀 and the tests are green ✅. Dark text keeps its colours: 👍🏽 ❤️ 🇯🇵 👩‍💻 🌚.\n\n"
			.. "The fix lives in `crates/zgx-script/src/reactive/ownership_of_effect_runs_and_their_timers.rs`, which a narrow column wraps mid-span, and `short` stays one piece."
		store.messages:push { id = "eu1", role = "user", text = "Did it ship? 🤞 Tell me 😅", at = "Sep 8, 1:50 PM", copy = "Did it ship?" }
		store.messages:push {
			id = "ea1",
			role = "assistant",
			text = reply,
			model = "Opus",
			at = "Sep 8, 1:50 PM",
			copy = reply,
			blocks = { { id = "t", kind = "text", text = reply } },
		}
	end,
}
local panel_stub: any = (require :: any)("@app/screens/panel")
-- (`@12`: the line it goes to, when it says one.)
local function at_word(at: any): string
	return if type(at) == "table" and at.line then `@{at.line}` else ""
end
panel_stub.open_file = function(session: any, path: string, _project: any, at: any)
	note(`open_file:{if type(session) == "table" then session.id else session}:{path}{at_word(at)}`)
end
-- A file outside the chat's folder, read-only in a tab of the owner's panel:
-- `open_host_file:<owner>:<whole path>:<device>@<line>`. The
-- `no_host_panel` command is a panel without it.
panel_stub.open_host_file = function(owner: string, absolute: string, device: string?, at: any)
	note(`open_host_file:{owner}:{absolute}:{device or ""}{at_word(at)}`)
end
-- A panel that can't show a folder to begin with (the real one can); the
-- `panel_reveals_dirs` command is one that can, noting `reveal_dir:<owner>:<path>`.
panel_stub.reveal_dir = nil
ui.command {
	id = "panel_reveals_dirs",
	title = "A panel that shows a folder in its Files pane",
	run = function()
		panel_stub.reveal_dir = function(owner: any, path: string, _project: any)
			note(`reveal_dir:{if type(owner) == "table" then owner.id else owner}:{path}`)
		end
	end,
}
-- A panel that can put a name in its Files pane's filter (the real one can),
-- noting `find_in_files:<owner>:<query>`.
panel_stub.find_in_files = nil
ui.command {
	id = "panel_finds_files",
	title = "A panel that finds a name in its Files pane",
	run = function()
		panel_stub.find_in_files = function(owner: any, query: string, _project: any)
			note(`find_in_files:{if type(owner) == "table" then owner.id else owner}:{query}`)
		end
	end,
}
ui.command {
	id = "no_host_panel",
	title = "A panel without the read-only file tab",
	run = function()
		panel_stub.open_host_file = nil
	end,
}
ui.command {
	id = "set_opener",
	title = "Take web links",
	run = function()
		local Links = require("@ds/links")
		Links.opener = function(url: string, owner: string?): boolean
			note(`opener:{url}`)
			note(`opener_for:{owner or "-"}:{url}`)
			return true
		end
	end,
}
local open_links = ui.state("test_open_links", "zeron")
ui.command {
	id = "set_links",
	title = "Links as the shell sets them",
	run = function()
		local Links = require("@ds/links")
		Links.panel = function(url: string, owner: string?): boolean
			note(`panel:{url}`)
			note(`panel_for:{owner or "-"}:{url}`)
			return true
		end
		Links.in_app = function(): boolean
			return open_links:peek() == "zeron"
		end
		Links.opener = function(url: string, owner: string?): boolean
			return open_links:peek() == "zeron" and (Links.panel :: any)(url, owner)
		end
	end,
}
sessions_stub.link = function(id: string): any
	return settled(`zeron://open/chat/{id}?workspace=w1`)
end
local files_stub = (require :: any)("@app/screens/files/api")
files_stub.reveal = function(target: any, path: string): any
	note(`reveal:{target.chat}:{target.root}:{path}`)
	return settled(nil)
end
-- What `links.resolve` and `links.open_chat` answer (screens/chat/links/api),
-- by the words asked: `resolve:<text>` is noted per candidate, `resolve_ctx`
-- (`owner|device|root|base_dir|doc`) is the context it came with, and
-- `resolve_cmds` its `agent_cmds` (joined by `|`). A text not here is not a
-- link. `links_hold` keeps the answer back until `links_release`;
-- `links_offline` is a device that can't be reached.
local links_api = (require :: any)("@app/screens/chat/links/api")
local RESOLVED: { [string]: any } = {
	["./a.rs"] = { kind = "workspace_file", path = "src/a.rs", how = "literal" },
	["../b/c.rs:7"] = { kind = "outside_file", path = "/work/b/c.rs", line = 7 },
	["~/notes.md"] = { kind = "outside_file", path = "/Users/me/notes.md" },
	["sandbox:/Users/me/x/a.rs#L3"] = { kind = "outside_file", path = "/Users/me/x/a.rs", line = 3 },
	["/work/atlas/src/main.rs:40:5-9"] = { kind = "workspace_file", path = "src/main.rs", line = 40, column = 5, end_line = 9 },
	["src/nope.rs"] = { kind = "missing" },
	["src/"] = { kind = "workspace_dir", path = "src" },
	-- Found where it wasn't written (the tooltip says how), and a name that
	-- two files share.
	["b.rs"] = { kind = "workspace_file", path = "crates/b/src/b.rs", how = "search" },
	["src/chat.rs:3"] = { kind = "workspace_file", path = "apps/zgx/src/chat.rs", line = 3, how = "agent_dir" },
	["apps/zgx/src/x.rs"] = { kind = "workspace_file", path = "src/x.rs", how = "stripped" },
	["lane_tab.luau"] = {
		kind = "ambiguous",
		candidates = { { path = "ui/screens/chat/lane_tab.luau", outside = false }, { path = "ui/templates/lane_tab.luau", outside = false } },
	},
	-- A name two folders and a file share: the candidates a folder (inside
	-- the chat's, outside it) and a file.
	["util"] = {
		kind = "ambiguous",
		candidates = {
			{ path = "ui/util", outside = false, dir = true },
			{ path = "/work/other/util", outside = true, dir = true },
			{ path = "tools/util.rs", outside = false },
		},
	},
	["zeron-chat:%73%31"] = { kind = "chat", chat = { id = "s1" } },
	["zeron://settings/providers"] = { kind = "web", url = "zeron://settings/providers" },
	-- An editor's link is the file pipeline (the host maps it as a path).
	["vscode://file/work/atlas/src/parse.rs:12"] = { kind = "workspace_file", path = "src/parse.rs", line = 12, how = "literal" },
	["cursor://file/Users/me/x/a.rs:3"] = { kind = "outside_file", path = "/Users/me/x/a.rs", line = 3 },
	["src/parse.rs:12"] = { kind = "workspace_file", path = "src/parse.rs", line = 12, how = "literal" },
	-- A tool row's paths (ds/activity: a whole one as `file://`).
	["file:///work/atlas/src/lexer.rs"] = { kind = "workspace_file", path = "src/lexer.rs", how = "literal" },
	["docs/notes.md"] = { kind = "workspace_file", path = "docs/notes.md", how = "literal" },
}
-- What the host says of inline code (source "code": it detects first, so a
-- word that is no path is `not_link`; one that is a path is a file or not
-- there): a real file with its line, a name nothing in the folder has, and
-- the chat a bare chat link names. The rest of the code is no path.
local CODE_RESOLVED: { [string]: any } = {
	["src/parse.rs:12"] = { kind = "workspace_file", path = "src/parse.rs", line = 12, how = "literal" },
	["Cargo.toml"] = { kind = "missing" },
	["zeron://open/chat/s1?workspace=abc"] = { kind = "chat", chat = { id = "s1", workspace = "abc" } },
}
-- What the host makes of the rest, by the rules the page had before it did
-- (screens/chat/file_links): a path in the folder or outside it, else no link.
local function by_the_old_rules(text: string, root: string?): any
	-- (A web address: the host answers it as itself, validated.)
	if string.match(text, "^https?://") then
		return { kind = "web", url = text }
	end
	local r = (require :: any)("@app/screens/chat/file_links").resolve(text, root)
	if not r then
		return { kind = "not_link" }
	end
	return {
		kind = if r.outside then "outside_file" else "workspace_file",
		path = r.path,
		line = r.line,
		column = r.column,
		end_line = r.end_line,
		how = "literal",
	}
end
local resolve_ctx = ui.state("resolve_ctx", "")
local resolve_cmds = ui.state("resolve_cmds", "")
-- Whether the host's index of the folder is still being built (`pending`).
local index_building = ui.state("index_building", false)
-- What the host says by what the agent ran above the reply (`agent_cmds`) or
-- by its index: `src/chat.rs:9` is in apps/zgx once the agent moved there,
-- else nowhere; `src/idx.rs` is found, or not judged while the index builds.
local function by_the_state(text: string, ctx: any): any
	if text == "src/chat.rs:9" then
		for _, cmd in ctx.agent_cmds or {} do
			if string.find(cmd, "cd apps/zgx", 1, true) then
				return { kind = "workspace_file", path = "apps/zgx/src/chat.rs", line = 9, how = "agent_dir" }
			end
		end
		return { kind = "missing" }
	elseif text == "src/idx.rs" then
		if index_building:peek() then
			return { kind = "missing", pending = true }
		end
		return { kind = "workspace_file", path = "src/idx.rs", how = "search" }
	end
	return nil
end
local links_hold = ui.state("links_hold", false)
local links_offline = ui.state("links_offline", false)
local held: { () -> () } = {}
links_api.resolve = function(ctx: any, candidates: { any }): any
	resolve_ctx:set(`{ctx.owner}|{ctx.device or "-"}|{ctx.root or "-"}|{ctx.base_dir or "-"}|{ctx.doc}`)
	resolve_cmds:set(table.concat(ctx.agent_cmds or {}, "|"))
	local answers: { [string]: any } = {}
	-- (One per call, with how many candidates it carried.)
	note(`resolve_call:{#candidates}`)
	for _, c in candidates do
		note(`resolve:{c.text}`)
		-- (How it was asked: a tool row's path is "tool", a reply's link "href".)
		note(`source:{c.source}:{c.text}`)
		local found = by_the_state(c.text, ctx)
			or (if c.source == "code"
				then CODE_RESOLVED[c.text] or RESOLVED[c.text] or { kind = "not_link" }
				else RESOLVED[c.text] or by_the_old_rules(c.text, ctx.root))
		-- (Outside the folder of a chat on another device: that device's.)
		if ctx.device ~= nil and found.kind == "outside_file" then
			found = table.clone(found)
			found.kind = "remote_outside"
		end
		answers[c.id] = found
	end
	if links_offline:peek() then
		return {
			after = function(_: any, _ok: any, err: (any) -> ())
				err({ message = "offline" })
			end,
		}
	end
	if links_hold:peek() then
		return {
			after = function(_: any, ok: (any) -> ())
				table.insert(held, function()
					ok(answers)
				end)
			end,
		}
	end
	return settled(answers)
end
-- What a tool row's tooltip says once asked (`Open.tip`, nothing
-- until it is filled in): `tip_for_tools` has it say where the file is.
ui.command {
	id = "tip_for_tools",
	title = "Tool rows' tooltips are the owner's",
	run = function()
		local open = (require :: any)("@app/screens/chat/links/open")
		open.tip = function(target: string, ctx: any): string?
			note(`tip:{ctx.owner}:{target}`)
			return `Here: {target}`
		end
	end,
}
-- (Or as a promise, the host's way: `Open.tip` after a lookup.)
ui.command {
	id = "tip_promised",
	title = "Tool rows' tooltips come after a lookup",
	run = function()
		local open = (require :: any)("@app/screens/chat/links/open")
		open.tip = function(target: string, ctx: any): any
			note(`tip:{ctx.owner}:{target}`)
			return settled(`Later: {target}`)
		end
	end,
}
-- (Or a promise held until `tip_release`, answers coming newest first: the
-- oldest, a row the pointer left, last.)
local tips_held: { () -> () } = {}
ui.command {
	id = "tip_held",
	title = "Tool rows' tooltips wait for the host",
	run = function()
		local open = (require :: any)("@app/screens/chat/links/open")
		open.tip = function(target: string, ctx: any): any
			note(`tip:{ctx.owner}:{target}`)
			return {
				after = function(_: any, ok: (any) -> ())
					table.insert(tips_held, function()
						ok(`Held: {target}`)
					end)
				end,
			}
		end
	end,
}
ui.command {
	id = "tip_release",
	title = "Let the held tooltips through",
	run = function()
		local now = tips_held
		tips_held = {}
		for i = #now, 1, -1 do
			now[i]()
		end
	end,
}
ui.command {
	id = "links_release",
	title = "Let the held link answers through",
	run = function()
		links_hold:set(false)
		local now = held
		held = {}
		for _, answer in now do
			answer()
		end
	end,
}
-- What `files.read` (a file of the chat's folder) and `files.read_host` (one
-- by its whole path) bring, for Download (screens/files/download): the host
-- noted as `read:<device>:<path>` / `read_host:<device>:<path>`. Each file as
-- the engine reads it: text with CRLF as LF and a BOM off (and which they
-- were), a binary file with no text, a text too big with none, a folder.
-- `read_offline` is a device that can't be reached.
local READ: { [string]: any } = {
	["src/parse.rs"] = { text = "fn parse() {}\n", encoding = "utf8", line_ending = "lf" },
	["docs/crlf.txt"] = { text = "one\ntwo\n", encoding = "utf8", line_ending = "crlf" },
	["docs/bom.txt"] = { text = "héllo\n", encoding = "utf8Bom", line_ending = "lf" },
	["assets/logo.png"] = { encoding = "binary", size = 4096 },
	["docs/latin.txt"] = { encoding = "unsupported", readonly = "unsupportedEncoding", size = 12 },
	["docs/big.txt"] = { truncated = true, readonly = "tooLarge", encoding = "unsupported", size = 9000000 },
	["/var/log/build.log"] = { text = "build ok\n", encoding = "utf8", line_ending = "lf" },
	["/var/log/blob.bin"] = { encoding = "binary", size = 64 },
	-- (Over what the host reads as text, and over what it sends as bytes.)
	["docs/huge.dat"] = { truncated = true, readonly = "tooLarge", encoding = "unsupported", size = 20000000 },
}
-- What `files.read_bytes` brings (src/files.rs), by the path it's asked
-- (the folder's, relative, or a whole one): base64 of each file's bytes, which
-- are not text: NULs, a CR LF, a SUB and a multi-byte character (a test reads
-- a file back as UTF-8).
-- Noted `read_bytes:<device>:<root>:<path>`. `bytes_old` is a device from
-- before the call.
local BYTES: { [string]: string } = {
	["assets/logo.png"] = "AFBLAwQNChoKw6kAAQ==",
	["/var/log/blob.bin"] = "AAECA38ADQrigqwA",
	["docs/big.txt"] = "eHh4eA==",
}
local bytes_old = ui.state("bytes_old", false)
local read_offline = ui.state("read_offline", false)
local function read_answer(called: string, device: string?, path: string, whole: boolean): any
	note(`{called}:{device or "here"}:{path}`)
	if read_offline:peek() then
		return { after = function(_: any, _ok: any, err: (any) -> ()) err({ message = "offline" }) end }
	end
	local f = READ[path]
	if not f or (whole and string.sub(path, 1, 1) ~= "/") then
		return { after = function(_: any, _ok: any, err: (any) -> ()) err({ message = if whole then "not_found" else "file not found" }) end }
	end
	local file = table.clone(f)
	file.path = path
	file.here = device == nil
	file.absolute = if whole then path else nil
	return settled(file)
end
files_stub.read = function(target: any, path: string): any
	return read_answer("read", target.device, path, false)
end
files_stub.read_host = function(target: any, path: string): any
	return read_answer("read_host", target.device, path, true)
end
files_stub.read_bytes = function(target: any, path: string, data: boolean?): any
	note(`read_bytes:{target.device or "here"}:{target.root or "-"}:{path}:{if data then "data" else "image"}`)
	local function fails(message: string): any
		return { after = function(_: any, _ok: any, err: (any) -> ()) err({ message = message }) end }
	end
	if read_offline:peek() then
		return fails("offline")
	elseif bytes_old:peek() then
		return fails("unsupported")
	end
	local base64 = BYTES[path]
	if not base64 then
		return fails(if path == "docs/huge.dat" then "too_large" else "not_found")
	end
	return settled({ name = string.match(path, "[^/]+$"), mime = "application/octet-stream", size = 1, image = false, base64 = base64 })
end
ui.command {
	id = "bytes_old",
	title = "The device is from before the bytes call",
	run = function()
		bytes_old:set(true)
	end,
}
ui.command {
	id = "read_offline",
	title = "The device can't be reached for a read",
	run = function()
		read_offline:set(true)
	end,
}
-- A turn linking what Download is for, in a chat whose folder is /work/atlas:
-- a text file, one with CRLF, one with a BOM, a picture, a file too big, a
-- folder, and (outside the folder) a text file and a binary one.
ui.command {
	id = "download_turn",
	title = "A turn linking files to download",
	run = function()
		local s = table.clone(store.session:peek() or {})
		s.cwd = "/work/atlas"
		store.session:set(s)
		local reply = "Take [text](src/parse.rs), [crlf](docs/crlf.txt), [bom](docs/bom.txt), [picture](assets/logo.png), "
			.. "[big](docs/big.txt), [huge](docs/huge.dat), [latin](docs/latin.txt) and [the folder](src/); outside it [log](/var/log/build.log) and [blob](/var/log/blob.bin)."
		store.messages:push {
			id = "dl1",
			role = "assistant",
			text = reply,
			model = "Opus",
			at = "Sep 8, 1:54 PM",
			copy = reply,
			blocks = { { id = "t", kind = "text", text = reply } },
		}
	end,
}
-- A chat's link opened by the host: `other` is another workspace, `ghost` a
-- link that is no chat's; any other opens (the route follows).
links_api.open_chat = function(url: string): any
	note(`open_chat:{url}`)
	local id = string.match(url, "^zeron%-chat:([%w_%-]+)$") or string.match(url, "^zeron://open/chat/([%w_%-]+)") or "s1"
	if string.find(url, "workspace=other", 1, true) then
		return settled("other_workspace")
	elseif id == "ghost" then
		return settled("unknown")
	end
	route.open_session(id)
	return settled("opened")
end
-- The chats as the sessions list titles them: `rename_s1` renames one,
-- `drop_s1` takes it out of the list (a chat gone).
ui.command {
	id = "rename_s1",
	title = "Rename the long chat",
	run = function()
		local now = table.clone(sessions.now:peek() :: any)
		now.chats = table.clone(now.chats)
		for i, c in now.chats do
			if c.id == "s1" then
				local renamed = table.clone(c)
				renamed.title = "Renamed chat"
				now.chats[i] = renamed
			end
		end
		sessions.now:set(now)
	end,
}
ui.command {
	id = "drop_s1",
	title = "The long chat goes from the list",
	run = function()
		local now = table.clone(sessions.now:peek() :: any)
		now.chats = {}
		for _, c in (sessions.now:peek() :: any).chats do
			if c.id ~= "s1" then
				table.insert(now.chats, c)
			end
		end
		sessions.now:set(now)
	end,
}
-- A link's tooltip as the view asks for it (`link_tip` of the open session's
-- view): `test_tip_target` asked, its text in `tip_text` ("-" for none).
local tip_target = ui.state("test_tip_target", "")
local tip_label = ui.state("test_tip_label", "")
local tip_source = ui.state("test_tip_source", "link")
local tip_text = ui.state("tip_text", "")
ui.command {
	id = "ask_tip",
	title = "Ask a link's tooltip",
	run = function()
		local Links = (require :: any)("@app/screens/chat/links")
		local view = Links.for_view(function(): any
			return Links.context.build(store.session:peek())
		end)
		local ask = if tip_source:peek() == "tool" then view.path_tip else view.link_tip
		local label = tip_label:peek()
		local p = ask(tip_target:peek(), if label ~= "" then label else nil)
		if not p then
			tip_text:set("-")
			return
		end
		p:after(function(text: any)
			tip_text:set(if text == nil then "-" else tostring(text))
		end, function(message: any)
			tip_text:set(`error:{message}`)
		end)
	end,
}
-- A tool row's path menu as the view makes it (`path_menu` of the open
-- session's view: source "tool"): `test_tip_target` asked, its entries'
-- names in `path_menu_text`, joined by "|".
local path_menu_text = ui.state("path_menu_text", "")
ui.command {
	id = "ask_path_menu",
	title = "Ask a tool row's path menu",
	run = function()
		local Links = (require :: any)("@app/screens/chat/links")
		local view = Links.for_view(function(): any
			return Links.context.build(store.session:peek())
		end)
		local function names(list: any)
			local out = {}
			for _, entry in list do
				table.insert(out, if entry.label then tostring(entry.label:get()) else "-")
			end
			path_menu_text:set(table.concat(out, "|"))
		end
		local menu = view.path_menu(tip_target:peek())
		if menu and menu.wait then
			menu.wait(names)
		elseif menu then
			names(menu)
		end
	end,
}
-- This Mac's apps, as a file's ⌘-click and ⌥-click go to them.
files_stub.open_external = function(target: any, path: string, absolute: boolean?): any
	note(`open_external:{target.chat}:{path}{if absolute then ":whole" else ""}`)
	return settled(nil)
end
-- A link clicked with a key held (the test driver's click holds none):
-- `test_link_target` opened by the open session's view with `test_link_mod`
-- ("cmd" or "alt") down.
local link_target = ui.state("test_link_target", "")
local link_mod = ui.state("test_link_mod", "")
ui.command {
	id = "open_link_held",
	title = "Open a link with a key held",
	run = function()
		local Links = (require :: any)("@app/screens/chat/links")
		local view = Links.for_view(function(): any
			return Links.context.build(store.session:peek())
		end)
		view.open(link_target:peek(), { [link_mod:peek()] = true })
	end,
}
-- A link opened by the view of a chat other than the one on show (a lane's,
-- a split pane's): `test_link_owner` is its owner, `test_link_target` the
-- link, `test_link_mod` the key held ("" for none).
local link_owner = ui.state("test_link_owner", "lane9")
ui.command {
	id = "open_link_in_lane",
	title = "Open a link as another chat's view",
	run = function()
		local Links = (require :: any)("@app/screens/chat/links")
		local view = Links.for_view(function(): any
			return Links.context.build({ id = link_owner:peek(), cwd = "/work/lane" })
		end)
		local mod = link_mod:peek()
		view.open(link_target:peek(), if mod ~= "" then { [mod] = true } else nil)
	end,
}
-- What ds/links reads of a click's keys (the span's `on_click` event) and of a
-- target: `mods_said` is each of them as a word.
local mods_said = ui.state("mods_said", "")
ui.command {
	id = "probe_links",
	title = "Ask ds/links what a click's keys and a target are",
	run = function()
		local Links = require("@ds/links")
		local function word(m: any): string
			return if m then `{if m.cmd then "cmd" else ""}{if m.alt then "alt" else ""}` else "-"
		end
		local says = {
			word(Links.mods({ shift = false, ctrl = false, alt = false, meta = false, cmd = false })),
			word(Links.mods({ meta = true, cmd = true })),
			word(Links.mods({ meta = true })),
			word(Links.mods({ ctrl = true, cmd = true })),
			word(Links.mods({ alt = true })),
			word(Links.mods({ cmd = true, alt = true })),
			word(Links.mods({ shift = true })),
			word(Links.mods(nil)),
		}
		local inert = {}
		for _, target in {
			"https://example.com/a?b=c%20d", "http://localhost:3000", "mailto:a@b.co", "https://user:pw@evil.example/",
			"https://exa mple.com", "https://a.com/%zz", "https://a.com/x\\y", "https:///x", "https://", "mailto:",
			"https://a.com/x\u{A0}y", "https://a.com/\u{202E}x", "https://a.com/x\u{2028}y", "https://a.com/\u{200F}x",
			"https://a.com/x\u{2066}y", "https://a.com\u{3000}/x", "https://a.com:99999/", "https://a.com:0/",
			"https://a.com:abc/", "https://a.com:/x", "https://:80/", "https://a%41.com/", "HTTPS://u:p@x",
			"HTTPS://example.com/a", "https://a.com:65535/x", "https://[::1]:8080/x", "https://[::1/x",
			"https://[zz::1]/", "https://[1:2:3:4:5:6:7:8]/", "https://[1:2:3:4:5:6:7]/", "https://[::ffff:1.2.3.4]/",
			"https://[::1]x/", "main:12", "lib:3", "README:3", "Makefile:3", "a.b:12",
			"slack://x", "tel:123", "javascript:alert(1)", "data:text/plain,hi", "ftp://x/y", "vscode://other/x",
			"zeron://other/x", "src/a.rs:12", "Cargo.toml:12", "C:\\x\\y", "./a.rs", "#sec", "a.rs",
			"vscode://file/Users/me/a.rs:12", "cursor://file/x", "windsurf://FILE/x", "zeron://settings/providers",
			"zeron://open/chat/s1", "zeron-chat:s1", "zeron-file:src/a.rs", "sandbox:/x/a.rs", "file:///x/a.rs",
			"zeron-invoke:x", "Foo::bar",
		} do
			table.insert(inert, `{target}={if Links.inert(target) then "inert" else "link"}`)
		end
		mods_said:set(table.concat(says, ",") .. ";" .. table.concat(inert, " "))
	end,
}
-- The user going to another tab of the owner's panel while a link waits.
ui.command {
	id = "panel_moves",
	title = "The owner's panel gets a tab",
	run = function()
		(require :: any)("@app/screens/panel/state").open("chat:s2", "files", { path = "other.rs" })
	end,
}
-- A turn linking files and chats as agents write them: each is one of
-- RESOLVED's, or a chat's own link.
ui.command {
	id = "links_turn",
	title = "A turn with links to resolve",
	run = function()
		local s = table.clone(store.session:peek() or {})
		s.cwd = "/work/atlas"
		store.session:set(s)
		local reply = "Go [dot](./a.rs), [up](../b/c.rs:7), [home](~/notes.md), [box](sandbox:/Users/me/x/a.rs#L3), "
			.. "[main](/work/atlas/src/main.rs:40:5-9), [gone](src/nope.rs), [dir](src/), "
			.. "[enc](zeron-chat:%73%31), [other](zeron://open/chat/s3?workspace=other), [ghost](zeron-chat:ghost), "
			.. "[amb](lane_tab.luau), [settings](zeron://settings/providers)."
		store.messages:push {
			id = "ka1",
			role = "assistant",
			text = reply,
			model = "Opus",
			at = "Sep 8, 1:53 PM",
			copy = reply,
			blocks = { { id = "t", kind = "text", text = reply } },
		}
	end,
}
-- A turn after the agent moved to another folder: an early reply (its commands
-- moved it nowhere) and a later one, whose tools `cd apps/zgx`, link the same
-- `src/chat.rs:9`, and a name two folders and a file share, a name the index
-- can't judge yet, and one nothing has.
ui.command {
	id = "agent_turn",
	title = "A turn after the agent moved to another folder",
	run = function()
		local s = table.clone(store.session:peek() or {})
		s.cwd = "/work/atlas"
		store.session:set(s)
		local early = "Early on, [early](src/chat.rs:9) and `src/chat.rs:9`."
		store.messages:push {
			id = "ag0",
			role = "assistant",
			text = early,
			model = "Opus",
			at = "Sep 8, 1:55 PM",
			copy = early,
			blocks = {
				{ id = "g:a0", kind = "tools", summary = "Ran 1 command", tools = {
					{ id = "a0", kind = "exec", verb = "Ran", target = "ls src" },
				} },
				{ id = "t", kind = "text", text = early },
			},
		}
		local later = "Then, [now](src/chat.rs:9), [idx](src/idx.rs), [gone](src/nope.rs), [amb](lane_tab.luau), "
			.. "[dirs](util), `src/chat.rs:9`, `lane_tab.luau` and `src/idx.rs`."
		store.messages:push {
			id = "ag1",
			role = "assistant",
			text = later,
			model = "Opus",
			at = "Sep 8, 1:56 PM",
			copy = later,
			blocks = {
				{ id = "g:a1", kind = "tools", summary = "Ran 2 commands", tools = {
					{ id = "a1", kind = "exec", verb = "Ran", target = "cd apps/zgx && cargo test" },
					{ id = "a2", kind = "exec", verb = "Used", target = "github.search" },
				} },
				{ id = "t", kind = "text", text = later },
			},
		}
	end,
}
-- A long thread whose one reply the host has set aside (more than 48 blocks:
-- its row keeps `runs`, not `blocks` or `tools`, and asks the host for them):
-- its first tools `cd apps/zgx`; a short reply follows, linking a path
-- written short. (A chat, s7, opened with `go_s7`; this fixture's host has no
-- replies set aside, so `Agent.reply_blocks` is answered here, and noted.)
local ASIDE_BLOCKS: { any } = {
	{ id = "g:cd", kind = "tools", summary = "Ran 1 command", tools = {
		{ id = "cd1", kind = "exec", verb = "Ran", target = "cd apps/zgx && cargo build" },
	} },
}
for n = 1, 60 do
	table.insert(ASIDE_BLOCKS, { id = `t{n}`, kind = "text", text = `Step {n}.` })
end
local agent_cmds_aside = ui.state("agent_cmds_aside", "")
ui.command {
	id = "long_agent_thread",
	title = "A long reply that moved the agent, then a short one",
	run = function()
		(require :: any)("@app/screens/chat/links/agent").reply_blocks = function(id: string): any
			note(`reply_blocks:{id}`)
			return if id == "lg1" then ASIDE_BLOCKS else nil
		end
		TRANSCRIPTS.s7 = {
			{ id = "lg0", role = "user", text = "Build it" },
			{
				id = "lg1",
				role = "assistant",
				text = "Step 1. Step 2.",
				model = "Opus",
				at = "Sep 8, 1:57 PM",
				copy = "Step 1.",
				streaming = false,
				runs = { { key = "t1", n = #ASIDE_BLOCKS, guess = 1000, sum = "a1" } },
			},
			{ id = "lg2", role = "user", text = "And?" },
			{
				id = "lg3",
				role = "assistant",
				text = "Also [after](src/chat.rs:9).",
				model = "Opus",
				at = "Sep 8, 1:58 PM",
				copy = "Also [after](src/chat.rs:9).",
				blocks = { { id = "t", kind = "text", text = "Also [after](src/chat.rs:9)." } },
			},
		}
		if store.session:peek() and (store.session:peek() :: any).id == "s7" then
			store.messages:set(TRANSCRIPTS.s7)
		end
	end,
}
-- What the commands above `lg1` itself (a set-aside reply, whose own tools
-- are the host's) and above `lg3` are, as words.
ui.command {
	id = "ask_agent_cmds_aside",
	title = "Ask for the commands above the long reply and the short one",
	run = function()
		local Agent = (require :: any)("@app/screens/chat/links/agent")
		local own = Agent.cmds("s7", TRANSCRIPTS.s7, "lg1")
		local below = Agent.cmds("s7", TRANSCRIPTS.s7, "lg3")
		agent_cmds_aside:set(`{table.concat(own, "|")};{table.concat(below, "|")}`)
	end,
}
-- A turn linking the web as agents write it, and the links that aren't:
-- an address, a scheme Zeron doesn't open, one with credentials, an editor's
-- link to a file, Settings'.
ui.command {
	id = "web_turn",
	title = "A turn with web links, and what isn't one",
	run = function()
		local s = table.clone(store.session:peek() or {})
		s.cwd = "/work/atlas"
		store.session:set(s)
		local reply = "See [docs](https://example.com/a.rs), [slack](slack://x), [phone](tel:123), "
			.. "[creds](https://user:pw@evil.example/), [code](vscode://file/work/atlas/src/parse.rs:12), "
			.. "[cur](cursor://file/Users/me/x/a.rs:3), [prefs](zeron://settings/providers)."
		store.messages:push {
			id = "wa1",
			role = "assistant",
			text = reply,
			model = "Opus",
			at = "Sep 8, 1:54 PM",
			copy = reply,
			blocks = { { id = "t", kind = "text", text = reply } },
		}
	end,
}
-- A turn linking a dev server as agents write it: a link, an address
-- written bare, a link to the preview proxy's own address, and one to the
-- web whose words aren't its address.
ui.command {
	id = "localhost_turn",
	title = "A turn with links to localhost",
	run = function()
		local s = table.clone(store.session:peek() or {})
		s.cwd = "/work/atlas"
		store.session:set(s)
		local reply = "Run [the dev server](http://localhost:3000/app?x=1#top), or http://127.0.0.1:3000/b . "
			.. "Its preview is [here](http://web.proj.localhost:7400/x) and the docs are [docs](https://evil.example/a)."
		store.messages:push {
			id = "lh1",
			role = "assistant",
			text = reply,
			model = "Opus",
			at = "Sep 8, 1:54 PM",
			copy = reply,
			blocks = { { id = "t", kind = "text", text = reply } },
		}
	end,
}
-- The open session's chat on the box in the sessions' list (where a link's
-- localhost is looked for: `session_on_box` says it of the session record).
ui.command {
	id = "chat_on_box",
	title = "The chat is listed on the box",
	run = function()
		local now = table.clone(sessions.now:peek() :: any)
		now.chats = table.clone(now.chats)
		for i, c in now.chats do
			if c.id == "s2" then
				local moved = table.clone(c)
				moved.device = "box"
				now.chats[i] = moved
			end
		end
		sessions.now:set(now)
		local s = store.session:peek()
		if s and s.id then
			publish(s.id, { device = "box" })
		end
	end,
}
-- What ds/links says of a link to localhost: `loopback_ports` is each of the
-- addresses as its port, or `-`.
local loopback_ports = ui.state("loopback_ports", "")
ui.command {
	id = "probe_loopback",
	title = "Ask ds/links which addresses are localhost",
	run = function()
		local Links = require("@ds/links")
		local out = {}
		for _, url in {
			"http://localhost:3000",
			"https://localhost",
			"http://localhost/a",
			"http://LOCALHOST.:3000/x",
			"http://127.0.0.1:8080/x",
			"http://127.1:3000",
			"http://127.0.0.2:3000",
			"http://[::1]:3000",
			"http://[0::1]:3000",
			"http://[0:0:0:0:0:0:0:1]:3000",
			"http://[::]:3000",
			"http://[::ffff:127.0.0.1]:3000",
			"http://[::ffff:8.8.8.8]:3000",
			"http://[::2]:3000",
			"http://0.0.0.0:9000",
			"http://0:3000",
			"https://app.localhost:5173/x?y#z",
			"http://web.proj.localhost:7400",
			"http://127.evil.com:3000",
			"http://localhost.evil.com:3000",
			"http://evil.localhost.com/",
			"https://example.com:3000",
			"http://localhost:99999",
			"http://localhost:/x",
			"ftp://localhost:21",
			"mailto:a@localhost",
			"src/a.rs",
		} do
			table.insert(out, `{url}={Links.loopback(url) or "-"}`)
		end
		loopback_ports:set(table.concat(out, " "))
	end,
}
ui.command {
	id = "link_turn",
	title = "A turn with file links",
	run = function()
		local s = table.clone(store.session:peek() or {})
		s.cwd = "/work/atlas"
		store.session:set(s)
		store.messages:push {
			id = "lu1",
			role = "user",
			text = "Look at [chat.rs](zeron-file:src/chat.rs) please, as in [Long chat](zeron-chat:s1), and [the site](https://example.com/)",
			at = "Sep 8, 1:50 PM",
			copy = "Look at chat.rs please",
		}
		local reply = "The fix is in [the parser](src/parse.rs#L12) and [the host](/work/atlas/src/main.rs:40). "
			.. "Not [this one](/etc/hosts.conf), nor [the docs](https://example.com/a.rs). "
			.. "PR: **https://github.com/zeronsh/example/pull/1**."
		store.messages:push {
			id = "la1",
			role = "assistant",
			text = reply,
			model = "Opus",
			at = "Sep 8, 1:50 PM",
			copy = reply,
			blocks = { { id = "t", kind = "text", text = reply } },
		}
	end,
}
-- A turn naming files and chats as agents write them, in a chat whose
-- folder is /work/atlas: a path in code (with a line), code that isn't a
-- path, another chat's own link written bare and as a link, and a file
-- read and one edited (their rows' lines open them). The chat the route
-- is on: `route_session`.
ui.command {
	id = "nav_turn",
	title = "A turn with paths in code and chat links",
	run = function()
		local s = table.clone(store.session:peek() or {})
		s.cwd = "/work/atlas"
		store.session:set(s)
		local reply = "See `src/parse.rs:12` and `Cargo.toml`, not `self.state` or `1.2/3.4`. "
			.. "Earlier: zeron://open/chat/s1?workspace=abc and [the long one](zeron://open/chat/s1?workspace=abc)."
		store.messages:push {
			id = "na1",
			role = "assistant",
			text = reply,
			model = "Opus",
			at = "Sep 8, 1:52 PM",
			copy = reply,
			streaming = true,
			blocks = {
				{ id = "g:n1", kind = "tools", summary = "Read 1 file · edited 1", live = true, tools = {
					{ id = "n1", kind = "read", verb = "Read", target = "lexer.rs", path = "/work/atlas/src/lexer.rs" },
					{ id = "n2", kind = "edit", verb = "Edited", target = "notes.md", path = "docs/notes.md", added = 1, removed = 0 },
				} },
				{ id = "t", kind = "text", text = reply },
			},
		}
	end,
}
-- The turn over (what a reply's inline code waits for): the last message
-- no longer streams.
ui.command {
	id = "nav_end",
	title = "The reply's turn is over",
	run = function()
		local n = store.messages:len()
		if n > 0 then
			store.messages:set_key({ n, "streaming" }, false)
		end
	end,
}
-- A file appearing in the folder, as the engine's frames say it: what the
-- host finds for `Cargo.toml` changes, and the folder has a new frame
-- (`files.events`, as the Files pane's watch brings it).
ui.command {
	id = "cargo_appears",
	title = "Cargo.toml is made in the folder",
	run = function()
		CODE_RESOLVED["Cargo.toml"] = { kind = "workspace_file", path = "Cargo.toml", how = "literal" }
		local events = (require :: any)("@app/screens/files/api").events
		local now = table.clone(events:peek())
		now["here:/work/atlas"] = (now["here:/work/atlas"] or 0) + 1
		events:set(now)
	end,
}
-- The resolution cache filled past its cap (screens/chat/links/cache): what
-- it holds after, and whether the first and the last put are still there.
local cache_held = ui.state("cache_held", "")
ui.command {
	id = "cache_fill",
	title = "The links cache gets 3000 words",
	run = function()
		local Cache = (require :: any)("@app/screens/chat/links/cache")
		local ctx = { owner = "s2", root = "/work/atlas", base_dir = "/work/atlas", doc = "chat" }
		Cache.clear()
		for i = 1, 3000 do
			Cache.put(ctx, `a{i}.rs`, "code", { kind = "not_link" })
		end
		local first, last = Cache.get(ctx, "a1.rs", "code") ~= nil, Cache.get(ctx, "a3000.rs", "code") ~= nil
		local size = Cache.size()
		Cache.clear("/work/atlas")
		cache_held:set(`{size}|{first}|{last}|{Cache.size()}`)
	end,
}
-- (And the file gone again.)
ui.command {
	id = "cargo_goes",
	title = "Cargo.toml is removed from the folder",
	run = function()
		CODE_RESOLVED["Cargo.toml"] = { kind = "missing" }
		local events = (require :: any)("@app/screens/files/api").events
		local now = table.clone(events:peek())
		now["here:/work/atlas"] = (now["here:/work/atlas"] or 0) + 1
		events:set(now)
	end,
}
-- A finished reply of text, a tool and text again, each text with code: one
-- reply, two Markdown texts asking about theirs.
ui.command {
	id = "code_blocks_turn",
	title = "A finished turn of two texts and a tool, each with inline code",
	run = function()
		local s = table.clone(store.session:peek() or {})
		s.cwd = "/work/atlas"
		store.session:set(s)
		local first = "First `src/parse.rs:12` and `self.state`."
		local second = "Then `Cargo.toml` and `Node.js`, and `src/parse.rs:12` again."
		store.messages:push {
			id = "cb1",
			role = "assistant",
			text = first .. "\n\n" .. second,
			model = "Opus",
			at = "Sep 8, 1:55 PM",
			copy = first .. "\n\n" .. second,
			blocks = {
				{ id = "t1", kind = "text", text = first },
				{ id = "g:c1", kind = "tools", summary = "Read 1 file", tools = {
					{ id = "c1", kind = "read", verb = "Read", target = "lexer.rs", path = "/work/atlas/src/lexer.rs" },
				} },
				{ id = "t2", kind = "text", text = second },
			},
		}
	end,
}
-- A reply (its turn over) with code, and links whose labels say a path or
-- say words.
ui.command {
	id = "code_turn",
	title = "A finished turn with inline code and labelled file links",
	run = function()
		local s = table.clone(store.session:peek() or {})
		s.cwd = "/work/atlas"
		store.session:set(s)
		local reply = "Code: `src/parse.rs:12`, `Cargo.toml`, `self.state`, `Node.js`.\n\n"
			.. "[src/parse.rs:12](src/parse.rs#L12) says its path.\n\n"
			.. "[the parser's way](src/parse.rs) says words.\n\n"
			.. "[parse.rs](src/parse.rs:3) says its file's name.\n\n"
			.. "[other.rs](src/parse.rs) says another's."
		store.messages:push {
			id = "cd1",
			role = "assistant",
			text = reply,
			model = "Opus",
			at = "Sep 8, 1:54 PM",
			copy = reply,
			blocks = { { id = "t", kind = "text", text = reply } },
		}
	end,
}
local route_session = ui.state("route_session", "")
ui.effect(function()
	local s = route.session:get()
	route_session:set(if s and s.id then s.id else "")
end)
local function invoke(kind: string, name: string): string
	local json = `\{"kind":"{kind}","name":"{name}"\}`
	return "zeron-invoke:" .. (string.gsub(json, ".", function(c: string): string
		return string.format("%02x", string.byte(c))
	end))
end
ui.command {
	id = "chip_turn",
	title = "A turn with chips",
	run = function()
		local s = table.clone(store.session:peek() or {})
		s.cwd = "/work/atlas"
		s.harness = "claude-code"
		store.session:set(s)
		local skill, command = invoke("skill", "frontend-design"), invoke("command", "review")
		store.messages:push {
			id = "cu1",
			role = "user",
			text = `[AGENTS.md](zeron-file:AGENTS.md) first\n\n[Long chat](zeron-chat:s1) then\n\n[$frontend-design]({skill}) and\n\n[/review]({command}) last`,
			at = "Sep 8, 1:52 PM",
		}
		local reply = `[AGENTS.md](AGENTS.md) came through\n\n[Long chat](zeron-chat:s1) too\n\n[$frontend-design]({skill}) as well\n\n[the docs](https://example.com/) stay a link\n\n[the review skill](/Users/me/.agents/skills/code-review/SKILL.md) is one\n\n[that skill](/Users/me/.agents/skills/not-listed/SKILL.md) is not\n\n[hosts](/etc/hosts.conf) is outside`
		store.messages:push {
			id = "ca1",
			role = "assistant",
			text = reply,
			model = "Opus",
			at = "Sep 8, 1:52 PM",
			copy = reply,
			blocks = { { id = "t", kind = "text", text = reply } },
		}
	end,
}
ui.command {
	id = "attachment_turn",
	title = "A prompt naming what it carries",
	run = function()
		store.messages:push {
			id = "au1",
			role = "user",
			text = "Look at (attachment: zgx.png) not (attachment: gone.png)",
			attachments = { { kind = "image", name = "zgx.png", src = "assets/favicons/zgx.png" } },
			at = "Sep 8, 1:54 PM",
		}
		store.messages:push {
			id = "au2",
			role = "user",
			text = "Also Look at (attachment: zgx.png) here",
			at = "Sep 8, 1:55 PM",
		}
	end,
}
ui.command {
	id = "attach_odd",
	title = "Attach pictures and files with odd names",
	run = function()
		require("@app/screens/chat/shared").attach_files({
			{ name = "Screenshot 2026-11-07 at 1.10.14\u{202F}PM.png", path = "assets/favicons/zgx.png" },
			{ name = "notes (draft) [v2] \u{1F4DD}.md", path = "README.md" },
			{ name = "see (attachment: other).txt", path = "README.md" },
			{ name = string.rep("a-very-long-name-", 8) .. "end.txt", path = "README.md" },
			{ name = "same.txt", path = "README.md" },
			{ name = "same.txt", path = "README.md" },
		})
	end,
}
ui.command {
	id = "mention_turn",
	title = "A prompt mentioning what it carries, read back",
	run = function()
		store.messages:push {
			id = "mu1",
			role = "user",
			text = "Look at [Image 1](zeron-image:1) and [notes \\[v2\\].md](zeron-attachment:2)",
			attachments = {
				{ kind = "image", name = "92a7aa9f-Image_1.png", src = "assets/favicons/zgx.png" },
				{ kind = "file", name = "1b2c3d4e-notes__v2_.md" },
			},
			at = "Sep 8, 1:56 PM",
		}
	end,
}
local SCRIPT = table.concat({
	"echo '--- extension-ish in main'; git grep -n 'extension' -- '*.rs' | head -20",
	"echo '--- plugin dirs'; ls -d crates/*plugin* apps/*/plugins 2>/dev/null",
	"echo '--- branches'; git branch -a | grep -i plugin",
	"echo '--- PRs'; gh pr list --search plugin --state all --limit 10",
	"echo '--- issues'; gh issue list --search plugin --state all --limit 10",
}, "\n")
ui.command {
	id = "script_turn",
	title = "A live turn that ran a five-line command",
	run = function()
		local one = string.gsub(SCRIPT, "%s+", " ")
		store.messages:push {
			id = "st1",
			role = "assistant",
			text = "",
			model = "Opus",
			streaming = true,
			started = ui.now() / 1000,
			blocks = {
				{ id = "g:st", kind = "tools", summary = "Thought process · ran 1 command · called 1 tool", live = true, tools = {
					{ id = "st-x", kind = "exec", verb = "Ran", target = one, call = SCRIPT },
					{ id = "st-t", kind = "exec", verb = "Used", target = "ToolSearch" },
					{ id = "st-r", kind = "thought", verb = "Thought" },
				} },
			},
		}
	end,
}
ui.command {
	id = "script_turn_raw",
	title = "A live turn whose command's line has its newlines",
	run = function()
		store.messages:push {
			id = "st2",
			role = "assistant",
			text = "",
			model = "Opus",
			streaming = true,
			started = ui.now() / 1000,
			blocks = {
				{ id = "g:st2", kind = "tools", summary = "Thought process · ran 1 command · called 1 tool", live = true, tools = {
					{ id = "st2-x", kind = "exec", verb = "Ran", target = SCRIPT },
					{ id = "st2-t", kind = "exec", verb = "Used", target = "ToolSearch" },
					{ id = "st2-r", kind = "thought", verb = "Thought" },
				} },
			},
		}
	end,
}
ui.command {
	id = "find_open",
	title = "Find in the chat",
	run = function()
		require("@app/screens/chat/find").open()
	end,
}
ui.command {
	id = "thinking_turn",
	title = "A live turn, thinking",
	run = function()
		store.messages:push {
			id = "th1",
			role = "assistant",
			text = "",
			model = "Opus",
			streaming = true,
			started = ui.now() / 1000,
			blocks = {
				{ id = "g:th", kind = "tools", summary = "Thought process", live = true, tools = {
					{ id = "th-r", kind = "thought", verb = "Thought process", call = "Weighing the parser first.", prose = true, live = true },
				} },
			},
		}
	end,
}
ui.command {
	id = "thought_grows",
	title = "The thought grows past the fold",
	run = function()
		local n = store.messages:len()
		store.messages:set_key(
			{ n, "blocks", 1, "tools", 1, "call" },
			"Weighing the parser first.\n\n**The parser**\n\nIt reads the whole file on every keystroke, and the file is the transcript, so the cost grows with the chat. A cursor into the last block would read only what changed, which is what the host already keeps.\n\n**The host**\n\nIt sends each block whole as it grows, so the parser's input is the bottleneck twice over. The last line is the freshest thought."
		)
	end,
}
ui.command {
	id = "thought_streams",
	title = "More of the thought arrives",
	run = function()
		store.draft:set { id = "th1", text = "", thought = "th-r", thought_text = "Weighing the parser first. Then the host." }
	end,
}
ui.command {
	id = "thought_written",
	title = "The thought is written",
	run = function()
		local n = store.messages:len()
		store.messages:set_key({ n, "blocks", 1, "tools", 1, "call" }, "Weighing the parser first. Then the host.")
		store.messages:set_key({ n, "blocks", 1, "tools", 1, "live" }, false)
		store.messages:set_key({ n, "blocks", 1, "live" }, false)
		store.draft:set { id = "", text = "" }
	end,
}
ui.command {
	id = "thought_settles",
	title = "The thought settles",
	run = function()
		local n = store.messages:len()
		store.messages:set_key({ n, "blocks", 1, "tools", 1, "live" }, false)
		store.messages:set_key({ n, "blocks", 1, "live" }, false)
	end,
}
ui.command {
	id = "bare_reply_text",
	title = "Its text arrives",
	run = function()
		local n = store.messages:len()
		store.messages:set_key({ n, "blocks" }, { { id = "t", kind = "text", text = "The moon knocked. I opened the window. It came home." } })
		store.messages:set_key({ n, "text" }, "The moon knocked. I opened the window. It came home.")
	end,
}
ui.command {
	id = "bare_reply_done",
	title = "It is done",
	run = function()
		local n = store.messages:len()
		store.messages:set_key({ n, "streaming" }, false)
		store.messages:set_key({ n, "at" }, "Sep 8, 2:00 PM")
		store.messages:set_key({ n, "copy" }, "The moon knocked. I opened the window. It came home.")
	end,
}
ui.command {
	id = "mention_s9",
	title = "Mention s9",
	run = function()
		require("@app/screens/chat/shared").mention_chat("s9")
	end,
}
ui.command {
	id = "mention_s1",
	title = "Mention s1",
	run = function()
		require("@app/screens/chat/shared").mention_chat("s1")
	end,
}
for _, id in { "s1", "s2", "s3", "s4", "s5", "s6", "s7", "s8", "s9" } do
	ui.command {
		id = `go_{id}`,
		title = `Open {id}`,
		run = function()
			route.open_session(id)
		end,
	}
end
ui.command {
	id = "go_new",
	title = "New chat",
	run = function()
		route.new_chat()
	end,
}
ui.command {
	id = "go_new_by_hand",
	title = "New chat, by hand",
	run = function()
		route.new_chat("atlas")
	end,
}
ui.command {
	id = "go_home",
	title = "A new chat",
	run = function()
		route.new_chat("atlas")
	end,
}

ui.command {
	id = "catalog_grows",
	title = "Another agent arrives",
	run = function()
		local c = store.catalog:peek()
		local harnesses: { any } = table.clone(c.harnesses)
		local models: { any } = table.clone(c.models)
		table.insert(harnesses, { id = "codex", label = "Codex", mark = "openai" })
		table.insert(models, { value = "gpt", label = "GPT-5.5", harness = "codex", efforts = EFFORT, effort = "medium" })
		store.catalog:set { state = "ready", harnesses = harnesses, models = models }
	end,
}
ui.command {
	id = "catalog_registry",
	title = "Factory Droid arrives",
	run = function()
		local c = store.catalog:peek()
		local harnesses: { any } = table.clone(c.harnesses)
		local models: { any } = table.clone(c.models)
		table.insert(harnesses, { id = "acp.factory-droid", label = "Factory Droid", mark = "acp.factory-droid" })
		table.insert(models, { value = "droid", label = "Droid Auto", harness = "acp.factory-droid", efforts = EFFORT, effort = "medium" })
		store.catalog:set { state = "ready", harnesses = harnesses, models = models }
	end,
}
ui.command {
	id = "catalog_empty",
	title = "No agents",
	run = function()
		store.catalog:set { state = "ready", harnesses = {}, models = {} }
	end,
}
ui.command {
	id = "catalog_of_box",
	title = "The box's catalog comes",
	run = function()
		local c = table.clone(store.catalog:peek()) :: any
		c.device = "box"
		store.catalog:set(c)
	end,
}
ui.command {
	id = "catalog_box_looking",
	title = "The box doesn't answer",
	run = function()
		store.catalog:set { state = "looking", complete = false, device = "box", harnesses = {}, models = {} }
	end,
}
ui.command {
	id = "catalog_box_settled",
	title = "The box's look settles unanswered",
	run = function()
		store.catalog:set { state = "ready", complete = true, device = "box", harnesses = {}, models = {} }
	end,
}
ui.command {
	id = "session_names_no_model",
	title = "The open session names no model",
	run = function()
		local s = store.session:peek()
		if s and s.id then
			local next = table.clone(META[s.id] or {}) :: any
			next.id = s.id
			next.state = "ready"
			next.harness = "claude-code"
			next.model = nil
			next.effort = nil
			next.model_label = "Its own model"
			META[s.id] = next
			store.session:set(next)
		end
	end,
}
ui.command {
	id = "catalog_complete_without_opus",
	title = "The catalog is complete, without Opus",
	run = function()
		local c = store.catalog:peek()
		local models: { any } = {}
		for _, m in c.models do
			if m.value ~= "opus" then
				table.insert(models, m)
			end
		end
		store.catalog:set({ state = "ready", complete = true, harnesses = c.harnesses, models = models } :: any)
	end,
}
ui.command {
	id = "catalog_marks_fusion_default",
	title = "The catalog marks Fusion its agent's default",
	run = function()
		local c = store.catalog:peek()
		local models: { any } = {}
		for _, m in c.models do
			local row = table.clone(m) :: any
			row.default = if m.value == "fusion" then true else nil
			table.insert(models, row)
		end
		store.catalog:set({ state = "ready", complete = (c :: any).complete, harnesses = c.harnesses, models = models } :: any)
	end,
}
ui.command {
	id = "catalog_complete_without_opus_marks_fusion",
	title = "The catalog is complete, without Opus, Fusion its default",
	run = function()
		local c = store.catalog:peek()
		local models: { any } = {}
		for _, m in c.models do
			if m.value ~= "opus" then
				local row = table.clone(m) :: any
				row.default = if m.value == "fusion" then true else nil
				table.insert(models, row)
			end
		end
		store.catalog:set({ state = "ready", complete = true, harnesses = c.harnesses, models = models } :: any)
	end,
}
ui.command {
	id = "session_model_elsewhere",
	title = "The open session runs a model the catalog doesn't list",
	run = function()
		local s = store.session:peek()
		if s and s.id then
			publish(s.id, { model = "pi/kimi-k3", model_label = "Kimi K3" })
		end
	end,
}

ui.command {
	id = "insert_words",
	title = "Insert words into the composer",
	run = function()
		store.insert("src/chat.rs")
	end,
}

local remade = ui.state("remade", 0)
ui.command {
	id = "remake_session",
	title = "Make the session page again",
	run = function()
		remade:add(1)
	end,
}

return ui.overlay {
	w_full = true,
	h_full = true,
	ui.column {
		w_full = true,
		h_full = true,
		pt = ui.raw(38, "the title bar's height"),
		ui.presence(function(): string
			return `{route.current:get().name}:{remade:get()}`
		end, function(key: string): Node
			local name = string.match(key, "^(%a+)")
			if name == "session" then
				return chat.Session()
			end
			return chat.Home()
		end, { w_full = true, grow = 1, min_h = 0 }),
	},
	chat.Composer(),
	require("@ds/menu_at").Host {},
	ds.toast.Host {},
	ui.row {
		absolute = true,
		left = ui.raw(80, "past the traffic lights"),
		top = ui.raw(6, "in the title bar's strip"),
		gap = "$space.2",
		ui.div {
			id = "fixture-drag-files",
			w = 24,
			h = 24,
			bg = "$hover",
			on_drag = function(): any
				return { tree_files = { 1 }, paths = { "src/lib.rs" }, root = "/tmp/atlas" }
			end,
		},
		ui.div {
			id = "fixture-drag-section",
			w = 24,
			h = 24,
			bg = "$hover",
			on_drag = function(): any
				return { section = "later" }
			end,
		},
	},
}
