-- Settings → Organization: organization details, security policies, leave and delete actions.

local ds = require("@ds")
local toast = require("@ds/toast")
local store = require("@app/screens/settings/store")
local search = require("@app/screens/settings/search")
local visits = require("@app/screens/settings/visits")

local M = {}

M.ID = "organization"
M.TITLE = "Organization"

search.index(M.ID, ui.t("settings.organization.title"), ui.t("settings.organization.terms"), {
	{
		key = "org_info",
		title = ui.t("settings.organization.name_label"),
		section = ui.t("settings.organization.overview_section"),
		terms = ui.t("settings.organization.terms"),
	},
	{
		key = "policies",
		title = ui.t("settings.organization.allow_whole_org_share.label"),
		section = ui.t("settings.organization.policies_section"),
	},
	{
		key = "policies",
		title = ui.t("settings.organization.allow_local_host_drivers.label"),
		section = ui.t("settings.organization.policies_section"),
	},
	{
		key = "policies",
		title = ui.t("settings.organization.allow_local_vault_leases.label"),
		section = ui.t("settings.organization.policies_section"),
	},
	{
		key = "policies",
		title = ui.t("settings.organization.default_local_approval_owner_only.label"),
		section = ui.t("settings.organization.policies_section"),
	},
	{
		key = "leave_org",
		title = ui.t("settings.organization.leave.label"),
		section = ui.t("settings.organization.danger_section"),
	},
	{
		key = "delete_org",
		title = ui.t("settings.organization.delete.label"),
		section = ui.t("settings.organization.danger_section"),
	},
})

local org_name = ui.state("settings_organization_name", "")
local org_touched = ui.state("settings_organization_touched", false)

local allow_whole_org_share = ui.state("settings_policy_whole_org_share", true)
local allow_local_host_drivers = ui.state("settings_policy_local_host_drivers", true)
local allow_local_vault_leases = ui.state("settings_policy_local_vault_leases", false)
local default_local_approval_owner_only = ui.state("settings_policy_local_approval_owner", true)

local leaving_open = ui.state("settings_org_leaving_open", false)
local leaving_busy = ui.state("settings_org_leaving_busy", false)
local leave_error = ui.state("settings_org_leave_error", nil :: string?)

local deleting_open = ui.state("settings_org_deleting_open", false)
local delete_busy = ui.state("settings_org_delete_busy", false)
local delete_signing_in = ui.state("settings_org_delete_signing_in", false)

ui.effect(function()
	local o = store.org:get()
	local n = if o then o.name else ""
	if not org_touched:peek() and org_name:peek() ~= n then
		org_name:set(n)
	end
end)

ui.effect(function()
	local typed = org_name:get()
	local o = store.org:peek()
	if o and typed ~= o.name and not org_touched:peek() then
		org_touched:set(true)
	end
end)

ui.effect(function()
	local p = store.policies:get()
	if p then
		ui.batch(function()
			allow_whole_org_share:set(p.allowWholeOrgShare == true)
			allow_local_host_drivers:set(p.allowLocalHostDrivers == true)
			allow_local_vault_leases:set(p.allowLocalVaultLeases == true)
			default_local_approval_owner_only:set(p.defaultLocalApprovalOwnerOnly == true)
		end)
	end
end)

local function load()
	store.load_org()
	store.load_policies()
end

local function rename_org()
	local n = string.match(org_name:peek(), "^%s*(.-)%s*$") or ""
	if n == "" or #n > 80 then
		return
	end
	store.rename_org(n, function(ok: boolean)
		if ok then
			org_touched:set(false)
		end
	end)
end

local function role_label(role: string?): string
	return if role == "admin" then ui.t("settings.members.admin"):get() else ui.t("settings.members.member"):get()
end

local function policy_row(label: Message, description: Message, value: State<boolean>, field: string): Node
	return ds.Settings.Row {
		label = label,
		description = description,
		control = ds.Switch {
			value = value,
			label = label,
			disabled = function(): boolean
				return not store.admin:get()
			end,
			on_change = function(on: boolean)
				store.update_policy({ [field] = on })
			end,
		},
	}
end

local function policies_kind(): string
	local s = store.state("policies")
	if s == "failed" then
		return "failed"
	elseif store.policies:get() == nil then
		return "loading"
	end
	return "ready"
end

local function policies_body(key: string): Node
	if key == "loading" then
		return ds.Settings.Group {
			ds.SkeletonRow { trail = 44 },
			ds.SkeletonRow { trail = 44 },
			ds.SkeletonRow { trail = 44 },
			ds.SkeletonRow { trail = 44 },
		}
	elseif key == "failed" then
		return ds.Callout {
			tone = "danger",
			title = ui.t("settings.organization.policies_failed") :: any,
			body = ui.t("settings.organization.policies_failed_body") :: any,
			action = {
				label = ui.t("common.retry") :: any,
				on_click = function()
					store.load_policies()
				end,
			},
		}
	end
	return ui.column {
		w_full = true,
		gap = "$space.3",
		ui.show(function(): boolean
			return not store.admin:get()
		end, ds.Callout {
			tone = "info",
			body = ui.t("settings.organization.policies_admin_hint") :: any,
		}),
		ds.Settings.Group {
			policy_row(
				ui.t("settings.organization.allow_whole_org_share.label"),
				ui.t("settings.organization.allow_whole_org_share.description"),
				allow_whole_org_share,
				"allowWholeOrgShare"
			),
			policy_row(
				ui.t("settings.organization.allow_local_host_drivers.label"),
				ui.t("settings.organization.allow_local_host_drivers.description"),
				allow_local_host_drivers,
				"allowLocalHostDrivers"
			),
			policy_row(
				ui.t("settings.organization.allow_local_vault_leases.label"),
				ui.t("settings.organization.allow_local_vault_leases.description"),
				allow_local_vault_leases,
				"allowLocalVaultLeases"
			),
			policy_row(
				ui.t("settings.organization.default_local_approval_owner_only.label"),
				ui.t("settings.organization.default_local_approval_owner_only.description"),
				default_local_approval_owner_only,
				"defaultLocalApprovalOwnerOnly"
			),
		},
	}
end

local function leave_org()
	local o = store.org:peek()
	if not o or leaving_busy:peek() then
		return
	end
	leaving_busy:set(true)
	leave_error:set(nil)
	local name = o.name
	store.leave_org(o.organization_id, function(ok: boolean, word: string?)
		leaving_busy:set(false)
		if ok then
			leaving_open:set(false)
			leave_error:set(nil)
			toast.show { title = ui.t("settings.organization.leave.left", { org = name }):get(), tone = "success" }
			return
		end
		if word == "last_admin" then
			leave_error:set(ui.t("settings.organization.leave.last_admin"):get())
		elseif word == "sole_member" then
			leave_error:set(ui.t("settings.organization.leave.sole_member"):get())
		else
			leave_error:set(store.says(word))
		end
	end)
end

local function delete_org(confirm: string)
	local o = store.org:peek()
	if not o or delete_busy:peek() then
		return
	end
	delete_busy:set(true)
	local name = o.name
	store.delete_org(o.organization_id, confirm, function(word: string?)
		delete_signing_in:set(false)
		delete_busy:set(false)
		if word == "cancelled" then
			return
		end
		deleting_open:set(false)
		if word then
			toast.show { title = ui.t("settings.organization.delete.failed"):get(), body = store.says(word), tone = "danger" }
			return
		end
		toast.show { title = ui.t("settings.organization.delete.deleted", { org = name }):get(), tone = "success" }
	end, function()
		delete_signing_in:set(true)
	end)
end
ui.effect(function()
	if not deleting_open:get() and delete_signing_in:peek() then
		store.cancel_delete()
	end
end)

local function page_kind(): string
	local s = store.state("org")
	if s == "failed" then
		return "failed"
	elseif store.org:get() == nil then
		return if s == "ready" then "none" else "loading"
	end
	return "org"
end

local function page_body(key: string): Node
	if key == "loading" then
		return ds.Settings.Group {
			ds.SkeletonRow { trail = 108 },
			ds.SkeletonRow { title = 130, line = 220, trail = 44 },
		}
	elseif key == "failed" then
		return ds.Callout {
			tone = "danger",
			title = ui.t("settings.organization.couldnt_load") :: any,
			body = ui.t("settings.organization.couldnt_load_body") :: any,
			action = {
				label = ui.t("common.retry") :: any,
				on_click = function()
					visits.again("organization", function()
						store.load_org(true)
						store.load_policies()
					end)
				end,
			},
		}
	elseif key == "none" then
		return ds.EmptyState {
			icon = "shield-check",
			title = ui.t("settings.organization.no_org") :: any,
			body = ui.t("settings.organization.no_org_body") :: any,
			size = "sm",
		}
	end

	return ui.column {
		w_full = true,
		gap = "$space.6",
		search.anchor(
			"org_info",
			ds.Settings.Section {
				title = ui.t("settings.organization.overview_section"),
				ds.Settings.Group {
					ds.Settings.Row {
						label = ui.t("settings.organization.name_label"),
						description = function()
							return if store.admin:get() then ui.t("settings.organization.name_admin"):get() else ui.t("settings.organization.name_member"):get()
						end,
						stacked = true,
						control = ui.row {
							w_full = true,
							gap = "$space.2",
							items = "center",
							ds.TextField {
								value = org_name,
								name = ui.t("settings.organization.name_label"),
								grow = 1,
								disabled = function(): boolean
									return not store.admin:get()
								end,
								on_commit = rename_org,
							},
							ui.show(function()
								return store.admin:get()
							end, ds.Button {
								ui.t("common.save"),
								tone = "secondary",
								disabled = function()
									local o = store.org:get()
									local n = string.match(org_name:get(), "^%s*(.-)%s*$") or ""
									return o == nil or n == "" or n == o.name
								end,
								on_click = rename_org,
							}),
						},
					},
					ds.Settings.Row {
						label = ui.t("settings.organization.role_label"),
						control = ds.Badge {
							function(): string
								local o = store.org:get()
								return role_label(if o then o.role else nil)
							end,
							size = "md",
						},
					},
					ds.Settings.Row {
						label = ui.t("settings.organization.id_label"),
						description = function(): string
							local o = store.org:get()
							return if o then o.organization_id else ""
						end,
					},
				},
			}
		),
		search.anchor(
			"policies",
			ds.Settings.Section {
				title = ui.t("settings.organization.policies_section"),
				description = ui.t("settings.organization.policies_description"),
				ui.presence(policies_kind, policies_body, { w_full = true, enter = { opacity = { 0, 1 }, duration = 120 }, exit = { opacity = 0, duration = 60 }, mode = "wait" }),
			}
		),
		ds.Settings.Section {
			title = ui.t("settings.organization.danger_section"),
			ds.Settings.Group {
				search.anchor(
					"leave_org",
					ds.Settings.Row {
						label = ui.t("settings.organization.leave.label"),
						description = ui.t("settings.organization.leave.description"),
						danger = true,
						on_click = function()
							if not leaving_busy:peek() then
								leave_error:set(nil)
								leaving_open:set(true)
							end
						end,
					}
				),
				ui.show(
					function()
						return store.admin:get()
					end,
					search.anchor("delete_org", ui.column {
						w_full = true,
						ds.Settings.Rule(),
						ds.Settings.Row {
							label = function(): string
								return if delete_busy:get()
									then ui.t("settings.organization.delete.busy"):get()
									else ui.t("settings.organization.delete.label"):get()
							end,
							description = ui.t("settings.organization.delete.description"),
							danger = true,
							on_click = function()
								if not delete_busy:peek() then
									delete_signing_in:set(false)
									deleting_open:set(true)
								end
							end,
						},
					})
				),
			},
		},
	}
end

local function dialogs(): Node
	return ui.column {
		ui.presence(function(): string
			local o = store.org:get()
			return if o then o.organization_id else ""
		end, function(_org_id: string): Node
			return ui.column {
				ds.Dialog {
					open = leaving_open,
					title = function(): string
						local o = store.org:get()
						return ui.t("settings.organization.leave.confirm_title", { org = if o then o.name else "" }):get()
					end,
					body = function(): string
						local o = store.org:get()
						return ui.t("settings.organization.leave.confirm_body", { org = if o then o.name else "" }):get()
					end,
					tone = "danger",
					size = "sm",
					confirm = {
						label = ui.t("settings.organization.leave.confirm"),
						keep_open = true,
						busy = function(): boolean
							return leaving_busy:get()
						end,
						on_click = leave_org,
					},
					ui.show(function(): boolean
						return leave_error:get() ~= nil
					end, ds.Callout {
						tone = "danger",
						body = function(): string
							return leave_error:get() or ""
						end,
					}),
				},
				ui.presence(function(): string
					local o = store.org:get()
					return if o then o.name else ""
				end, function(name: string): Node
					return ds.Dialog {
						open = deleting_open,
						title = ui.t("settings.organization.delete.confirm_title", { org = name }),
						body = ui.t("settings.organization.delete.confirm_body", { org = name }),
						tone = "danger",
						size = "md",
						confirm_text = name,
						confirm = {
							label = ui.t("settings.organization.delete.confirm"),
							keep_open = true,
							busy = function(): boolean
								return delete_busy:get()
							end,
							on_click = function()
								delete_org(name)
							end,
						},
						ui.show(
							delete_signing_in,
							ui.column {
								w_full = true,
								gap = "$space.1",
								ui.text {
									ui.t("settings.organization.delete.step_up.title"),
									text_size = "$font.size.md",
									line_height = "$font.line.md",
									weight = "$font.weight.medium",
									color = "$text.primary",
									wrap = true,
								},
								ui.text {
									function(): string
										return ui.t("settings.organization.delete.step_up.body", { org = name }):get()
									end,
									text_size = "$font.size.sm",
									line_height = "$font.line.sm",
									color = "$text.secondary",
									wrap = true,
								},
							}
						),
					}
				end),
			}
		end),
	}
end

function M.view(): Node
	visits.once("organization", load)
	return ui.column {
		w_full = true,
		items = "center",
		ds.Settings.Page {
			title = ui.t("settings.organization.title"),
			description = function(): string
				local o = store.org:get()
				return if o
					then ui.t("settings.organization.description", { org = o.name }):get()
					else ui.t("settings.organization.description_empty"):get()
			end :: any,
			ui.presence(page_kind, page_body, { w_full = true, enter = { opacity = { 0, 1 }, duration = 120 }, exit = { opacity = 0, duration = 60 }, mode = "wait" }),
		},
		dialogs(),
	}
end

return M
