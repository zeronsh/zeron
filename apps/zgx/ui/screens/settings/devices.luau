-- Settings → Devices: the computers your sessions sync across, the shipping app's Devices (crates/ui settings/devices.rs): this one first, each with its system, t

local ds = require("@ds")
local Menu = require("@ds/menu")
local locale = require("@ds/locale")
local toast = require("@ds/toast")
local status = require("@ds/status")
local sessions = require("@account/sessions")
local hosts = require("@account/hosts")
local search = require("@app/screens/settings/search")
local rename = require("@app/screens/settings/rename_row")

local M = {}

M.ID = "devices"
M.TITLE = "Devices"

search.index(M.ID, ui.t("settings.devices.title"), ui.t("settings.devices.terms"), {
	{ key = "hosts", title = ui.t("settings.devices.hosts.section"), terms = ui.t("settings.devices.hosts.terms") },
	{ key = "devices", title = ui.t("settings.devices.yours.label"), terms = ui.t("settings.devices.yours.terms") },
	{ key = "devices", title = ui.t("settings.devices.rename_one.label"), terms = ui.t("settings.devices.rename_one.terms") },
	{ key = "devices", title = ui.t("settings.devices.remove_one.label"), terms = ui.t("settings.devices.remove_one.terms") },
})

local PLATFORMS: { [string]: string } = {
	macos = "macOS",
	linux = "Linux",
	windows = "Windows",
	ios = "iOS",
	android = "Android",
}

function M.describe(d: sessions.Device, now: number): string
	local parts = { PLATFORMS[d.platform] or d.platform }
	if d.version then
		table.insert(parts, `v{d.version}`)
	end
	if d.here then
		return table.concat(parts, " · ")
	elseif d.online then
		table.insert(parts, ui.t("settings.devices.online"):get())
	elseif d.seen then
		table.insert(parts, ui.t("settings.devices.last_seen", { ago = status.ago(math.max(0, now - d.seen)) }):get())
	else
		table.insert(parts, ui.t("settings.devices.offline"):get())
	end
	return table.concat(parts, " · ")
end


local renaming = ui.state("settings_device_renaming", "")
local new_name = ui.state("settings_device_name", "")
local removing = ui.state("settings_device_removing", "")
local removing_name = ui.state("settings_device_removing_name", "")
local removing_open = ui.state("settings_device_removing_open", false)
local removing_busy = ui.state("settings_device_removing_busy", false)
local pending = ui.state("settings_device_pending_names", {} :: { [string]: string })

local function device(id: string): sessions.Device?
	for _, d in sessions.devices:get() or {} do
		if d.id == id then
			return d
		end
	end
	return nil
end

local function trimmed(s: string): string
	return string.match(s, "^%s*(.-)%s*$") or ""
end

local function name_of(d: sessions.Device): string
	return pending:get()[d.id] or d.name
end

local function set_pending(id: string, name: string?)
	pending:set_key(id, name)
end

ui.effect(function()
	local waiting = pending:get()
	for id, name in waiting do
		local d = device(id)
		if not d or d.name == name then
			set_pending(id, nil)
		end
	end
end)

local function why(err: any): string
	local word = if type(err) == "string" then err elseif type(err) == "table" or type(err) == "userdata" then err.message else nil
	if word == "offline" then
		return ui.t("settings.engine.offline"):get()
	elseif word == "online" then
		return ui.t("settings.devices.online_now"):get()
	elseif word == "outdated" then
		return ui.t("settings.engine.outdated"):get()
	end
	return ui.t("settings.devices.try_later"):get()
end

local function save_rename(id: string)
	local name = trimmed(new_name:peek())
	renaming:set("")
	local d = device(id)
	if not d or name == "" or name == name_of(d) then
		return
	end
	set_pending(id, name)
	sessions.rename_device(id, name):after(function() end, function(err: any)
		set_pending(id, nil)
		toast.show { title = ui.t("settings.devices.couldnt_rename"):get(), body = why(err), tone = "danger" }
	end)
end

local function remove()
	local id = removing:peek()
	if id == "" or removing_busy:peek() then
		return
	end
	removing_busy:set(true)
	sessions.remove_device(id):after(function()
		ui.batch(function()
			removing_busy:set(false)
			removing_open:set(false)
		end)
	end, function(err: any)
		ui.batch(function()
			removing_busy:set(false)
			removing_open:set(false)
		end)
		toast.show { title = ui.t("settings.devices.couldnt_remove"):get(), body = why(err), tone = "danger" }
	end)
end

function M.icon(platform: string): any
	return if platform == "linux" then "remote-server" elseif platform == "ios" or platform == "android" then "smartphone" else "laptop"
end
local icon_of = M.icon

function M.picker(shown: () -> string?, choose: (id: string) -> (), extra: (() -> { any })?): Node
	local function computers(): { sessions.Device }
		return sessions.computers(sessions.devices:get(), true)
	end
	local function here(): string
		for _, d in sessions.devices:get() or {} do
			if d.here then
				return d.id
			end
		end
		return ""
	end
	local function extras(): { any }
		return if extra then extra() else {}
	end
	return ui.show(
		function(): boolean
			return #computers() > 1 or #extras() > 0
		end,
		ui.component(function(): Node
			local chosen = ui.use_state(shown() or here())
			ui.effect(function()
				local id = shown() or here()
				if id ~= chosen:peek() then
					chosen:set(id)
				end
			end)
			return ds.Select {
				value = chosen,
				name = ui.t("settings.providers.device"),
				size = "sm",
				w = 200,
				options = function(): { any }
					local options = {}
					for _, d in computers() do
						table.insert(options, {
							value = d.id,
							label = d.name,
							icon = icon_of(d.platform),
							description = if not d.here and d.online == false then ui.t("settings.devices.offline") else nil,
						})
					end
					for _, e in extras() do
						table.insert(options, e)
					end
					return options
				end,
				on_change = choose,
			}
		end)({})
	)
end

local clock: State<number> = ui.state("settings_devices_clock", 0)

local function device_row(_d: sessions.Device, _i: number, d: State<sessions.Device>): Node
	local id = d:peek().id
	local menu_open = ui.use_state(false)
	local trigger = ui.ref()
	local function editing(): boolean
		return renaming:get() == id
	end
	local function refocus()
		ui.after(0, function()
			local el = trigger:peek()
			if el then
				el:focus()
			end
		end)
	end
	local more = ds.IconButton {
		icon = "more-horizontal",
		label = ui.t("settings.devices.more_for", { name = d:peek().name }),
		size = "md",
		tone = "quiet",
		on_click = function()
			menu_open:set(not menu_open:peek())
		end,
	}
	local function online(): boolean
		return d:get().online == true
	end
	local remove_row = Menu.Row {
		icon = "trash-bin-minimalistic",
		label = locale.s("settings.devices.remove"),
		danger = true,
		on_click = function()
			menu_open:set(false)
			removing:set(id)
			removing_name:set(name_of(d:peek()))
			removing_open:set(true)
		end,
	}
	local remove_later = Menu.Row {
		icon = "trash-bin-minimalistic",
		label = locale.s("settings.devices.remove"),
		description = locale.s("settings.devices.remove_online"),
		disabled = true,
	}
	local menu = ui.menu(Menu.panel {
		open = menu_open,
		anchor = more,
		placement = { side = "bottom", align = "end", offset = 4 },
		w = 232,
		Menu.Group {
			Menu.Row {
				icon = "pen",
				label = locale.s("settings.devices.rename"),
				on_click = function()
					menu_open:set(false)
					new_name:set(name_of(d:peek()))
					renaming:set(id)
				end,
			},
		},
		if d:peek().here
			then nil
			else ui.column {
				w_full = true,
				Menu.Rule {},
				Menu.Group {
					ui.show(function(): boolean
						return not online()
					end, remove_row),
					ui.show(online, remove_later),
				},
			},
	})
	local icon = icon_of(d:peek().platform)
	return rename.Row {
		row = ds.Settings.Row {
			label = function(): string
				return name_of(d:get())
			end,
			description = function(): string
				return M.describe(d:get(), clock:get())
			end,
			lead = rename.lead(icon),
			badge = if d:peek().here then ds.Badge { ui.t("settings.devices.this_device"), size = "sm" } else nil,
			truncate = true,
			control = ui.div { ref = trigger, menu },
		},
		lead = function(): Node
			return rename.lead(icon)
		end,
		editing = editing,
		value = new_name,
		name = ui.t("settings.devices.name_of", { name = d:peek().name }),
		can_save = function(): boolean
			return trimmed(new_name:get()) ~= ""
		end,
		on_save = function()
			save_rename(id)
			refocus()
		end,
		on_cancel = function()
			renaming:set("")
			refocus()
		end,
	}
end

local function list_kind(list: State<{ sessions.Device }>): string
	if #list:get() > 0 then
		return "devices"
	end
	local s = sessions.state:get()
	return if s == "offline" then "offline" elseif s == "ready" then "none" else "loading"
end

local host_form_open = ui.state("settings_host_form_open", false)
local host_edit_id = ui.state("settings_host_edit_id", nil :: string?)
local host_name = ui.state("settings_host_name", "")
local host_address = ui.state("settings_host_address", "")
local host_token = ui.state("settings_host_token", "")
local host_cert_pem = ui.state("settings_host_cert_pem", nil :: string?)
local host_inspected_fp = ui.state("settings_host_inspected_fp", "")
local host_cert_fp = ui.state("settings_host_cert_fp", "")
local host_cert_clear = ui.state("settings_host_cert_clear", false)
local host_form_error = ui.state("settings_host_form_error", "")
local host_form_ok = ui.state("settings_host_form_ok", "")
local host_form_busy = ui.state("settings_host_form_busy", false)
local host_testing = ui.state("settings_host_testing", false)
local host_inspecting = ui.state("settings_host_inspecting", false)

local host_delete_open = ui.state("settings_host_delete_open", false)
local host_delete_id = ui.state("settings_host_delete_id", "")
local host_delete_name = ui.state("settings_host_delete_name", "")
local host_delete_busy = ui.state("settings_host_delete_busy", false)

local function err_text(err: any): string
	if type(err) == "string" then
		return err
	elseif type(err) == "table" or type(err) == "userdata" then
		return tostring(err.message or err)
	end
	return ui.t("settings.devices.try_later"):get()
end

local function host_status_label(st: string): string
	local key = `settings.devices.hosts.status_{st}`
	if st == "connected" or st == "connecting" or st == "reconnecting" or st == "disconnected"
		or st == "auth_error" or st == "tls_error" or st == "incompatible" or st == "error"
	then
		return ui.t(key):get()
	end
	return ui.t("settings.devices.hosts.status_disconnected"):get()
end

local function host_description(h: hosts.Host): string
	local parts = { h.address }
	if h.version and h.version ~= "" then
		table.insert(parts, `v{h.version}`)
	end
	if h.compatible == true then
		table.insert(parts, ui.t("settings.devices.hosts.compatible"):get())
	elseif h.compatible == false then
		table.insert(parts, ui.t("settings.devices.hosts.incompatible"):get())
	end
	table.insert(parts, host_status_label(h.status))
	if h.error and h.error ~= "" then
		table.insert(parts, h.error)
	end
	return table.concat(parts, " · ")
end

local function open_add_host()
	ui.batch(function()
		host_edit_id:set(nil)
		host_name:set("")
		host_address:set("")
		host_token:set("")
		host_cert_pem:set(nil)
		host_inspected_fp:set("")
		host_cert_fp:set("")
		host_cert_clear:set(false)
		host_form_error:set("")
		host_form_ok:set("")
		host_form_busy:set(false)
		host_testing:set(false)
		host_inspecting:set(false)
		host_form_open:set(true)
	end)
end

local function open_edit_host(h: hosts.Host)
	ui.batch(function()
		host_edit_id:set(h.id)
		host_name:set(h.name)
		host_address:set(h.address)
		host_token:set("")
		host_cert_pem:set(nil)
		host_inspected_fp:set("")
		host_cert_fp:set(h.fingerprint or "")
		host_cert_clear:set(false)
		host_form_error:set("")
		host_form_ok:set("")
		host_form_busy:set(false)
		host_testing:set(false)
		host_inspecting:set(false)
		host_form_open:set(true)
	end)
end

local function inspect_host_cert()
	if host_inspecting:peek() then
		return
	end
	host_form_error:set("")
	host_form_ok:set("")
	host_inspecting:set(true)
	hosts.inspect_cert(trimmed(host_address:peek())):after(function(res: any)
		ui.batch(function()
			host_inspecting:set(false)
			host_cert_pem:set(res.pem)
			host_inspected_fp:set(res.fingerprintDisplay or res.fingerprint or "")
			host_cert_fp:set("")
			host_cert_clear:set(false)
		end)
	end, function(err: any)
		ui.batch(function()
			host_inspecting:set(false)
			host_form_error:set(err_text(err))
		end)
	end)
end

local function test_host_form()
	if host_testing:peek() then
		return
	end
	host_form_error:set("")
	host_form_ok:set("")
	host_testing:set(true)
	local req: any = {
		id = host_edit_id:peek(),
		address = trimmed(host_address:peek()),
		token = trimmed(host_token:peek()),
		clearCertificate = host_cert_clear:peek(),
	}
	if req.token == "" then
		req.token = nil
	end
	if host_cert_pem:peek() then
		req.tlsCertPem = host_cert_pem:peek()
		req.tlsFingerprint = trimmed(host_cert_fp:peek())
	elseif not host_cert_clear:peek() and trimmed(host_cert_fp:peek()) ~= "" then
		req.tlsFingerprint = trimmed(host_cert_fp:peek())
	end
	hosts.test(req):after(function(res: any)
		ui.batch(function()
			host_testing:set(false)
			host_form_ok:set(ui.t("settings.devices.hosts.test_ok", { version = res.version or "?" }):get())
		end)
	end, function(err: any)
		ui.batch(function()
			host_testing:set(false)
			host_form_error:set(err_text(err))
		end)
	end)
end

local function save_host_form()
	if host_form_busy:peek() then
		return
	end
	host_form_error:set("")
	host_form_ok:set("")
	host_form_busy:set(true)
	local req: any = {
		id = host_edit_id:peek(),
		name = trimmed(host_name:peek()),
		address = trimmed(host_address:peek()),
		token = trimmed(host_token:peek()),
		clearCertificate = host_cert_clear:peek(),
	}
	if req.token == "" then
		req.token = nil
	end
	if host_cert_pem:peek() then
		req.tlsCertPem = host_cert_pem:peek()
		req.tlsFingerprint = trimmed(host_cert_fp:peek())
	elseif not host_cert_clear:peek() and trimmed(host_cert_fp:peek()) ~= "" then
		req.tlsFingerprint = trimmed(host_cert_fp:peek())
	end
	hosts.save(req):after(function()
		ui.batch(function()
			host_form_busy:set(false)
			host_token:set("")
			host_cert_pem:set(nil)
			host_inspected_fp:set("")
			host_form_open:set(false)
		end)
	end, function(err: any)
		ui.batch(function()
			host_form_busy:set(false)
			host_form_error:set(err_text(err))
		end)
	end)
end

local function confirm_delete_host()
	local id = host_delete_id:peek()
	if id == "" or host_delete_busy:peek() then
		return
	end
	host_delete_busy:set(true)
	hosts.delete(id):after(function()
		ui.batch(function()
			host_delete_busy:set(false)
			host_delete_open:set(false)
		end)
	end, function(err: any)
		ui.batch(function()
			host_delete_busy:set(false)
			host_delete_open:set(false)
		end)
		toast.show { title = ui.t("settings.devices.couldnt_remove"):get(), body = err_text(err), tone = "danger" }
	end)
end

local function remote_host_row(_h: hosts.Host, _i: number, h: State<hosts.Host>): Node
	local id = h:peek().id
	local menu_open = ui.use_state(false)
	local function is_active(): boolean
		return hosts.active:get() == id and not hosts.disconnected:get()
	end
	local function is_disconnected_active(): boolean
		return hosts.active:get() == id and hosts.disconnected:get()
	end
	local more = ds.IconButton {
		icon = "more-horizontal",
		label = ui.t("settings.devices.more_for", { name = h:peek().name }),
		size = "md",
		tone = "quiet",
		on_click = function()
			menu_open:set(not menu_open:peek())
		end,
	}
	local menu = ui.menu(Menu.panel {
		open = menu_open,
		anchor = more,
		placement = { side = "bottom", align = "end", offset = 4 },
		w = 220,
		Menu.Group {
			ui.show(function(): boolean
				return not is_active()
			end, Menu.Row {
				icon = "remote-server",
				label = function(): string
					return if is_disconnected_active()
						then ui.t("settings.devices.hosts.reconnect"):get()
						else ui.t("settings.devices.hosts.connect"):get()
				end,
				on_click = function()
					menu_open:set(false)
					hosts.connect(id)
				end,
			}),
			ui.show(is_active, Menu.Row {
				icon = "refresh",
				label = locale.s("settings.devices.hosts.reconnect"),
				on_click = function()
					menu_open:set(false)
					hosts.reconnect(id)
				end,
			}),
			ui.show(is_active, Menu.Row {
				icon = "close-circle",
				label = locale.s("settings.devices.hosts.disconnect"),
				on_click = function()
					menu_open:set(false)
					hosts.disconnect()
				end,
			}),
			Menu.Row {
				icon = "check-circle",
				label = locale.s("settings.devices.hosts.test"),
				on_click = function()
					menu_open:set(false)
					hosts.test({ id = id }):after(function(res: any)
						toast.show {
							title = h:peek().name,
							body = ui.t("settings.devices.hosts.test_ok", { version = res.version or "?" }):get(),
						}
					end, function(err: any)
						toast.show { title = h:peek().name, body = err_text(err), tone = "danger" }
					end)
				end,
			},
			Menu.Row {
				icon = "pen",
				label = locale.s("settings.devices.hosts.edit"),
				on_click = function()
					menu_open:set(false)
					open_edit_host(h:peek())
				end,
			},
		},
		Menu.Rule {},
		Menu.Group {
			Menu.Row {
				icon = "trash-bin-minimalistic",
				label = locale.s("settings.devices.hosts.delete"),
				danger = true,
				on_click = function()
					menu_open:set(false)
					host_delete_id:set(id)
					host_delete_name:set(h:peek().name)
					host_delete_open:set(true)
				end,
			},
		},
	})
	return ds.Settings.Row {
		label = function(): string
			return h:get().name
		end,
		description = function(): string
			return host_description(h:get())
		end,
		lead = rename.lead("remote-server"),
		badge = ui.show(function(): boolean
			return hosts.active:get() == id
		end, ds.Badge {
			function(): string
				if hosts.disconnected:get() then
					return ui.t("settings.devices.hosts.status_disconnected"):get()
				end
				return ui.t("settings.devices.hosts.active"):get()
			end,
			size = "sm",
		}),
		truncate = true,
		control = ui.row {
			gap = "$space.2",
			items = "center",
			ui.show(function(): boolean
				return not is_active()
			end, function(): Node
				return ds.Button {
					function(): string
						return if is_disconnected_active()
							then ui.t("settings.devices.hosts.reconnect"):get()
							else ui.t("settings.devices.hosts.connect"):get()
					end,
					size = "sm",
					tone = "secondary",
					on_click = function()
						hosts.connect(id)
					end,
				}
			end),
			menu,
		},
	}
end

local function host_form_dialog(): Node
	ui.effect(function()
		if not host_form_open:get() then
			if host_token:peek() ~= "" then
				host_token:set("")
			end
			if host_cert_pem:peek() ~= nil then
				host_cert_pem:set(nil)
			end
			if host_inspected_fp:peek() ~= "" then
				host_inspected_fp:set("")
			end
		end
	end)
	return ds.Dialog {
		open = host_form_open,
		size = "sm",
		title = function(): string
			return if host_edit_id:get()
				then ui.t("settings.devices.hosts.form_edit_title"):get()
				else ui.t("settings.devices.hosts.form_add_title"):get()
		end,
		body = ui.t("settings.devices.hosts.form_body"),
		confirm = {
			label = ui.t("settings.devices.hosts.form_save"),
			keep_open = true,
			busy = function(): boolean
				return host_form_busy:get()
			end,
			on_click = save_host_form,
		},
		ui.column {
			w_full = true,
			gap = "$space.3",
			ds.TextField {
				value = host_name,
				label = ui.t("settings.devices.hosts.form_name"),
				placeholder = ui.t("settings.devices.hosts.form_name_placeholder"),
				w_full = true,
			},
			ds.TextField {
				value = host_address,
				label = ui.t("settings.devices.hosts.form_address"),
				placeholder = ui.t("settings.devices.hosts.form_address_placeholder"),
				inputmode = "url",
				w_full = true,
			},
			ds.TextField {
				value = host_token,
				label = ui.t("settings.devices.hosts.form_token"),
				placeholder = function(): string
					return if host_edit_id:get()
						then ui.t("settings.devices.hosts.form_token_edit_placeholder"):get()
						else ui.t("settings.devices.hosts.form_token_placeholder"):get()
				end,
				secure = true,
				w_full = true,
			},
			ui.column {
				w_full = true,
				gap = "$space.2",
				ui.row {
					w_full = true,
					gap = "$space.2",
					items = "center",
					ds.Button {
						function(): string
							return if host_inspecting:get()
								then ui.t("settings.devices.hosts.form_inspecting"):get()
								else ui.t("settings.devices.hosts.form_inspect_cert"):get()
						end,
						size = "sm",
						tone = "secondary",
						disabled = function(): boolean
							return host_inspecting:get() or trimmed(host_address:get()) == ""
						end,
						on_click = inspect_host_cert,
					},
					ds.Button {
						function(): string
							return if host_testing:get()
								then ui.t("settings.devices.hosts.testing"):get()
								else ui.t("settings.devices.hosts.test"):get()
						end,
						size = "sm",
						tone = "secondary",
						disabled = function(): boolean
							return host_testing:get() or trimmed(host_address:get()) == ""
						end,
						on_click = test_host_form,
					},
				},
				ui.show(function(): boolean
					return (host_inspected_fp:get() ~= "" or trimmed(host_cert_fp:get()) ~= "") and not host_cert_clear:get()
				end, function(): Node
					return ui.column {
						w_full = true,
						gap = "$space.2",
						ui.show(function(): boolean
							return host_inspected_fp:get() ~= ""
						end, function(): Node
							return ds.Callout {
								tone = "info",
								title = ui.t("settings.devices.hosts.form_inspected_title") :: any,
								body = function(): string
									return host_inspected_fp:get()
								end,
							}
						end),
						ds.TextField {
							value = host_cert_fp,
							label = ui.t("settings.devices.hosts.form_fingerprint"),
							placeholder = ui.t("settings.devices.hosts.form_fingerprint_placeholder"),
							w_full = true,
						},
						ds.Button {
							ui.t("settings.devices.hosts.form_clear_cert"),
							size = "sm",
							tone = "ghost",
							on_click = function()
								host_cert_pem:set(nil)
								host_inspected_fp:set("")
								host_cert_fp:set("")
								host_cert_clear:set(true)
							end,
						},
					}
				end),
			},
			ui.show(function(): boolean
				return host_form_ok:get() ~= ""
			end, function(): Node
				return ds.Callout {
					tone = "success",
					title = function(): string
						return host_form_ok:get()
					end,
				}
			end),
			ui.show(function(): boolean
				return host_form_error:get() ~= ""
			end, function(): Node
				return ds.Callout {
					tone = "danger",
					title = function(): string
						return host_form_error:get()
					end,
				}
			end),
			ds.Callout {
				tone = "neutral",
				title = ui.t("settings.devices.hosts.form_security_title") :: any,
				body = ui.t("settings.devices.hosts.form_security_body") :: any,
			},
		},
	}
end

function M.view(): Node
	local list = ui.computed(function(): { sessions.Device }
		return sessions.computers(sessions.devices:get())
	end)
	local remote_list = hosts.list
	clock = ui.use_state(os.time())
	ui.every(60000, function()
		clock:set(os.time())
		return true
	end)
	return ui.column {
		w_full = true,
		items = "center",
		ds.Settings.Page {
			title = ui.t("settings.devices.title"),
			description = ui.t("settings.devices.description"),
			search.anchor(
				"hosts",
				ds.Settings.Section {
					title = ui.t("settings.devices.hosts.section"),
					description = ui.t("settings.devices.hosts.description"),
					trail = ds.Button {
						ui.t("settings.devices.hosts.add"),
						size = "sm",
						tone = "secondary",
						on_click = open_add_host,
					},
					ds.Settings.Group {
						ds.Settings.Row {
							label = ui.t("settings.devices.hosts.local_name"),
							description = ui.t("settings.devices.hosts.local_description"),
							lead = rename.lead("laptop"),
							badge = ui.show(function(): boolean
								return hosts.active:get() == "local"
							end, function(): Node
								return ds.Badge { ui.t("settings.devices.hosts.active"), size = "sm" }
							end),
							control = ui.show(function(): boolean
								return hosts.active:get() ~= "local"
							end, function(): Node
								return ds.Button {
									ui.t("settings.devices.hosts.switch_local"),
									size = "sm",
									tone = "secondary",
									on_click = function()
										hosts.switch_local()
									end,
								}
							end),
						},
					},
					ui.show(function(): boolean
						return #remote_list:get() > 0
					end, ds.Settings.Each(remote_list, remote_host_row, {
						key = function(h: hosts.Host): string
							return h.id
						end,
					})),
				}
			),
			search.anchor(
				"devices",
				ds.Settings.Section {
					title = ui.t("settings.devices.yours.label"),
					ui.presence(function(): string
						return list_kind(list)
					end, function(kind: string): Node
						if kind == "loading" then
							return ui.column {
								w_full = true,
								label = ui.t("common.loading"),
								live = "polite",
								ds.Settings.Group {
									ds.SkeletonRow { trail = 28 },
									ds.SkeletonRow { title = 110, line = 180, trail = 28 },
								},
							}
						elseif kind == "offline" then
							return ds.Callout {
								tone = "danger",
								title = ui.t("settings.devices.offline_title") :: any,
								body = ui.t("settings.engine.offline") :: any,
							}
						elseif kind == "none" then
							return ds.EmptyState {
								icon = "laptop",
								title = ui.t("settings.devices.empty_title"),
								body = ui.t("settings.devices.empty_body"),
								size = "sm",
							}
						end
						return ds.Settings.Each(list, device_row, {
							key = function(d: sessions.Device): string
								return d.id
							end,
						})
					end, { w_full = true, enter = { opacity = { 0, 1 }, duration = 120 }, exit = { opacity = 0, duration = 60 }, mode = "wait" }),
				}
			),
		},
		host_form_dialog(),
		ds.Dialog {
			open = host_delete_open,
			title = (function(): string
				return ui.t("settings.devices.hosts.delete_title", { name = host_delete_name:get() }):get()
			end) :: any,
			body = ui.t("settings.devices.hosts.delete_body"),
			tone = "danger",
			size = "sm",
			confirm = {
				label = ui.t("settings.devices.hosts.delete_confirm"),
				keep_open = true,
				busy = function(): boolean
					return host_delete_busy:get()
				end,
				on_click = confirm_delete_host,
			},
		},
		ds.Dialog {
			open = removing_open,
			title = (function(): string
				return ui.t("settings.devices.remove_title", { name = removing_name:get() }):get()
			end) :: any,
			body = ui.t("settings.devices.remove_body"),
			tone = "danger",
			size = "sm",
			confirm = {
				label = ui.t("settings.devices.remove_confirm"),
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
