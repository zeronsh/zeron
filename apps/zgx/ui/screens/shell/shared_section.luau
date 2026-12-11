--!strict

local auth = require("@account/auth")
local multiplayer = require("@account/multiplayer")
local route = require("@app/screens/shell/route")
local settings_store = require("@app/screens/settings/store")
local ds = require("@ds")
local badge = require("@ds/badge")
local locale = require("@ds/locale")

local M = {}

type FilterKind = "all" | "direct" | "org"

local function matches_filter(share: multiplayer.ShareSummary, filter: FilterKind, my_id: string?): boolean
	if filter == "all" then
		return true
	elseif filter == "org" then
		return share.org_role ~= "none"
	else
		if share.org_role == "none" then
			return true
		end
		if my_id and share.members then
			for _, member in share.members do
				if member.user_id == my_id then
					return true
				end
			end
		end
		return false
	end
end

local function host_label(share: multiplayer.ShareSummary): any
	if share.host_kind == "org_cloud" then
		return locale.t("multiplayer.host.org_cloud")
	elseif share.host_kind == "personal_cloud" then
		return locale.t("multiplayer.host.personal_cloud")
	elseif share.host_device_id and share.host_device_id ~= "" then
		return share.host_device_id
	else
		return locale.t("multiplayer.host.local")
	end
end

local function host_icon(kind: string): any
	if kind == "local" then
		return "laptop"
	end
	return "cloud"
end

local function role_label(role: string): any
	if role == "owner" then
		return locale.t("multiplayer.role.owner")
	elseif role == "driver" then
		return locale.t("multiplayer.role.driver")
	end
	return locale.t("multiplayer.role.viewer")
end

local function role_tone(role: string): badge.Tone
	if role == "owner" then
		return "accent"
	elseif role == "driver" then
		return "success"
	end
	return "neutral"
end

function M.View(): Node
	local expanded = ui.use_state(true)
	local filter = ui.use_state("all" :: FilterKind)

	ui.effect(function()
		if auth.signed_in:get() and #settings_store.members:peek() == 0 then
			settings_store.load_members()
		end
	end)

	local visible = ui.computed(function(): { multiplayer.ShareSummary }
		local shares = multiplayer.shares:get()
		local f = filter:get()
		local user: any = auth.user:get()
		local my_id = if user and type(user.id) == "string" then user.id else nil
		local out: { multiplayer.ShareSummary } = {}
		for _, share in shares do
			if matches_filter(share, f, my_id) then
				table.insert(out, share)
			end
		end
		return out
	end)

	local function filter_pill(id: string, kind: FilterKind, label_msg: any): Node
		local active = function(): boolean
			return filter:get() == kind
		end
		return ui.button {
			id = id,
			px = "$space.2",
			py = "$space.1",
			rounded = "$radius.full",
			cursor = "pointer",
			label = label_msg,
			bg = function()
				return if active() then "$surface.raised" else nil
			end,
			border = function()
				return if active() then "$border.subtle" else nil
			end,
			on_click = function()
				filter:set(kind)
			end,
			ui.text {
				label_msg,
				text_size = "$font.size.xs",
				weight = "$font.weight.medium",
				color = function()
					return if active() then "$text.primary" else "$text.secondary"
				end,
			},
		}
	end

	local function share_row(share: multiplayer.ShareSummary): Node
		local hovered = ui.use_state(false)
		local owner = multiplayer.resolve_member(share.owner_user_id, settings_store.members:get())
		local active_session = function(): boolean
			local s = route.session:get()
			return s ~= nil and s.id == share.chat_id
		end

		return ui.button {
			id = `shared-row-{share.chat_id}`,
			w_full = true,
			px = "$space.2",
			py = "$space.2",
			rounded = "$radius.md",
			cursor = "pointer",
			label = share.title or locale.t("multiplayer.shared.untitled"),
			bg = function()
				if active_session() then
					return "$zeron.menu.selected"
				end
				return if hovered:get() then "$hover" else nil
			end,
			on_hover = function(over: boolean)
				hovered:set(over)
			end,
			on_click = function()
				route.open_session(share.chat_id)
			end,
			ui.column {
				w_full = true,
				gap = "$space.1",
				ui.row {
					w_full = true,
					items = "center",
					gap = "$space.2",
					min_w = 0,
					ds.Avatar {
						seed = share.owner_user_id,
						size = 18,
						src = owner.avatar,
						label = owner.name,
					},
					ds.FadeText {
						if share.title and share.title ~= "" then share.title else locale.t("multiplayer.shared.untitled"),
						grow = 1,
						min_w = 0,
						text_size = "$font.size.sm",
						weight = "$font.weight.medium",
						color = "$text.primary",
					},
					ui.show(function(): boolean
						return #multiplayer.presence_for(share.chat_id) > 0
					end, ui.row {
						items = "center",
						gap = "$space.1",
						shrink = 0,
						ds.Dot {
							tone = "success",
							pulse = true,
							size = 6,
							label = locale.t("multiplayer.presence.active_label"),
						},
						ui.text {
							function(): string
								return tostring(#multiplayer.presence_for(share.chat_id))
							end,
							literal = true,
							text_size = "$font.size.xs",
							color = "$text.tertiary",
						},
					}),
				},
				ui.row {
					w_full = true,
					items = "center",
					gap = "$space.1",
					wrap = true,
					ds.Badge {
						host_label(share),
						icon = host_icon(share.host_kind),
						tone = "neutral",
						look = "outline",
						size = "sm",
					},
					ds.Badge {
						role_label(share.role),
						tone = role_tone(share.role),
						look = "soft",
						size = "sm",
					},
					if share.frozen
						then ds.Badge {
							locale.t("multiplayer.shared.frozen_pill"),
							tone = "warning",
							look = "soft",
							size = "sm",
						}
						else nil,
				},
			},
		}
	end

	return ui.show(function(): boolean
		return #multiplayer.shares:get() > 0 or multiplayer.state:get() == "loading"
	end, ui.column {
		id = "shared-section",
		w_full = true,
		gap = "$space.1",
		ui.button {
			id = "shared-section-toggle",
			w_full = true,
			px = "$space.2",
			py = "$space.1",
			rounded = "$radius.md",
			cursor = "pointer",
			label = locale.t("multiplayer.shared.title"),
			on_click = function()
				expanded:toggle()
			end,
			ui.row {
				w_full = true,
				items = "center",
				gap = "$space.1",
				ds.Icon {
					name = function()
						return if expanded:get() then "alt-arrow-down" else "alt-arrow-right"
					end,
					size = 12,
					color = "$text.tertiary",
				},
				ui.text {
					locale.t("multiplayer.shared.title"),
					text_size = "$font.size.xs",
					weight = "$font.weight.semibold",
					color = "$text.tertiary",
				},
				ui.div { grow = 1 },
				ds.Count {
					n = function(): number
						return #multiplayer.shares:get()
					end,
					tone = "neutral",
				},
			},
		},
		ui.show(expanded, ui.column {
			w_full = true,
			gap = "$space.1",
			ui.row {
				id = "shared-filter-pills",
				w_full = true,
				gap = "$space.1",
				wrap = true,
				filter_pill("shared-filter-all", "all", locale.t("multiplayer.filter.all")),
				filter_pill("shared-filter-direct", "direct", locale.t("multiplayer.filter.direct")),
				filter_pill("shared-filter-org", "org", locale.t("multiplayer.filter.org")),
			},
			ui.each(visible, share_row, {
				key = function(share: multiplayer.ShareSummary): string
					return `{share.chat_id}:{share.acl_version}:{tostring(share.frozen)}:{share.role}:{share.org_role}:{share.title or ""}`
				end,
			}),
			ui.show(function(): boolean
				return #visible:get() == 0 and multiplayer.state:get() ~= "loading"
			end, ui.div {
				id = "shared-empty-filter",
				px = "$space.2",
				py = "$space.1",
				ui.text {
					locale.t("multiplayer.shared.empty_filter"),
					text_size = "$font.size.xs",
					color = "$text.tertiary",
				},
			}),
		}),
	})
end

return M
