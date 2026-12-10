-- Settings → Shortcuts: every shortcut Zeron has, grouped as the shipping app's page groups them, each with its keys.

local ds = require("@ds")
local Shortcut = require("@ds/shortcut_recorder")
local search = require("@app/screens/settings/search")

local M = {}

M.ID = "shortcuts"
M.TITLE = "Shortcuts"

export type Key = { id: string, title: string, key: string?, group: string?, menu: string? }

local function keys(): { Key }
	local ok, shell_keys = pcall(require, "@app/screens/shell/keys")
	local list = if ok and type(shell_keys) == "table" then (shell_keys :: any).LIST else nil
	if type(list) ~= "table" then
		return {}
	end
	local shown: ((k: any) -> boolean)? = (shell_keys :: any).shown
	if not shown then
		return list :: { Key }
	end
	local out: { Key } = {}
	for _, k in list :: { any } do
		if (shown :: (k: any) -> boolean)(k) then
			table.insert(out, k)
		end
	end
	return out
end

local function shell_keys(): any
	local ok, k = pcall(require, "@app/screens/shell/keys")
	return if ok and type(k) == "table" then k else nil
end
local function title_of(k: Key): string
	local s = shell_keys()
	return if s and s.title then s.title(k) else k.title
end
local function group_of(group: string): string
	local s = shell_keys()
	return if s and s.group_title then s.group_title(group) else group
end
local function title_message(k: Key): string | Message
	local n = string.match(k.id, "^shell%.session_(%d+)$")
	if n then
		return ui.t("shell.keys.title.session_n", { i = n })
	end
	local key = `shell.keys.title.{(string.gsub(k.id, "%.", "_"))}`
	return if ui.t(key):get() ~= key then ui.t(key) else k.title
end
local GROUP_KEYS: { [string]: string } = {
	Sessions = "shell.keys.group.sessions",
	Panels = "shell.keys.group.panels",
	Go = "shell.keys.group.go",
	App = "shell.keys.group.app",
}
local function group_message(group: string?): (string | Message)?
	local key = if group then GROUP_KEYS[group] else nil
	return if key then ui.t(key) else group
end

local ORDER = { "Sessions", "Panels", "Go", "App" }

local function grouped(): { { name: string, keys: { Key } } }
	local by: { [string]: { Key } } = {}
	local names: { string } = {}
	for _, k in keys() do
		if k.key then
			local g = k.group or "App"
			if not by[g] then
				by[g] = {}
				table.insert(names, g)
			end
			table.insert(by[g], k)
		end
	end
	local out = {}
	local seen: { [string]: boolean } = {}
	for _, g in ORDER do
		if by[g] then
			table.insert(out, { name = g, keys = by[g] })
			seen[g] = true
		end
	end
	for _, g in names do
		if not seen[g] then
			table.insert(out, { name = g, keys = by[g] })
		end
	end
	return out
end

do
	local rows = {}
	for _, k in keys() do
		if k.key then
			table.insert(rows, { key = `key_{k.id}`, title = title_message(k), section = group_message(k.group), terms = ui.t("settings.shortcuts.row_terms") })
		end
	end
	table.insert(rows, {
		key = "key_appshot",
		title = ui.t("settings.shortcuts.appshot.label"),
		section = ui.t("settings.shortcuts.appshot.section"),
		terms = ui.t("settings.shortcuts.appshot.terms"),
	})
	search.index(M.ID, ui.t("settings.shortcuts.title"), ui.t("settings.shortcuts.terms"), rows)
end

local function appshot(): Node?
	local ok, appshots = pcall(require, "@app/screens/chat/appshots")
	if not ok or type(appshots) ~= "table" or not (appshots :: any).shortcut then
		return nil
	end
	local a = appshots :: any
	return ui.show(a.enabled, ds.Settings.Section {
		title = ui.t("settings.shortcuts.appshot.section") :: any,
		ds.Settings.Group {
			search.anchor("key_appshot", ds.Settings.Row {
				label = ui.t("settings.shortcuts.appshot.label") :: any,
				description = ui.t("settings.shortcuts.appshot.description") :: any,
				control = ui.row {
					gap = "$space.2",
					items = "center",
					ui.presence(function(): string
						return a.shortcut:get()
					end, function(keys: string): Node
						return ds.Kbd { keys = keys }
					end),
					ds.Button {
						ui.t("settings.shortcuts.appshot.change"),
						tone = "ghost",
						size = "sm",
						on_click = function()
							require("@app/screens/shell/route").settings("appshots")
						end,
					},
				},
			}),
		},
	})
end

local recording = ui.state("settings_shortcuts_recording", nil :: string?)
local notice = ui.state("settings_shortcuts_notice", nil :: string?)

local function owner_name(owner: string): string
	local s = shell_keys()
	local k = if s then s.get(owner) else nil
	return if k then title_of(k) else owner
end

local function binding(k: Key): Node
	local s = shell_keys()
	if not (s and s.combo) then
		return ds.Kbd { keys = k.key :: string }
	end
	local id = k.id
	return ui.row {
		gap = "$space.2",
		items = "center",
		ui.show(function(): boolean
			return s.customized(id)
		end, ds.Button {
			ui.t("settings.shortcuts.reset"),
			tone = "ghost",
			size = "sm",
			label = function(): string
				return ui.t("settings.shortcuts.reset_label", { name = title_of(k), keys = Shortcut.shown(k.key :: string) }):get()
			end,
			on_click = function()
				notice:set(nil)
				s.reset(id)
			end,
		}),
		Shortcut.Recorder {
			value = function(): string
				return s.combo(id)
			end,
			label = function(): string
				return title_of(k)
			end :: any,
			on_listening = function(on: boolean)
				if on then
					notice:set(nil)
					recording:set(id)
				elseif recording:peek() == id then
					recording:set(nil)
				end
			end,
			on_change = function(combo: string)
				local owner = s.owner(combo, id)
				if owner then
					notice:set(ui.t("settings.shortcuts.taken", { keys = Shortcut.shown(combo), name = owner_name(owner) }):get())
					return
				end
				notice:set(nil)
				s.bind(id, combo)
			end,
		},
	}
end

local function restore(): Node?
	local s = shell_keys()
	if not (s and s.reset_all) then
		return nil
	end
	return ui.show(function(): boolean
		return next(s.bound:get()) ~= nil
	end, ds.Button {
		tone = "ghost",
		size = "sm",
		ds.Icon { name = "restart", size = "sm" },
		ui.t("settings.shortcuts.restore"),
		on_click = function()
			notice:set(nil)
			s.reset_all()
		end,
	})
end

function M.view(): Node
	local sections: { Node } = {}
	for _, g in grouped() do
		local rows: { Node } = {}
		for _, k in g.keys do
			table.insert(rows, search.anchor(`key_{k.id}`, ds.Settings.Row {
				label = function(): string
					return title_of(k)
				end,
				control = binding(k),
			}))
		end
		local name = g.name
		table.insert(sections, ds.Settings.Section {
			title = ui.computed(function(): string
				return group_of(name)
			end) :: any,
			ds.Settings.Group(rows :: any),
		})
	end
	local appshot_section = appshot()
	if appshot_section then
		table.insert(sections, appshot_section)
	end
	if #sections == 0 then
		table.insert(sections, ds.EmptyState {
			icon = "keyboard",
			title = ui.t("settings.shortcuts.empty_title") :: any,
			body = ui.t("settings.shortcuts.empty_body") :: any,
			size = "sm",
		})
	end
	return ds.Settings.Page {
		title = ui.t("settings.shortcuts.title") :: any,
		description = function(): string
			if recording:get() then
				return ui.t("settings.shortcuts.recording"):get()
			end
			return notice:get() or ui.t("settings.shortcuts.description"):get()
		end :: any,
		trail = restore(),
		table.unpack(sections),
	}
end

return M
