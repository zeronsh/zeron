local ds = require("@ds")
local Menu = require("@ds/menu")
local Surface = require("@ds/surface")
local FadeText = require("@ds/fade_text")
local Icon = require("@ds/icon")
local toast = require("@ds/toast")
local locale = require("@ds/locale")
local auth = require("@account/auth")
local store = require("@app/screens/settings/store")

local M = {}

local open = ui.state("shell_org_switcher_open", false)
local switching = ui.state("shell_org_switching", nil :: string?)
local creating = ui.state("shell_org_create_open", false)
local create_name = ui.state("shell_org_create_name", "")
local create_error = ui.state("shell_org_create_error", nil :: string?)
local creating_busy = ui.state("shell_org_create_busy", false)
local loaded_user = ""
local loaded_org: string? = nil
local load_gen = 0

local function role_label(role: string?): string
	return if role == "admin" then ui.t("settings.members.admin"):get() else ui.t("settings.members.member"):get()
end

local function org_key(o: store.Org): string
	return o.organization_id
end

local function inv_key(inv: store.PendingInvitation): string
	return inv.id
end

ui.effect(function()
	local acc = auth.account:get() :: auth.Account
	if acc.state ~= "signed_in" or not acc.user then
		load_gen += 1
		loaded_user = ""
		loaded_org = nil
		open:set(false)
		return
	end
	if loaded_user ~= acc.user.id or loaded_org ~= acc.organization_id then
		loaded_user = acc.user.id
		loaded_org = acc.organization_id
		load_gen += 1
		local mine = load_gen
		ui.after(0, function()
			if load_gen ~= mine then
				return
			end
			store.load_orgs()
			store.load_pending_invitations()
		end)
	end
end)

ui.effect(function()
	local typed = create_name:get()
	if typed ~= "" and create_error:peek() ~= nil then
		create_error:set(nil)
	end
end)

local function submit_create()
	if creating_busy:peek() then
		return
	end
	local trimmed = string.match(create_name:peek(), "^%s*(.-)%s*$") or ""
	if trimmed == "" then
		create_error:set(ui.t("shell.org_switcher.name_empty"):get())
		return
	elseif #trimmed > 80 then
		create_error:set(ui.t("shell.org_switcher.name_too_long"):get())
		return
	end
	creating_busy:set(true)
	create_error:set(nil)
	store.create_org(trimmed, function(ok: boolean, word: string?)
		creating_busy:set(false)
		if ok then
			creating:set(false)
			create_name:set("")
			create_error:set(nil)
		else
			create_error:set(store.says(word))
		end
	end)
end

local function switch_to(id: string)
	local cur = store.org:peek()
	if (cur and cur.organization_id == id) or switching:peek() ~= nil then
		open:set(false)
		return
	end
	switching:set(id)
	open:set(false)
	store.switch_org(id, function()
		switching:set(nil)
	end)
end

local function org_row(_o: store.Org, _i: number, o: State<store.Org>): Node
	local id = o:peek().organization_id
	local function is_current(): boolean
		local cur = store.org:get()
		return cur ~= nil and cur.organization_id == id
	end
	return Menu.Row {
		icon = "users-group-rounded",
		label = function()
			return o:get().name
		end,
		-- Active row uses a background wash without a check glyph per UI design rules.
		bg = function(): Color
			return if is_current() then "$zeron.menu.selected" else "#00000000"
		end,
		trail = {
			ds.Badge {
				function(): string
					return role_label(o:get().role)
				end,
				size = "sm",
				tone = "neutral",
			},
		},
		on_click = function()
			switch_to(id)
		end,
	}
end

local function invitation_row(_inv: store.PendingInvitation, _i: number, inv: State<store.PendingInvitation>): Node
	local id = inv:peek().id
	return ui.row {
		w_full = true,
		px = "$space.2",
		py = "$space.1",
		gap = "$space.2",
		items = "center",
		rounded = Menu.row_radius(),
		ui.column {
			grow = 1,
			min_w = 0,
			gap = "$zeron.space.hair",
			FadeText {
				function(): string
					local cur = inv:get()
					return cur.organization_name or cur.organization_id
				end,
				text_size = "$font.size.sm",
				line_height = "$font.line.sm",
				weight = "$font.weight.medium",
				color = "$text.primary",
			},
			FadeText {
				function(): string
					return ui.t("shell.org_switcher.invited_as", { role = role_label(inv:get().role) }):get()
				end,
				text_size = "$font.size.xs",
				line_height = "$font.line.xs",
				color = "$text.tertiary",
			},
		},
		ui.row {
			shrink = 0,
			gap = "$space.1",
			items = "center",
			ds.Button {
				ui.t("shell.org_switcher.accept"),
				size = "sm",
				tone = "secondary",
				on_click = function()
					open:set(false)
					store.accept_invitation(id, function(ok: boolean)
						if ok then
							toast.show { title = ui.t("shell.org_switcher.joined"):get(), tone = "success" }
						end
					end)
				end,
			},
			ds.Button {
				ui.t("shell.org_switcher.decline"),
				size = "sm",
				tone = "ghost",
				on_click = function()
					store.decline_invitation(id)
				end,
			},
		},
	}
end

function M.View(): Node
	local function active_name(): string
		local o = store.org:get()
		if o and o.name ~= "" then
			return o.name
		end
		return ui.t("shell.org_switcher.no_org"):get()
	end
	local function toggle()
		local next_open = not open:peek()
		open:set(next_open)
		if next_open then
			store.load_pending_invitations()
		end
	end
	local trigger = Surface {
		id = "sidebar-org-switcher",
		depth = "flat",
		interactive = true,
		selected = function(): boolean
			return open:get()
		end,
		role = "button",
		focusable = true,
		expanded = function(): boolean
			return open:get()
		end,
		label = ui.t("shell.org_switcher.label"),
		w_full = true,
		h = "$zeron.menu.row",
		px = "$space.2",
		gap = "$space.2",
		items = "center",
		border = 0,
		direction = "row",
		on_click = toggle,
		on_key = function(e)
			if e.key == " " or e.key == "Enter" then
				toggle()
				return true
			end
			return false
		end,
		ui.div {
			shrink = 0,
			color = "$text.secondary",
			Icon { name = "users-group-rounded", size = 14 },
		},
		FadeText {
			active_name,
			grow = 1,
			min_w = 0,
			text_size = "$font.size.sm",
			weight = "$font.weight.medium",
			color = "$text.primary",
		},
		ui.show(function(): boolean
			local o = store.org:get()
			return o ~= nil and o.role ~= nil
		end, ds.Badge {
			function(): string
				local o = store.org:get()
				return role_label(if o then o.role else nil)
			end,
			size = "sm",
			tone = "neutral",
		}),
		ui.show(function(): boolean
			return #store.pending_invitations:get() > 0
		end, ds.Badge {
			function(): string
				return tostring(#store.pending_invitations:get())
			end,
			size = "sm",
			tone = "accent",
			dot = true,
			shape = "pill",
		}),
		ui.div {
			shrink = 0,
			color = "$text.tertiary",
			Icon { name = "alt-arrow-down", size = 12 },
		},
	}

	local menu = ui.menu(Menu.panel {
		open = open,
		anchor = trigger,
		placement = { side = "bottom", align = "start", offset = 4 },
		w = 272,
		Menu.Group {
			heading = locale.s("shell.org_switcher.organizations"),
			ui.each(store.orgs, org_row, { key = org_key }),
		},
		ui.show(function(): boolean
			return #store.pending_invitations:get() > 0
		end, ui.column {
			w_full = true,
			Menu.Rule(),
			Menu.Group {
				heading = locale.s("shell.org_switcher.pending_invitations"),
				ui.each(store.pending_invitations, invitation_row, { key = inv_key }),
			},
		}),
		Menu.Rule(),
		Menu.Group {
			Menu.Row {
				icon = "plus",
				label = locale.s("shell.org_switcher.create_org"),
				on_click = function()
					open:set(false)
					create_name:set("")
					create_error:set(nil)
					creating:set(true)
				end,
			},
		},
	})

	local dialog = ds.Dialog {
		open = creating,
		title = ui.t("shell.org_switcher.create_title"),
		body = ui.t("shell.org_switcher.create_body"),
		size = "sm",
		confirm = {
			label = ui.t("shell.org_switcher.create_confirm"),
			keep_open = true,
			busy = function(): boolean
				return creating_busy:get()
			end,
			on_click = submit_create,
		},
		ds.TextField {
			value = create_name,
			name = ui.t("shell.org_switcher.create_name_label"),
			placeholder = ui.t("shell.org_switcher.create_placeholder"),
			w_full = true,
			autofocus = true,
			error = function(): string?
				return create_error:get()
			end,
			on_commit = submit_create,
		},
	}

	return ui.show(
		auth.signed_in,
		ui.column {
			w_full = true,
			shrink = 0,
			menu,
			dialog,
		}
	)
end

return M
