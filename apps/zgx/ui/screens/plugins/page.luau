--!strict

local ds = require("@ds")
local sessions = require("@account/sessions")
local state = require("@app/screens/plugins/state")
local words = require("@app/screens/plugins/words")
local plugin_settings = require("@app/screens/plugins/settings")
local devices_page = require("@app/screens/settings/devices")
local visits = require("@app/screens/settings/visits")
local Text = require("@ds/text")
local Menu = require("@ds/menu")
local sizes = require("@ds/sizes")

local M = {}

local tab = ui.state("plugins_tab", "installed")
local query = ui.state("plugins_query", "")
local removing = ui.state("plugins_removing", nil :: string?)
local removing_on = ui.state("plugins_removing_on", nil :: string?)
local removing_open = ui.state("plugins_removing_open", false)
local naming = ui.state("plugins_naming", false)
local new_name = ui.state("plugins_new_name", "")
local installing = ui.state("plugins_installing", false)
local install_link = ui.state("plugins_install_link", "")
local install_busy = ui.state("plugins_install_busy", false)
local updating = ui.state("plugins_updating", nil :: string?)
local checked_at = ui.state("plugins_checked_at", {} :: { [string]: number })

local function device(): string?
	return state.device()
end

local function shown_device(): sessions.Device?
	local id = device()
	for _, d in sessions.devices:get() or {} do
		if (id and d.id == id) or (not id and d.here) then
			return d
		end
	end
	return nil
end

local function device_name(): string
	local d = shown_device()
	if d == nil or d.here then
		return ui.t("settings.providers.this_mac"):get()
	end
	return d.name
end

local function away(): boolean
	if not device() then
		return false
	end
	local d = shown_device()
	return state.remote:get().state == "offline" or (d ~= nil and d.online == false)
end

local function device_now(): string?
	local d = state.remote:peek().device
	return if type(d) == "string" and d ~= "" then d else nil
end

local function choose(id: string)
	local here = false
	for _, d in sessions.now:peek().devices or {} do
		if d.id == id then
			here = d.here
		end
	end
	state.target(if here then nil else id)
end

local function package_filter(): { any }
	return { { ui.t("plugins.page.package_filter"):get(), { "zeron-plugin" } } }
end

local function failed(title: string | Message): (err: any) -> ()
	local where = device_name()
	return function(err: any)
		local message = if type(err) == "table" and err.message then tostring(err.message) else nil
		ds.toast.show {
			title = title,
			body = if message == "offline" then ui.t("plugins.page.cant_reach", { device = where }) elseif message then words.failure(message) else nil,
			tone = "warning",
		}
	end
end

local function settled(plain: string, versioned: string): (done: any) -> ()
	return function(done: any)
		if type(done) ~= "table" or type(done.plugin) ~= "table" then
			return
		end
		if done.waiting then
			return
		end
		local name = done.plugin.name or done.plugin.id
		local version = if type(done.plugin.version) == "string" and done.plugin.version ~= "" then done.plugin.version else nil
		ds.toast.show {
			title = if version then ui.t(versioned, { name = name, version = version }) else ui.t(plain, { name = name }),
			tone = "success",
		}
	end
end

local function install(from: { path: string?, url: string?, device: string? })
	local p: any = state.install(from)
	if p == nil then
		installing:set(false)
		return
	end
	install_busy:set(true)
	p:after(function(done: any)
		install_busy:set(false)
		installing:set(false)
		install_link:set("")
		settled("plugins.page.installed_toast", "plugins.page.installed_toast_version")(done)
	end, function(err: any)
		install_busy:set(false)
		failed(ui.t("plugins.page.couldnt_install"))(err)
	end)
end

local function choose_file()
	if install_busy:peek() then
		return
	end
	ui.task(function()
		local files = ui.open_files({ title = ui.t("plugins.page.install_title"):get(), filters = package_filter() }):await()
		local file = files and files[1]
		if file then
			install { path = file.path, device = device() }
		end
	end)
end

local function update(id: string, name: string)
	updating:set(id)
	local p: any = state.update(id, device())
	if p == nil then
		updating:set(nil)
		return
	end
	p:after(function(done: any)
		updating:set(nil)
		settled("plugins.page.updated_toast", "plugins.page.updated_toast_version")(done)
	end, function(err: any)
		updating:set(nil)
		failed(ui.t("plugins.page.couldnt_update", { name = name }))(err)
	end)
end

local function check_updates()
	local at = checked_at:peek()
	local on = device_now()
	local key = on or ""
	if os.time() - (at[key] or 0) <= 600 then
		return
	end
	local next = table.clone(at)
	next[key] = os.time()
	checked_at:set(next)
	local p: any = state.check_updates(on)
	if p ~= nil then
		p:after(function(_: any) end, function(_: any) end)
	end
end

local function matches(p: state.Item, q: string): boolean
	if q == "" then
		return true
	end
	local hay = string.lower(`{p.name} {p.description or ""} {words.author(p)}`)
	return string.find(hay, q, 1, true) ~= nil
end

local found = ui.computed(function(): { state.Item }
	local q = string.lower(query:get())
	local mine = tab:get() == "yours"
	local out: { state.Item } = {}
	for _, p in state.shown:get() do
		if (not mine or p.own or p.author.kind == "you") and matches(p, q) then
			table.insert(out, p)
		end
	end
	return out
end)

local function count(which: string): () -> number
	return function(): number
		if device() and (away() or state.remote:get().state ~= "ready") then
			return "–" :: any
		end
		local n = 0
		for _, p in state.shown:get() do
			if which == "installed" or p.own or p.author.kind == "you" then
				n += 1
			end
		end
		return n
	end
end

local function kind(p: state.Item): string
	if p.failed then
		return "broken"
	elseif p.status == "off" and #(p.ask or {}) > 0 then
		return "review"
	elseif p.status == "on" or p.status == "off" then
		return "switch"
	elseif p.status == "pending" or p.status == "tampered" then
		return "review"
	end
	return "broken"
end

local SETTLE_MS = 260

local Control = ui.component(function(props: { now: State<any>, on: string? }): Node
	local now, on_device = props.now, props.on
	local on = ui.use_state(now:peek().status == "on")
	ui.effect(function()
		local want = now:get().status == "on"
		if on:peek() ~= want then
			on:set(want)
		end
	end)
	local menu_open = ui.use_state(false)
	local function remove()
		removing:set(now:peek().id)
		removing_on:set(on_device)
		removing_open:set(true)
	end
	return ui.row {
		gap = "$space.2",
		items = "center",
		ui.div {
			w = function(): number
				return (ui.theme.get("zeron.icon_button.sm") :: number)
			end,
			shrink = 0,
			ui.show(function(): boolean
				return on_device == nil and plugin_settings.has(now:get().id)
			end, ds.IconButton {
			icon = "settings-minimalistic",
			label = function(): string
				return ui.t("plugins.page.settings_of", { name = now:get().name }):get()
			end,
			size = "sm",
			tone = "quiet",
			hook = false,
			on_click = function()
				plugin_settings.open(now:peek().id)
			end,
		}),
		},
		ui.switch(function(): string
			return kind(now:get())
		end, {
			switch = ds.Switch {
				value = on,
				label = function(): string
					return now:get().name
				end,
				on_change = function(value: boolean)
					local id, name = now:peek().id, now:peek().name
					ui.after(SETTLE_MS, function()
						if on:peek() ~= value then
							return
						end
						-- (The account's switch is set here, for every device.)
						local target = if state.account(now:peek()) then nil else on_device
						local p: any = state.set_off(id, not value, target)
						if p ~= nil then
							p:after(function(_: any) end, function(err: any)
								on:set(now:peek().status == "on")
								failed(ui.t("plugins.page.couldnt_switch", { name = name }))(err)
							end)
						end
					end)
				end,
			},
			review = ds.Button {
				tone = "accent",
				size = "sm",
				on_click = function()
					state.review(now:peek().id, on_device, if on_device then device_name() else nil)
				end,
				ui.t("plugins.page.review"),
			},
			broken = if on_device == nil
				then ds.Button {
					tone = "secondary",
					size = "sm",
					on_click = function()
						state.open_folder(now:peek().id)
					end,
					ui.t("plugins.page.show_folder"),
				}
				else ui.div {},
		}),
		-- Remove, in its ⋯ menu. (Zeron's own are turned off, never removed:
		-- the menu's room kept, so every row's controls line up.)
		ui.div {
			w = "$zeron.icon_button.sm",
			h = "$zeron.icon_button.sm",
			shrink = 0,
			ui.show(function(): boolean
				return now:get().builtin ~= true
			end, ui.menu(Menu.more {
				open = menu_open,
				anchor = ds.IconButton(Menu.trigger {
					icon = "more-horizontal",
					label = function(): string
						return ui.t("plugins.page.more_for", { name = now:get().name }):get()
					end,
					size = "sm",
					tone = "quiet",
					hook = false,
					on_click = function()
						menu_open:set(not menu_open:peek())
					end,
				}),
				Menu.Group {
					Menu.Row {
						icon = "trash-bin-minimalistic",
						label = ui.t("plugins.page.remove"),
						role = "menuitem",
						danger = true,
						on_click = function()
							menu_open:set(false)
							remove()
						end,
					},
				},
			})),
		},
	}
end)

-- Update, at the end of the line saying what it changes, so the row's
-- control and its version stay where every other row has them.
local function updatable(it: any): boolean
	return type(it.update) == "table" and it.update.refused == nil and not it.builtin and kind(it) ~= "broken"
end

local UpdateButton = ui.component(function(props: { now: State<any> }): Node
	local now = props.now
	local function busy(): boolean
		return updating:get() == now:get().id
	end
	return ui.show(function(): boolean
		return updatable(now:get())
	end, ds.Button {
		ui.t("plugins.page.update"),
		tone = "secondary",
		size = "xs",
		shrink = 0,
		busy = busy,
		on_click = function()
			if not busy() then
				update(now:peek().id, now:peek().name)
			end
		end,
	})
end)

local function row(p: state.Item, _i: number, now: State<any>): Node
	return ds.Settings.Row {
		label = function(): string
			return now:get().name
		end,
		description = function(): string
			local it = now:get()
			local problem = (it :: any).problem
			if type(problem) == "string" and problem ~= "" and it.status == "on" then
				return problem
			end
			return words.about(it)
		end,
		-- Who made it and which version, leading the line under its name
		-- (the line left whole to what's wrong, when something is).
		byline = function(): string
			local it: any = now:get()
			local wrong = it.failed ~= nil
				or it.status == "broken"
				or (type(it.problem) == "string" and it.problem ~= "" and it.status == "on")
			return if wrong then "" else `{words.author(it)} · v{it.version}`
		end,
		-- (Its icon from its device: the listing carries it.)
		lead = words.tile(p, sizes.ROW_LEAD),
		-- (Zeron's own: what it's allowed, wrapped on a line of its own.)
		-- (Someone else's: a newer version found where it came from.)
		detail = function(): string?
			local it = now:get()
			return words.grants(it) or words.update(it)
		end,
		truncate = true,
		-- Its controls; before them, Unverified for one whose maker Zeron
		-- can't vouch for.
		control = ui.row {
			gap = "$space.3",
			items = "center",
			UpdateButton { now = now },
			ui.show(function(): boolean
				return words.unverified(now:get())
			end, ds.Badge { ui.t("plugins.words.unverified"), tone = "warning", class = "plugin-unverified" }),
			ui.show(function(): boolean
				return state.account(now:get())
			end, ds.Badge { ui.t("plugins.page.all_devices"), tone = "neutral", class = "plugin-all-devices" }),
			Control { now = now, on = device_now() },
		},
	}
end

local function none(which: string): Node
	local title = if which == "yours" then ui.t("plugins.page.none_yours") else ui.t("plugins.page.none")
	return ui.switch(function(): string
		return if device() then "elsewhere" else "here"
	end, {
		here = ds.EmptyState {
			icon = "widget",
			title = title,
			body = ui.t("plugins.page.none_body"),
			size = "sm",
			action = {
				label = ui.t("plugins.page.show_plugins_folder"),
				on_click = function()
					state.open_folder(nil)
				end,
			},
		},
		elsewhere = ds.EmptyState {
			icon = "widget",
			title = title,
			body = ui.t("plugins.page.none_body_device"),
			size = "sm",
			action = {
				label = ui.t("plugins.page.install_link"),
				on_click = function()
					installing:set(true)
				end,
			},
		},
	})
end

local function away_notice(): Node
	return ds.Callout {
		tone = "neutral",
		icon = "wifi-off",
		title = function(): string
			return ui.t("plugins.page.device_offline_title", { device = device_name() }):get()
		end,
		body = ui.t("plugins.page.device_offline_body"),
		action = {
			label = ui.t("plugins.page.try_again"),
			on_click = function()
				local d = device()
				if d then
					state.target(d)
				end
			end,
		},
	}
end

local function dialogs(): { Node }
	return {
		ds.Dialog {
			open = removing_open,
			title = ui.t("plugins.page.remove_title"),
			body = function(): string
				return if removing_on:get()
					then ui.t("plugins.page.remove_body_device", { device = device_name() }):get()
					else ui.t("plugins.page.remove_body"):get()
			end,
			tone = "danger",
			confirm = {
				label = ui.t("common.remove"),
				on_click = function()
					local id, on = removing:peek(), removing_on:peek()
					removing:set(nil)
					if id then
						local p: any = state.remove(id, on)
						if p ~= nil then
							p:after(function(_: any) end, failed(ui.t("plugins.page.couldnt_remove")))
						end
					end
				end,
			},
		},
		ds.Dialog {
			open = naming,
			title = ui.t("plugins.page.new_title"),
			body = ui.t("plugins.page.new_body"),
			size = "sm",
			confirm = {
				label = ui.t("plugins.page.make_it"),
				on_click = function()
					local name = string.match(new_name:peek(), "^%s*(.-)%s*$") or ""
					if name ~= "" then
						state.new_plugin(name)
						tab:set("yours")
					end
				end,
			},
			ds.TextField {
				value = new_name,
				label = ui.t("plugins.page.name"),
				placeholder = ui.t("plugins.page.name_placeholder"),
				select_on_focus = true,
				w_full = true,
			},
		},
		ds.Dialog {
			open = installing,
			title = function(): string
				return if device()
					then ui.t("plugins.page.install_dialog_title_device", { device = device_name() }):get()
					else ui.t("plugins.page.install_dialog_title"):get()
			end,
			body = function(): string
				return if device() then ui.t("plugins.page.install_dialog_body_device"):get() else ui.t("plugins.page.install_dialog_body"):get()
			end,
			size = "sm",
			confirm = {
				label = ui.t("plugins.page.install"),
				keep_open = true,
				busy = function(): boolean
					return install_busy:get()
				end,
				on_click = function()
					local link = string.match(install_link:peek(), "^%s*(.-)%s*$") or ""
					if link ~= "" then
						install { url = link, device = device() }
					end
				end,
			},
			ds.TextField {
				value = install_link,
				label = ui.t("plugins.page.link"),
				placeholder = "github.com/owner/plugin",
				select_on_focus = true,
				w_full = true,
			},
			ds.Button {
				id = "plugins-choose-file",
				tone = "secondary",
				size = "sm",
				disabled = function(): boolean
					return install_busy:get()
				end,
				on_click = choose_file,
				ui.t("plugins.page.choose_file"),
			},
		},
	}
end

function M.View(): Node
	visits.once("plugins", function()
		local d = device()
		if d then
			state.target(d)
		end
	end)
	local shown_id = ui.computed(function(): string
		return device() or ""
	end)
	ui.effect(function()
		shown_id:get()
		check_updates()
	end)
	local was_online: boolean? = nil
	ui.effect(function()
		local d = shown_device()
		local id = device()
		local online = d ~= nil and d.online ~= false
		if id and online and was_online == false and state.remote:peek().state == "offline" then
			state.target(id)
		end
		was_online = if id then online else nil
	end)
	return ds.Settings.Catalog {
		title = ui.t("plugins.page.title"),
		description = ui.t("plugins.page.description"),
		-- (On the title's line, as Providers' is.)
		actions = devices_page.picker(device, choose),
		search = { value = query, placeholder = ui.t("plugins.page.search") },
		tabs = {
			value = tab,
			label = ui.t("plugins.page.tabs"),
			options = {
				{ value = "installed", label = ui.t("plugins.page.installed"), count = count("installed") },
				{ value = "yours", label = ui.t("plugins.page.yours"), count = count("yours") },
			},
		},
		import = {
			label = ui.t("plugins.page.install_more"),
			on_click = function()
				installing:set(true)
			end,
		},
		status = function(): string
			if device() then
				if away() then
					return "away"
				end
				return if state.remote:get().state == "ready" then "ready" else "loading"
			end
			return state.now:get().state
		end,
		states = {
			offline = function(): Node
				return ds.Callout {
					tone = "warning",
					title = ui.t("plugins.page.offline_title"),
					body = ui.t("plugins.page.offline_body"),
				}
			end,
			setup = function(): Node
				return ds.Callout {
					tone = "info",
					title = ui.t("plugins.page.setup_title"),
					body = ui.t("plugins.page.setup_body"),
				}
			end,
			away = away_notice,
		},
		found = found,
		row = row,
		key = function(p: state.Item): string
			return `{device() or ""}/{p.id}`
		end,
		none = none,
		overlays = dialogs(),
	}
end

return M
