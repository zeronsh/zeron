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
	-- The window's size; either may be a function (a size that switches).
	w: number | () -> number,
	h: number | () -> number,
	-- What floats over the window (dialogs, sheets): a modal never mounts
	-- inside the window's clipped frame, so these stand beside it.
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

-- The window's pages as the shell lists them (screens/settings/init.luau and
-- screens/shell/settings: each module's ID and TITLE, its glyph and its
-- group), so the list beside a real page says what it would. (Cloud and
-- Billing list only while the account has Cloud: not here.)
local PAGES: { SettingsTypes.NavItem } = {
	{ heading = "Personal" },
	{ value = "general", label = "General", icon = "settings-minimalistic" },
	{ value = "appearance", label = "Appearance", icon = "tuning" },
	{ value = "activity", label = "Activity", icon = "inbox" },
	{ value = "notifications", label = "Notifications", icon = "bell" },
	{ value = "voice", label = "Voice", icon = "microphone" },
	{ value = "files", label = "Files", icon = "folder" },
	{ value = "shortcuts", label = "Shortcuts", icon = "keyboard" },
	{ value = "appshots", label = "Appshots", icon = "gallery" },
	{ value = "profile", label = "Account", icon = "user-rounded" },
	{ heading = "Browser" },
	{ value = "browser", label = "Browsing", icon = "global" },
	{ value = "browser_history", label = "History", icon = "clock-circle" },
	-- Agents are per device (their installs and logins live
	-- there), whichever device the page is showing.
	{ heading = "Devices" },
	{ value = "providers", label = "Providers", icon = "widget" },
	{ value = "devices", label = "Devices", icon = "laptop" },
	{ value = "projects", label = "Projects", icon = "folder-with-files" },
	{ heading = "Organization" },
	{ value = "members", label = "Members", icon = "users-group-rounded" },
	{ heading = "Customize" },
	{ value = "plugins", label = "Plugins", icon = "widget" },
	{ heading = "Zeron" },
	{ value = "about", label = "About & updates", icon = "info-square" },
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

-- A real screen, built as the app builds it. A fault in it shows what it
-- was in place of the page, so the gallery stays up. `fill`: a screen that
-- takes the height it's given (a plugin's tab).
function M.real(build: () -> Node, fill: boolean?): Node
	local ok, built = pcall(build)
	if ok then
		-- (Marked: tests/styleguide.test.luau checks each Screens page shows
		-- the app's own screen.)
		return ui.column { id = "real-screen", w_full = true, h_full = fill, built }
	end
	return ds.Callout { tone = "danger", title = "This screen didn't build", body = tostring(built) }
end

-- The fixture the Settings pages run on (styleguide/fixtures/settings), and
-- the real screens it brings in. A module's computeds and effects belong to
-- whatever was building when it was first required, and go with it: a
-- screen first loaded while one example was drawn lost its lists as soon as
-- the next example replaced that one. So they are loaded here from a timer,
-- which has no builder, a beat after the page asks, and the page draws once
-- they are there (or says why they aren't).
local fixture: any = nil
local failure: string? = nil
local loading = false
local loaded = ui.state("sg_settings_fixture_loaded", 0)

-- What the fixture pulls in, warmed one a tick (each a fresh require is a
-- script's worth of work: all at once, after a reload, it ran past a
-- script's time budget). Literal requires, so the checker follows them.
local WARM: { () -> any } = {
	function(): any
		return require("@app/settings_stub")
	end,
	function(): any
		return require("@app/screens/settings/store")
	end,
	function(): any
		return require("@app/screens/settings/providers")
	end,
	function(): any
		return require("@app/screens/settings/add_agent")
	end,
	function(): any
		return require("@app/screens/plugins/page")
	end,
	function(): any
		return require("@app/screens/settings/members")
	end,
	function(): any
		return require("@app/screens/settings/profile")
	end,
	function(): any
		return require("@styleguide/fixtures/settings")
	end,
}

local function load_fixture()
	if fixture ~= nil or loading then
		return
	end
	loading = true
	failure = nil
	local step = 1
	local tries = 0
	local function next_step()
		ui.after(0, function()
			local ok, got = pcall(WARM[step])
			if not ok then
				-- (A step that ran out of time once gets another tick.)
				local msg = tostring(got)
				if string.find(msg, "time budget", 1, true) and tries < 2 then
					tries += 1
					next_step()
					return
				end
				failure = msg
				loading = false
				loaded:set(loaded:peek() + 1)
				return
			end
			tries = 0
			if step < #WARM then
				step += 1
				next_step()
				return
			end
			fixture = got
			loading = false
			loaded:set(loaded:peek() + 1)
		end)
	end
	next_step()
end

-- `build(fixture)` once the fixture is loaded; its fault, if it has one, in
-- place of the page.
function M.with_settings(build: (fixture: any) -> Node): Node
	load_fixture()
	return ui.presence(function(): string
		loaded:get()
		return if fixture ~= nil then "ready" elseif failure ~= nil then "failed" else "loading"
	end, function(state: string): Node
		if state == "ready" then
			return build(fixture)
		elseif state == "failed" then
			return ds.Callout { tone = "danger", title = "The Settings fixture didn't load", body = failure or "" }
		end
		return ui.column { w_full = true }
	end, { w_full = true })
end

return M
