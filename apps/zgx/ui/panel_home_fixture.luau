ui.theme.strict("warn")
local ds = require("@ds")
ds.setup()
local _stub = require("@app/files_stub")
local sessions = require("@account/sessions")
local store = require("@app/screens/chat/store")
local route = require("@app/screens/shell/route")
require("@app/screens/shell/activity").on:set(false)
require("@app/screens/shell/sidebar").options.organize:set({})
local lanes = require("@app/screens/chat/lanes")

local said = ui.state("calls", "")
local function note(what: string)
	said:set(if said:peek() == "" then what else `{said:peek()},{what}`)
end

local function settled(ok: boolean, value: any): any
	return {
		after = function(_self: any, done: ((any) -> ())?, failed: ((any) -> ())?)
			ui.after(0, function()
				if ok and done then
					done(value)
				elseif not ok and failed then
					failed(value)
				end
			end)
		end,
	}
end

for _, scheme in { "light", "dark" } do
	ui.command {
		id = `fixture.{scheme}`,
		title = `Fixture: {scheme}`,
		menu = "Fixture",
		run = function()
			ui.theme.follow_system(false)
			ui.theme.current:set(`zeron-{scheme}`)
		end,
	}
end

local NOW = os.time()
local children = {
	{ id = "side-a", parent = "chat-1", title = "Why does the sync test flake?", device = "d", status = "working", updated = NOW - 60, created = NOW - 120, agent = "claude" },
	{ id = "side-b", parent = "chat-1", title = "Draft the release notes", device = "d", updated = NOW - 1800, created = NOW - 1900, agent = "openai" },
}
local online = true
local box_project = false
local tears_down = true
local worktree_mate = false
local where = "/proj"
local created = NOW - 3600
local extra_devices: { any } = {}
local function publish()
	local devs = {
		{ id = "d", name = "work-laptop", platform = "macos", here = true, online = true, worktree_teardown = tears_down },
		{ id = "box", name = "devbox", platform = "linux", here = false, online = online },
	}
	for _, dev in extra_devices do
		table.insert(devs, dev)
	end
	local chats: { any } = {
		{ id = "chat-1", title = "Parent", project = "p1", device = "d", branch = "zeron/panel-home", cwd = where, status = "idle", updated = NOW, created = created, side_chats = #children },
		{ id = "chat-2", title = "On the devbox", device = "box", branch = "main", cwd = "/srv", updated = NOW, created = NOW - 3600 },
	}
	if worktree_mate then
		table.insert(chats, { id = "chat-3", title = "In the same worktree", project = "p1", device = "d", branch = "zeron/panel-home", cwd = "/proj", updated = NOW, created = NOW - 3600 })
	end
	sessions.now:set({
		state = "ready",
		here = "d",
		devices = devs,
		projects = if box_project
			then {
				{ id = "p1", name = "comet-native", device = "d", path = "/Users/me/comet-native", git = true },
				{ id = "p2", name = "comet-native", device = "box", path = "/srv/comet-native", git = true },
			}
			else { { id = "p1", name = "comet-native", device = "d", path = "/Users/me/comet-native", git = true } },
		chats = chats,
		archived = {},
		children = { ["chat-1"] = table.clone(children) },
		places = { pinned = {}, sections = {} },
		places_ready = true,
	} :: any)
end
publish()

local subs = {
	{ id = "t1", kind = "agent", verb = "Ran a subagent", subagent = { ref = "chat-1--sub--1", title = "scan the repo", status = "running" } },
	{ id = "t2", kind = "agent", verb = "Ran a subagent", subagent = { ref = "chat-1--sub--2", title = "read the docs", status = "done" } },
}
local function publish_messages()
	store.messages:set({
		{ id = "m1", role = "user", text = "Scan it" },
		{ id = "m2", role = "assistant", text = "", started = NOW - 300, tools = table.clone(subs) },
	} :: any)
end
store.session:set({ id = "chat-1", state = "ready", title = "Parent" } :: any)
publish_messages()

local stub_sessions = sessions :: any
stub_sessions.create = function(req: any): any
	note(`create:{req.parent}:{req.id}`)
	if req.project or req.device or req.no_project then
		note(`place:{req.id}:{req.project or ""}:{req.device or ""}`)
	end
	return settled(true, req.id)
end
stub_sessions.fork = function(source: string, _parent: string?, id: string?): any
	note(`fork:{source}:{id}`)
	return settled(true, id)
end
local stub_store = store :: any
stub_store.send = function(req: any): any
	note(`send:{req.session}:{req.text}`)
	return settled(true, nil)
end
local stub_lanes = lanes :: any
stub_lanes.watch = function(slot: string, id: string?, frozen: boolean?, _chat: string?)
	note(`watch:{id or "none"}{if frozen then ":frozen" else ""}`)
	if id then
		lanes.view(slot).messages:set({ { id = `{id}-m`, role = "assistant", text = `This is {id}` } })
	end
end

local home_api = require("@app/screens/panel/home_api") :: any
local actions_fail = false
local snapshot = {
	actions = { { id = "a1", name = "Dev server", command = "npm run dev", icon = "play", setup = false } },
	importable = { { name = "Tests", command = "cargo test", icon = "test", setup = false } },
}
home_api.actions = function(space: string, device: string?): any
	note(`actions:{space}:{device or ""}`)
	if actions_fail then
		return settled(false, { message = "The engine couldn't read zeron.json" })
	end
	return settled(true, table.clone(snapshot))
end
home_api.save_action = function(space: string, _device: string?, draft: any): any
	note(`save:{space}:{draft.id or "new"}:{draft.name}:{draft.command}:{draft.icon}:{tostring(draft.setup)}:{tostring(draft.teardown)}`)
	local next_actions = {}
	local found = false
	for _, a in snapshot.actions do
		if draft.id and a.id == draft.id then
			table.insert(next_actions, { id = a.id, name = draft.name, command = draft.command, icon = draft.icon, setup = draft.setup, teardown = draft.teardown })
			found = true
		else
			table.insert(next_actions, a)
		end
	end
	if not found then
		table.insert(next_actions, { id = `a{#next_actions + 1}`, name = draft.name, command = draft.command, icon = draft.icon, setup = draft.setup, teardown = draft.teardown })
	end
	snapshot = { actions = next_actions, importable = snapshot.importable }
	return settled(true, table.clone(snapshot))
end
home_api.delete_action = function(space: string, _device: string?, id: string): any
	note(`delete:{space}:{id}`)
	local next_actions = {}
	for _, a in snapshot.actions do
		if a.id ~= id then
			table.insert(next_actions, a)
		end
	end
	snapshot = { actions = next_actions, importable = snapshot.importable }
	return settled(true, table.clone(snapshot))
end
local teardown_fails = false
local delete_refused = false
local delete_waits = false
local finish_delete: (() -> ())? = nil
home_api.delete_worktree = function(at: any, skip: boolean): any
	note(`delete_worktree:{at.space}:{at.device}:{at.repo}:{at.worktree}:{tostring(skip)}`)
	if delete_waits then
		return {
			after = function(_self: any, done: (any) -> ())
				finish_delete = function()
					done({ ok = true })
				end
			end,
		}
	elseif delete_refused then
		return settled(false, { message = "A session is still working in this worktree. Stop it first." })
	elseif teardown_fails and not skip then
		return settled(true, {
			ok = false,
			failure = { name = "Stop services", reason = "exit", code = 1, output = "$ docker compose down --volumes\n Container panel-home-db-1  Stopping\nError response from daemon: cannot stop container: permission denied\n" },
		})
	end
	return settled(true, { ok = true })
end
ui.command { id = "teardown_action", title = "A teardown action", run = function()
	table.insert(snapshot.actions, { id = "a9", name = "Stop services", command = "docker compose down --volumes", icon = "configure", setup = false, teardown = true } :: any)
end }
ui.command { id = "teardown_fails", title = "The teardown fails", run = function()
	teardown_fails = true
end }
ui.command { id = "delete_refused", title = "The deletion is refused", run = function()
	delete_refused = true
end }
ui.command { id = "delete_waits", title = "The deletion takes its time", run = function()
	delete_waits = true
end }
ui.command { id = "delete_finishes", title = "The deletion finishes", run = function()
	if finish_delete then
		finish_delete()
	end
end }
ui.command { id = "worktree_mate", title = "Another session in the worktree", run = function()
	worktree_mate = true
	publish()
end }
ui.command { id = "own_folder", title = "The session in the project's own folder", run = function()
	where = "/Users/me/comet-native"
	publish()
end }
ui.command { id = "same_path_again", title = "A later session in a new worktree at the same path", run = function()
	created = os.time() + 60
	publish()
end }
ui.command { id = "older_engine", title = "An engine from before teardown", run = function()
	tears_down = false
	publish()
end }
home_api.run_action = function(space: string, chat: string, device: string?, id: string): any
	note(`run:{space}:{chat}:{device or ""}:{id}`)
	return settled(true, "term-action")
end

local tapi = require("@app/screens/panel/terminal_api") :: any
tapi.start = function(_target: any): any
	note("term:open")
	return settled(true, { command = "bridge new", claim = "claim-1" })
end
tapi.claimed = function(_claim: string): any
	return settled(true, "term-new")
end
tapi.command = function(id: string, _device: string?): any
	note(`term:attach:{id}`)
	return settled(true, `bridge {id}`)
end
tapi.status = function(): any
	return settled(true, { busy = false, exited = false })
end
tapi.close = function(id: string): any
	note(`term:close:{id}`)
	return settled(true, nil)
end
local terms: { [string]: any } = {}
tapi.term = function(key: string, options: any?): any
	if not terms[key] and options then
		terms[key] = { command = options.command, close = function() end }
	end
	return terms[key]
end
tapi.view = function(props: any): Node
	return ui.column {
		id = "stub-terminal",
		grow = 1,
		ui.text { `terminal {if props.term then props.term.command else ""}`, literal = true },
	}
end

local Panel = require("@app/screens/panel")
local open_plugin_tab = Panel.open_plugin_tab
Panel.open_plugin_tab = function(session: any, tab: any)
	local d = tab.data or {}
	note(`plugin_tab:{tab.plugin}:{tab.kind}:{d.view or ""}:{d.scope or ""}`)
	open_plugin_tab(session, tab)
end

ui.command { id = "many", title = "Many lanes", run = function()
	for i = 1, 300 do
		table.insert(children, { id = `side-{i}`, parent = "chat-1", title = `Side chat {i}`, device = "d", status = if i == 250 then "input" else nil, updated = NOW - 3000 - i, created = NOW - 9000 })
	end
	publish()
	for i = 3, 202 do
		table.insert(subs, { id = `t{i}`, kind = "agent", verb = "Ran a subagent", subagent = { ref = `chat-1--sub--{i}`, title = `Subagent {i}`, status = "done" } })
	end
	publish_messages()
end }
local finishes = 0
ui.command { id = "side_done", title = "Draft the release notes finishes", run = function()
	finishes += 1
	for _, c in children do
		if c.id == "side-b" then
			c.status = "done"
			c.updated = os.time() - 5 + (finishes - 1) * 10
		end
	end
	publish()
end }
ui.command { id = "side_elsewhere", title = "A side chat on the devbox", run = function()
	table.insert(children, { id = "side-box", parent = "chat-1", title = "Try it on the devbox", device = "box", updated = NOW - 10, created = NOW - 20, agent = "claude" })
	publish()
end }
ui.command { id = "side_cloud", title = "Side chats on Cloud sandboxes", run = function()
	table.insert(extra_devices, { id = "cloud-1", name = "Cloud session", platform = "cloud", here = false, online = true, cloud = true })
	table.insert(extra_devices, { id = "cloud-2", name = "Cloud session", platform = "cloud", here = false, online = false, cloud = true })
	table.insert(children, { id = "side-c1", parent = "chat-1", title = "Cloud run one", device = "cloud-1", updated = NOW - 5, created = NOW - 15, agent = "claude" })
	table.insert(children, { id = "side-c2", parent = "chat-1", title = "Cloud run two", device = "cloud-2", updated = NOW - 12, created = NOW - 22, agent = "claude" })
	table.insert(children, { id = "side-c3", parent = "chat-1", title = "Cloud run archived sandbox", device = "cloud-gone", updated = NOW - 18, created = NOW - 28, agent = "claude" })
	publish()
end }
ui.command { id = "box_project", title = "The project on the devbox too", run = function()
	box_project = true
	publish()
end }
ui.command { id = "lanes_at_work", title = "Lanes at work further down", run = function()
	table.insert(children, { id = "side-old", parent = "chat-1", title = "Long-running refactor", device = "d", status = "working", updated = NOW - 7200, created = NOW - 7300, agent = "claude" })
	publish()
	table.insert(subs, { id = "t3", kind = "agent", verb = "Ran a subagent", subagent = { ref = "chat-1--sub--3", title = "watch the build", status = "running" } })
	publish_messages()
end }
local menu_of = ui.state("test_menu_of", "")
local menu_labels = ui.state("test_menu_labels", "")
local function labels(entries: { any }?): string
	local out = {}
	for _, e in entries or {} do
		table.insert(out, if e.separator then "---" elseif e.heading then `#{e.heading}` else e.label)
	end
	return table.concat(out, ",")
end
ui.command { id = "session_menu", title = "Session menu", run = function()
	local sidebar: any = require("@app/screens/shell/sidebar")
	menu_labels:set(labels(sidebar.session_menu(menu_of:peek())))
end }
ui.command { id = "subagent_menu", title = "Subagent menu", run = function()
	local entries = require("@app/screens/panel/home").subagent_menu(function()
		lanes.open_subagent("chat-1", { ref = "chat-1--sub--1", title = "scan the repo", status = "running" })
	end)
	menu_labels:set(labels(entries))
	entries[1].on_select()
end }
local stub_browser = require("@app/screens/panel/browser_api") :: any
do
	local said = ui.shared("chat.subagents", {} :: { any })
	ui.effect(function()
		said:set(require("@app/screens/chat/lanes").subagents_of(require("@app/screens/chat/store").messages:get()))
	end)
end
stub_browser.open_externally = function(url: string)
	note(`external:{url}`)
end
local port_pick = ui.state("test_menu_pick", "")
local function port_entries(): { any }
	return require("@app/screens/panel/home").port_menu("http://web.proj.localhost:7400", function()
		note("port_open")
	end)
end
ui.command { id = "port_menu", title = "Port menu", run = function()
	menu_labels:set(labels(port_entries()))
end }
ui.command { id = "port_menu_pick", title = "Port menu pick", run = function()
	for _, e in port_entries() do
		if e.label == port_pick:peek() then
			e.on_select()
		end
	end
end }
ui.command { id = "away", title = "Device away", run = function()
	online = false
	publish()
end }
ui.command { id = "actions_fail", title = "Actions fail", run = function()
	actions_fail = true
end }
ui.command { id = "actions_ok", title = "Actions work", run = function()
	actions_fail = false
end }

route.open_session("chat-1")

local session = ui.state("test_home_session", { id = "chat-1", cwd = "/proj" } :: any)
local generation = ui.state("test_home_generation", 1)

return ui.column {
	w_full = true,
	h_full = true,
	bg = "$zeron.window",
	on_focus = function()
		Panel.focus_moved()
	end,
	on_key = function(e): boolean
		return Panel.home_key(e)
	end,
	ui.row {
		w_full = true,
		grow = 1,
		min_h = 0,
		ui.column {
			w = 260,
			p = "$space.3",
			gap = "$space.2",
			ui.button { id = "outside", label = "Outside", h = 28, w_full = true, ui.text { "Outside" } },
			ds.TextField { value = ui.state("test_home_draft", ""), name = "Message", w_full = true },
		},
		ui.presence(function(): string
			return tostring(generation:get())
		end, function(): Node
			return Panel.Panel {
				session = session,
				project = { id = "p1", path = "/proj", name = "comet-native" },
				grow = 1,
				h_full = true,
			}
		end, { grow = 1, h_full = true, min_h = 0 }),
	},
}
