ui.theme.strict("warn")
local ds = require("@ds")
local Composer = require("@ds/composer")
ds.setup()
if ui.state("test_place_radii", "default"):peek() == "hot" or ui.shared("test_place_hot_radii", false):peek() == true then
	ui.theme.tokens { zeron = { composer = { radius = 36, tray = { radius = 24 } } } }
end

local art = ui.state("test_place_art", true)
local effect = ui.state("test_place_effect", "scanlines")
local dark = ui.state("test_place_dark", true)
local width = ui.state("test_place_w", 640)
local card = ui.state("test_place_card", false)
local menu_specimen = ui.state("test_place_menu_specimen", false)
local bare = ui.state("test_place_bare", false)
local picture = ui.state("test_place_picture", "plate-1-night")
local usage = ui.state("test_place_usage", { tokens = 408389, window = 1000000 } :: Composer.Usage?)
local reach_default = ui.state("test_place_reach_default", "devices" :: string?)
local fixed = ui.state("test_place_fixed", nil :: Composer.Fixed?)
local reach_picked = ui.state("test_place_reach_picked", nil :: string?)

ui.effect(function()
	ui.theme.follow_system(false)
	ui.theme.current:set(if dark:get() then "zeron-dark" else "zeron-light")
end)

local menu_tokens = ui.state("test_place_menu_tokens", {} :: { [string]: any })
ui.effect(function()
	local _ = ui.theme.current:get()
	menu_tokens:set {
		menu_bg = tostring(ui.theme.get("menu.bg")),
		menu_hover = tostring(ui.theme.get("menu.hover")),
		tint = tostring(ui.theme.get("zeron.menu.tint")),
		hover = tostring(ui.theme.get("hover")),
	}
end)

local HARNESSES: { ds.Harness } = { { id = "claude", label = "Claude", mark = "claude" } }
local MODELS: { ds.Model } = { { value = "opus", label = "Opus 5.5", harness = "claude" } }
local PROJECTS: { Composer.Project } = {
	{ value = "zeron", label = "zeron", hue = "violet" },
	{ value = "atlas", label = "Atlas Platform Monorepo", hue = "teal" },
}
local BRANCHES = {
	{ value = "main", label = "main" },
	{ value = "zeron/create-readme-update-for-onboarding", label = "zeron/create-readme-update-for-onboarding" },
}

local box = ui.ref()
return ui.column {
	ref = box,
	w_full = true,
	h_full = true,
	relative = true,
	overflow = "hidden",
	theme = function(): string
		return if dark:get() then "zeron-dark" else "zeron-light"
	end,
	bg = function(): any
		return ui.raw(if dark:get() then "#111113" else "#f4f4f5", "a capture's backdrop: the window's glass snapshots white")
	end,
	items = "center",
	justify = "center",
	ds.Wallpaper {
		effect = effect,
		shown = function(): boolean
			return art:get() and not bare:get()
		end,
		faded = false,
		width = function(): number
			return box.width or 960
		end,
		key = function(): string
			return picture:get()
		end,
		content = function(): Node
			return ui.div {
				id = `wall-{picture:peek()}`,
				absolute = true,
				left = 0,
				right = 0,
				top = 0,
				bottom = 0,
				ds.wallpaper.Picture { src = `assets/art/{picture:peek()}.jpg`, w = 2100, h = 700, x = 0.62, y = 0.7, zoom = 1.4 },
			}
		end,
	},
	require("@ds/menu_at").Host {},
	ui.column {
		id = "place-shot",
		p = "$space.6",
	ui.column {
		id = "place-stage",
		w = function(): number
			return width:get()
		end :: any,
		ui.show(function(): boolean
			return menu_specimen:get()
		end, ui.row {
			justify = "start",
			pb = "$space.2",
			require("@ds/context_menu") {
				still = require("@ds/editor_menu").entries({
					selected = "dasdasd",
					copyable = true,
					editable = true,
					clipboard = true,
					platform = true,
					looks_up = true,
				}, { takes_paste = true }),
				items = function()
					return nil
				end,
			},
		}),
		ui.show(function(): boolean
			return card:get()
		end, ui.row {
			justify = "end",
			pb = "$space.2",
			ds.context_usage.Card {
				usage = function(): Composer.Usage?
					return usage:get()
				end,
			},
		}),
		ds.Composer {
			value = ui.state("test_place_draft", ""),
			expanded = true,
			menus_below = true,
			access = ui.state("test_place_access", "full" :: string?),
			plan = ui.state("test_place_plan", false),
			model = ui.state("test_place_model", "opus" :: string?),
			effort = ui.state("test_place_effort", "high" :: string?),
			harnesses = HARNESSES,
			models = MODELS,
			project = ui.state("test_place_project", "zeron" :: string?),
			projects = PROJECTS,
			device = ui.state("test_place_device", nil :: string?),
			devices = ui.state("test_place_devices", {} :: { Composer.Device }),
			checkout = ui.state("test_place_checkout", "worktree" :: string?),
			branch = ui.state("test_place_branch", "zeron/create-readme-update-for-onboarding" :: string?),
			branches = BRANCHES,
			reach = ui.state("test_place_reach", nil :: string?),
			reach_default = function(): string?
				return reach_default:get()
			end,
			branch_fixed = function(): Composer.Fixed?
				return fixed:get()
			end,
			on_reach = function(r: string)
				reach_picked:set(r)
			end,
			context = function(): number
				local u = usage:get()
				return if u and u.tokens and u.window then u.tokens / u.window else 0
			end,
			usage = function(): Composer.Usage?
				return usage:get()
			end,
			over_art = function(): boolean
				return art:get()
			end,
		},
	},
	},
}
