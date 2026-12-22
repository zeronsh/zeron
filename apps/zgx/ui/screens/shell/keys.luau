-- The main window's shortcuts, one list: what the shell's commands are made from (screens/shell/init, each its `ui.command`, its menu item and its key) and what S

export type Key = {
	id: string,
	title: string,
	key: string,
	group: string,
	menu: string,
	reserved: boolean?,
	rule: boolean?,
	elsewhere: boolean?,
	-- A built-in plugin's (its id): only while it's on.
	plugin: string?,
}

local M = {}

M.LIST = {
	{ id = "shell.new_chat", title = "New chat", key = "cmd+n", group = "Sessions", menu = "File", reserved = true },
	{ id = "shell.new_project", title = "New project", key = "cmd+shift+n", group = "Sessions", menu = "File", reserved = true },
	{ id = "shell.archive", title = "Archive session", key = "cmd+shift+a", group = "Sessions", menu = "File", reserved = true },
	{ id = "shell.pin", title = "Pin or unpin this session", key = "cmd+shift+p", group = "Sessions", menu = "File", reserved = true },
	{ id = "shell.model_picker", title = "Choose model", key = "cmd+/", group = "Sessions", menu = "View", reserved = true },
	{ id = "shell.focus_composer", title = "Focus composer", key = "cmd+l", group = "Sessions", menu = "View" },
	{ id = "shell.toggle_sidebar", title = "Toggle sidebar", key = "cmd+b", group = "Panels", menu = "View", reserved = true },
	{ id = "shell.toggle_files", title = "Toggle panel", key = "cmd+r", group = "Panels", menu = "View", reserved = true },
	{ id = "shell.toggle_files_tab", title = "Toggle files", key = "cmd+e", group = "Panels", menu = "View", reserved = true },
	{ id = "shell.toggle_terminal", title = "Toggle terminal", key = "cmd+j", group = "Panels", menu = "View", reserved = true },
	{ id = "panel.annotate", title = "Annotate Element", key = "cmd+shift+i", group = "Panels", menu = "View", elsewhere = true },
	{ id = "panel.new_browser_tab", title = "New Browser Tab", key = "cmd+t", group = "Panels", menu = "File", elsewhere = true },
	{ id = "panel.focus_address", title = "Open Location", key = "", group = "Panels", menu = "View", elsewhere = true },
	{ id = "panel.reload_page", title = "Reload Page", key = "cmd+shift+r", group = "Panels", menu = "View", elsewhere = true },
	-- (Orchestrators', while it's on: the Control room's composer, wherever
	-- it shows. ⌘K is Search's.)
	{ id = "control.focus_capture", title = "Focus Capture", key = "cmd+shift+k", group = "Go", menu = "Go", reserved = true, plugin = "orchestrators" },
	-- (Its tabs: Overview, Board, Chat.)
	{ id = "control.tab_map", title = "Control room: Map", key = "cmd+alt+1", group = "Go", menu = "Go", reserved = true, plugin = "orchestrators" },
	{ id = "control.tab_board", title = "Control room: Board", key = "cmd+alt+2", group = "Go", menu = "Go", reserved = true, plugin = "orchestrators" },
	{ id = "control.tab_notes", title = "Control room: Notes", key = "cmd+alt+3", group = "Go", menu = "Go", reserved = true, plugin = "orchestrators" },
	{ id = "control.tab_chat", title = "Control room: Chat", key = "cmd+alt+4", group = "Go", menu = "Go", reserved = true, plugin = "orchestrators" },
	{ id = "shell.next_session", title = "Next session", key = "ctrl+tab", group = "Go", menu = "Go", reserved = true },
	{ id = "shell.previous_session", title = "Previous session", key = "ctrl+shift+tab", group = "Go", menu = "Go", reserved = true },
} :: { Key }
for i = 1, 9 do
	table.insert(M.LIST, { id = `shell.session_{i}`, title = `Session {i}`, key = `cmd+{i}`, group = "Go", menu = "Go", reserved = true })
end
for _, k in
	{
		{ id = "shell.palette", title = "Search", key = "cmd+k", group = "App", menu = "File", reserved = true },
		{ id = "shell.check_updates", title = "Check for Updates…", key = "", group = "App", menu = "Application", rule = true },
		{ id = "shell.settings", title = "Settings", key = "cmd+,", group = "App", menu = "Application", reserved = true },
		{ id = "shell.find", title = "Find", key = "cmd+f", group = "App", menu = "Edit" },
		{ id = "shell.dictate", title = "Hold to dictate", key = "cmd+d", group = "App", menu = "Edit", elsewhere = true },
		{ id = "shell.close", title = "Close", key = "cmd+w", group = "App", menu = "File", reserved = true },
		{ id = "shell.reload", title = "Reload Zeron", key = "", group = "App", menu = "View" },
		{ id = "shell.reload_interface", title = "Reload interface", key = "", group = "App", menu = "View" },
	} :: { Key }
do
	table.insert(M.LIST, k)
end

local by_id: { [string]: Key } = {}
for _, k in M.LIST do
	by_id[k.id] = k
end
function M.get(id: string): Key?
	return by_id[id]
end

function M.shown(k: Key): boolean
	if not k.plugin then
		return true
	end
	return (require :: any)("@account/plugins").on(k.plugin)
end

M.bound = (if ui ~= nil then ui.persist("shell_keymap", {} :: { [string]: string }) else nil) :: State<{ [string]: string }>

function M.combo(id: string): string
	local own = if M.bound then M.bound:get()[id] else nil
	if own ~= nil then
		return own
	end
	local k = by_id[id]
	return if k then k.key else ""
end
function M.key(id: string): () -> string
	return function(): string
		return M.combo(id)
	end
end
function M.customized(id: string): boolean
	return M.bound:get()[id] ~= nil
end
function M.bind(id: string, combo: string)
	local map = table.clone(M.bound:peek())
	local k = by_id[id]
	map[id] = if k and k.key == combo then nil else combo
	M.bound:set(map)
end
function M.reset(id: string)
	if M.bound:peek()[id] ~= nil then
		M.bind(id, (by_id[id] :: Key).key)
	end
end
function M.reset_all()
	if next(M.bound:peek()) ~= nil then
		M.bound:set({})
	end
end
function M.owner(combo: string, id: string?): string?
	local owner = ui.shortcut_owner(combo)
	return if owner ~= id then owner else nil
end

function M.title(k: Key): string
	local n = string.match(k.id, "^shell%.session_(%d+)$")
	if n then
		return ui.t("shell.keys.title.session_n", { i = n }):get()
	end
	local key = `shell.keys.title.{(string.gsub(k.id, "%.", "_"))}`
	local said = ui.t(key):get()
	return if said == key then k.title else said
end

local GROUPS: { [string]: string } = {
	Sessions = "shell.keys.group.sessions",
	Panels = "shell.keys.group.panels",
	Go = "shell.keys.group.go",
	App = "shell.keys.group.app",
}
function M.group_title(group: string): string
	local key = GROUPS[group]
	return if key then ui.t(key):get() else group
end

return M
