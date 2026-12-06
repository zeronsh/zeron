-- Settings → Projects: the folders your sessions work in, under the device each is on (this one first, then your other computers, then Cloud's), each with its til

local motion = require("@ds/motion")
local ds = require("@ds")
local Menu = require("@ds/menu")
local control = require("@ds/control")
local sizes = require("@ds/sizes")
local locale = require("@ds/locale")
local toast = require("@ds/toast")
local sessions = require("@account/sessions")
local projects = require("@account/projects")
local search = require("@app/screens/settings/search")
local rename = require("@app/screens/settings/rename_row")
local look = require("@app/screens/shell/project_look")
local files = require("@app/screens/files/api")
local cloud_projects = require("@app/screens/shell/cloud_projects")

local M = {}

M.ID = "projects"
M.TITLE = "Projects"

search.index(M.ID, ui.t("settings.projects.title"), ui.t("settings.projects.terms"), {
	{ key = "projects", title = ui.t("settings.projects.yours.label"), terms = ui.t("settings.projects.yours.terms") },
	{ key = "projects", title = ui.t("settings.projects.rename_one.label"), terms = ui.t("settings.projects.rename_one.terms") },
	{ key = "projects", title = ui.t("settings.projects.remove_one.label"), terms = ui.t("settings.projects.remove_one.terms") },
})

local query = ui.state("settings_projects_query", "")
local renaming = ui.state("settings_project_renaming", "")
local new_name = ui.state("settings_project_name", "")
local pending = ui.state("settings_project_pending_names", {} :: { [string]: string })
local removing = ui.state("settings_project_removing", "")
local removing_name = ui.state("settings_project_removing_name", "")
local said_last = ""
local removing_open = ui.state("settings_project_removing_open", false)
local removing_busy = ui.state("settings_project_removing_busy", false)

local RUNNING: { [string]: boolean } = { working = true, waiting = true, input = true }

local function trimmed(s: string): string
	return string.match(s, "^%s*(.-)%s*$") or ""
end

local function project(id: string): sessions.Project?
	for _, p in sessions.projects:get() do
		if p.id == id then
			return p
		end
	end
	return nil
end

local function name_of(p: sessions.Project): string
	return pending:get()[p.id] or p.name
end

local function set_pending(id: string, name: string?)
	pending:set_key(id, name)
end

ui.effect(function()
	for id, name in pending:get() do
		local p = project(id)
		if not p or p.name == name then
			set_pending(id, nil)
		end
	end
end)

local function sessions_in(id: string): ({ sessions.Chat }, { sessions.Chat })
	local all: { sessions.Chat } = {}
	local running: { sessions.Chat } = {}
	local now = sessions.now:get()
	for _, list in { now.chats, now.archived or {} } do
		for _, c in list do
			if c.project == id then
				table.insert(all, c)
				if c.status and RUNNING[c.status] then
					table.insert(running, c)
				end
			end
		end
	end
	return all, running
end

local counts = ui.computed(function(): { [string]: number }
	local out: { [string]: number } = {}
	local now = sessions.now:get()
	for _, list in { now.chats, now.archived or {} } do
		for _, c in list do
			if c.project then
				out[c.project] = (out[c.project] or 0) + 1
			end
		end
	end
	return out
end)

local function is_cloud(device: string): boolean
	return string.sub(device, 1, 6) == "cloud-" or device == "cloud"
end

type Row = sessions.Project & { key: string?, members: { sessions.Project }? }

local function cloud_devices(): { [string]: boolean }
	local out: { [string]: boolean } = {}
	local all = sessions.devices:get()
	local yours: { [string]: boolean } = {}
	for _, d in sessions.computers(all) do
		yours[d.id] = true
	end
	for _, d in all do
		if (d.cloud or d.platform == "cloud") and not yours[d.id] then
			out[d.id] = true
		end
	end
	for _, p in sessions.projects:get() do
		if not yours[p.device] and is_cloud(p.device) then
			out[p.device] = true
		end
	end
	return out
end

local cloud_rows = ui.computed(function(): { [string]: Row }
	local on_cloud = cloud_devices()
	local members: { [string]: { sessions.Project } } = {}
	for _, p in sessions.projects:get() do
		if on_cloud[p.device] then
			local key = cloud_projects.key(p)
			members[key] = members[key] or {}
			table.insert(members[key], p)
		end
	end
	local out: { [string]: Row } = {}
	for key, list in members do
		local row = table.clone(cloud_projects.lead(list)) :: Row
		row.key = key
		row.members = list
		out[key] = row
	end
	return out
end)

local function row_of(key: string): (sessions.Project?, { sessions.Project })
	local row = cloud_rows:get()[key]
	if row then
		return row, row.members or {}
	end
	local p = project(key)
	return p, if p then { p } else {}
end

type Group = { id: string, name: string, here: boolean, cloud: boolean, gone: boolean, projects: { Row } }

local function by_name(a: Row, b: Row): boolean
	local x, y = string.lower(name_of(a)), string.lower(name_of(b))
	if x ~= y then
		return x < y
	end
	return a.id < b.id
end

local groups = ui.computed(function(): { Group }
	local q = string.lower(trimmed(query:get()))
	local on_cloud = cloud_devices()
	local by_device: { [string]: { Row } } = {}
	for _, p in sessions.projects:get() do
		if on_cloud[p.device] then
			continue
		end
		local hay = string.lower(`{name_of(p)} {p.path}`)
		if q == "" or string.find(hay, q, 1, true) then
			by_device[p.device] = by_device[p.device] or {}
			table.insert(by_device[p.device], p :: Row)
		end
	end
	for _, list in by_device do
		table.sort(list, by_name)
	end
	local clouds: { Row } = {}
	for _, row in cloud_rows:get() do
		local hay = string.lower(`{name_of(row)} {row.github or ""} {row.path}`)
		if q == "" or string.find(hay, q, 1, true) then
			table.insert(clouds, row)
		end
	end
	table.sort(clouds, by_name)
	local out: { Group } = {}
	local placed: { [string]: boolean } = {}
	local function add(id: string, name: string, here: boolean, cloud: boolean, gone: boolean)
		if by_device[id] and not placed[id] then
			placed[id] = true
			table.insert(out, { id = id, name = name, here = here, cloud = cloud, gone = gone, projects = by_device[id] })
		end
	end
	local all = sessions.devices:get()
	for _, d in sessions.computers(all) do
		add(d.id, d.name, d.here == true, false, false)
	end
	if #clouds > 0 then
		table.insert(out, { id = "cloud", name = ui.t("settings.projects.cloud"):get(), here = false, cloud = true, gone = false, projects = clouds })
	end
	local rest: { string } = {}
	for id in by_device do
		if not placed[id] then
			table.insert(rest, id)
		end
	end
	table.sort(rest)
	for _, id in rest do
		add(id, ui.t("settings.projects.device_gone"):get(), false, false, true)
	end
	return out
end)

local function why(err: any): string
	local word = if type(err) == "string" then err elseif type(err) == "table" or type(err) == "userdata" then err.message else nil
	if word == "offline" then
		return ui.t("settings.engine.offline"):get()
	elseif type(word) == "string" and word ~= "" and word ~= "failed" and #word <= 160 then
		return word
	end
	return ui.t("settings.devices.try_later"):get()
end

local function sessions_of(members: { sessions.Project }): ({ sessions.Chat }, { sessions.Chat })
	local all: { sessions.Chat } = {}
	local running: { sessions.Chat } = {}
	for _, m in members do
		local a, r = sessions_in(m.id)
		table.move(a, 1, #a, #all + 1, all)
		table.move(r, 1, #r, #running + 1, running)
	end
	return all, running
end

local function save_rename(key: string)
	local name = trimmed(new_name:peek())
	renaming:set("")
	local p, members = row_of(key)
	if not p or name == "" or name == name_of(p) then
		return
	end
	local said = false
	for _, m in members do
		if name_of(m) ~= name then
			local id = m.id
			set_pending(id, name)
			sessions.rename_project_or_say(id, name):after(function() end, function(err: any)
				set_pending(id, nil)
				if not said then
					said = true
					toast.show { title = ui.t("settings.projects.couldnt_rename"):get(), body = why(err), tone = "danger" }
				end
			end)
		end
	end
end

local function remove()
	local key = removing:peek()
	if key == "" or removing_busy:peek() then
		return
	end
	local _, members = row_of(key)
	removing_busy:set(true)
	local function done(err: any?)
		ui.batch(function()
			removing_busy:set(false)
			removing_open:set(false)
		end)
		if err ~= nil then
			toast.show { title = ui.t("settings.projects.couldnt_remove"):get(), body = why(err), tone = "danger" }
		end
	end
	local function go()
		local left, failed = #members, nil :: any
		if left == 0 then
			done(nil)
			return
		end
		local function one(err: any?)
			if err ~= nil and failed == nil then
				failed = err
			end
			left -= 1
			if left == 0 then
				done(failed)
			end
		end
		for _, m in members do
			projects.delete(m.id):after(function()
				one(nil)
			end, function(err: any)
				one(err or "failed")
			end)
		end
	end
	local _, running = sessions_of(members)
	local left = #running
	if left == 0 then
		go()
		return
	end
	for _, c in running do
		sessions.stop(c.id):after(function()
			left -= 1
			if left == 0 then
				go()
			end
		end, function()
			left -= 1
			if left == 0 then
				go()
			end
		end)
	end
end

local function removal_words(): string
	local p, members = row_of(removing:get())
	if not p then
		return said_last
	end
	local all, running = sessions_of(members)
	local parts = {
		if #all == 0 then ui.t("settings.projects.remove_none"):get() else ui.t("settings.projects.remove_sessions", { n = #all }):get(),
	}
	if #running > 0 then
		table.insert(
			parts,
			if #all == 1 then ui.t("settings.projects.remove_running_only"):get() else ui.t("settings.projects.remove_running", { n = #running }):get()
		)
	end
	local where: string? = nil
	for _, d in sessions.devices:get() do
		if d.id == p.device and not d.cloud then
			where = d.name
		end
	end
	if is_cloud(p.device) then
		table.insert(parts, ui.t("settings.projects.remove_keeps_repo"):get())
	else
		table.insert(parts, ui.t("settings.projects.remove_keeps_folder", { path = p.path, device = where or ui.t("settings.projects.its_device"):get() }):get())
	end
	said_last = table.concat(parts, " ")
	return said_last
end

local function project_row(_p: Row, _i: number, p: State<Row>): Node
	local id = p:peek().key or p:peek().id
	local merged = p:peek().members ~= nil
	local menu_open = ui.use_state(false)
	local trigger = ui.ref()
	local more = ds.IconButton(Menu.trigger {
		icon = "more-horizontal",
		label = ui.t("settings.projects.more_for", { name = p:peek().name }),
		size = "md",
		tone = "quiet",
		on_click = function()
			menu_open:set(not menu_open:peek())
		end,
	})
	-- Its name and icon in the window's one editor (Edit project: the
	-- sidebar's, screens/shell/project_editor), on every device. (A Cloud
	-- row's: what's saved goes to each of its projects.)
	local function edit()
		local now = p:peek()
		local others: { string }? = nil
		if now.members then
			others = {}
			for _, m in now.members do
				if m.id ~= now.id then
					table.insert(others :: { string }, m.id)
				end
			end
		end
		require("@app/screens/shell/sidebar").edit_project(now.id, nil, others)
	end
	local function face(): Node
		return ds.Tile {
			size = sizes.ROW_LEAD,
			project = if merged
				then function(): string?
					return p:get().id
				end
				else id,
			label = function(): string
				return name_of(p:get())
			end,
			hue = function(): string?
				return look.of(p:get()).hue
			end,
			src = function(): string?
				return look.of(p:get()).src
			end,
			emoji = function(): string?
				return look.of(p:get()).emoji
			end,
		}
	end
	local function tile(): Node
		return ui.div {
			shrink = 0,
			role = "button",
			label = ui.t("settings.projects.icon_of", { name = p:peek().name }),
			tooltip = ui.t("settings.projects.change_icon_tip"):get(),
			focusable = true,
			cursor = "pointer",
			rounded = "$radius.md",
			hover = { opacity = control.FADE.hover },
			active = { opacity = control.FADE.pressed },
			focus = control.ring,
			on_click = edit,
			face(),
		}
	end
	local menu = ui.menu(Menu.more {
		open = menu_open,
		anchor = more,
		Menu.Group {
			Menu.Row {
				role = "menuitem",
				icon = "pen",
				label = locale.s("settings.projects.rename"),
				on_click = function()
					menu_open:set(false)
					new_name:set(name_of(p:peek()))
					renaming:set(id)
				end,
			},
			Menu.Row {
				role = "menuitem",
				icon = "palette",
				label = locale.s("settings.projects.change_icon"),
				on_click = function()
					menu_open:set(false)
					edit()
				end,
			},
			ui.show(
				function(): boolean
					return p:get().device == sessions.here:get()
				end,
				Menu.Row {
					role = "menuitem",
					icon = "folder",
					label = locale.s("settings.projects.show", { platform = locale.platform() }),
					on_click = function()
						menu_open:set(false)
						local now = p:peek()
						files.reveal({ space = now.id, device = now.device, root = now.path }, ""):after(function() end, function(err: any)
							toast.show { title = ui.t("settings.projects.couldnt_show"):get(), body = why(err), tone = "danger" }
						end)
					end,
				}
			),
		},
		Menu.Rule {},
		Menu.Group {
			Menu.Row {
				role = "menuitem",
				icon = "trash-bin-minimalistic",
				label = locale.s("settings.projects.remove"),
				danger = true,
				on_click = function()
					menu_open:set(false)
					removing:set(id)
					removing_name:set(name_of(p:peek()))
					removing_open:set(true)
				end,
			},
		},
	})
	return rename.Row {
		row = ds.Settings.Row {
			label = function(): string
				return name_of(p:get())
			end,
			description = function(): string
				local now = p:get()
				local n = 0
				local all = counts:get()
				for _, m in now.members or { now } do
					n += all[m.id] or 0
				end
				local count = if n == 0 then ui.t("settings.projects.no_sessions"):get() else ui.t("settings.projects.sessions", { n = n }):get()
				local where = if now.members or is_cloud(now.device) then (now.github or now.path) else now.path
				return if where and where ~= "" then `{count} · {where}` else count
			end,
			lead = tile(),
			truncate = true,
			control = ui.div { ref = trigger, menu },
		},
		lead = face,
		editing = function(): boolean
			return renaming:get() == id
		end,
		value = new_name,
		name = ui.t("settings.projects.name_of", { name = p:peek().name }),
		can_save = function(): boolean
			return trimmed(new_name:get()) ~= ""
		end,
		on_save = function()
			save_rename(id)
			Menu.refocus(trigger)
		end,
		on_cancel = function()
			renaming:set("")
			Menu.refocus(trigger)
		end,
	}
end

local function group(_g: Group, _i: number, g: State<Group>): Node
	local list = ui.computed(function(): { Row }
		return g:get().projects
	end)
	local function name(): string
		return g:get().name
	end
	return ui.column {
		w_full = true,
		gap = "$space.2",
		role = "group",
		label = name,
		ui.row {
			px = ds.Settings.inset(),
			gap = "$space.2",
			items = "center",
			ds.SectionTitle { name, heading = 2 },
			ui.show(function(): boolean
				return g:get().here
			end, ds.Badge { ui.t("settings.devices.this_device"), size = "sm" }),
		},
		ds.Settings.Each(list, project_row, {
			key = function(p: Row): string
				return p.key or p.id
			end,
		}),
	}
end

local function add_project()
	require("@app/screens/shell/add_project").open()
end

local function list_kind(): string
	if #groups:get() > 0 then
		return "projects"
	end
	local s = sessions.state:get()
	if #sessions.projects:get() > 0 then
		return "nothing_found"
	end
	return if s == "offline" then "offline" elseif s == "ready" then "none" else "loading"
end

local function list_body(kind: string): Node
	if kind == "loading" then
		return ui.column {
			w_full = true,
			label = ui.t("common.loading"),
			live = "polite",
			ds.Settings.Group {
				ds.SkeletonRow { trail = 28 },
				ds.SkeletonRow { title = 110, line = 220, trail = 28 },
				ds.SkeletonRow { title = 130, line = 200, trail = 28 },
			},
		}
	elseif kind == "offline" then
		return ds.Callout {
			tone = "danger",
			title = ui.t("settings.projects.offline_title") :: any,
			body = ui.t("settings.engine.offline") :: any,
		}
	elseif kind == "none" then
		return ds.EmptyState {
			icon = "folder-with-files",
			title = ui.t("settings.projects.empty_title") :: any,
			body = ui.t("settings.projects.empty_body") :: any,
			size = "sm",
			action = { label = ui.t("settings.projects.add") :: any, on_click = add_project },
		}
	elseif kind == "nothing_found" then
		return ds.EmptyState {
			icon = "search",
			title = ui.t("settings.projects.nothing_found") :: any,
			body = ui.t("settings.projects.nothing_found_body") :: any,
			size = "sm",
		}
	end
	return ui.each(groups, group, {
		key = function(g: Group): string
			return g.id
		end,
		w_full = true,
		gap = "$space.6",
	})
end

function M.view(): Node
	return ui.column {
		w_full = true,
		items = "center",
		ds.Settings.Page {
			title = ui.t("settings.projects.title"),
			description = ui.t("settings.projects.description"),
			-- The search beside the one action, over the list it filters.
			actions = ui.row {
				gap = "$space.2",
				items = "center",
				ds.SearchField {
					value = query,
					placeholder = ui.t("settings.projects.find") :: any,
					size = "sm",
					w = sizes.FIELD.search,
					name = ui.t("settings.projects.find") :: any,
				},
				ds.Button { ui.t("settings.projects.add"), size = "sm", on_click = add_project },
			},
			search.anchor(
				"projects",
				ui.presence(list_kind, list_body, {
					w_full = true,
					enter = motion.timed({ opacity = { 0, 1 } }, "fast"),
					exit = motion.timed({ opacity = 0 }, "instant"),
					mode = "wait",
				})
			),
		},
		ds.Dialog {
			open = removing_open,
			title = (function(): string
				return ui.t("settings.projects.remove_title", { name = removing_name:get() }):get()
			end) :: any,
			body = removal_words :: any,
			tone = "danger",
			size = "sm",
			confirm = {
				label = ui.t("settings.projects.remove_confirm"),
				keep_open = true,
				busy = function(): boolean
					return removing_busy:get()
				end,
				on_click = remove,
			},
		},
	}
end

return M
