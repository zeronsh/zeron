local ds = require("@ds")
local SettingsTypes = require("@ds/settings")

local M = {}

local TITLEBAR = ds.Onboarding.TITLEBAR
local LIGHT, LIGHT_GAP, LIGHT_X = 12, 8, 13

local LIGHTS = { "#ff5f57", "#febc2e", "#28c840" }

local function lights(): Node
	local dots: { Node } = {}
	for _, color in LIGHTS do
		table.insert(dots, ui.div { w = LIGHT, h = LIGHT, rounded = "$radius.full", bg = ui.raw(color, "macOS's own window buttons") })
	end
	return ui.row {
		absolute = true,
		left = LIGHT_X,
		top = (TITLEBAR - LIGHT) / 2,
		gap = ui.raw(LIGHT_GAP, "macOS's step from one window button to the next"),
		aria_hidden = true,
		pointer_events = "none",
		table.unpack(dots),
	}
end

export type Stage = {
	states: { { value: string, label: string } }?,
	state: State<string>?,
	also: Node?,
	w: number | () -> number,
	h: number,
	overlays: { Node }?,
	[number]: Child,
}

function M.stage(props: Stage): Node
	local screen: { any } = {}
	for _, c in ipairs(props :: any) do
		table.insert(screen, c)
	end
	return ui.column {
		w_full = true,
		gap = "$space.3",
		items = "start",
		if (props.states and props.state) or props.also
			then ui.row {
				gap = "$space.3",
				items = "center",
				flex_wrap = true,
				if props.states and props.state
					then ds.Segmented { value = props.state, options = props.states, label = "State" }
					else nil,
				props.also,
			}
			else nil,
		table.unpack(props.overlays or {}),
		ui.column {
			id = "stage",
			w_full = true,
			max_w = props.w,
			h = props.h,
			shrink = 0,
			relative = true,
			rounded = "$radius.xl",
			border = 1,
			border_color = "$border.subtle",
			bg = "$zeron.window",
			overflow = "hidden",
			table.unpack(screen),
			lights(),
			ds.toast.Host {},
		},
	}
end

export type Step = ds.OnboardingStep
export type Forward = ds.OnboardingForward
export type Quiet = ds.OnboardingQuiet
export type Form = ds.OnboardingForm

M.step = ds.Onboarding.Step
M.scroll_step = ds.Onboarding.ScrollStep
M.forward = ds.Onboarding.Forward
M.quiet = ds.Onboarding.Quiet
M.back = ds.Onboarding.Back
M.form = ds.Onboarding.Form

function M.window(props: { narrow: (() -> boolean)?, fixed: boolean?, [number]: Child }): Node
	local kids: { any } = {}
	for _, c in ipairs(props :: any) do
		table.insert(kids, c)
	end
	local narrow = props.narrow
	local px = if narrow
		then function()
			return if narrow() then "$space.4" else "$space.6"
		end
		else "$space.6"
	local page: Node
	if props.fixed then
		page = ui.column {
			w_full = true,
			grow = 1,
			min_h = 0,
			items = "center",
			px = px,
			pt = "$space.4",
			pb = "$space.6",
			table.unpack(kids),
		}
	else
		page = ui.scroll {
			w_full = true,
			grow = 1,
			min_h = 0,
			fade = { 16, 16 },
			fade_overflow = true,
			ui.column {
				w_full = true,
				items = "center",
				px = px,
				pt = "$space.4",
				pb = "$space.6",
				table.unpack(kids),
			},
		}
	end
	return ui.column {
		w_full = true,
		h_full = true,
		ui.div { h = TITLEBAR, w_full = true, shrink = 0 },
		page,
	}
end

local PAGES: { SettingsTypes.NavItem } = {
	{ heading = "Personal" },
	{ value = "profile", label = "Profile", icon = "user-rounded" },
	{ value = "appearance", label = "Appearance", icon = "tuning" },
	{ value = "shortcuts", label = "Shortcuts", icon = "keyboard" },
	{ heading = "Devices" },
	{ value = "providers", label = "Providers", icon = "widget" },
	{ heading = "Organization" },
	{ value = "members", label = "Members", icon = "users-group-rounded" },
	{ value = "plugins", label = "Plugins", icon = "plug-circle" },
	{ value = "billing", label = "Billing", icon = "wallet" },
}

function M.settings(props: { page: string, [number]: Child }): Node
	local page = ui.state(`settings_at_{props.page}`, props.page)
	local room = ui.ref()
	local function wide(): boolean
		return (room.width or 900) >= 640
	end
	return ui.row {
		ref = room,
		w_full = true,
		h_full = true,
		ui.show(wide, ds.Settings.Nav {
				value = page,
				top = TITLEBAR,
				on_choose = function() end,
				items = PAGES,
			}),
		ui.column {
			grow = 1,
			min_w = 0,
			h_full = true,
			ui.div { h = TITLEBAR, w_full = true, shrink = 0 },
			ui.scroll {
				w_full = true,
				grow = 1,
				min_h = 0,
				fade = { 16, 16 },
				fade_overflow = true,
				ui.column { w_full = true, items = "center", px = "$space.6", pt = "$space.4", pb = "$space.6", props[1] },
			},
		},
	}
end

return M
