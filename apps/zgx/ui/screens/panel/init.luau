-- The session page's right panel: tabs, as Zeron's right panel has them (crates/ui/src/shell.rs `render_right_tab_strip`, surface_chrome.rs), each tab a file view

local ds = require("@ds")
local control = require("@ds/control")
local token = require("@ds/token")
local motion = require("@ds/motion")
local TabStrip = require("@ds/tab_strip")
local Icon = require("@ds/icon")
local FileIcon = require("@ds/file_icons")
local FadeText = require("@ds/fade_text")
local Dock = require("@app/screens/chat/dock")
local ContextMenu = require("@ds/context_menu")
local IconButton = require("@ds/icon_button").IconButton

local state = require("@app/screens/panel/state")
require("@app/screens/panel/lanes_seen")
local Files = require("@app/screens/files")
local HostFile = require("@app/screens/panel/host_file")
local FilePaths = require("@app/screens/files/paths")
local shell_view: any = nil
do
	local ok, found = pcall(function()
		return (require :: any)("@app/screens/shell/view")
	end)
	if ok then
		shell_view = found
	end
end

type TerminalModule = {
	title: (tab: state.Tab) -> string?,
	closing: (tab: state.Tab, done: (busy: boolean) -> ()) -> (),
	close: (tab: state.Tab) -> (),
	Terminal: (props: { key: string, tab: string, project: any?, session: any? }) -> Node,
}
local Terminal: TerminalModule? = nil
do
	local ok, found = pcall(function(): TerminalModule
		return (require :: any)("@app/screens/panel/terminal")
	end)
	if ok then
		Terminal = found
	else
		print(`zeron-zgx: the panel's terminals didn't load: {found}`)
	end
end

type LaneModule = {
	Tab: (props: { tab: any }) -> Node,
	title: (tab: any) -> string,
	icon: (tab: any) -> string,
	tile: (tab: any) -> Node,
	state: (tab: any) -> string?,
	open_find: (tab: any) -> boolean,
	open_model: (tab: any) -> boolean,
}
local Lanes: LaneModule? = nil
local lanes_card: any = nil
do
	local ok, found = pcall(function(): LaneModule
		return (require :: any)("@app/screens/chat/lane_tab")
	end)
	if ok then
		Lanes = found
		lanes_card = (require :: any)("@app/screens/chat/lanes")
	else
		print(`zeron-zgx: the panel's side chats didn't load: {found}`)
	end
end

type BrowserModule = {
	title: (tab: state.Tab) -> string?,
	icon: (tab: state.Tab) -> string?,
	has_keyboard: (tab: state.Tab) -> boolean,
	open_find: (tab: state.Tab) -> (),
	close: (tab: state.Tab) -> (),
	Browser: (props: { key: string, tab: string, project: any?, session: any?, open_url: ((url: string) -> ())? }) -> Node,
}
local Browser: BrowserModule? = nil
do
	local ok, found = pcall(function(): BrowserModule
		return (require :: any)("@app/screens/panel/browser")
	end)
	if ok then
		Browser = found
	else
		print(`zeron-zgx: the panel's browser didn't load: {found}`)
	end
end

type HomeModule = { Page: (props: any) -> Node, key: (e: any) -> boolean }
local Home: HomeModule? = nil
do
	local ok, found = pcall(function(): HomeModule
		return (require :: any)("@app/screens/panel/home")
	end)
	if ok then
		Home = found
	else
		print(`zeron-zgx: the panel's home didn't load: {found}`)
	end
end

type Tab = state.Tab

local M = {}

function M.home_key(e: any): boolean
	return Home ~= nil and Home.key(e)
end

local strip_offset_now = ui.state("panel_strip_offset", 0)
local strip_offsets = ui.state("panel_strip_offsets", {} :: { [string]: number })

local focus_in: string? = nil
local claimed = false
local closer: ((id: string) -> ())? = nil
local shown_key: (() -> string?)? = nil
local is_shown: (() -> boolean)? = nil

local function terminal_focused(k: string): boolean
	local s = state.of(k)
	local tab = if s.active then state.find(k, s.active) else nil
	if not tab or tab.kind ~= "terminal" then
		return false
	end
	local ok, term = pcall(function(): any
		return (require :: any)("@app/screens/panel/terminal_api").term(tab.id)
	end)
	if not ok or not term then
		return false
	end
	local ok2, focused = pcall(function(): any
		return term.focused
	end)
	return ok2 and focused == true
end

function M.focus_moved()
	if not claimed then
		focus_in = nil
	end
	claimed = false
end

local pressed_in = false
function M.press_moved()
	if not pressed_in then
		focus_in = nil
	end
	pressed_in = false
end

local no_project_panel = false

local function route_key(): string?
	local ok, route = pcall(function(): any
		return (require :: any)("@app/screens/shell/route")
	end)
	if not ok or not route then
		return nil
	end
	local session = if route.session then route.session:peek() else nil
	local project = if route.project then route.project:peek() else nil
	local page = if route.page then route.page:peek() else nil
	local k = state.key(session, project, page)
	if k or not no_project_panel then
		return k
	end
	return if route.chat and route.chat:peek().name == "home" then state.NO_PROJECT else nil
end

local function panel_open(): boolean
	local files = if shell_view then shell_view.files else nil
	return files ~= nil and files:peek() == true
end

local function set_panel(on: boolean)
	local set_files = (if shell_view then shell_view.set_files else nil) :: ((boolean) -> ())?
	if set_files then
		set_files(on)
	end
end

local function toggle_kind(kind: state.Kind): boolean
	local k = route_key() or (if shown_key then shown_key() else nil)
	if not k then
		return false
	end
	local s = state.of(k)
	local active = if s.active then state.find(k, s.active) else nil
	if panel_open() and active and active.kind == kind then
		set_panel(false)
		return true
	end
	local first: string? = nil
	for _, t in s.tabs do
		if t.kind == kind then
			first = t.id
			break
		end
	end
	if first then
		state.activate(k, first)
	else
		state.open(k, kind)
	end
	set_panel(true)
	return true
end

local function show_kind(kind: state.Kind): boolean
	local k = route_key() or (if shown_key then shown_key() else nil)
	if not k then
		return false
	end
	local s = state.of(k)
	local active = if s.active then state.find(k, s.active) else nil
	if panel_open() and active and active.kind == kind then
		return true
	end
	return toggle_kind(kind)
end

function M.show_files(): boolean
	return show_kind("files")
end

function M.show_terminal(): boolean
	local k = route_key() or (if shown_key then shown_key() else nil)
	if not k then
		return false
	end
	state.open(k, "terminal")
	set_panel(true)
	return true
end

function M.toggle_files(): boolean
	return toggle_kind("files")
end

function M.toggle_terminal(): boolean
	return toggle_kind("terminal")
end

function M.step_tab(by: number): boolean
	local k = if shown_key then shown_key() else nil
	if not k or (focus_in ~= k and not terminal_focused(k)) then
		return false
	end
	local s = state.of(k)
	local n = #s.tabs
	if n == 0 then
		return false
	end
	local at = 0
	for i, t in s.tabs do
		if t.id == s.active then
			at = i
		end
	end
	local to = ((at - 1 + by) % n) + 1
	state.activate(k, s.tabs[to].id)
	return true
end

function M.find_in_browser(): boolean
	local k = if shown_key then shown_key() else nil
	if not k or not Browser then
		return false
	end
	local s = state.of(k)
	local tab = if s.active then state.find(k, s.active) else nil
	if not tab or tab.kind ~= "browser" then
		return false
	end
	if focus_in ~= k and not Browser.has_keyboard(tab) then
		return false
	end
	Browser.open_find(tab)
	return true
end

function M.find_in_lane(): boolean
	local k = if shown_key then shown_key() else nil
	if not k or not Lanes or focus_in ~= k then
		return false
	end
	local s = state.of(k)
	local tab = if s.active then state.find(k, s.active) else nil
	if not tab or (tab.kind ~= "side_chat" and tab.kind ~= "subagent") then
		return false
	end
	return Lanes.open_find(tab)
end

function M.model_in_lane(): boolean
	local k = if shown_key then shown_key() else nil
	if not k or not Lanes or focus_in ~= k then
		return false
	end
	local s = state.of(k)
	local tab = if s.active then state.find(k, s.active) else nil
	if not tab or tab.kind ~= "side_chat" then
		return false
	end
	return Lanes.open_model(tab)
end

function M.close_active_tab(): boolean
	local k = if shown_key then shown_key() else nil
	local close_tab = closer
	if not k or not close_tab or (is_shown and not is_shown()) then
		return false
	end
	local active = state.of(k).active
	if not active then
		return false
	end
	close_tab(active)
	return true
end

function M.close_focused_tab(): boolean
	local k = if shown_key then shown_key() else nil
	if not k or (focus_in ~= k and not terminal_focused(k)) then
		return false
	end
	return M.close_active_tab()
end

local CHIP_H = 28
local LABEL_MAX = 160
local SLOT = 20
local CHIP_INSET = (CHIP_H - SLOT) / 2
local BAND_H = Dock.head()
local STRIP_EDGE = (BAND_H - CHIP_H) / 2
local STRIP_START = ui.raw(STRIP_EDGE, "a strip's tabs as far in from the card's side as from its top")
local CARD_EDGE = 1
local STRIP_FADE = 36

local read = control.value :: (v: any) -> any
local base_name = require("@app/screens/files/paths").base_name
local SessionRow = require("@ds/session_row")

function M.tab_with_file(key: string, path: string, except: string?): string?
	for _, t in state.of(key).tabs do
		if t.kind == "files" and t.id ~= except then
			local shown = Files.tab_file(t.id)
			if (shown or t.path) == path then
				return t.id
			end
		end
	end
	return nil
end

function M.open_file(session: any, path: string, project: any?, at: any?)
	local k = state.key(session, project)
	if not k then
		return
	end
	local other = M.tab_with_file(k, path)
	local s = state.of(k)
	local active = if s.active then state.find(k, s.active) else nil
	local shown: string
	if other then
		state.activate(k, other)
		shown = other
	elseif active and active.kind == "files" and Files.show_in_tab(active.id, path) then
		shown = active.id
	else
		shown = state.open(k, "files", { path = path })
	end
	if at ~= nil and Files.show_line then
		Files.show_line(shown, path, at)
	end
	local set_files = (if shell_view then shell_view.set_files else nil) :: ((boolean) -> ())?
	if set_files then
		set_files(true)
	end
end

-- A file outside `owner`'s folder (`absolute`: its whole path, a real one:
-- never `~/…` or a relative one, which the caller has made whole; `device`:
-- the one it's on, nil for this Mac, as is this Mac's own id) in the owner
-- chat's panel, read-only: the `file` tab already showing it (the same path
-- on the same device), else a new one, and the panel open. `at` (`{ line,
-- column?, end_line? }`, or a number): its editor goes there once it shows,
-- the line washed.
function M.open_host_file(owner: string, absolute: string, device: string?, at: any?)
	local k = if type(owner) == "string" and type(absolute) == "string" and HostFile.whole(absolute) then state.key(owner, nil) else nil
	if not k then
		return
	end
	device = HostFile.device(device)
	local shown: string? = nil
	for _, t in state.of(k).tabs do
		if t.kind == "file" and t.path == absolute and HostFile.device(t.device) == device then
			shown = t.id
			break
		end
	end
	if shown then
		state.activate(k, shown)
	else
		shown = state.open(k, "file", { path = absolute, device = device })
	end
	if at ~= nil then
		HostFile.show_line(shown :: string, at)
	end
	local set_files = (if shell_view then shell_view.set_files else nil) :: ((boolean) -> ())?
	if set_files then
		set_files(true)
	end
end

-- The Files tab of panel `k` to show something in: the one in front, else the
-- first (brought to the front), else a new one.
local function files_tab(k: string): string
	local s = state.of(k)
	local active = if s.active then state.find(k, s.active) else nil
	if active and active.kind == "files" then
		return active.id
	end
	for _, t in s.tabs do
		if t.kind == "files" then
			state.activate(k, t.id)
			return t.id
		end
	end
	return state.open(k, "files")
end

-- Folder `path` (from the top of `owner`'s folder, as the tree's paths are)
-- shown in `owner`'s Files pane: the files tab in front, else the first,
-- else a new one, and the panel open. The tree places it (its folders read
-- as they open), selects it and scrolls to it, out over a file if the pane
-- is narrow; no file is opened, none replaced. The folder's own top (`""`,
-- `.`: a link to `../`) is the pane at its tree's top: shown, nothing placed.
function M.reveal_dir(owner: any, path: string, project: any?)
	local k = if type(path) == "string" then state.key(owner, project) else nil
	if not k then
		return
	end
	-- (A trailing `/`, as a folder is written, is not part of its path.)
	local dir = string.gsub(path, "/+$", "")
	if dir == "." then
		dir = ""
	end
	local shown = files_tab(k)
	if dir ~= "" then
		Files.show_dir(shown, dir)
	end
	local set_files = (if shell_view then shell_view.set_files else nil) :: ((boolean) -> ())?
	if set_files then
		set_files(true)
	end
end

-- `query` (a name) in the filter of `owner`'s Files pane: its tab in front,
-- the tree out to show what has the name, the panel open. The tree finds it
-- in folders not read yet, as a typed filter does.
function M.find_in_files(owner: any, query: string, project: any?)
	local k = if type(query) == "string" and query ~= "" then state.key(owner, project) else nil
	if not k then
		return
	end
	Files.show_filter(files_tab(k), query)
	local set_files = (if shell_view then shell_view.set_files else nil) :: ((boolean) -> ())?
	if set_files then
		set_files(true)
	end
end

function M.open_url(session: any, url: string?, project: any?, page: any?): boolean
	local k = state.key(session, project, page)
	if not k then
		return false
	end
	local found: string? = nil
	if url then
		for _, t in state.of(k).tabs do
			if t.kind == "browser" and t.url == url then
				found = t.id
			end
		end
	end
	if found then
		state.activate(k, found)
	else
		state.open(k, "browser", { url = url })
	end
	local set_files = (if shell_view then shell_view.set_files else nil) :: ((boolean) -> ())?
	if set_files then
		set_files(true)
	end
	return true
end

function M.open_plugin_tab(session: any, tab: { [string]: any })
	local page = tab.page
	if type(page) == "table" and page.plugin ~= tab.plugin then
		return
	end
	local k = state.key(session, nil, page)
	if not k then
		return
	end
	local key = if type(tab.data) == "table" then tab.data.key else nil
	local address = if type(tab.data) == "table" then tab.data.url else nil
	local found: string? = nil
	for _, t in state.of(k).tabs do
		if t.kind == "plugin" and t.plugin == tab.plugin and t.plugin_kind == tab.kind then
			local there = if type(t.data) == "table" then t.data else {}
				local same = if key ~= nil then there.key == key else t.title == tab.title or (address ~= nil and there.url == address)
			if same then
				found = t.id
			end
		end
	end
	if found then
		state.activate(k, found)
	else
		state.open(k, "plugin", { plugin = tab.plugin, plugin_kind = tab.kind, title = tab.title, icon = tab.icon, data = tab.data })
	end
	local set_files = (if shell_view then shell_view.set_files else nil) :: ((boolean) -> ())?
	if set_files then
		set_files(true)
	end
end

function M.open_lane_tab(session: string, lane: { kind: string, id: string, title: string, data: any? })
	local k = state.key(session, nil)
	if not k then
		return
	end
	local found: string? = nil
	for _, t in state.of(k).tabs do
		if t.kind == lane.kind and t.chat == lane.id then
			found = t.id
		end
	end
	if found then
		state.activate(k, found)
	else
		state.open(k, lane.kind :: any, { chat = lane.id, title = lane.title, data = lane.data })
	end
	local set_files = (if shell_view then shell_view.set_files else nil) :: ((boolean) -> ())?
	if set_files then
		set_files(true)
	end
end
if lanes_card then
	lanes_card.opener = M.open_lane_tab
end

function M.tab_menu(tab: Tab): { any }
	if tab.kind ~= "side_chat" or not tab.chat or not lanes_card then
		return {}
	end
	if lanes_card.unsent:peek()[tab.chat] ~= nil or lanes_card.forks:peek()[tab.chat] ~= nil then
		return {}
	end
	local sidebar: any = (require :: any)("@app/screens/shell/boundary").load("@app/screens/shell/sidebar")
	local more = if sidebar and sidebar.session_menu then sidebar.session_menu(tab.chat) else nil
	return more or {}
end

local function title_of(tab: Tab): (string, boolean)
	if (tab.kind == "side_chat" or tab.kind == "subagent") and Lanes then
		return Lanes.title(tab), false
	end
	if tab.kind == "plugin" then
		return tab.title or ui.t("panel.tab.plugin"):get(), false
	end
	if tab.kind == "browser" then
		local t = if Browser then Browser.title(tab) else nil
		return if t and t ~= "" then t else ui.t("panel.tab.browser"):get(), false
	end
	if tab.kind == "files" then
		local path, dirty = Files.tab_file(tab.id)
		return if path then base_name(path) else ui.t("panel.tab.files"):get(), dirty
	end
	if tab.kind == "file" then
		-- (Read-only: never unsaved.)
		return base_name(tab.path or ""), false
	end
	if tab.title and tab.title ~= "" then
		return tab.title, false
	end
	if Terminal and Terminal.title then
		local t = Terminal.title(tab)
		if t and t ~= "" then
			return t, false
		end
	end
	return ui.t("panel.tab.terminal", { n = tab.n or 1 }):get(), false
end

export type Props = { project: any?, session: any?, page: any?, visible: (() -> boolean)?, on_last_closed: (() -> ())?, content: { [any]: any }?, [any]: any }


M.Panel = ui.component(function(props: Props): Node
	local project, session, page = props.project, props.session, props.page
	if project == nil and session == nil then
		local route = require("@app/screens/shell/route") :: any
		project, session, page = route.project, route.session, route.page
	end
	if props.no_project then
		no_project_panel = true
	end
	local key = ui.computed(function(): string?
		return state.key(read(session), read(project), read(page)) or (if props.no_project then state.NO_PROJECT else nil)
	end)
	local leaving = ui.use_state(nil :: { key: string, tab: Tab }?)
	local function held(k: string?): Tab?
		local l = leaving:get()
		return if l and l.key == k then l.tab else nil
	end
	local function tabs(): { Tab }
		local k = key:get()
		local h = held(k)
		return if h then { h } else state.of(k).tabs
	end
	local tab_list = ui.computed(function(): { Tab }
		return tabs()
	end)
	local function active(): string?
		local k = key:get()
		local h = held(k)
		return if h then h.id else state.of(k).active
	end

	local asking = ui.use_state(false)
	local asked = ui.use_state(nil :: { key: string, id: string, title: string, why: string }?)
	ui.effect(function()
		if not asking:get() and asked:peek() then
			asked:set(nil)
		end
	end)
	local function let_go(tab: Tab)
		if tab.kind == "terminal" and Terminal and Terminal.close then
			Terminal.close(tab)
		elseif tab.kind == "browser" and Browser then
			Browser.close(tab)
		elseif (tab.kind == "side_chat" or tab.kind == "subagent") and lanes_card then
			lanes_card.watch(tab.id, nil)
		elseif tab.kind == "files" then
			Files.close_tab(tab.id)
		elseif tab.kind == "file" then
			HostFile.close(tab.id)
		end
	end
	local function close_now(k: string, id: string)
		local tab = state.find(k, id)
		state.close(k, id)
		local close_with_last = require("@app/screens/settings/prefs").close_panel_with_last_tab:peek() == true
		if not tab then
			return
		end
		if close_with_last and #state.of(k).tabs == 0 then
			local shell_files = if shell_view then shell_view.files else nil
			local was_open = shell_files ~= nil and shell_files:peek() == true
			local on_last = props.on_last_closed
			if on_last then
				on_last()
			else
				local set_files = (if shell_view then shell_view.set_files else nil) :: ((boolean) -> ())?
				if set_files then
					set_files(false)
				end
			end
			if was_open and shell_files and shell_files:peek() == false then
				leaving:set({ key = k, tab = tab })
				return
			end
		end
		let_go(tab)
	end
	local function close(id: string)
		local k = key:peek()
		if not k then
			return
		end
		local tab = state.find(k, id)
		if not tab then
			return
		end
		local title, dirty = title_of(tab)
		if dirty then
			asked:set({ key = k, id = id, title = title, why = "unsaved" })
			asking:set(true)
		elseif tab.kind == "terminal" and Terminal and Terminal.closing then
			Terminal.closing(tab, function(busy: boolean)
				if busy then
					asked:set({ key = k, id = id, title = title, why = "running" })
					asking:set(true)
				else
					close_now(k, id)
				end
			end)
		else
			close_now(k, id)
		end
	end
	local function close_many(ids: { string })
		for _, id in ids do
			close(id)
		end
	end

	local chip_refs: { [string]: any } = {}
	local chip_faces: { [string]: () -> Node } = {}
	local chips_mounted = ui.use_state(0)
	local function chip_ref(id: string): any
		chips_mounted:get()
		return chip_refs[id]
	end
	local strip: any

	local function chip(tab: Tab, _i: number): Node
		local id = tab.id
		local hovered = ui.use_state(false)
		local ref = ui.ref()
		chip_refs[id] = ref
		ui.on_cleanup(function()
			if chip_refs[id] == ref then
				chip_refs[id], chip_faces[id] = nil, nil
			end
		end)
		local function is_active(): boolean
			return active() == id
		end
		local function title(): string
			local t = title_of(tab)
			return t
		end
		local function dirty(): boolean
			local _, d = title_of(tab)
			return d
		end
		local function make_icon(): Node
			return if tab.kind == "terminal"
			then Icon { name = "terminal", size = 14 }
			elseif tab.kind == "browser" then ui.presence(function(): string
					return if Browser then Browser.icon(tab) or "" else ""
				end, function(path: string): Node
					if path == "" then
						return Icon { name = "global", size = 14 }
					end
					return ui.image { src = path, w = 14, h = 14, fit = "contain", rounded = "$radius.sm" }
				end)
			elseif tab.kind == "plugin" then Icon { name = (tab.icon or "widget") :: any, size = 14 }
			elseif (tab.kind == "side_chat" or tab.kind == "subagent") and Lanes then Icon { name = Lanes.icon(tab) :: any, size = 14 }
			else ui.presence(function(): string
				if tab.kind == "files" then
					local path = Files.tab_file(tab.id)
					return if path then base_name(path) else ""
				end
				return title()
			end, function(name: string): Node
				if name == "" then
					return Icon { name = "folder-with-files", size = 14 }
				end
				return FileIcon { name = name, size = 14 }
			end)
		end
		local function make_tile(): Node
			if tab.kind == "side_chat" and Lanes then
				return Lanes.tile(tab)
			end
			return ds.Tile { size = SLOT, inside = make_icon() }
		end
		chip_faces[id] = function(): Node
			return ui.row {
				grow = 1,
				min_w = 0,
				h_full = true,
				pl = ui.raw(CHIP_INSET, "as far in as the tile is from its top"),
				pr = ui.raw(CHIP_INSET, "the tab's inset"),
				gap = "$zeron.space.tight",
				items = "center",
				make_tile(),
				FadeText {
					title,
					max_w = LABEL_MAX,
					min_w = 0,
					grow = 1,
					text_size = "$font.size.sm",
					weight = "$font.weight.medium",
				},
			}
		end
		local function others(side: string?): { string }
			local out: { string } = {}
			local list = tabs()
			local me = 0
			for i, t in list do
				if t.id == id then
					me = i
				end
			end
			for i, t in list do
				if t.id ~= id and (side == nil or (side == "left" and i < me) or (side == "right" and i > me)) then
					table.insert(out, t.id)
				end
			end
			return out
		end
		return ContextMenu {
			label = ui.t("panel.tab.actions"),
			ring = "$radius.lg",
			shrink = 0,
			items = function(): { any }
				local entries: { any } = {
					{ label = ui.t("panel.tab.close"):get(), icon = "close-thin", shortcut = "cmd+w", on_select = function()
						close(id)
					end },
					{ label = ui.t("panel.tab.close_others"):get(), on_select = function()
						close_many(others(nil))
					end },
					{ label = ui.t("panel.tab.close_left"):get(), on_select = function()
						close_many(others("left"))
					end },
					{ label = ui.t("panel.tab.close_right"):get(), on_select = function()
						close_many(others("right"))
					end },
				}
				local more = M.tab_menu(tab)
				if #more > 0 then
					table.insert(entries, { separator = true })
					for _, e in more do
						table.insert(entries, e)
					end
				end
				return entries
			end,
			ui.row {
				id = `panel-tab-{id}`,
				ref = ref,
				on_mount = function()
					chips_mounted:set(chips_mounted:peek() + 1)
				end,
				class = if tab.kind == "files" then "panel-tab file-tab" else "panel-tab",
				provide = if tab.kind == "files"
					then {
						panel = id,
						file = ui.computed(function(): string?
							return token.file(Files.tab_file(id) or tab.path)
						end),
					}
					else { panel = id },
				role = "tab",
				label = title,
				selected = is_active,
				h = CHIP_H,
				shrink = 0,
				pl = ui.raw(CHIP_INSET, "as far in as the tile is from its top"),
				pr = ui.raw(CHIP_INSET, "the tab's inset"),
				gap = "$zeron.space.tight",
				items = "center",
				rounded = "$radius.lg",
				cursor = "pointer",
				relative = true,
				active = { bg = "$pressed" },
				color = function(): string
					return if is_active() or hovered:get() then "$text.primary" else "$text.secondary"
				end,
				on_hover = function(inside: boolean)
					hovered:set(inside)
				end,
				on_click = function()
					local k = key:peek()
					if k then
						state.activate(k, id)
					end
				end,
				on_aux_click = function(e)
					if e.button == "middle" then
						close(id)
					end
				end,
				focus = control.ring,
				on_key = TabStrip.keys(id, function(): { string }
					return strip.order:peek()
				end, function(other: string)
					local k = key:peek()
					if k then
						state.activate(k, other)
					end
				end, function(other: string): any
					return chip_refs[other]
				end),
				on_press = function(e: any)
					strip.press(e)
				end,
				on_drag = function(): any
					strip.begin(id)
					local payload: any = { panel_tab = id }
					if tab.kind == "files" then
						local path = Files.tab_file(id) or tab.path
						if path then
							local target = FilePaths.target_of(project, session)
							payload.paths = { path }
							payload.root = if target then target.root else nil
						end
					elseif tab.kind == "side_chat" and tab.chat and lanes_card
						and lanes_card.unsent:peek()[tab.chat] == nil and lanes_card.forks:peek()[tab.chat] == nil then
						payload.session = tab.chat
					end
					return payload
				end,
				drag_preview = function(): Node
					return strip.preview(id)
				end,
				on_drag_end = function(payload: any, accepted: boolean)
					strip.ended(payload, accepted)
				end,
				opacity = function(): number
					return strip.opacity(id)
				end,
				TabStrip.Wash(function(): boolean
					return hovered:get() and not is_active()
				end),
				make_tile(),
				FadeText {
					title,
					max_w = LABEL_MAX,
					min_w = 0,
					text_size = "$font.size.sm",
					weight = "$font.weight.medium",
				},
				ui.row {
					w = SLOT,
					h = SLOT,
					shrink = 0,
					items = "center",
					justify = "center",
					ui.presence(function(): string
						if hovered:get() then
							return "close"
						elseif dirty() then
							return "dirty"
						end
						return (if tab.kind == "side_chat" and Lanes then Lanes.state(tab) else nil) or ""
					end, function(which: string): Node
						if which == "" then
							return ui.div {}
						elseif which == "close" then
							return IconButton {
								label = ui.t("panel.tab.close"),
								-- zgx-lint: allow(untracked-get)
								tooltip = ui.t("panel.tab.close_tooltip", { key = ui.shortcut_text("cmd+w") }):get(),
								tooltip_side = "bottom",
								size = "sm",
								tone = "quiet",
								w = SLOT,
								h = SLOT,
								rounded = "$radius.sm",
								on_click = function()
									close(id)
								end,
								Icon { name = "close", size = 12 },
							}
						elseif which == "dirty" then
							return ui.div {
								role = "img",
								label = ui.t("panel.tab.unsaved"),
								w = 6,
								h = 6,
								rounded = "$radius.full",
								bg = "$accent",
							}
						end
						return ui.div { id = `panel-tab-{id}-state`, SessionRow.state(which :: any) }
					end, { shrink = 0 }),
				},
			},
		}
	end

	local strip_offset = strip_offset_now
	local strip_for = key:peek()
	local strip_wanted: number? = strip_offset:peek()
	ui.effect(function()
		local k = key:get()
		if k ~= strip_for then
			strip_for = k
			strip_wanted = if k then strip_offsets:peek()[k] or 0 else 0
			strip_offset:set(strip_wanted :: number)
		end
	end)
	ui.effect(function()
		local v = strip_offset:get()
		local k = key:peek()
		if k and strip_offsets:peek()[k] ~= v then
			strip_offsets:set_key(k, v)
		end
	end)
	local strip_ref = ui.ref()
	local strip_content = ui.ref()
	strip = TabStrip.new {
		key = "panel_tab",
		items = function(): { string }
			local out: { string } = {}
			for _, t in tabs() do
				table.insert(out, t.id)
			end
			return out
		end,
		width = function(id: string): number
			local r = chip_ref(id)
			return if r then r.width or 0 else 0
		end,
		content = strip_content,
		offset = strip_offset,
		selected = active,
		face = function(id: string): Node
			local f = chip_faces[id]
			return if f then f() else ui.div {}
		end,
		commit = function(id: string, index: number)
			local k = key:peek()
			if k then
				state.move(k, id, index)
			end
		end,
		h = CHIP_H,
		rounded = "$radius.lg",
	}
	local shown_tabs = ui.computed(function(): { Tab }
		local by: { [string]: Tab } = {}
		for _, t in tab_list:get() do
			by[t.id] = t
		end
		local out: { Tab } = {}
		local seen: { [string]: boolean } = {}
		for _, id in strip.order:get() do
			local t = by[id]
			if t and not seen[id] then
				seen[id] = true
				table.insert(out, t)
			end
		end
		return out
	end)
	ui.effect(function()
		local a = active()
		local list = tabs()
		local _ = strip_content.width
		local view = strip_ref.width or 0
		if not a or view <= 0 then
			return
		end
		for _, t in list do
			local r = chip_ref(t.id)
			if not r or (r.width or 0) <= 0 then
				return
			end
		end
		if strip.busy() then
			return
		end
		if strip_wanted then
			local w = strip_wanted
			strip_wanted = nil
			strip_offset:set(w)
			return
		end
		local left = 0
		local gap = (ui.theme.get("zeron.space.hair") :: number?) or 2
		for i, t in list do
			local r = chip_refs[t.id]
			local w = if r then r.width or 0 else 0
			if t.id ~= a then
				left += w + gap
			else
				local right = left + w
				local off = strip_offset:peek()
				if left < off then
					strip_offset:set(left)
				elseif i == #list then
					strip_offset:set(1e6)
				elseif right > off + view then
					strip_offset:set(right - view)
				end
				return
			end
		end
	end)
	local function new_tab_button(): Node
		return IconButton {
			label = ui.t("panel.strip.new_tab"),
			tooltip_side = "bottom",
			size = "sm",
			tone = "quiet",
			w = CHIP_H,
			h = CHIP_H,
			rounded = "$radius.lg",
			on_click = function()
				local k = key:peek()
				if k then
					state.activate(k, nil)
				end
			end,
			Icon { name = "plus", size = 14 },
		}
	end
	local pinned_now = false
	local new_pinned = ui.computed(function(): boolean
		if #tabs() == 0 then
			pinned_now = false
			return false
		end
		local view = strip_ref.width or 0
		if view <= 0 then
			return pinned_now
		end
		local content = strip_content.width or 0
		local hair = (ui.theme.get("zeron.space.hair") :: number?) or 2
		local one = (ui.theme.get("space.1") :: number?) or 4
		local needs = content + (if pinned_now then CHIP_H + hair else 0)
		local room = view + (if pinned_now then CHIP_H + one else 0)
		local threshold = if pinned_now then -2 else 0.5
		pinned_now = needs > room + threshold
		return pinned_now
	end)
	local strip_row = ui.row(strip.zone {
		id = "panel-strip",
		role = "tablist",
		label = ui.t("panel.strip.label"),
		w_full = true,
		h = BAND_H,
		shrink = 0,
		pl = STRIP_START,
		pr = STRIP_START,
		items = "center",
		window_drag = true,
		strip.Frame(ui.scroll_x {
			ref = strip_ref,
			offset = strip_offset,
			grow = 1,
			min_w = 0,
			h = CHIP_H,
			fade_x = { STRIP_FADE, STRIP_FADE },
			fade_overflow = true,
			ui.row {
				ref = strip_content,
				relative = true,
				gap = "$zeron.space.hair",
				items = "center",
				strip.Highlight(),
				ui.each(shown_tabs, chip, {
					key = function(t: Tab): string
						return t.id
					end,
					direction = "row",
					gap = "$zeron.space.hair",
					animate = motion.tab_slide(),
				}),
				ui.show(function(): boolean
					return #tabs() > 0 and not new_pinned:get()
				end, new_tab_button()),
				ui.row { hook = "panel.strip", items = "center", gap = "$space.1" },
			},
		}),
		ui.show(new_pinned, ui.div { shrink = 0, ml = "$space.1", new_tab_button() }),
	})

	local function open_kind(kind: state.Kind)
		local k = key:peek()
		if k then
			state.open(k, kind)
		end
	end
	local function empty_page(k: string, visible: () -> boolean): Node
		if not Home then
			return ds.EmptyState {
				icon = "split-columns",
				size = "sm",
				fill = true,
				title = ui.t("panel.nothing.title") :: any,
				body = ui.t("panel.nothing.body") :: any,
			}
		end
		local sid = if string.sub(k, 1, 5) == "chat:" then string.sub(k, 6) else nil
		return Home.Page {
			key = k,
			session = sid,
			showing = visible,
			above = BAND_H + CARD_EDGE,
			open_kind = function(kind: string)
				open_kind(kind :: state.Kind)
			end,
			open_plugin_tab = function(session_id: string, tab: { [string]: any })
				M.open_plugin_tab(session_id, tab)
			end,
			open_action = function(title: string, run: { [string]: any })
				state.open(k, "terminal", { title = title, run = run })
			end,
			new_side_chat = if lanes_card then lanes_card.new_side_chat else nil,
			fork = if lanes_card then lanes_card.fork else nil,
			side = if lanes_card then lanes_card.side else nil,
			subagents = if lanes_card then lanes_card.subagents else nil,
			open_side = if lanes_card
				then function(session_id: string, child: any)
					lanes_card.open(session_id, { kind = "side_chat", id = child.id, title = child.title })
				end
				else nil,
			open_subagent = if lanes_card then lanes_card.open_subagent else nil,
			open_url = function(session_id: string, url: string)
				M.open_url(session_id, url)
			end,
		}
	end

	local function body(k: string, tab: Tab): Node
		if (tab.kind == "side_chat" or tab.kind == "subagent") and Lanes then
			return Lanes.Tab { tab = tab }
		end
		if tab.kind == "plugin" then
			local plugin = tab.plugin or ""
			return ui.column {
				grow = 1,
				w_full = true,
				provide = { tab = { kind = tab.plugin_kind, title = tab.title, data = tab.data } },
				ui.column {
					class = `plugin-tab plugin-{plugin}`,
					grow = 1,
					w_full = true,
					ds.EmptyState {
						icon = "widget",
						size = "sm",
						fill = true,
						title = (tab.title or ui.t("panel.tab.plugin")) :: any,
						body = ui.t("panel.plugin_off") :: any,
					},
				},
			}
		end
		if tab.kind == "browser" then
			if Browser then
				return Browser.Browser {
					key = k,
					tab = tab.id,
					project = project,
					session = session,
					open_url = function(url: string)
						state.open(k, "browser", { url = url })
					end,
				}
			end
			return ds.EmptyState {
				icon = "global",
				size = "sm",
				fill = true,
				title = ui.t("panel.broken.browser.title") :: any,
				body = ui.t("panel.broken.browser.body") :: any,
			}
		end
		if tab.kind == "file" then
			return HostFile.Tab {
				tab = tab.id,
				path = tab.path or "",
				device = tab.device,
				project = project,
				session = session,
				-- (A string, read as the tab is made.)
				escape_hint = ui.t("panel.escape_hint"):get(),
			}
		end
		if tab.kind == "files" then
			return Files.Tab {
				project = project,
				session = session,
				view = tab.id,
				initial = tab.path,
				escape_hint = ui.t("panel.escape_hint"):get(),
				open_elsewhere = function(path: string): boolean
					local other = M.tab_with_file(k, path, tab.id)
					if other then
						state.activate(k, other)
						return true
					end
					return false
				end,
				on_open_in_new_tab = function(path: string)
					local other = M.tab_with_file(k, path)
					if other then
						state.activate(k, other)
					else
						state.open(k, "files", { path = path })
					end
				end,
			}
		end
		if Terminal then
			return Terminal.Terminal { key = k, tab = tab.id, project = project, session = session }
		end
		return ds.EmptyState {
			icon = "terminal",
			size = "sm",
			fill = true,
			title = ui.t("panel.broken.terminals.title") :: any,
			body = ui.t("panel.broken.terminals.body") :: any,
		}
	end

	local own = ui.ref()
	local measured: { width: number? }? = nil
	local files = if shell_view then shell_view.files else nil
	local function showing(): boolean
		if files and files:get() == true then
			return true
		end
		local w = if measured then measured.width else nil
		return w == nil or w > 0.5
	end
	local function closed(): boolean
		return not showing()
	end
	ui.effect(function()
		local l = leaving:get()
		if not l then
			return
		end
		if key:get() ~= l.key or #state.of(l.key).tabs > 0 or (files and files:get() == true) or closed() then
			leaving:set(nil)
			let_go(l.tab)
		end
	end)

	local content = ui.presence(function(): string
		local k = key:get()
		if not k then
			return "none"
		end
		local a = active()
		if a then
			return `{k}\0{a}`
		end
		if closed() then
			return "shut"
		end
		return `{k}\0empty`
	end, function(which: string): Node
		local k = key:peek()
		if which == "shut" then
			return ui.div {}
		end
		if which == "none" or not k then
			return ds.EmptyState {
				icon = "split-columns",
				size = "sm",
				fill = true,
				title = ui.t("panel.nothing.title") :: any,
				body = ui.t("panel.nothing.body") :: any,
			}
		end
		local a = state.of(k).active
		local tab = if a then state.find(k, a) else nil
		local h = leaving:peek()
		if not tab and h and h.key == k then
			tab = h.tab
		end
		if not tab then
			return empty_page(k, showing)
		end
		local ok, built = pcall(body, k, tab)
		if ok then
			return built
		end
		print(`zeron-zgx: a panel tab didn't build: {built}`)
		return ds.EmptyState {
			icon = "danger-triangle",
			size = "sm",
			fill = true,
			title = ui.t("panel.broken.tab.title") :: any,
			body = ui.t("panel.broken.tab.body") :: any,
		}
	end, { w_full = true, grow = 1, min_h = 0, hidden = closed })

	local panes = ui.column {
		w_full = true,
		grow = 1,
		min_h = 0,
		relative = true,
		hidden = closed,
		content,
	}

	local question = ui.div {
		hook = false,
		ds.Dialog {
			open = asking,
			title = ui.t("panel.close_question.title") :: any,
			tone = "danger",
			confirm = {
				label = ui.t("common.close") :: any,
				on_click = function()
					local a = asked:peek()
					if a then
						close_now(a.key, a.id)
					end
				end,
			},
			ui.text {
				function(): string
					local a = asked:get()
					if not a then
						return ""
					end
					if a.why == "running" then
						return ui.t("panel.close_question.running", { title = a.title }):get()
					end
					return ui.t("panel.close_question.unsaved", { title = a.title }):get()
				end,
				literal = true,
				wrap = true,
				text_size = "$font.size.md",
				color = "$text.secondary",
			},
		},
	}

	local box: { [any]: any } = {}
	for k, v in props do
		if k ~= "project" and k ~= "session" and k ~= "page" and k ~= "no_project" and k ~= "visible" and k ~= "on_last_closed" and k ~= "children" and k ~= "content" then
			box[k] = v
		end
	end
	box.id = box.id or "panel"
	box.hook = "panel"
	if box.w == nil and box.w_full == nil then
		box.w_full = true
	end
	if box.h == nil and box.h_full == nil and box.grow == nil then
		box.h_full = true
	end
	box.min_h = 0
	closer = close
	is_shown = props.visible
	shown_key = function(): string?
		return key:peek()
	end
	box.on_focus = function()
		focus_in = key:peek()
		claimed = true
	end
	box.on_press = function()
		pressed_in = true
	end
	ui.on_cleanup(function()
		if closer == close then
			closer, shown_key, focus_in, is_shown = nil, nil, nil, nil
		end
	end)
	box.on_key = function(e): boolean?
		local k = key:peek()
		if not k then
			return nil
		end
		local s = state.of(k)
		if e.key == "Escape" and not (e.cmd or e.ctrl or e.alt or e.shift) and s.active then
			local r = chip_refs[s.active]
			local el = if r then r:peek() else nil
			if el and el:focus() then
				return true
			end
			return nil
		end
		if e.cmd and not e.shift and not e.alt and string.lower(e.key) == "w" then
			if s.active then
				close(s.active)
				return true
			end
			return nil
		end
		if e.ctrl and string.lower(e.key) == "tab" and #s.tabs > 0 then
			local at = 0
			for i, t in s.tabs do
				if t.id == s.active then
					at = i
				end
			end
			local n = #s.tabs
			local to = if e.shift then (if at <= 1 then n else at - 1) else (at % n) + 1
			state.activate(k, s.tabs[to].id)
			return true
		end
		return nil
	end
	box.ref = box.ref or own
	measured = box.ref
	box.relative = true
	local inner: { [any]: any } = {
		w_full = true,
		grow = 1,
		min_h = 0,
		ui.column { w_full = true, shrink = 0, hidden = closed, strip_row },
		panes,
	}
	for k, v in props.content or {} do
		inner[k] = v
	end
	if inner.w ~= nil then
		local w = inner.w
		inner.w_full = nil
		inner.w = function(): number
			local v = if type(w) == "function" then w() else w
			return ui.raw(math.max(v - 2 * CARD_EDGE, 0), "the width the shell lays it out at, inside the card's edge")
		end
	end
	box[#box + 1] = ui.column {
		w_full = true,
		grow = 1,
		min_h = 0,
		relative = true,
		overflow = "hidden",
		rounded = "$zeron.inset.radius",
		bg = "$zeron.inset.bg",
		border = CARD_EDGE,
		border_color = "$zeron.inset.edge",
		ui.column(inner),
	}
	box[#box + 1] = question
	return ui.column(box)
end)

return M
