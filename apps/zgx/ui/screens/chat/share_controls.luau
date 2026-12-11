--!strict

local auth = require("@account/auth")
local multiplayer = require("@account/multiplayer")
local sessions = require("@account/sessions")
local chat_store = require("@app/screens/chat/store")
local boundary = require("@app/screens/shell/boundary")
local route = require("@app/screens/shell/route")
local settings_store = require("@app/screens/settings/store")
local ds = require("@ds")
local people = require("@ds/people")
local Menu = require("@ds/menu")
local locale = require("@ds/locale")

local M = {}

local POPOVER_W = ui.raw(340, "share settings popover width")
local active_presence_chat: string? = nil

local function current_chat_meta(chat_id: string?): { [string]: any }?
	if not chat_id or chat_id == "" then
		return nil
	end
	local now = sessions.now:peek()
	for _, c in now.chats do
		if c.id == chat_id then
			local host_kind: multiplayer.HostKind = if c.cloud then "personal_cloud" else "local"
			return {
				chat_id = c.id,
				title = c.title,
				host_device_id = c.device,
				space_id = c.project,
				branch = (c :: any).branch,
				host_kind = host_kind,
			}
		end
	end
	local sess = chat_store.session:peek()
	if sess and sess.id == chat_id then
		local host_kind: multiplayer.HostKind = if sess.host_kind == "org_cloud" or sess.host_kind == "personal_cloud" or sess.host_kind == "local"
			then sess.host_kind :: multiplayer.HostKind
			elseif sess.cloud then "personal_cloud"
			else "local"
		return {
			chat_id = sess.id,
			title = sess.title,
			host_device_id = sess.device,
			space_id = sess.project,
			branch = sess.branch,
			host_kind = host_kind,
		}
	end
	return {
		chat_id = chat_id,
		host_kind = "local",
	}
end

local function error_message(err: any): any
	local s = if type(err) == "table" and type(err.message) == "string"
		then err.message
		elseif type(err) == "string" then err
		else tostring(err or "")
	if s == "policy_denied" then
		return locale.t("multiplayer.error.policy_denied")
	elseif s == "forbidden" then
		return locale.t("multiplayer.error.forbidden")
	elseif s == "frozen" then
		return locale.t("multiplayer.error.frozen")
	elseif s == "offline" then
		return locale.t("multiplayer.error.offline")
	end
	return locale.t("multiplayer.error.generic")
end

local function open_notes_panel()
	local panel: any = boundary.load("@app/screens/panel")
	if panel and panel.show_notes then
		panel.show_notes()
	end
end

function M.View(): Node
	local popover_open = ui.use_state(false)
	local busy = ui.use_state(false)
	local notice = ui.use_state(nil :: any)

	local local_write = ui.use_state(false)
	local local_terminal = ui.use_state(false)
	local owner_approvals = ui.use_state(true)

	ui.effect(function()
		if auth.signed_in:get() then
			if #settings_store.members:peek() == 0 then
				settings_store.load_members()
			end
			if not settings_store.org:peek() then
				settings_store.load_org()
			end
			if not settings_store.policies:peek() then
				settings_store.load_policies()
			end
		end
	end)

	local chat_id = ui.computed(function(): string?
		local cur = route.current:get()
		if cur.name ~= "session" then
			return nil
		end
		return cur.session
	end)

	local share = ui.computed(function(): multiplayer.ShareSummary?
		return multiplayer.share_for(chat_id:get())
	end)

	local presence_list = ui.computed(function(): { multiplayer.PresenceMember }
		return multiplayer.presence_for(chat_id:get())
	end)

	local notes_list = ui.computed(function(): { multiplayer.ChatComment }
		return multiplayer.comments_for(chat_id:get())
	end)

	local can_manage = ui.computed(function(): boolean
		local id = chat_id:get()
		if not id or id == "" then
			return false
		end
		local s = share:get()
		if s then
			return s.role == "owner" or settings_store.admin:get() == true
		end
		local sess = chat_store.session:get()
		if sess and sess.id == id and (sess.role == nil or sess.role == "owner") then
			return true
		end
		for _, c in sessions.now:get().chats do
			if c.id == id then
				return true
			end
		end
		return false
	end)

	local function resolved_host_kind(): multiplayer.HostKind
		local s = share:get()
		if s then
			return s.host_kind
		end
		local meta = current_chat_meta(chat_id:peek())
		if meta and meta.host_kind then
			return meta.host_kind :: multiplayer.HostKind
		end
		return "local"
	end

	-- Keep safety switches synchronized with the active share (or org policy defaults when unshared)
	ui.effect(function()
		local s = share:get()
		local policies: any = settings_store.policies:get()
		if s then
			local_write:set(s.local_write_opt_in == true)
			local_terminal:set(s.local_terminal_opt_in == true)
			owner_approvals:set(s.owner_only_approvals == true)
		else
			local_write:set(false)
			local_terminal:set(false)
			local def = if policies and policies.defaultLocalApprovalOwnerOnly ~= nil
				then policies.defaultLocalApprovalOwnerOnly == true
				else true
			owner_approvals:set(def)
		end
	end)

	-- Broadcast viewing / left presence for shared sessions
	ui.effect(function()
		local signed = auth.signed_in:get()
		local id = chat_id:get()
		local s = if id then multiplayer.share_for(id) else nil
		if active_presence_chat and active_presence_chat ~= id then
			local prev = active_presence_chat
			active_presence_chat = nil
			if multiplayer.peek_share_for(prev) then
				pcall(multiplayer.set_presence, prev, "left")
			end
		end
		if signed and id and s and active_presence_chat ~= id then
			active_presence_chat = id
			pcall(multiplayer.set_presence, id, "viewing")
		end
	end)

	ui.on_cleanup(function()
		if active_presence_chat and multiplayer.peek_share_for(active_presence_chat) then
			pcall(multiplayer.set_presence, active_presence_chat, "left")
			active_presence_chat = nil
		end
	end)

	local function ensure_org_data()
		if not settings_store.org:peek() then
			settings_store.load_org()
		end
		if not settings_store.policies:peek() then
			settings_store.load_policies()
		end
		if #settings_store.members:peek() == 0 then
			settings_store.load_members()
		end
		local id = chat_id:peek()
		if id and id ~= "" then
			pcall(multiplayer.get_share, id)
		end
	end

	local function run_update(patch: { [string]: any })
		local id = chat_id:peek()
		if not id or id == "" or busy:peek() then
			return
		end
		local s = multiplayer.peek_share_for(id)
		local meta = current_chat_meta(id) or {}
		local payload: { [string]: any } = {
			chat_id = id,
			org_role = if s then s.org_role else "none",
			host_kind = if s then s.host_kind else (meta.host_kind or "local"),
			host_device_id = if s then s.host_device_id else meta.host_device_id,
			space_id = if s then s.space_id else meta.space_id,
			branch = if s then s.branch else meta.branch,
			title = if s then s.title else meta.title,
			local_write_opt_in = local_write:peek(),
			local_terminal_opt_in = local_terminal:peek(),
			owner_only_approvals = owner_approvals:peek(),
		}
		for k, v in patch do
			payload[k] = v
		end
		busy:set(true)
		notice:set(nil)
		multiplayer
			.update_share(payload)
			:after(function()
				busy:set(false)
			end, function(err: any)
				busy:set(false)
				notice:set(error_message(err))
			end)
	end

	local function policy_flags(): (boolean, boolean)
		local policies: any = settings_store.policies:get()
		local whole_org = if policies and policies.allowWholeOrgShare ~= nil
			then policies.allowWholeOrgShare == true
			elseif policies and policies.allow_whole_org_share ~= nil then policies.allow_whole_org_share == true
			else true
		local local_drivers = if policies and policies.allowLocalHostDrivers ~= nil
			then policies.allowLocalHostDrivers == true
			elseif policies and policies.allow_local_host_drivers ~= nil then policies.allow_local_host_drivers == true
			else true
		return whole_org, local_drivers
	end

	local presence_people = ui.computed(function(): { people.Who }
		local list = presence_list:get()
		local members = settings_store.members:get()
		local me: any = auth.user:get()
		local my_id = if me and type(me.id) == "string" then me.id else nil
		local out: { people.Who } = {}
		local others: { people.Who } = {}
		for _, entry in list do
			local who = multiplayer.resolve_member(entry.user_id, members, me)
			local item: people.Who = {
				id = who.user_id,
				name = who.name,
				src = who.avatar,
			}
			if my_id and entry.user_id == my_id then
				table.insert(others, item)
			else
				table.insert(out, item)
			end
		end
		if #out == 0 then
			return others
		end
		return out
	end)

	local active_status_text = ui.computed(function(): string
		local list = presence_list:get()
		local members = settings_store.members:get()
		local me: any = auth.user:get()
		for _, entry in list do
			if entry.state == "typing" then
				local who = multiplayer.resolve_member(entry.user_id, members, me)
				return locale.s("multiplayer.presence.typing", { name = who.name })
			elseif entry.state == "commenting" then
				local who = multiplayer.resolve_member(entry.user_id, members, me)
				return locale.s("multiplayer.presence.commenting", { name = who.name })
			end
		end
		return ""
	end)

	local function share_popover(anchor_node: Node): Node
		local function org_row(id: string, role_value: multiplayer.OrgRole, title_msg: any, desc_msg: any, is_disabled: boolean): Node
			return Menu.Row {
				id = id,
				label = title_msg,
				description = desc_msg,
				disabled = is_disabled,
				checked = function(): boolean
					local s = share:get()
					local current = if s then s.org_role else "none"
					return current == role_value
				end,
				on_click = function()
					if is_disabled then
						return
					end
					run_update({ org_role = role_value })
				end,
			}
		end

		local function member_row(member: multiplayer.ShareMember): Node
			local members = settings_store.members:get()
			local who = multiplayer.resolve_member(member.user_id, members)
			local is_local = resolved_host_kind() == "local"
			local _, local_drivers = policy_flags()
			local driver_disabled = is_local and not local_drivers
			local next_role: multiplayer.MemberRole = if member.role == "driver" then "viewer" else "driver"

			return ui.row {
				id = `share-member-{member.user_id}`,
				w_full = true,
				items = "center",
				gap = "$space.2",
				px = "$space.2",
				py = "$space.1",
				ds.Avatar {
					seed = member.user_id,
					size = 20,
					src = who.avatar,
					label = who.name,
				},
				ui.column {
					grow = 1,
					min_w = 0,
					ds.FadeText {
						who.name,
						text_size = "$font.size.sm",
						color = "$text.primary",
					},
					ui.text {
						if member.role == "driver" then locale.t("multiplayer.role.driver") else locale.t("multiplayer.role.viewer"),
						text_size = "$font.size.xs",
						color = "$text.tertiary",
					},
				},
				ds.Button {
					id = `share-member-role-{member.user_id}`,
					size = "xs",
					tone = "secondary",
					disabled = function(): boolean
						local _, local_drivers_now = policy_flags()
						return next_role == "driver" and resolved_host_kind() == "local" and not local_drivers_now
					end,
					on_click = function()
						local id = chat_id:peek()
						if not id then
							return
						end
						local _, local_drivers_now = policy_flags()
						if next_role == "driver" and resolved_host_kind() == "local" and not local_drivers_now then
							return
						end
						notice:set(nil)
						multiplayer.add_member(id, member.user_id, next_role):after(function() end, function(err: any)
							notice:set(error_message(err))
						end)
					end,
					if member.role == "driver"
						then locale.t("multiplayer.share.make_viewer")
						else locale.t("multiplayer.share.make_driver"),
				},
				ds.IconButton {
					id = `share-remove-{member.user_id}`,
					icon = "close-thin",
					size = "sm",
					tone = "quiet",
					label = locale.t("multiplayer.share.remove_member"),
					on_click = function()
						local id = chat_id:peek()
						if not id then
							return
						end
						notice:set(nil)
						multiplayer.remove_member(id, member.user_id):after(function() end, function(err: any)
							notice:set(error_message(err))
						end)
					end,
				},
			}
		end

		local function invite_candidate_row(candidate: any): Node
			local me: any = auth.user:get()
			local my_id = if me and type(me.id) == "string" then me.id else nil
			local uid = multiplayer.member_user_id(candidate, my_id) or ""
			local who = multiplayer.resolve_member(uid, settings_store.members:get(), me)

			local function grant_member(role: multiplayer.MemberRole)
				local id = chat_id:peek()
				local _, local_drivers_now = policy_flags()
				if not id or uid == "" or (role == "driver" and resolved_host_kind() == "local" and not local_drivers_now) then
					return
				end
				if multiplayer.peek_share_for(id) == nil then
					run_update({ org_role = "none", members = { { user_id = uid, role = role } } })
					return
				end
				notice:set(nil)
				multiplayer.add_member(id, uid, role):after(function() end, function(err: any)
					notice:set(error_message(err))
				end)
			end

			return ui.row {
				id = `share-candidate-{uid}`,
				w_full = true,
				items = "center",
				gap = "$space.2",
				px = "$space.2",
				py = "$space.1",
				ds.Avatar {
					seed = uid,
					size = 20,
					src = who.avatar,
					label = who.name,
				},
				ds.FadeText {
					who.name,
					grow = 1,
					min_w = 0,
					text_size = "$font.size.sm",
					color = "$text.primary",
				},
				ds.Button {
					id = `share-add-viewer-{uid}`,
					size = "xs",
					tone = "secondary",
					on_click = function()
						grant_member("viewer")
					end,
					locale.t("multiplayer.role.viewer"),
				},
				ds.Button {
					id = `share-add-driver-{uid}`,
					size = "xs",
					tone = "secondary",
					disabled = function(): boolean
						local _, local_drivers_now = policy_flags()
						return resolved_host_kind() == "local" and not local_drivers_now
					end,
					on_click = function()
						grant_member("driver")
					end,
					locale.t("multiplayer.role.driver"),
				},
			}
		end

		local current_members = ui.computed(function(): { multiplayer.ShareMember }
			local s = share:get()
			return if s and s.members then s.members else {}
		end)

		local addable_members = ui.computed(function(): { any }
			local members = settings_store.members:get()
			local s = share:get()
			local me: any = auth.user:get()
			local my_id = if me and type(me.id) == "string" then me.id else nil
			local owner_id = if s then s.owner_user_id else my_id
			local present: { [string]: boolean } = {}
			if s and s.members then
				for _, m in s.members do
					present[m.user_id] = true
				end
			end
			local out: { any } = {}
			for _, m in members do
				local uid = multiplayer.member_user_id(m, my_id)
				if uid and uid ~= "" and uid ~= owner_id and m.you ~= true and not present[uid] then
					table.insert(out, m)
				end
			end
			return out
		end)

		local function local_switch_row(row_id: string, state_val: any, title_msg: any, field_name: string): Node
			return ui.row {
				id = row_id,
				w_full = true,
				items = "center",
				gap = "$space.2",
				px = "$space.2",
				py = "$space.1",
				ui.text {
					title_msg,
					grow = 1,
					text_size = "$font.size.sm",
					color = "$text.primary",
				},
				ds.Switch {
					value = state_val,
					label = title_msg,
					on_change = function(on: boolean)
						run_update({ [field_name] = on })
					end,
				},
			}
		end

		return ui.popover(Menu.panel {
			id = "share-popover",
			open = popover_open,
			anchor = anchor_node,
			placement = { side = "bottom", align = "end", offset = 6 },
			w = POPOVER_W,
			Menu.Group {
				heading = locale.t("multiplayer.share.org_access"),
				ui.presence(function(): string
					local whole_org, local_drivers = policy_flags()
					return `{resolved_host_kind()}:{tostring(whole_org)}:{tostring(local_drivers)}`
				end, function(): Node
					local whole_org, local_drivers = policy_flags()
					local viewer_disabled = not whole_org
					local driver_disabled = not whole_org or (resolved_host_kind() == "local" and not local_drivers)
					local viewer_desc = if viewer_disabled
						then locale.t("multiplayer.policy.whole_org_disabled")
						else locale.t("multiplayer.share.org_viewer_desc")
					local driver_desc = if not whole_org
						then locale.t("multiplayer.policy.whole_org_disabled")
						elseif resolved_host_kind() == "local" and not local_drivers then locale.t("multiplayer.policy.local_drivers_disabled")
						else locale.t("multiplayer.share.org_driver_desc")
					return ui.column {
						w_full = true,
						org_row(
							"share-org-none",
							"none",
							locale.t("multiplayer.share.org_none"),
							locale.t("multiplayer.share.org_none_desc"),
							false
						),
						org_row(
							"share-org-viewer",
							"viewer",
							locale.t("multiplayer.share.org_viewer"),
							viewer_desc,
							viewer_disabled
						),
						org_row(
							"share-org-driver",
							"driver",
							locale.t("multiplayer.share.org_driver"),
							driver_desc,
							driver_disabled
						),
					}
				end),
			},
			ui.show(function(): boolean
				return #current_members:get() > 0 or #addable_members:get() > 0
			end, Menu.Rule {}),
			ui.show(function(): boolean
				return #current_members:get() > 0 or #addable_members:get() > 0
			end, Menu.Group {
				heading = locale.t("multiplayer.share.people_heading"),
				ui.each(current_members, member_row, {
					key = function(m: multiplayer.ShareMember): string
						local _, local_drivers = policy_flags()
						return `{m.user_id}:{m.role}:{resolved_host_kind()}:{tostring(local_drivers)}`
					end,
				}),
				ui.each(addable_members, invite_candidate_row, {
					key = function(m: any): string
						local _, local_drivers = policy_flags()
						return `{multiplayer.member_user_id(m) or ""}:{resolved_host_kind()}:{tostring(local_drivers)}`
					end,
				}),
			}),
			ui.show(function(): boolean
				return resolved_host_kind() == "local"
			end, Menu.Rule {}),
			ui.show(function(): boolean
				return resolved_host_kind() == "local"
			end, Menu.Group {
				heading = locale.t("multiplayer.share.local_safety"),
				local_switch_row("share-switch-local-write", local_write, locale.t("multiplayer.share.local_write_opt_in"), "local_write_opt_in"),
				local_switch_row("share-switch-local-terminal", local_terminal, locale.t("multiplayer.share.local_terminal_opt_in"), "local_terminal_opt_in"),
				local_switch_row("share-switch-owner-approvals", owner_approvals, locale.t("multiplayer.share.owner_only_approvals"), "owner_only_approvals"),
			}),
			ui.show(function(): boolean
				return notice:get() ~= nil
			end, ui.div {
				id = "share-popover-error",
				px = "$space.2",
				py = "$space.1",
				ui.text {
					function(): any
						return notice:get() or ""
					end,
					text_size = "$font.size.xs",
					color = "$zeron.destructive.ink",
				},
			}),
			ui.show(function(): boolean
				return share:get() ~= nil
			end, Menu.Rule {}),
			ui.show(function(): boolean
				return share:get() ~= nil
			end, Menu.Row {
				id = "share-stop-btn",
				icon = "trash-bin-minimalistic",
				label = locale.t("multiplayer.share.stop_sharing"),
				danger = true,
				on_click = function()
					local id = chat_id:peek()
					if not id then
						return
					end
					notice:set(nil)
					multiplayer
						.unshare(id)
						:after(function()
							popover_open:set(false)
						end, function(err: any)
							notice:set(error_message(err))
						end)
				end,
			}),
		})
	end

	return ui.row {
		id = "titlebar-share-controls",
		items = "center",
		gap = "$space.2",
		ui.show(function(): boolean
			return #presence_people:get() > 0
		end, function(): Node
			return ui.row {
				id = "presence-stack",
				items = "center",
				gap = "$space.1",
				ds.AvatarStack {
					people = presence_people:get(),
					size = 20,
					max = 4,
					label = locale.s("multiplayer.presence.stack_label"),
				},
				ui.show(function(): boolean
					return active_status_text:get() ~= ""
				end, ui.row {
					items = "center",
					gap = "$space.1",
					ds.Dot { tone = "success", pulse = true, size = 6 },
					ui.text {
						function(): string
							return active_status_text:get()
						end,
						literal = true,
						text_size = "$font.size.xs",
						color = "$text.secondary",
					},
				}),
			}
		end),
		ds.Button {
			id = "share-team-notes-btn",
			size = "sm",
			tone = "ghost",
			on_click = open_notes_panel,
			ui.row {
				items = "center",
				gap = "$space.1",
				ds.Icon { name = "chat-round-line", size = 14 },
				ui.text {
					locale.t("multiplayer.notes.button"),
					text_size = "$font.size.xs",
					weight = "$font.weight.medium",
				},
				ui.show(function(): boolean
					return #notes_list:get() > 0
				end, ds.Count {
					n = function(): number
						return #notes_list:get()
					end,
					tone = "accent",
				}),
			},
		},
		ui.show(can_manage, function(): Node
			local trigger = ds.Button {
				id = "share-popover-trigger",
				size = "sm",
				tone = "secondary",
				on_click = function()
					local next_open = not popover_open:peek()
					popover_open:set(next_open)
					if next_open then
						ensure_org_data()
					end
				end,
				ui.row {
					items = "center",
					gap = "$space.1",
					ds.Icon { name = "users-group-rounded", size = 14 },
					ui.text {
						locale.t("multiplayer.share.button"),
						text_size = "$font.size.xs",
						weight = "$font.weight.medium",
					},
				},
			}
			return share_popover(trigger)
		end),
	}
end

return M
